use super::factors::{Attempt, Engine, Factors, Manage, Start, Subject, Verify};
use super::{Config, Error, Result, event, invalidate, name};
use crate::transport::Fleet;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::{sync::Semaphore, time::timeout};
use tokio_postgres::{Client, Transaction};
use uuid::Uuid;

pub(crate) struct Service {
    root: std::path::PathBuf,
    pub(super) cfg: Config,
    pub(super) flows: super::google::Flows,
    dummy_hash: String,
    slots: Semaphore,
    // Reuse authenticated connections, never an authorization decision.
    // Only completed, non-transactional introspections return a connection.
    idle_checks: Mutex<Vec<(Instant, Client)>>,
    pub(super) auth: Arc<Semaphore>,
    attempts: Mutex<Attempts>,
}
#[derive(Default)]
struct Attempts {
    window: Option<Instant>,
    names: HashMap<String, u8>,
    total: u16,
}
impl Attempts {
    fn allow(&mut self, username: &str) -> bool {
        if self
            .window
            .is_none_or(|at| at.elapsed() >= Duration::from_secs(60))
        {
            *self = Self {
                window: Some(Instant::now()),
                ..Default::default()
            };
        }
        if self.total >= 120 {
            return false;
        }
        self.total += 1;
        let attempts = self.names.entry(username.to_owned()).or_default();
        *attempts += 1;
        *attempts <= 10
    }
}

#[derive(
    Deserialize, Serialize, clap::ValueEnum, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug,
)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Role {
    Viewer,
    Member,
    Auditor,
    Operator,
}
impl Role {
    pub(super) fn code(self) -> &'static str {
        match self {
            Self::Member => "member",
            Self::Viewer => "viewer",
            Self::Auditor => "auditor",
            Self::Operator => "operator",
        }
    }
}
#[derive(Serialize, PartialEq, Eq)]
pub(crate) struct Binding {
    pub id: String,
    pub account: String,
    pub team: String,
    pub scope: String,
    pub role: Role,
    pub policy: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub product_role: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub directory_rule: Option<String>,
    #[serde(skip)]
    pub role_mfa: bool,
}
pub(crate) struct Principal {
    pub id: String,
    pub username: String,
    pub bindings: Vec<Binding>,
}
#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Change {
    Grant {
        account: Uuid,
        team: String,
        scope: String,
        role: Role,
        policy: String,
        product_role: Option<String>,
    },
    SetProductRole {
        binding: Uuid,
        product_role: String,
    },
    MapGroup {
        provider: String,
        group: String,
        team: String,
        scope: String,
        role: Role,
        product_role: Option<String>,
        policy: String,
    },
    UnmapGroup {
        id: Uuid,
    },
    SyncGroups,
    RegisterWorkload {
        client_id: String,
        team: String,
        kind: String,
        agent: String,
        fingerprint: String,
        routes: Vec<String>,
    },
    RevokeWorkload {
        id: Uuid,
    },
    Revoke {
        binding: Uuid,
    },
    SetRole {
        binding: Uuid,
        role: Role,
    },
    RevokeSessions {
        account: Uuid,
    },
    SetEnabled {
        account: Uuid,
        enabled: bool,
    },
}

fn load_factors(row: &tokio_postgres::Row, index: usize) -> Result<Factors> {
    match row.try_get::<_, Option<&str>>(index)? {
        None => Ok(Factors::default()),
        Some(value) => serde_json::from_str(value).map_err(|_| Error::Unavailable),
    }
}
async fn save_factors(tx: &Transaction<'_>, account: &str, record: &Factors) -> Result<()> {
    let data = serde_json::to_string(record).map_err(|_| Error::Unavailable)?;
    tx.execute(
        "UPDATE accounts SET factors=$1 WHERE id=$2",
        &[&data, &account],
    )
    .await?;
    Ok(())
}

