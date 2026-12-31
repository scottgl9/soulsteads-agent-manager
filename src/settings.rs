//! Owner-operated, validated edits of the local inventory and node policies.
use crate::{node, owner, paths::ManagerPaths, transport::Fleet};
use anyhow::{Result, ensure};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    fs::{File, OpenOptions},
    io::{Read, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};

const MAX: u64 = 1024 * 1024;

#[derive(Serialize)]
pub(crate) struct Document {
    pub text: String,
    pub revision: String,
}

pub(crate) fn check_ancestors(path: &Path) -> Result<()> {
    ensure!(
        path.is_absolute()
            && path.components().all(|part| matches!(
                part,
                std::path::Component::RootDir | std::path::Component::Normal(_)
            )),
        "use an absolute physical settings path"
    );
    let parent = path
        .parent()
        .ok_or_else(|| anyhow::anyhow!("settings file needs a parent directory"))?;
    let uid = unsafe { libc::geteuid() };
    for directory in parent.ancestors() {
        let meta = directory.symlink_metadata()?;
        ensure!(
            meta.is_dir()
                && (meta.uid() == 0 || meta.uid() == uid)
                && (meta.mode() & 0o022 == 0 || (meta.uid() == 0 && meta.mode() & 0o1000 != 0)),
            "settings path needs physical, trusted directory ancestors"
        );
    }
    Ok(())
}

pub(crate) fn read_private(path: &Path) -> Result<String> {
    check_ancestors(path)?;
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let meta = file.metadata()?;
    ensure!(
        meta.is_file()
            && meta.uid() == unsafe { libc::geteuid() }
            && meta.mode() & 0o077 == 0
            && meta.nlink() == 1
            && meta.len() <= MAX,
        "settings file must be an owner-private, bounded regular file"
    );
    let mut text = String::new();
    Read::by_ref(&mut file)
        .take(MAX + 1)
        .read_to_string(&mut text)?;
    ensure!(text.len() as u64 <= MAX, "settings file is too large");
    Ok(text)
}
fn revision(text: &str) -> String {
    format!("{:x}", Sha256::digest(text.as_bytes()))
}
pub(crate) fn target(paths: &ManagerPaths, name: &str) -> Result<PathBuf> {
    if name == "fleet" {
        return Ok(paths.config().join("fleet.toml"));
    }
    let id = name
        .strip_prefix("node:")
        .ok_or_else(|| anyhow::anyhow!("unknown settings document"))?;
    let fleet = Fleet::load(paths)?;
    let machine = fleet
        .machine
        .iter()
        .find(|m| m.id == id)
        .ok_or_else(|| anyhow::anyhow!("unknown machine"))?;
    machine
        .local
        .clone()
        .ok_or_else(|| anyhow::anyhow!("only local policies can be edited here"))
}
pub(crate) fn list(paths: &ManagerPaths) -> Result<Vec<String>> {
    let fleet = Fleet::load(paths)?;
    let mut result = vec!["fleet".to_owned()];
    result.extend(
        fleet
            .machine
            .into_iter()
            .filter(|m| m.local.is_some())
            .map(|m| format!("node:{}", m.id)),
    );
    Ok(result)
}
pub(crate) fn get(paths: &ManagerPaths, name: &str) -> Result<Document> {
    owner::private_root(paths.state())?;
    let text = read_private(&target(paths, name)?)?;
    Ok(Document {
        revision: revision(&text),
        text,
    })
}
pub(crate) fn save(
    paths: &ManagerPaths,
    name: &str,
    expected: &str,
    text: &str,
    console: &url::Url,
) -> Result<()> {
    save_at(paths, name, expected, text, console, None)
}

