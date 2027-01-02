//! Product roles select one reviewed local identity. Workloads authenticate
//! on a Gateway mTLS listener and never obtain interactive Manager sessions.
use super::{Change, Error, Result, Role, Service, name, service::record_change};
use crate::transport::Fleet;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio_postgres::{Client, Transaction};
use uuid::Uuid;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct WorkloadRequest {
    client_id: String,
    client_secret: String,
    agent: String,
    fingerprint: String,
}

fn workload_name(value: &str) -> bool {
    name(value)
        && value
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'-' | b'_'))
}

impl Service {
    pub(super) fn validate_product_role(
        &self,
        scope: &str,
        role: Role,
        key: Option<&str>,
    ) -> Result<()> {
        if role == Role::Member {
            let app = self.application(scope.strip_prefix("app:").ok_or(Error::Invalid)?)?;
            if !app.accepts_role(key) {
                return Err(Error::Invalid);
            }
        } else if key.is_some() {
            return Err(Error::Invalid);
        }
        Ok(())
    }
    pub async fn workload(&self, req: WorkloadRequest) -> Result<Value> {
        let app = self.authenticate(&req.client_id, &req.client_secret)?;
        if !app.workloads
            || !workload_name(&req.agent)
            || !crate::transport::valid_revision(&req.fingerprint)
        {
            return Err(Error::Denied);
        }
        let (_permit, client) = self.client().await?;
        let row = client
            .query_opt(
                "SELECT id,team,kind,routes FROM workloads
            WHERE audience=$1 AND client_id=$2 AND policy=$3 AND agent=$4 AND fingerprint=$5",
                &[
                    &self.cfg.audience,
                    &app.client_id,
                    &app.policy(),
                    &req.agent,
                    &req.fingerprint,
                ],
            )
            .await?;
        self.finish_check(client);
        let row = row.ok_or(Error::Denied)?;
        Ok(
            json!({"iss":self.cfg.audience,"aud":app.client_id,"agent":req.agent,"fingerprint":req.fingerprint,
            "id":row.try_get::<_,String>(0)?,"team":row.try_get::<_,String>(1)?,
            "kind":row.try_get::<_,String>(2)?,"routes":row.try_get::<_,Vec<String>>(3)?}),
        )
    }

    pub(super) async fn authorization_list(&self, db: &Client) -> Result<Value> {
        async fn rows(db: &Client, sql: &str, audience: &str) -> Result<Vec<Value>> {
            db.query(sql, &[&audience])
                .await?
                .into_iter()
                .map(|r| serde_json::from_str(r.try_get(0)?).map_err(|_| Error::Unavailable))
                .collect()
        }
        let mut workloads = rows(
            db,
            "SELECT (to_jsonb(w)-'audience')::text FROM workloads w
            WHERE audience=$1 ORDER BY client_id,agent",
            &self.cfg.audience,
        )
        .await?;
        for item in &mut workloads {
            let client = item["client_id"].as_str().ok_or(Error::Unavailable)?;
            let configured = self
                .application(client)
                .is_ok_and(|app| app.workloads && item["policy"] == app.policy());
            let fields = item.as_object_mut().ok_or(Error::Unavailable)?;
            fields.remove("policy");
            fields.insert("configured".into(), json!(configured));
        }
        let groups=rows(db,"SELECT (to_jsonb(d)-'policy'-'audience'-'provider_tag')::text FROM directory_rules d WHERE audience=$1 ORDER BY scope,provider,group_key",&self.cfg.audience).await?;
        let row = db
            .query_one(
                "SELECT checked_at::text,failures,conflicts,coalesce(checked_at<=clock_timestamp()-interval '3 minutes',false) FROM directory_sync",
                &[],
            )
            .await?;
        Ok(
            json!({"groups":groups,"workloads":workloads,"providers":self.cfg.group_readers.enabled(),
            "stale":row.try_get::<_,bool>(3)?,"checked_at":row.try_get::<_,Option<String>>(0)?,"failures":row.try_get::<_,i32>(1)?,"conflicts":row.try_get::<_,i32>(2)?}),
        )
    }