impl Service {
    pub fn configured(root: &std::path::Path) -> anyhow::Result<Option<Self>> {
        let path = root.join("team-access.json");
        if let Err(e) = path.symlink_metadata()
            && e.kind() == std::io::ErrorKind::NotFound
        {
            return Ok(None);
        }
        Config::read(&path)
            .and_then(|cfg| Self::new(cfg, root))
            .map(Some)
            .map_err(|_| anyhow::anyhow!("invalid private team-access.json"))
    }
    pub(super) fn new(cfg: Config, root: &std::path::Path) -> Result<Self> {
        let dummy_hash = crate::owner::hash_password(&Uuid::new_v4().to_string())
            .map_err(|_| Error::Unavailable)?;
        Ok(Self {
            cfg,
            root: root.to_owned(),
            flows: Default::default(),
            dummy_hash,
            slots: Semaphore::new(12),
            idle_checks: Mutex::default(),
            auth: Arc::new(Semaphore::new(3)),
            attempts: Mutex::default(),
        })
    }
    pub(super) fn session_tag(&self) -> Result<String> {
        Ok(crate::owner::mfa_state(&self.root)?.tag(self.cfg.provider_tag()))
    }
    pub async fn validate_policy(&self, policy: &super::mfa_policy::Policy) -> Result<()> {
        policy.validate()?;
        if policy
            .applications
            .iter()
            .any(|id| !self.cfg.applications.iter().any(|app| app.client_id == *id))
        {
            return Err(Error::Invalid);
        }
        let (_permit, db) = self.client().await?;
        let accounts: std::collections::HashSet<String> = db
            .query("SELECT id FROM accounts", &[])
            .await?
            .into_iter()
            .map(|r| r.get(0))
            .collect();
        if policy
            .administrators
            .union(&policy.purchase_approvers)
            .any(|id| !accounts.contains(&id.to_string()))
        {
            return Err(Error::Invalid);
        }
        Ok(())
    }
    pub fn audience(&self) -> &str {
        &self.cfg.audience
    }
    pub(super) async fn client(&self) -> Result<(tokio::sync::SemaphorePermit<'_>, Client)> {
        let permit = self.slots.try_acquire().map_err(|_| Error::Busy)?;
        let cached = {
            let mut idle = self.idle_checks.lock().map_err(|_| Error::Unavailable)?;
            idle.retain(|(at, db)| at.elapsed() < Duration::from_secs(60) && !db.is_closed());
            idle.pop()
        };
        let client = if let Some((_, client)) = cached {
            Config::verify_role(&client).await?;
            client
        } else {
            self.cfg.connect().await?
        };
        self.cfg.check_store(&client).await?;
        Ok((permit, client))
    }
    pub(super) fn finish_check(&self, db: Client) {
        if let Ok(mut idle) = self.idle_checks.lock()
            && idle.len() < 12
        {
            idle.push((Instant::now(), db));
        }
    }
    pub async fn refused(&self, account: &str, event_name: &str) -> Result<()> {
        let (_permit, mut client) = self.client().await?;
        let tx = client.transaction().await?;
        event(&tx, &self.cfg, account, event_name, Some(account)).await?;
        tx.commit().await?;
        Ok(())
    }
    pub async fn logout(&self, token: &str) -> Result<()> {
        let (_permit, mut client) = self.client().await?;
        let tx = client.transaction().await?;
        let deleted = tx
            .query_opt(
                "DELETE FROM sessions WHERE digest=$1 AND audience=$2 RETURNING account",
                &[&digest(token)?, &self.cfg.audience],
            )
            .await?;
        if let Some(row) = deleted {
            let account: String = row.try_get(0)?;
            event(&tx, &self.cfg, &account, "logout", Some(&account)).await?;
        }
        tx.commit().await?;
        Ok(())
    }
    pub(super) fn policy(&self, fleet: &Fleet, scope: &str, role: Role) -> Result<String> {
        if role == Role::Member {
            return self
                .cfg
                .applications
                .iter()
                .find(|a| a.scope() == scope)
                .map(|a| a.policy())
                .ok_or(Error::Invalid);
        }
        let target = crate::node::team::target(fleet, scope).map_err(|_| Error::Invalid)?;
        if role == Role::Operator && !target.control {
            return Err(Error::Invalid);
        }
        Ok(target.policy)
    }
    pub fn check_product_hosts(&self, origin: &url::Url) -> anyhow::Result<()> {
        for app in &self.cfg.applications {
            let redirect = url::Url::parse(&app.redirect_uri)?;
            anyhow::ensure!(
                redirect.host_str() != origin.host_str(),
                "managed applications must use a different hostname from Manager"
            );
        }
        Ok(())
    }
    pub fn google_enabled(&self) -> bool {
        self.cfg.google.is_some()
    }
    pub fn has_products(&self) -> bool {
        !self.cfg.applications.is_empty()
    }
    pub async fn list(&self, fleet: &Fleet) -> Result<Value> {
        let (_permit, client) = self.client().await?;
        let users = client
            .query(
                "SELECT a.id,a.username,a.enabled,
                    (SELECT count(*) FROM sessions s WHERE s.account=a.id AND s.audience=$1
                     AND s.provider_tag=$2 AND s.revision=a.revision AND s.expires_at>clock_timestamp()),
                    (a.factors::json->>'otp') IS NOT NULL,
                    coalesce(json_array_length(a.factors::json->'keys'),0),
                    CASE WHEN a.ad_guid IS NOT NULL THEN 'active_directory'
                         WHEN a.ldap_uuid IS NOT NULL THEN 'openldap'
                         WHEN a.google_sub IS NOT NULL THEN 'google' ELSE 'password' END
                 FROM accounts a ORDER BY a.username LIMIT 1001",
                &[&self.cfg.audience, &self.session_tag()?],
            )
            .await?;
        if users.len() > 1000 {
            return Err(Error::Unavailable);
        }
        let grants = bindings(&client, &self.cfg, None).await?;
        let policy = crate::owner::mfa_state(&self.root)?.policy;
        let accounts = users
            .iter()
            .map(|row| {
                let id: String = row.try_get(0)?;
                let required = policy.required(&id, &grants)?;
                Ok(
                    json!({"id":id, "mfa_required":required,"provider":row.try_get::<_,String>(6)?,
                    "username":row.try_get::<_,String>(1)?,"enabled":row.try_get::<_,bool>(2)?,
                    "sessions":row.try_get::<_,i64>(3)?,
                    "totp":row.try_get::<_,bool>(4)?,"passkeys":row.try_get::<_,i32>(5)?}),
                )
            })
            .collect::<Result<Vec<_>>>()?;
        let applications=self.cfg.applications.iter().map(|a|json!({"scope":a.scope(),"policy":a.policy(),"application":true,"redirect_uri":a.redirect_uri,"roles":a.roles,"workloads":a.workloads})).collect::<Vec<_>>();
        Ok(
            json!({"authorization":self.authorization_list(&client).await?,"accounts":accounts,"bindings":grants,"applications":applications,"targets":crate::node::team::targets(fleet)}),
        )
    }
}
pub(super) fn digest(token: &str) -> Result<Vec<u8>> {
    if !token.starts_with("team.")
        || token.len() != 69
        || !token[5..].bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Err(Error::Denied);
    }
    Ok(Sha256::digest(token.as_bytes()).to_vec())
}