pub(crate) fn save_at(
    paths: &ManagerPaths,
    name: &str,
    expected: &str,
    text: &str,
    console: &url::Url,
    reviewed_path: Option<&Path>,
) -> Result<()> {
    owner::private_root(paths.state())?;
    ensure!(text.len() as u64 <= MAX, "settings file is too large");
    // Serialize with web machine enrollment and with other settings writers.
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(paths.state().join(".machine-enrollment.lock"))?;
    let meta = lock.metadata()?;
    ensure!(
        meta.is_file()
            && meta.uid() == unsafe { libc::geteuid() }
            && meta.mode() & 0o077 == 0
            && meta.nlink() == 1,
        "invalid settings lock"
    );
    rustix::fs::flock(&lock, rustix::fs::FlockOperation::NonBlockingLockExclusive).map_err(
        |_| {
            anyhow::anyhow!(
                "another settings or machine enrollment save is in progress; retry shortly"
            )
        },
    )?;
    let path = target(paths, name)?;
    ensure!(
        reviewed_path.is_none_or(|reviewed| reviewed == path),
        "machine policy location changed; reload the inventory"
    );
    ensure!(
        revision(&read_private(&path)?) == expected,
        "settings changed since they were loaded; reload before saving"
    );
    let fleet = if name == "fleet" {
        Fleet::from_text(paths, text)?
    } else {
        Fleet::load(paths)?
    };
    for app in &fleet.app {
        ensure!(
            app.endpoint()?.origin() != console.origin(),
            "application needs a separate origin"
        );
    }
    for machine in &fleet.machine {
        if let Some(policy) = &machine.local {
            let ids = if name.strip_prefix("node:") == Some(machine.id.as_str()) {
                node::policy_text_ids(text, &machine.id)?
            } else {
                node::policy_ids(policy, &machine.id)?
            };
            for app in fleet.app.iter().filter(|app| app.node == machine.id) {
                ensure!(
                    ids.contains(&app.resource),
                    "application references an unknown local resource on {}",
                    machine.id
                );
            }
        }
    }
    let parent = path
        .parent()
        .ok_or_else(|| anyhow::anyhow!("invalid settings path"))?;
    let parent_meta = parent.symlink_metadata()?;
    ensure!(
        parent_meta.is_dir()
            && parent_meta.uid() == unsafe { libc::geteuid() }
            && parent_meta.mode() & 0o022 == 0,
        "settings directory must be owned by you and not writable by others"
    );
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    temp.write_all(text.as_bytes())?;
    temp.as_file().sync_all()?;
    // Detect an external edit during validation before replacing the original.
    ensure!(
        revision(&read_private(&path)?) == expected,
        "settings changed since they were loaded; reload before saving"
    );
    temp.persist(&path)?;
    File::open(parent)?.sync_all()?;
    Ok(())
}

