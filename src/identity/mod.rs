//! Opt-in team identity. The local owner and trusted host keep separate credentials.
pub(crate) mod authorization;
mod config;
pub(crate) mod factors;
pub(crate) mod google;
mod groups;
pub(crate) mod mfa_policy;
pub(crate) mod products;
mod service;

use axum::http::StatusCode;
use clap::Subcommand;
use config::Config;
pub(crate) use service::{Binding, Change, Principal, Role, Service};
use std::{
    io::{IsTerminal, Read},
    path::PathBuf,
};
use tokio_postgres::{Client, Transaction};
use uuid::Uuid;

#[derive(Debug)]
pub(crate) enum Error {
    Invalid,
    Denied,
    Conflict,
    Busy,
    Unavailable,
}

type Result<T> = std::result::Result<T, Error>;
impl From<tokio_postgres::Error> for Error {
    fn from(error: tokio_postgres::Error) -> Self {
        if error.code() == Some(&tokio_postgres::error::SqlState::UNIQUE_VIOLATION) {
            Error::Conflict
        } else {
            Error::Unavailable
        }
    }
}
impl From<Error> for StatusCode {
    fn from(error: Error) -> Self {
        match error {
            Error::Invalid => StatusCode::BAD_REQUEST,
            Error::Denied => StatusCode::UNAUTHORIZED,
            Error::Conflict => StatusCode::CONFLICT,
            Error::Busy => StatusCode::TOO_MANY_REQUESTS,
            Error::Unavailable => StatusCode::SERVICE_UNAVAILABLE,
        }
    }
}

fn name(s: &str) -> bool {
    crate::node::valid(s)
}

#[derive(clap::Args)]
pub(crate) struct Args {
    /// Private Manager root containing team-access.json.
    root: PathBuf,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Initialize an empty soulsteads_identity schema once.
    Init,
    /// Upgrade a v1, v2 or v3 team store, preserving accounts and ending active sessions.
    Upgrade,
    /// Inspect available targets and the current role assignments.
    Access,
    /// Assign one role to a local resource or a registered application.
    Grant {
        account: Uuid,
        team: String,
        role: Role,
        scope: String,
        #[arg(long)]
        product_role: Option<String>,
    },
    /// Replace the named product role and revoke the previous sessions.
    SetProductRole { binding: Uuid, product_role: String },
    /// Grant a local or application role to an external group.
    MapGroup {
        provider: String,
        group: String,
        team: String,
        role: Role,
        scope: String,
        #[arg(long)]
        product_role: Option<String>,
    },
    /// Remove a mapping and invalidate its derived access.
    UnmapGroup { id: Uuid },
    /// Refresh all directory memberships now.
    SyncGroups,
    /// Register an agent or service by its Gateway certificate and allowed routes.
    RegisterWorkload {
        client_id: String,
        team: String,
        kind: String,
        agent: String,
        fingerprint: String,
        #[arg(long, required = true)]
        route: Vec<String>,
    },
    /// Immediately deny this workload on its next authorization check.
    RevokeWorkload { id: Uuid },
    /// Remove a role assignment by its immutable binding ID.
    Revoke { binding: Uuid },
    /// Replace a local service role, rotating the binding ID and ending all sessions.
    SetRole {
        binding: Uuid,
        #[arg(value_parser = service_role, value_name = "viewer|auditor|operator")]
        role: Role,
    },
    /// Create a password or explicitly mapped OpenLDAP, AD or Google account, initially without grants.
    Create {
        username: String,
        #[arg(long, group = "external", conflicts_with = "password_stdin")]
        ldap_entry_uuid: Option<Uuid>,
        #[arg(long, group = "external", conflicts_with = "password_stdin")]
        ad_object_guid: Option<Uuid>,
        #[arg(long, group = "external", conflicts_with = "password_stdin")]
        google_subject: Option<String>,
        #[arg(long)]
        password_stdin: bool,
    },
    /// Recover a team account by clearing all factors and revoking sessions.
    ResetFactors { username: String },
    /// Replace a local password and revoke active sessions.
    ResetPassword {
        username: String,
        #[arg(long)]
        password_stdin: bool,
    },
    /// Disable an account and revoke all its sessions.
    Disable { username: String },
    /// Explicitly restore a disabled account with its prior grants.
    Enable { username: String },
    /// Revoke sessions across all audiences without disabling the account.
    RevokeSessions { username: String },
    /// Show accounts without verifiers.
    List,
    /// Show the last 100 access events.
    Audit,
}

