//! Directory reads happen outside the database transaction. A generation
//! prevents a stale worker from publishing over newer rules or observations.
use super::{Config, Error, Result, Role, Service, service::record_change};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    time::Duration,
};
use tokio::time::timeout;
use uuid::Uuid;

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Readers {
    openldap: Option<Bind>,
    active_directory: Option<Bind>,
    google_refresh_token: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Bind {
    pub dn: String,
    pub password: String,
}
impl Readers {
    pub fn validate(&self, cfg: &Config) -> Result<()> {
        for (reader, dir) in [
            (&self.openldap, &cfg.openldap),
            (&self.active_directory, &cfg.active_directory),
        ] {
            if let Some(b) = reader
                && (dir.is_none()
                    || b.dn.trim().is_empty()
                    || b.dn.len() > 1024
                    || b.dn.chars().any(char::is_control)
                    || b.password.is_empty()
                    || b.password.len() > 2048
                    || b.password.contains('\0'))
            {
                return Err(Error::Invalid);
            }
        }
        if self.google_refresh_token.as_ref().is_some_and(|v| {
            cfg.google.is_none()
                || !(16..=4096).contains(&v.len())
                || v.chars().any(char::is_whitespace)
        }) {
            return Err(Error::Invalid);
        }
        Ok(())
    }
    pub fn enabled(&self) -> Vec<&'static str> {
        [
            ("openldap", self.openldap.is_some()),
            ("active_directory", self.active_directory.is_some()),
            ("google", self.google_refresh_token.is_some()),
        ]
        .into_iter()
        .filter_map(|(p, on)| on.then_some(p))
        .collect()
    }
    pub fn check(&self, provider: &str, group: &str) -> Result<()> {
        if !self.enabled().contains(&provider)
            || group.trim() != group
            || group.chars().any(char::is_control)
            || if provider == "google" {
                !super::name(group) || group.contains('.')
            } else {
                !group.contains('=') || group.len() > 1024
            }
        {
            return Err(Error::Invalid);
        }
        Ok(())
    }
}

struct Rule {
    id: String,
    provider: String,
    group: String,
    scope: String,
    team: String,
    role: String,
    product_role: Option<String>,
    policy: String,
    provider_tag: String,
}
impl Rule {
    fn valid(&self, service: &Service, fleet: &crate::transport::Fleet) -> bool {
        let Ok(role) = <Role as clap::ValueEnum>::from_str(&self.role, false) else {
            return false;
        };
        self.provider_tag == service.cfg.directory_tag()
            && service
                .cfg
                .group_readers
                .check(&self.provider, &self.group)
                .is_ok()
            && service
                .validate_product_role(&self.scope, role, self.product_role.as_deref())
                .is_ok()
            && service
                .policy(fleet, &self.scope, role)
                .is_ok_and(|policy| policy == self.policy)
    }
    async fn members(&self, cfg: &Config) -> Result<HashSet<String>> {
        let readers = &cfg.group_readers;
        match self.provider.as_str() {
            "google" => {
                cfg.google
                    .as_ref()
                    .ok_or(Error::Invalid)?
                    .members(
                        readers
                            .google_refresh_token
                            .as_deref()
                            .ok_or(Error::Invalid)?,
                        &self.group,
                    )
                    .await
            }
            provider => {
                let (dir, reader) = match provider {
                    "openldap" => (&cfg.openldap, &readers.openldap),
                    "active_directory" => (&cfg.active_directory, &readers.active_directory),
                    _ => return Err(Error::Invalid),
                };
                dir.as_ref()
                    .ok_or(Error::Invalid)?
                    .members(reader.as_ref().ok_or(Error::Invalid)?, &self.group)
                    .await
            }
        }
    }
}