async fn bindings(
    client: &impl tokio_postgres::GenericClient,
    cfg: &Config,
    account: Option<&str>,
) -> Result<Vec<Binding>> {
    let rows = client
        .query(
            "SELECT id,account,team,scope,role,policy,product_role,directory_rule FROM bindings
        WHERE audience=$1 AND ($2::text IS NULL OR account=$2) AND (directory_rule IS NULL OR
        (valid_until>clock_timestamp() AND EXISTS (SELECT 1 FROM directory_rules r
        WHERE r.id=bindings.directory_rule AND r.provider_tag=$3 AND r.provider=ANY($4))))
        ORDER BY scope,account LIMIT 4097",
            &[
                &cfg.audience,
                &account,
                &cfg.directory_tag(),
                &cfg.group_readers.enabled(),
            ],
        )
        .await?;
    if rows.len() > 4096 {
        return Err(Error::Unavailable);
    }
    rows.iter()
        .map(|row| {
            let role = match row.try_get::<_, &str>(4)? {
                "member" => Role::Member,
                "viewer" => Role::Viewer,
                "operator" => Role::Operator,
                "auditor" => Role::Auditor,
                _ => return Err(Error::Unavailable),
            };
            let scope: String = row.try_get(3)?;
            let product_role: Option<String> = row.try_get(6)?;
            let role_mfa = product_role.as_ref().is_some_and(|r| {
                cfg.applications
                    .iter()
                    .find(|a| a.scope() == scope)
                    .and_then(|a| a.roles.get(r))
                    .copied()
                    .unwrap_or(false)
            });
            Ok(Binding {
                product_role,
                role_mfa,
                directory_rule: row.try_get(7)?,
                id: row.try_get(0)?,
                account: row.try_get(1)?,
                team: row.try_get(2)?,
                scope: row.try_get(3)?,
                role,
                policy: row.try_get(5)?,
            })
        })
        .collect()
}