fn service_role(input: &str) -> std::result::Result<Role, String> {
    match <Role as clap::ValueEnum>::from_str(input, false)? {
        Role::Member => Err("Member is only valid for an application grant".into()),
        role => Ok(role),
    }
}

fn new_password(stdin: bool) -> Result<String> {
    let password = if stdin {
        if std::io::stdin().is_terminal() {
            return Err(Error::Invalid);
        }
        let mut data = String::new();
        std::io::stdin()
            .take(515)
            .read_to_string(&mut data)
            .map_err(|_| Error::Invalid)?;
        if data.len() > 514 {
            return Err(Error::Invalid);
        }
        data.trim_end_matches(['\r', '\n']).to_owned()
    } else {
        let first = rpassword::prompt_password("New team password (15+ characters): ")
            .map_err(|_| Error::Invalid)?;
        if first != rpassword::prompt_password("Repeat password: ").map_err(|_| Error::Invalid)? {
            return Err(Error::Invalid);
        }
        first
    };
    if !crate::owner::valid_password(&password) || password.contains(['\r', '\n', '\0']) {
        return Err(Error::Invalid);
    }
    crate::owner::hash_password(&password).map_err(|_| Error::Unavailable)
}

async fn event(
    tx: &Transaction<'_>,
    cfg: &Config,
    actor: &str,
    event: &str,
    account: Option<&str>,
) -> Result<()> {
    tx.execute(
        "INSERT INTO events(audience,actor,event,account) VALUES ($1,$2,$3,$4)",
        &[&cfg.audience, &actor, &event, &account],
    )
    .await?;
    Ok(())
}

async fn invalidate(tx: &Transaction<'_>, id: &str) -> Result<()> {
    if tx
        .execute(
            "UPDATE accounts SET revision=revision+1 WHERE id=$1",
            &[&id],
        )
        .await?
        != 1
    {
        return Err(Error::Conflict);
    }
    tx.execute("DELETE FROM sessions WHERE account=$1", &[&id])
        .await?;
    Ok(())
}