impl Service {
    pub fn has_readers(&self) -> bool {
        !self.cfg.group_readers.enabled().is_empty()
    }
    pub async fn sync_groups(&self, fleet: &crate::transport::Fleet) -> Result<Value> {
        let (_permit, mut db) = self.client().await?;
        let aud = &self.cfg.audience;
        let revision: i64 = db
            .query_one("SELECT revision FROM directory_sync", &[])
            .await?
            .try_get(0)?;
        let rules = db
            .query(
                "SELECT id,provider,group_key,scope,team,role,product_role,policy,provider_tag
            FROM directory_rules WHERE audience=$1 ORDER BY id",
                &[aud],
            )
            .await?
            .into_iter()
            .map(|r| {
                Ok(Rule {
                    id: r.try_get(0)?,
                    provider: r.try_get(1)?,
                    group: r.try_get(2)?,
                    scope: r.try_get(3)?,
                    team: r.try_get(4)?,
                    role: r.try_get(5)?,
                    product_role: r.try_get(6)?,
                    policy: r.try_get(7)?,
                    provider_tag: r.try_get(8)?,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        if rules.is_empty() {
            return Ok(json!({"granted":0,"revoked":0,"failures":0,"conflicts":0}));
        }
        let mut observed = HashMap::new();
        let mut failed = HashSet::new();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(45);
        for rule in &rules {
            let key = (&rule.provider, &rule.group);
            if rule.valid(self, fleet) && !observed.contains_key(&key) {
                let users = tokio::time::timeout_at(
                    deadline,
                    timeout(Duration::from_secs(10), rule.members(&self.cfg)),
                )
                .await
                .ok()
                .and_then(|r| r.ok())
                .and_then(Result::ok);
                observed.insert(key, users);
            }
            if !rule.valid(self, fleet) || observed.get(&key).is_none_or(Option::is_none) {
                failed.insert((&rule.provider, &rule.scope));
            }
        }
        let tx = db.transaction().await?;
        tx.execute("LOCK TABLE resources IN SHARE ROW EXCLUSIVE MODE", &[])
            .await?;
        if tx.execute("UPDATE directory_sync SET revision=revision+1,checked_at=clock_timestamp(),failures=$1
            WHERE revision=$2",&[&(failed.len() as i32),&revision]).await?!=1 {return Err(Error::Conflict)}
        // Never match by login name or email. Never overwrite a direct grant.
        let accounts = tx
            .query(
                "SELECT id,ldap_uuid,ad_guid,google_sub FROM accounts
                WHERE enabled AND password_hash IS NULL ORDER BY id FOR UPDATE",
                &[],
            )
            .await?;
        let mut desired = HashMap::new();
        let mut conflicts = HashSet::new();
        for row in &accounts {
            let account: String = row.try_get(0)?;
            for rule in &rules {
                if failed.contains(&(&rule.provider, &rule.scope)) {
                    continue;
                }
                let ix = match rule.provider.as_str() {
                    "openldap" => 1,
                    "active_directory" => 2,
                    "google" => 3,
                    _ => return Err(Error::Unavailable),
                };
                let Some(external) = row.try_get::<_, Option<&str>>(ix)? else {
                    continue;
                };
                if !observed
                    .get(&(&rule.provider, &rule.group))
                    .and_then(Option::as_ref)
                    .is_some_and(|ids| ids.contains(external))
                {
                    continue;
                }
                let key = (account.clone(), rule.scope.clone());
                if let Some(other) = desired.insert(key.clone(), rule)
                    && (other.role != rule.role || other.product_role != rule.product_role)
                {
                    conflicts.insert(key);
                }
            }
        }
        for key in &conflicts {
            desired.remove(key);
        }
        tx.execute(
            "UPDATE directory_sync SET conflicts=$1",
            &[&(conflicts.len() as i32)],
        )
        .await?;
        let mut revoked = 0;
        let mut renewed = Vec::<String>::new();
        let mut manual = 0;
        let current = tx
            .query(
                "SELECT id,account,team,scope,coalesce(product_role,role),directory_rule,
            valid_until>clock_timestamp() FROM bindings WHERE audience=$1 FOR UPDATE",
                &[aud],
            )
            .await?;
        for row in current {
            let id: String = row.try_get(0)?;
            let account: String = row.try_get(1)?;
            let scope: String = row.try_get(3)?;
            let key = (account.clone(), scope.clone());
            let Some(old) = row.try_get::<_, Option<&str>>(5)? else {
                desired.remove(&key);
                manual += 1;
                continue;
            };
            if desired.get(&key).is_some_and(|rule| rule.id == old) && row.try_get::<_, bool>(6)? {
                renewed.push(id);
                desired.remove(&key);
                continue;
            }
            tx.execute("DELETE FROM bindings WHERE id=$1", &[&id])
                .await?;
            record_change(
                &tx,
                aud,
                "directory",
                "group_revoke",
                [&account, row.try_get(2)?, &scope, row.try_get(4)?],
            )
            .await?;
            revoked += 1;
        }
        if desired.len() + renewed.len() + manual > 4096 {
            return Err(Error::Conflict);
        }
        tx.execute("UPDATE bindings SET valid_until=clock_timestamp()+interval '3 minutes' WHERE id=ANY($1)",&[&renewed]).await?;
        for ((account, scope), rule) in &desired {
            tx.execute("INSERT INTO bindings(id,account,audience,scope,team,role,policy,product_role,directory_rule,valid_until)
             VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,clock_timestamp()+interval '3 minutes')",
             &[&Uuid::new_v4().to_string(),account,aud,scope,&rule.team,&rule.role,&rule.policy,&rule.product_role,&rule.id]).await?;
            record_change(
                &tx,
                aud,
                "directory",
                "group_grant",
                [
                    account,
                    &rule.team,
                    scope,
                    rule.product_role.as_deref().unwrap_or(&rule.role),
                ],
            )
            .await?;
        }
        tx.commit().await?;
        Ok(
            json!({"granted":desired.len(),"revoked":revoked,"renewed":renewed.len(),"conflicts":conflicts.len(),"failures":failed.len()}),
        )
    }
}