#[derive(serde::Deserialize, clap::Args)]
#[serde(deny_unknown_fields)]
pub(crate) struct ComponentInput {
    /// ID of an enrolled local machine.
    #[arg(long)]
    pub node: String,
    /// New resource ID on that machine.
    #[arg(long)]
    pub id: String,
    /// Product to observe; no process or control grant is created.
    #[arg(long, value_parser = ["hermes", "home", "messaging", "workboard", "router", "openclaw", "harness", "runtime", "acp", "computer", "chat-connector", "gateway", "forge", "skillstore", "hindsight"])]
    pub kind: String,
    /// Existing absolute profile, Home or file to observe.
    #[arg(long)]
    pub path: Option<String>,
    /// Local TCP port to observe.
    #[arg(long)]
    pub port: Option<u16>,
    /// Optional logical agent ID for grouping.
    #[arg(long)]
    pub agent: Option<String>,
}
#[derive(serde::Deserialize, clap::Args)]
#[serde(deny_unknown_fields)]
pub(crate) struct ApplicationInput {
    /// ID of the enrolled machine.
    #[arg(long)]
    pub node: String,
    /// Existing resource ID on that machine.
    #[arg(long)]
    pub resource: String,
    /// Label shown in Applications.
    #[arg(long)]
    pub name: String,
    /// Browser-reachable HTTP(S) URL without credentials, query or fragment.
    #[arg(long)]
    pub url: String,
    /// Offer the in-Manager viewer for a trusted app that permits framing.
    #[arg(long, conflicts_with = "chat_agent")]
    #[serde(default)]
    pub embed: bool,
    /// Logical agent ID linked to this Messaging resource.
    #[arg(long, requires = "workspace_agent")]
    pub chat_agent: Option<String>,
    /// Direct chat to open in a compatible Messaging Workspace.
    #[arg(long, requires = "chat_agent")]
    pub workspace_agent: Option<String>,
}
fn quote(value: &str) -> String {
    serde_json::to_string(value).expect("string serialization")
}
fn append(
    paths: &ManagerPaths,
    target: &str,
    doc: Document,
    addition: &str,
    console: &url::Url,
) -> Result<()> {
    let separator = if doc.text.ends_with('\n') {
        "\n"
    } else {
        "\n\n"
    };
    save(
        paths,
        target,
        &doc.revision,
        &format!("{}{separator}{addition}", doc.text),
        console,
    )
}
pub(crate) fn add_component(
    paths: &ManagerPaths,
    input: &ComponentInput,
    console: &url::Url,
) -> Result<()> {
    ensure!(
        node::valid(&input.node) && node::valid(&input.id),
        "invalid machine or resource ID"
    );
    ensure!(
        [
            "hermes",
            "home",
            "messaging",
            "workboard",
            "router",
            "openclaw",
            "harness",
            "runtime",
            "acp",
            "computer",
            "chat-connector",
            "gateway",
            "forge",
            "skillstore",
            "hindsight"
        ]
        .contains(&input.kind.as_str()),
        "unsupported component type"
    );
    ensure!(
        input.path.is_some() || input.port.is_some(),
        "provide an absolute path or a port"
    );
    ensure!(
        input
            .path
            .as_ref()
            .is_none_or(|path| Path::new(path).is_absolute())
            && input.port != Some(0),
        "invalid path or port"
    );
    ensure!(
        input.agent.as_ref().is_none_or(|agent| node::valid(agent)),
        "invalid agent ID"
    );
    let target = format!("node:{}", input.node);
    let doc = get(paths, &target)?;
    ensure!(
        !node::policy_text_ids(&doc.text, &input.node)?.contains(&input.id),
        "resource ID already exists on this machine"
    );
    let mut lines = format!(
        "[[resource]]\nid = {}\nkind = {}\n",
        quote(&input.id),
        quote(&input.kind)
    );
    if let Some(path) = &input.path {
        lines.push_str(&format!("path = {}\n", quote(path)));
    }
    if let Some(port) = input.port {
        lines.push_str(&format!("port = {port}\n"));
    }
    if let Some(agent) = &input.agent {
        lines.push_str(&format!("agents = [{}]\n", quote(agent)));
    }
    append(paths, &target, doc, &lines, console)
}
pub(crate) fn add_application(
    paths: &ManagerPaths,
    input: &ApplicationInput,
    console: &url::Url,
) -> Result<()> {
    ensure!(
        node::valid(&input.node) && node::valid(&input.resource),
        "invalid machine or resource ID"
    );
    ensure!(
        !input.name.trim().is_empty() && input.name.len() <= 64,
        "invalid application name"
    );
    let target = url::Url::parse(&input.url)?;
    ensure!(
        ["http", "https"].contains(&target.scheme())
            && target.username().is_empty()
            && target.password().is_none()
            && target.query().is_none()
            && target.fragment().is_none(),
        "application URL must be HTTP or HTTPS without credentials, query or fragment"
    );
    let doc = get(paths, "fleet")?;
    let fleet = Fleet::from_text(paths, &doc.text)?;
    ensure!(
        !fleet.app.iter().any(|app| app.node == input.node
            && app.resource == input.resource
            && app.name == input.name),
        "this application binding already exists"
    );
    let mut addition = format!(
        "[[app]]\nnode = {}\nresource = {}\nname = {}\nurl = {}\nembed = {}\n",
        quote(&input.node),
        quote(&input.resource),
        quote(&input.name),
        quote(&input.url),
        input.embed
    );
    match (&input.chat_agent, &input.workspace_agent) {
        (Some(id), Some(agent)) => {
            ensure!(
                node::valid(id) && node::valid(agent),
                "invalid chat agent ID"
            );
            addition.push_str(&format!(
                "chat_agents = {{ {} = {} }}\n",
                quote(id),
                quote(agent)
            ));
        }
        (None, None) => {}
        _ => anyhow::bail!("provide both the logical agent ID and Workspace agent ID"),
    }
    append(paths, "fleet", doc, &addition, console)
}

#[derive(Serialize)]
pub(crate) struct PortPlan {
    pub port: u16,
    pub address: String,
    pub steps: Vec<String>,
}