impl Service {
    pub async fn login(
        &self,
        engine: &Engine,
        username: String,
        password: String,
    ) -> Result<Value> {
        if !crate::owner::valid_username(&username)
            || password.is_empty()
            || password.len() > 512
            || password.contains('\0')
        {
            return Err(Error::Denied);
        }
        if !self
            .attempts
            .lock()
            .map_err(|_| Error::Unavailable)?
            .allow(&username)
        {
            return Err(Error::Busy);
        }
        let permit = self
            .auth
            .clone()
            .try_acquire_owned()
            .map_err(|_| Error::Busy)?;
        let (_slot, mut client) = self.client().await?;
        let row = client.query_opt(
            "SELECT id,revision,password_hash,ldap_uuid,ad_guid FROM accounts WHERE username=$1 AND enabled",
            &[&username],
        ).await?;
        let (id, revision, hash, ldap, ad) = match row {
            Some(r) => (
                r.try_get::<_, String>(0)?,
                r.try_get::<_, i64>(1)?,
                r.try_get::<_, Option<String>>(2)?,
                r.try_get::<_, Option<String>>(3)?,
                r.try_get::<_, Option<String>>(4)?,
            ),
            None => (String::new(), 0, None, None, None),
        };
        let verified = if let Some(uuid) = ldap.or_else(|| ad.clone()) {
            let dir = if ad.is_some() {
                &self.cfg.active_directory
            } else {
                &self.cfg.openldap
            }
            .as_ref()
            .ok_or(Error::Denied)?;
            timeout(
                Duration::from_secs(5),
                dir.verify(&username, &password, &uuid),
            )
            .await
            .map_err(|_| Error::Unavailable)??
        } else {
            let local = hash.is_some();
            let encoded = hash.unwrap_or_else(|| self.dummy_hash.clone());
            tokio::task::spawn_blocking(move || {
                let _permit = permit;
                crate::owner::verify_password(&encoded, &password).unwrap_or(false) && local
            })
            .await
            .map_err(|_| Error::Unavailable)?
        };
        self.issue(engine, &mut client, id, revision, verified, None)
            .await
    }