async fn administer(mut client: Client, cfg: &Config, command: Command) -> Result<()> {
    let (username, action, password, ldap, ad, google) = match command {
        Command::Create {
            username,
            ldap_entry_uuid,
            ad_object_guid,
            google_subject,
            password_stdin,
        } => {
            if (ldap_entry_uuid.is_some() && cfg.openldap.is_none())
                || (ad_object_guid.is_some()
                    && (cfg.active_directory.is_none() || !name(&username)))
                || google_subject
                    .as_ref()
                    .is_some_and(|sub| cfg.google.is_none() || !google::valid_subject(sub))
                || ldap_entry_uuid
                    .or(ad_object_guid)
                    .is_some_and(|id| id.is_nil())
            {
                return Err(Error::Invalid);
            }
            let password = if ldap_entry_uuid.is_none()
                && ad_object_guid.is_none()
                && google_subject.is_none()
            {
                Some(new_password(password_stdin)?)
            } else {
                None
            };
            (
                username,
                "create",
                password,
                ldap_entry_uuid.map(|id| id.to_string()),
                ad_object_guid.map(|id| id.to_string()),
                google_subject,
            )
        }
        Command::ResetPassword {
            username,
            password_stdin,
        } => (
            username,
            "password_reset",
            Some(new_password(password_stdin)?),
            None,
            None,
            None,
        ),
        Command::ResetFactors { username } => (username, "reset_factors", None, None, None, None),
        Command::Disable { username } => (username, "disable", None, None, None, None),
        Command::Enable { username } => (username, "enable", None, None, None, None),
        Command::RevokeSessions { username } => {
            (username, "revoke_sessions", None, None, None, None)
        }
        Command::List | Command::Audit => {
            let sql = if matches!(command, Command::List) {
                "SELECT json_build_object('id',id,'username',username,'enabled',enabled,
                 'directory',ldap_uuid IS NOT NULL OR ad_guid IS NOT NULL,
                 'totp',(factors::json->>'otp') IS NOT NULL,
                 'passkeys',coalesce(json_array_length(factors::json->'keys'),0),
                 'provider',CASE WHEN ad_guid IS NOT NULL THEN 'active_directory' WHEN ldap_uuid IS NOT NULL THEN 'openldap' WHEN google_sub IS NOT NULL THEN 'google' ELSE 'password' END)::text FROM accounts ORDER BY username"
            } else {
                "SELECT row_to_json(e)::text FROM events e ORDER BY id DESC LIMIT 100"
            };
            for row in client.query(sql, &[]).await? {
                println!("{}", row.try_get::<_, String>(0)?);
            }
            return Ok(());
        }
        _ => unreachable!(),
    };
    if !crate::owner::valid_username(&username) {
        return Err(Error::Invalid);
    }
    let tx = client.transaction().await?;
    let id = if action == "create" {
        tx.execute("LOCK TABLE accounts IN SHARE ROW EXCLUSIVE MODE", &[])
            .await?;
        let count: i64 = tx
            .query_one("SELECT count(*) FROM accounts", &[])
            .await?
            .try_get(0)?;
        if count >= 1000 {
            return Err(Error::Conflict);
        }
        let id = Uuid::new_v4().to_string();
        tx.execute(
            "INSERT INTO accounts(id,username,password_hash,ldap_uuid,ad_guid,google_sub) VALUES ($1,$2,$3,$4,$5,$6)",
            &[&id, &username, &password, &ldap,&ad,&google],
        )
        .await?;
        id
    } else {
        let id: String = tx
            .query_opt(
                "SELECT id FROM accounts WHERE username=$1 FOR UPDATE",
                &[&username],
            )
            .await?
            .ok_or(Error::Invalid)?
            .try_get(0)?;
        match action {
            "disable" | "enable" => {
                tx.execute(
                    "UPDATE accounts SET enabled=$2 WHERE id=$1",
                    &[&id, &(action == "enable")],
                )
                .await?;
            }
            "reset_factors" => {
                tx.execute("DELETE FROM passkey_owners WHERE account=$1", &[&id])
                    .await?;
                tx.execute("UPDATE accounts SET factors=NULL WHERE id=$1", &[&id])
                    .await?;
            }
            "password_reset" => {
                let updated = tx
                    .execute(
                        "UPDATE accounts SET password_hash=$2 WHERE id=$1 AND password_hash IS NOT NULL",
                        &[&id, &password],
                    )
                    .await?;
                if updated != 1 {
                    return Err(Error::Invalid);
                }
            }
            _ => {}
        }
        invalidate(&tx, &id).await?;
        id
    };
    event(&tx, cfg, "manager-host", action, Some(&id)).await?;
    tx.commit().await?;
    println!("Updated team account {username}.");
    Ok(())
}