    pub(super) async fn change_authorization(
        &self,
        tx: &Transaction<'_>,
        fleet: &Fleet,
        change: Change,
        actor: &str,
    ) -> Result<()> {
        let aud = &self.cfg.audience;
        let (event, team, scope, detail) = match change {
            Change::SetProductRole {
                binding,
                product_role,
            } => {
                let row = tx
                    .query_opt(
                        "SELECT account,team,scope,policy FROM bindings
                    WHERE EXISTS(SELECT 1 FROM accounts a WHERE a.id=bindings.account AND a.enabled) AND id=$1 AND audience=$2 AND role='member' AND directory_rule IS NULL
                    AND product_role IS DISTINCT FROM $3 FOR UPDATE",
                        &[&binding.to_string(), aud, &product_role],
                    )
                    .await?
                    .ok_or(Error::Conflict)?;
                let account: &str = row.try_get(0)?;
                let scope: &str = row.try_get(2)?;
                self.validate_product_role(scope, Role::Member, Some(&product_role))?;
                if self.policy(fleet, scope, Role::Member)? != row.try_get::<_, String>(3)? {
                    return Err(Error::Conflict);
                }
                // Remove dependent codes before rotating the primary key.
                record_change(
                    tx,
                    aud,
                    actor,
                    "set_product_role",
                    [account, row.try_get(1)?, scope, &product_role],
                )
                .await?;
                tx.execute(
                    "UPDATE bindings SET id=$2,product_role=$3 WHERE id=$1",
                    &[
                        &binding.to_string(),
                        &Uuid::new_v4().to_string(),
                        &product_role,
                    ],
                )
                .await?;
                return Ok(());
            }
            Change::MapGroup {
                provider,
                group,
                team,
                scope,
                role,
                product_role,
                policy,
            } => {
                self.cfg.group_readers.check(&provider, &group)?;
                self.validate_product_role(&scope, role, product_role.as_deref())?;
                if !name(&team) || self.policy(fleet, &scope, role)? != policy {
                    return Err(Error::Invalid);
                }
                tx.execute("INSERT INTO resources(audience,scope,team) VALUES($1,$2,$3) ON CONFLICT DO NOTHING",&[aud,&scope,&team]).await?;
                let id = Uuid::new_v4().to_string();
                if tx.execute("INSERT INTO directory_rules(id,audience,provider,group_key,scope,team,role,product_role,policy,provider_tag)
                    SELECT $1,$2,$3,$4,$5,$6,$7,$8,$9,$10 FROM resources WHERE audience=$2 AND scope=$5 AND team=$6
                    AND (SELECT count(*) FROM directory_rules)<128",
                    &[&id,aud,&provider,&group,&scope,&team,&role.code(),&product_role,&policy,&self.cfg.directory_tag()]).await?!=1 {
                    return Err(Error::Conflict)
                }
                tx.execute("UPDATE directory_sync SET revision=revision+1", &[])
                    .await?;
                (
                    "map_group",
                    team,
                    scope,
                    format!(
                        "{provider}/{id}/{}",
                        product_role.as_deref().unwrap_or(role.code())
                    ),
                )
            }
            Change::UnmapGroup { id } => {
                let id = id.to_string();
                for r in tx.query("DELETE FROM bindings WHERE directory_rule=$1 AND audience=$2 RETURNING account,team,scope,coalesce(product_role,role)",&[&id,aud]).await? {
                    record_change(tx,aud,actor,"group_revoke",[r.try_get(0)?,r.try_get(1)?,r.try_get(2)?,r.try_get(3)?]).await?;
                }
                let r=tx.query_opt("DELETE FROM directory_rules WHERE id=$1 AND audience=$2 RETURNING team,scope",&[&id,aud]).await?.ok_or(Error::Conflict)?;
                let scope: String = r.try_get(1)?;
                tx.execute(
                    "DELETE FROM resources WHERE audience=$1 AND scope=$2 AND NOT EXISTS
                    (SELECT 1 FROM bindings WHERE audience=$1 AND scope=$2) AND NOT EXISTS
                    (SELECT 1 FROM directory_rules WHERE audience=$1 AND scope=$2)",
                    &[aud, &scope],
                )
                .await?;
                tx.execute("UPDATE directory_sync SET revision=revision+1", &[])
                    .await?;
                ("unmap_group", r.try_get(0)?, scope, id)
            }
            Change::RegisterWorkload {
                client_id,
                team,
                kind,
                agent,
                fingerprint,
                routes,
            } => {
                let app = self.application(&client_id)?;
                if !app.workloads
                    || !name(&team)
                    || !workload_name(&agent)
                    || !matches!(kind.as_str(), "agent" | "service")
                    || !crate::transport::valid_revision(&fingerprint)
                    || routes.is_empty()
                    || routes.len() > 128
                    || routes.iter().any(|r| !workload_name(r))
                    || routes
                        .iter()
                        .collect::<std::collections::HashSet<_>>()
                        .len()
                        != routes.len()
                {
                    return Err(Error::Invalid);
                }
                let id = Uuid::new_v4().to_string();
                if tx.execute("INSERT INTO workloads(id,audience,client_id,policy,team,kind,agent,fingerprint,routes)
                    SELECT $1,$2,$3,$4,$5,$6,$7,$8,$9 WHERE (SELECT count(*) FROM workloads)<1000",
                    &[&id,aud,&client_id,&app.policy(),&team,&kind,&agent,&fingerprint,&routes]).await?!=1 {return Err(Error::Conflict)}
                (
                    "register_workload",
                    team,
                    app.scope(),
                    format!("{kind}/{agent}/{id}"),
                )
            }
            Change::RevokeWorkload { id } => {
                let r=tx.query_opt("DELETE FROM workloads WHERE id=$1 AND audience=$2 RETURNING team,client_id,agent,kind",
                    &[&id.to_string(),aud]).await?.ok_or(Error::Conflict)?;
                (
                    "revoke_workload",
                    r.try_get(0)?,
                    format!("app:{}", r.try_get::<_, &str>(1)?),
                    format!(
                        "{}/{}/{id}",
                        r.try_get::<_, &str>(3)?,
                        r.try_get::<_, &str>(2)?
                    ),
                )
            }
            _ => return Err(Error::Invalid),
        };
        tx.execute(
            "INSERT INTO events(audience,actor,event,team,scope,role) VALUES($1,$2,$3,$4,$5,$6)",
            &[aud, &actor, &event, &team, &scope, &detail],
        )
        .await?;
        Ok(())
    }
}