    pub(super) async fn google_session(&self, engine: &Engine, subject: &str) -> Result<Value> {
        let (_permit, mut client) = self.client().await?;
        let row = client
            .query_opt(
                "SELECT id,revision FROM accounts WHERE enabled AND google_sub=$1",
                &[&subject],
            )
            .await?;
        let (id, revision) = match row {
            Some(row) => (row.try_get(0)?, row.try_get(1)?),
            None => (String::new(), 0),
        };
        self.issue(engine, &mut client, id, revision, true, None)
            .await
    }
    pub async fn verify_factor(&self, engine: &Engine, verify: Verify) -> Result<Value> {
        let (_slot, mut db) = self.client().await?;
        match verify {
            Verify::Passkey { username } => {
                if !crate::owner::valid_username(&username) {
                    return Err(Error::Denied);
                }
                if !self
                    .attempts
                    .lock()
                    .map_err(|_| Error::Unavailable)?
                    .allow(&username)
                {
                    return Err(Error::Busy);
                }
                // Externally managed users must authenticate with their provider
                // before using any registered factor, even a verified passkey.
                let row = db
                    .query_opt(
                        "SELECT id,revision,factors FROM accounts a WHERE username=$1
                    AND enabled AND password_hash IS NOT NULL AND factors IS NOT NULL
                    AND EXISTS(SELECT 1 FROM bindings WHERE account=a.id AND audience=$2)",
                        &[&username, &self.cfg.audience],
                    )
                    .await?
                    .ok_or(Error::Denied)?;
                let record = load_factors(&row, 2)?;
                engine.start(
                    Subject::Team(row.try_get(0)?, row.try_get(1)?),
                    &record,
                    Start::PasskeyOnly,
                )
            }
            Verify::Finish { challenge, proof } => {
                let attempt = engine.attempt(challenge, proof)?;
                let Subject::Team(id, revision) = &attempt.subject else {
                    return Err(Error::Denied);
                };
                self.issue(engine, &mut db, id.clone(), *revision, true, Some(attempt))
                    .await
            }
            Verify::Enroll { ticket, action } => {
                let subject = engine.setup_subject(ticket)?;
                let Subject::Team(id, revision) = &subject else {
                    return Err(Error::Denied);
                };
                let tx = db.transaction().await?;
                let row=tx.query_opt("SELECT username,factors FROM accounts WHERE id=$1 AND revision=$2 AND enabled FOR UPDATE",&[id,revision]).await?.ok_or(Error::Denied)?;
                let grants = bindings(&tx, &self.cfg, Some(id)).await?;
                if grants.is_empty()
                    || !crate::owner::mfa_state(&self.root)?
                        .policy
                        .required(id, &grants)?
                {
                    return Err(Error::Denied);
                }
                let mut record = load_factors(&row, 1)?;
                let (reply, change) = engine.setup_only(
                    ticket,
                    subject.clone(),
                    &mut record,
                    row.try_get(0)?,
                    action,
                )?;
                if let Some(name) = change {
                    self.change_factors(&tx, id, &record, name).await?;
                }
                tx.commit().await?;
                Ok(reply)
            }
            Verify::Google => Err(Error::Denied),
        }
    }

    pub async fn manage_factor(
        &self,
        engine: &Engine,
        token: &str,
        action: Manage,
    ) -> Result<Value> {
        let (_slot, mut db) = self.client().await?;
        let tx = db.transaction().await?;
        let hash = digest(token)?;
        let state = crate::owner::mfa_state(&self.root)?;
        let row = tx.query_opt(
            "SELECT a.id,a.username,a.revision,a.factors,s.authenticated_at>clock_timestamp()-interval '5 minutes'
             FROM accounts a JOIN sessions s ON s.account=a.id AND s.revision=a.revision
             WHERE s.digest=$1 AND s.audience=$2 AND s.provider_tag=$3 AND a.enabled
             AND s.expires_at>clock_timestamp() FOR UPDATE OF a,s",
            &[&hash, &self.cfg.audience, &state.tag(self.cfg.provider_tag())],
        )
        .await?
        .ok_or(Error::Denied)?;
        let id: String = row.try_get(0)?;
        if !matches!(action, Manage::Status) && !row.try_get::<_, bool>(4)? {
            return Err(Error::Conflict);
        }
        let mut record = load_factors(&row, 3)?;
        let grants = bindings(&tx, &self.cfg, Some(&id)).await?;
        let required = state.policy.required(&id, &grants)?;
        let (reply, change) = engine.manage_protected(
            required,
            &mut record,
            Subject::Team(id.clone(), row.try_get(2)?),
            row.try_get(1)?,
            hash.try_into().map_err(|_| Error::Unavailable)?,
            action,
        )?;
        if let Some(name) = change {
            self.change_factors(&tx, &id, &record, name).await?;
        }
        tx.commit().await?;
        Ok(reply)
    }