pub(crate) fn port_plan(port: u16) -> Result<PortPlan> {
    ensure!(port != 0, "choose a port from 1 to 65535");
    Ok(PortPlan {
        port,
        address: format!("http://127.0.0.1:{port}/"),
        steps: vec![
            "On the Manager host, inspect the actual service definition and its effective overrides, or the command used for a manual launch. Make a private staging copy before changing its --port value; preserve its executable, state directory and other arguments.".into(),
            format!("In Settings, review local machine policies for the Manager console observation and change its port to {port} if it represents this listener. Save the policy; do not change unrelated observations."),
            format!("Run check-inventory with --port {port} on the host. Confirm the new port is available and update any private SSH tunnel, reverse proxy, public HTTPS origin and app origins as needed."),
            "After pending actions finish, review and install the staged service definition using the host's service manager, then restart Manager. For a manual launch, stop the old process and start it with the reviewed --port value.".into(),
            "Open the new loopback address, sign in again and refresh inventory. If it does not start, inspect service logs and restore the previous launcher and console observation before retrying.".into(),
        ],
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn saves_valid_documents_and_rejects_stale_or_invalid_changes() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700))?;
        let policy = root.join("node.toml");
        let fleet = root.join("fleet.toml");
        std::fs::write(
            &policy,
            "id='local'\n[[resource]]\nid='chat'\nkind='messaging'\nport=8787\n",
        )?;
        std::fs::write(
            &fleet,
            format!("[[machine]]\nid='local'\nlocal='{}'\n", policy.display()),
        )?;
        for file in [&policy, &fleet] {
            std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o600))?;
        }
        let paths = ManagerPaths::user(root);
        let console = url::Url::parse("http://127.0.0.1:7810")?;
        let doc = get(&paths, "fleet")?;
        let binding = format!(
            "{}\n[[app]]\nnode='local'\nresource='chat'\nname='Workspace'\nurl='http://127.0.0.1:8787/'\nembed=false\n",
            doc.text
        );
        save(&paths, "fleet", &doc.revision, &binding, &console)?;
        assert!(save(&paths, "fleet", &doc.revision, &doc.text, &console).is_err());
        let node = get(&paths, "node:local")?;
        assert!(save(&paths, "node:local", &node.revision, "invalid", &console).is_err());
        let without_binding = node.text.replace("id='chat'", "id='other'");
        assert!(
            save(
                &paths,
                "node:local",
                &node.revision,
                &without_binding,
                &console
            )
            .is_err()
        );
        assert_eq!(std::fs::read_to_string(&policy)?, node.text);
        let replacement = node.text.replace("port=8787", "port=8788");
        save(&paths, "node:local", &node.revision, &replacement, &console)?;
        assert_eq!(std::fs::read_to_string(&policy)?, replacement);
        assert_eq!(
            std::fs::metadata(&policy)?.permissions().mode() & 0o777,
            0o600
        );
        let component = ComponentInput {
            node: "local".into(),
            id: "new-chat".into(),
            kind: "messaging".into(),
            path: None,
            port: Some(8789),
            agent: None,
        };
        add_component(&paths, &component, &console)?;
        assert!(add_component(&paths, &component, &console).is_err());
        let application = ApplicationInput {
            node: "local".into(),
            resource: "new-chat".into(),
            name: "New workspace".into(),
            url: "http://127.0.0.1:8789/".into(),
            embed: false,
            chat_agent: None,
            workspace_agent: None,
        };
        add_application(&paths, &application, &console)?;
        assert!(add_application(&paths, &application, &console).is_err());
        let sensitive = ApplicationInput {
            url: "http://127.0.0.1:8789/?token=secret".into(),
            name: "Other".into(),
            ..application
        };
        assert!(add_application(&paths, &sensitive, &console).is_err());
        assert!(!std::fs::read_to_string(&fleet)?.contains("secret"));
        Ok(())
    }

    #[test]
    fn refuses_symlinked_and_nonprivate_settings() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700))?;
        let source = root.join("source");
        std::fs::write(&source, "data")?;
        std::fs::set_permissions(&source, std::fs::Permissions::from_mode(0o600))?;
        std::os::unix::fs::symlink(&source, root.join("fleet.toml"))?;
        let paths = ManagerPaths::user(root);
        assert!(get(&paths, "fleet").is_err());
        std::fs::remove_file(root.join("fleet.toml"))?;
        std::fs::write(root.join("fleet.toml"), "data")?;
        std::fs::set_permissions(
            root.join("fleet.toml"),
            std::fs::Permissions::from_mode(0o644),
        )?;
        assert!(get(&paths, "fleet").is_err());
        let unsafe_dir = root.join("unsafe");
        std::fs::create_dir(&unsafe_dir)?;
        std::fs::set_permissions(&unsafe_dir, std::fs::Permissions::from_mode(0o777))?;
        let nested = unsafe_dir.join("file");
        std::fs::write(&nested, "private")?;
        std::fs::set_permissions(&nested, std::fs::Permissions::from_mode(0o600))?;
        assert!(read_private(&nested).is_err());
        Ok(())
    }
}