async fn execute(args: Args) -> Result<()> {
    let root = args.root.canonicalize().map_err(|_| Error::Invalid)?;
    crate::owner::private_root(&root).map_err(|_| Error::Invalid)?;
    if !matches!(crate::owner::setup(&root), Ok(crate::owner::Setup::Account)) {
        return Err(Error::Invalid);
    }
    let cfg = Config::read(&root.join("team-access.json"))?;
    let mut client = cfg.connect().await?;
    if matches!(args.command, Command::Init) {
        let tx = client.transaction().await?;
        tx.batch_execute(include_str!("schema.sql")).await?;
        tx.execute(
            "INSERT INTO schema_version(version,audience) VALUES (1,$1)",
            &[&cfg.audience],
        )
        .await?;
        tx.batch_execute(include_str!("providers.sql")).await?;
        tx.batch_execute(include_str!("factors.sql")).await?;
        tx.batch_execute(include_str!("authorization.sql")).await?;
        event(&tx, &cfg, "manager-host", "initialize", None).await?;
        tx.commit().await?;
        println!("Initialized the team identity schema.");
        return Ok(());
    }
    if matches!(args.command, Command::Upgrade) {
        let tx = client.transaction().await?;
        let version: i32 = tx.query_one(
            "SELECT version FROM schema_version WHERE version IN (1,2,3) AND audience=$1 FOR UPDATE",
            &[&cfg.audience],
        )
        .await?
        .try_get(0)?;
        if version == 1 {
            tx.batch_execute(include_str!("providers.sql")).await?;
        }
        if version < 3 {
            tx.batch_execute(include_str!("factors.sql")).await?;
        }
        tx.batch_execute(include_str!("authorization.sql")).await?;
        event(&tx, &cfg, "manager-host", "upgrade", None).await?;
        tx.commit().await?;
        println!("Upgraded team identity to version 4 and ended previous sessions.");
        return Ok(());
    }
    cfg.check_store(&client).await?;
    match args.command {
        Command::Access
        | Command::Grant { .. }
        | Command::Revoke { .. }
        | Command::SetProductRole { .. }
        | Command::RegisterWorkload { .. }
        | Command::RevokeWorkload { .. }
        | Command::MapGroup { .. }
        | Command::UnmapGroup { .. }
        | Command::SyncGroups
        | Command::SetRole { .. } => {
            let fleet = crate::transport::Fleet::load(&crate::paths::ManagerPaths::user(&root))
                .map_err(|_| Error::Invalid)?;
            let service = Service::new(cfg, &root)?;
            let change = match args.command {
                Command::Access => {
                    println!("{}", service.list(&fleet).await?);
                    return Ok(());
                }
                Command::Grant {
                    account,
                    team,
                    role,
                    scope,
                    product_role,
                } => {
                    let policy = service.policy(&fleet, &scope, role)?;
                    Change::Grant {
                        product_role,
                        account,
                        team,
                        role,
                        scope,
                        policy,
                    }
                }
                Command::MapGroup {
                    provider,
                    group,
                    team,
                    role,
                    scope,
                    product_role,
                } => {
                    let policy = service.policy(&fleet, &scope, role)?;
                    Change::MapGroup {
                        provider,
                        group,
                        team,
                        role,
                        scope,
                        product_role,
                        policy,
                    }
                }
                Command::UnmapGroup { id } => Change::UnmapGroup { id },
                Command::SyncGroups => Change::SyncGroups,
                Command::RegisterWorkload {
                    client_id,
                    team,
                    kind,
                    agent,
                    fingerprint,
                    route,
                } => Change::RegisterWorkload {
                    client_id,
                    team,
                    kind,
                    agent,
                    fingerprint,
                    routes: route,
                },
                Command::RevokeWorkload { id } => Change::RevokeWorkload { id },
                Command::SetProductRole {
                    binding,
                    product_role,
                } => Change::SetProductRole {
                    binding,
                    product_role,
                },
                Command::Revoke { binding } => Change::Revoke { binding },
                Command::SetRole { binding, role } => Change::SetRole { binding, role },
                _ => unreachable!(),
            };
            let reply = service.change(&fleet, change, "manager-host").await?;
            println!("{reply}");
            Ok(())
        }
        command => administer(client, &cfg, command).await,
    }
}

pub(crate) async fn run(args: Args) -> anyhow::Result<()> {
    execute(args).await.map_err(|e| {
        anyhow::anyhow!(match e {
            Error::Conflict =>
                "Conflicting role, team or account. Check team access and try again.",
            Error::Invalid =>
                "Check the owner, private team profile, account, target and password requirements.",
            _ => "Team identity unavailable. Check PostgreSQL, schema and TLS.",
        })
    })
}
