//! Opt-in team identity. The local owner and trusted host keep separate credentials.
mod config;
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
    /// Inspect available targets and the current role assignments.
    Access,
    /// Assign one role to a local resource or a registered application.
    Grant {
        account: Uuid,
        team: String,
        role: Role,
        scope: String,
    },
    /// Remove a role assignment by its immutable binding ID.
    Revoke { binding: Uuid },
    /// Create a password or explicitly mapped OpenLDAP account, initially without grants.
    Create {
        username: String,
        #[arg(long, conflicts_with = "password_stdin")]
        ldap_entry_uuid: Option<Uuid>,
        #[arg(long)]
        password_stdin: bool,
    },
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
    tx.execute(
        "UPDATE accounts SET revision=revision+1 WHERE id=$1",
        &[&id],
    )
    .await?;
    tx.execute("DELETE FROM sessions WHERE account=$1", &[&id])
        .await?;
    Ok(())
}

async fn administer(mut client: Client, cfg: &Config, command: Command) -> Result<()> {
    let (username, action, password, ldap) = match command {
        Command::Create {
            username,
            ldap_entry_uuid,
            password_stdin,
        } => {
            if ldap_entry_uuid.is_some() && cfg.openldap.is_none() {
                return Err(Error::Invalid);
            }
            let password = if ldap_entry_uuid.is_none() {
                Some(new_password(password_stdin)?)
            } else {
                None
            };
            (
                username,
                "create",
                password,
                ldap_entry_uuid.map(|id| id.to_string()),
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
        ),
        Command::Disable { username } => (username, "disable", None, None),
        Command::Enable { username } => (username, "enable", None, None),
        Command::RevokeSessions { username } => (username, "revoke_sessions", None, None),
        Command::List | Command::Audit => {
            let sql = if matches!(command, Command::List) {
                "SELECT json_build_object('id',id,'username',username,'enabled',enabled,
                 'directory',ldap_uuid IS NOT NULL)::text FROM accounts ORDER BY username"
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
            "INSERT INTO accounts(id,username,password_hash,ldap_uuid) VALUES ($1,$2,$3,$4)",
            &[&id, &username, &password, &ldap],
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
            "password_reset" => {
                if tx
                    .execute(
                        "UPDATE accounts SET password_hash=$2 WHERE id=$1 AND ldap_uuid IS NULL",
                        &[&id, &password],
                    )
                    .await?
                    != 1
                {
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
        event(&tx, &cfg, "manager-host", "initialize", None).await?;
        tx.commit().await?;
        println!("Initialized the team identity schema.");
        return Ok(());
    }
    cfg.check_store(&client).await?;
    match args.command {
        Command::Access | Command::Grant { .. } | Command::Revoke { .. } => {
            let fleet = crate::transport::Fleet::load(&crate::paths::ManagerPaths::user(&root))
                .map_err(|_| Error::Invalid)?;
            let service = Service::new(cfg)?;
            let reply = match args.command {
                Command::Access => service.list(&fleet).await?,
                Command::Grant {
                    account,
                    team,
                    role,
                    scope,
                } => {
                    let policy = service.policy(&fleet, &scope, role)?;
                    service
                        .change(
                            &fleet,
                            Change::Grant {
                                account,
                                team,
                                role,
                                scope,
                                policy,
                            },
                        )
                        .await?
                }
                Command::Revoke { binding } => {
                    service.change(&fleet, Change::Revoke { binding }).await?
                }
                _ => unreachable!(),
            };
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