    async fn change_factors(
        &self,
        tx: &Transaction<'_>,
        id: &str,
        record: &Factors,
        name: &str,
    ) -> Result<()> {
        tx.execute("DELETE FROM passkey_owners WHERE account=$1", &[&id])
            .await?;
        for key in record.credential_ids() {
            tx.execute(
                "INSERT INTO passkey_owners(credential,account) VALUES($1,$2)",
                &[&key, &id],
            )
            .await?;
        }
        save_factors(tx, id, record).await?;
        invalidate(tx, id).await?;
        event(tx, &self.cfg, id, name, Some(id)).await
    }

    async fn issue(
        &self,
        engine: &Engine,
        client: &mut Client,
        id: String,
        revision: i64,
        verified: bool,
        attempt: Option<Attempt>,
    ) -> Result<Value> {
        let tx = client.transaction().await?;
        // A reset, reassignment or suspension while a password is being checked invalidates that proof.
        let current = tx
            .query_opt(
                "SELECT factors,google_sub IS NOT NULL FROM accounts WHERE id=$1 AND revision=$2 AND enabled FOR UPDATE",
                &[&id, &revision],
            )
            .await?;
        let grants = bindings(&tx, &self.cfg, Some(&id)).await?;
        let assigned = !grants.is_empty();
        if !(verified && current.is_some() && assigned) {
            event(
                &tx,
                &self.cfg,
                "anonymous",
                "login_denied",
                (!id.is_empty()).then_some(id.as_str()),
            )
            .await?;
            tx.commit().await?;
            return Err(Error::Denied);
        }
        let state = crate::owner::mfa_state(&self.root)?;
        let current = current.ok_or(Error::Denied)?;
        let mut record = load_factors(&current, 0)?;
        if let Some(proof) = attempt {
            if let Err(error) = engine.verify(&mut record, proof) {
                event(&tx, &self.cfg, &id, "factor_denied", Some(&id)).await?;
                tx.commit().await?;
                return Err(error);
            }
            save_factors(&tx, &id, &record).await?;
        } else if record.enabled() {
            let start = if current.try_get(1)? {
                Start::Google
            } else {
                Start::Primary
            };
            return engine.start(Subject::Team(id, revision), &record, start);
        } else if state.policy.required(&id, &grants)? {
            let reply =
                engine.require_setup(Subject::Team(id.clone(), revision), current.try_get(1)?)?;
            event(&tx, &self.cfg, &id, "mfa_setup_required", Some(&id)).await?;
            tx.commit().await?;
            return Ok(reply);
        }
        let token = format!(
            "team.{}{}",
            Uuid::new_v4().simple(),
            Uuid::new_v4().simple()
        );
        tx.execute("DELETE FROM sessions WHERE expires_at<=clock_timestamp() OR digest IN (
            SELECT digest FROM sessions WHERE account=$1 AND audience=$2 ORDER BY expires_at DESC OFFSET 7)",
            &[&id,&self.cfg.audience]).await?;
        tx.execute(
            "INSERT INTO sessions(digest,audience,account,revision,provider_tag,expires_at)
            VALUES ($1,$2,$3,$4,$5,clock_timestamp()+interval '1 hour')",
            &[
                &digest(&token)?,
                &self.cfg.audience,
                &id,
                &revision,
                &state.tag(self.cfg.provider_tag()),
            ],
        )
        .await?;
        event(&tx, &self.cfg, &id, "login", Some(&id)).await?;
        tx.commit().await?;
        Ok(json!({"session":token}))
    }

    pub async fn session(&self, token: &str) -> Result<Principal> {
        let (_permit, mut client) = self.client().await?;
        let tx = client.transaction().await?;
        let row = tx
            .query_opt(
                "SELECT a.id,a.username FROM accounts a JOIN sessions s
            ON s.account=a.id AND s.revision=a.revision WHERE s.digest=$1 AND s.audience=$2
            AND s.provider_tag=$3 AND a.enabled AND s.expires_at>clock_timestamp() FOR SHARE OF a,s",
                &[&digest(token)?, &self.cfg.audience,&self.session_tag()?],
            )
            .await?
            .ok_or(Error::Denied)?;
        let id: String = row.try_get(0)?;

        let grants = bindings(&tx, &self.cfg, Some(&id)).await?;
        if grants.is_empty() {
            return Err(Error::Denied);
        }
        tx.commit().await?;
        Ok(Principal {
            id,
            username: row.try_get(1)?,
            bindings: grants,
        })
    }

    pub async fn change(
        &self,
        fleet: &Fleet,
        change: Change,
        actor: &'static str,
    ) -> Result<Value> {
        if matches!(change, Change::SyncGroups) {
            return self.sync_groups(fleet).await;
        }
        let (_permit, mut client) = self.client().await?;
        let tx = client.transaction().await?;
        let audience = &self.cfg.audience;
        // Serialize infrequent role edits, including the last grant leaving a team.
        tx.execute("LOCK TABLE resources IN SHARE ROW EXCLUSIVE MODE", &[])
            .await?;
        match change {
            Change::Grant {
                account,
                team,
                scope,
                role,
                policy,
                product_role,
            } => {
                self.validate_product_role(&scope, role, product_role.as_deref())?;
                if !name(&team) || self.policy(fleet, &scope, role)? != policy {
                    return Err(Error::Invalid);
                }
                let role = role.code();
                let account = account.to_string();
                tx.query_opt(
                    "SELECT id FROM accounts WHERE id=$1 AND enabled FOR UPDATE",
                    &[&account],
                )
                .await?
                .ok_or(Error::Invalid)?;
                if tx
                    .query_one(
                        "SELECT count(*) FROM bindings WHERE audience=$1",
                        &[audience],
                    )
                    .await?
                    .try_get::<_, i64>(0)?
                    >= 4096
                {
                    return Err(Error::Conflict);
                }
                tx.execute("INSERT INTO resources(audience,scope,team) VALUES($1,$2,$3) ON CONFLICT DO NOTHING",
                    &[audience,&scope,&team]).await?;
                let added=tx.execute("INSERT INTO bindings(id,account,audience,scope,team,role,policy,product_role)
                    SELECT $1,$2,$3,$4,$5,$6,$7,$8 FROM resources WHERE audience=$3 AND scope=$4 AND team=$5",
                    &[&Uuid::new_v4().to_string(),&account,audience,&scope,&team,&role,&policy,&product_role]).await?;
                if added != 1 {
                    return Err(Error::Conflict);
                }
                record_change(
                    &tx,
                    audience,
                    actor,
                    "grant",
                    [
                        &account,
                        &team,
                        &scope,
                        product_role.as_deref().unwrap_or(role),
                    ],
                )
                .await?;
            }
            Change::SetRole { binding, role } => {
                if role == Role::Member {
                    return Err(Error::Invalid);
                }
                // A replacement gets a fresh ID so a stale form cannot edit or revoke it.
                // Only a current local service assignment can change role in place.
                let row = tx
                    .query_opt(
                        "SELECT b.account,b.team,b.scope,b.policy FROM bindings b
                     JOIN accounts a ON a.id=b.account
                     WHERE b.audience=$1 AND b.id=$2 AND b.role<>'member' AND b.role<>$3 AND b.directory_rule IS NULL
                     AND a.enabled FOR UPDATE OF a,b",
                        &[audience, &binding.to_string(), &role.code()],
                    )
                    .await?
                    .ok_or(Error::Conflict)?;
                let scope = row.try_get::<_, &str>(2)?;
                if self.policy(fleet, scope, role)? != row.try_get::<_, &str>(3)? {
                    return Err(Error::Conflict);
                }
                tx.execute(
                    "UPDATE bindings SET id=$1,role=$2 WHERE audience=$3 AND id=$4",
                    &[
                        &Uuid::new_v4().to_string(),
                        &role.code(),
                        audience,
                        &binding.to_string(),
                    ],
                )
                .await?;
                record_change(
                    &tx,
                    audience,
                    actor,
                    "set_role",
                    [row.try_get(0)?, row.try_get(1)?, scope, role.code()],
                )
                .await?;
            }
            Change::RevokeSessions { account } => {
                let id = account.to_string();
                invalidate(&tx, &id).await?;
                event(&tx, &self.cfg, actor, "revoke_sessions", Some(&id)).await?;
            }
            Change::SetEnabled { account, enabled } => {
                let id = account.to_string();
                if tx
                    .execute(
                        "UPDATE accounts SET enabled=$2 WHERE id=$1 AND enabled<>$2",
                        &[&id, &enabled],
                    )
                    .await?
                    != 1
                {
                    return Err(Error::Conflict);
                }
                invalidate(&tx, &id).await?;
                event(
                    &tx,
                    &self.cfg,
                    actor,
                    if enabled { "enable" } else { "disable" },
                    Some(&id),
                )
                .await?;
            }
            Change::Revoke { binding } => {
                let row = tx.query_opt("DELETE FROM bindings WHERE audience=$1 AND id=$2 AND directory_rule IS NULL RETURNING account,team,scope,coalesce(product_role,role)",
                    &[audience,&binding.to_string()]).await?.ok_or(Error::Conflict)?;
                let scope: String = row.try_get(2)?;
                tx.execute(
                    "DELETE FROM resources WHERE audience=$1 AND scope=$2 AND NOT EXISTS
                    (SELECT 1 FROM bindings WHERE audience=$1 AND scope=$2) AND NOT EXISTS (SELECT 1 FROM directory_rules WHERE audience=$1 AND scope=$2)",
                    &[audience, &scope],
                )
                .await?;
                record_change(
                    &tx,
                    audience,
                    actor,
                    "revoke",
                    [row.try_get(0)?, row.try_get(1)?, &scope, row.try_get(3)?],
                )
                .await?;
            }
            other => self.change_authorization(&tx, fleet, other, actor).await?,
        }
        tx.commit().await?;
        Ok(json!({"ok":true}))
    }
}

pub(super) async fn record_change(
    tx: &Transaction<'_>,
    audience: &str,
    actor: &str,
    event: &str,
    [account, team, scope, role]: [&str; 4],
) -> Result<()> {
    invalidate(tx, account).await?;
    tx.execute(
        "INSERT INTO events(audience,actor,event,account,team,scope,role)
        VALUES($1,$2,$3,$4,$5,$6,$7)",
        &[&audience, &actor, &event, &account, &team, &scope, &role],
    )
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn team_credentials_are_distinct_and_attempts_bounded() {
        assert!(digest(&format!("owner.{}", "a".repeat(64))).is_err());
        assert!(digest(&format!("team.{}", "x".repeat(64))).is_err());
        assert_eq!(
            digest(&format!("team.{}", "a".repeat(64))).unwrap().len(),
            32
        );
        let mut attempts = Attempts::default();
        for _ in 0..10 {
            assert!(attempts.allow("a"));
        }
        assert!(!attempts.allow("a"));
        assert!(attempts.allow("b"));
    }
}
