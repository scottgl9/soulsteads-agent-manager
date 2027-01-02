//! Local Tailscale client integration for Tailscale and Headscale.
//! Only the host selects the Unix socket. Never proxy an arbitrary LocalAPI
//! request, persist a login URL or return a raw daemon response.
use anyhow::{Context, Result, bail, ensure};
use reqwest::{Client, Method};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fs::{File, OpenOptions},
    io::Write,
    net::{IpAddr, SocketAddr},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    time::Duration,
};
use uuid::Uuid;

const CLOUD: &str = "https://controlplane.tailscale.com";
const FILE: &str = "tailnet.json";
const MAX_BODY: usize = 8 * 1024 * 1024;

#[derive(clap::Args)]
pub(crate) struct Args {
    /// Manager's private state directory.
    root: PathBuf,
    #[command(subcommand)]
    command: Action,
}

#[derive(clap::Subcommand, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Action {
    /// Read the daemon state and known peers without probing the network.
    Status,
    /// Start interactive registration. Use Manager's Machines page to finish.
    Join {
        /// HTTPS origin of your Headscale server. Omit for Tailscale.
        #[arg(long)]
        login_server: Option<String>,
        /// One DNS label. Omit to reuse the unique generated name.
        #[arg(long)]
        hostname: Option<String>,
    },
    /// Change the local Tailscale node name. Use auto for a unique name.
    Rename { hostname: String },
    /// Reconnect the active device profile.
    Connect,
    /// Stop networking without forgetting the active device profile.
    Disconnect,
    /// Remove the current device login and disable the Manager tailnet listener.
    Logout,
    /// Check installer prerequisites without writing state or changing the device.
    #[serde(skip)]
    Check {
        #[arg(long)]
        hostname: Option<String>,
    },
    /// Enable an additional listener only on the local tailnet address.
    Bind {
        /// Explicitly rename the device when binding an existing profile.
        #[arg(long)]
        hostname: Option<String>,
    },
    /// Disable the additional listener while keeping the device connected.
    Unbind,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    hostname: Option<String>,
    generated: Option<String>,
    requested: bool,
    pin: Option<Pin>,
    // Complete an install-time request only for a registration started here.
    joining: Option<String>,
}
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Pin {
    control: String,
    node: String,
    ip: IpAddr,
}

fn valid_name(name: &str) -> bool {
    (1..=63).contains(&name.len())
        && !name.starts_with('-')
        && !name.ends_with('-')
        && name
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
}
fn dns(value: &str) -> Option<String> {
    let host = value.trim_end_matches('.').to_ascii_lowercase();
    (host.len() <= 253 && host.split('.').all(valid_name)).then_some(host)
}
fn control(raw: &str) -> Result<String> {
    let url =
        url::Url::parse(raw).map_err(|_| anyhow::anyhow!("Use an HTTPS login server origin."))?;
    ensure!(
        url.scheme() == "https" && raw == url.origin().ascii_serialization() && raw.len() <= 512,
        "Use an HTTPS login server without credentials, path, query or trailing slash."
    );
    Ok(raw.into())
}
fn is_tail_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            u32::from(ip) >> 22 == u32::from(std::net::Ipv4Addr::new(100, 64, 0, 0)) >> 22
        }
        IpAddr::V6(ip) => ip.segments()[..3] == [0xfd7a, 0x115c, 0xa1e0],
    }
}
fn cloud(server: &str) -> bool {
    matches!(
        server,
        CLOUD | "https://login.tailscale.com" | "https://controlplane.tailscale.com:443"
    )
}

impl Config {
    fn read(root: &Path) -> Result<Self> {
        crate::owner::private_root(root)?;
        let Some(f) = crate::owner::open_private(root, FILE)? else {
            return Ok(Self::default());
        };
        ensure!(
            f.metadata()?.len() <= 4096,
            "Tailnet configuration is too large"
        );
        let config: Self = serde_json::from_reader(f).context("Invalid tailnet configuration")?;
        ensure!(
            config.hostname.as_ref().is_none_or(|n| valid_name(n))
                && config.generated.as_ref().is_none_or(|n| valid_name(n))
                && config.pin.as_ref().is_none_or(|p| is_tail_ip(p.ip)
                    && !p.node.is_empty()
                    && control(&p.control).is_ok())
                && config.joining.as_ref().is_none_or(|s| control(s).is_ok()),
            "Invalid tailnet settings"
        );
        Ok(config)
    }
    fn name(&mut self, input: Option<String>) -> Result<String> {
        let name = match input.or_else(|| self.hostname.clone()).as_deref() {
            None | Some("auto") => self
                .generated
                .get_or_insert_with(|| {
                    format!(
                        "soulsteads-manager-{}",
                        &Uuid::new_v4().simple().to_string()[..12]
                    )
                })
                .clone(),
            Some(value) => value.to_ascii_lowercase(),
        };
        ensure!(
            valid_name(&name),
            "Use one DNS label of up to 63 letters, digits and hyphens."
        );
        Ok(name)
    }
    fn save(&self, root: &Path) -> Result<()> {
        let mut tmp = tempfile::NamedTempFile::new_in(root)?;
        tmp.write_all(&serde_json::to_vec(self)?)?;
        tmp.as_file().sync_all()?;
        tmp.persist(root.join(FILE))
            .context("Could not save tailnet settings")?;
        File::open(root)?.sync_all()?;
        Ok(())
    }
}

fn lock(root: &Path) -> Result<File> {
    crate::owner::private_root(root)?;
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
        .open(root.join("tailnet.lock"))?;
    let meta = file.metadata()?;
    ensure!(
        meta.is_file()
            && meta.uid() == crate::policy_edit::owner_uid()
            && meta.mode() & 0o077 == 0
            && meta.nlink() == 1,
        "Invalid private tailnet lock"
    );
    file.try_lock()
        .context("A network change is already in progress")?;
    Ok(file)
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "PascalCase")]
struct Status {
    backend_state: String,
    #[serde(rename = "AuthURL")]
    auth_url: String,
    #[serde(rename = "Self")]
    this: Option<Machine>,
    peer: Option<std::collections::HashMap<String, Machine>>,
    current_tailnet: Option<Network>,
}
#[derive(Deserialize, Default)]
#[serde(default, rename_all = "PascalCase")]
struct Network {
    name: String,
    #[serde(rename = "MagicDNSSuffix")]
    suffix: String,
}
#[derive(Deserialize, Default)]
#[serde(default, rename_all = "PascalCase")]
struct Machine {
    #[serde(rename = "ID")]
    id: String,
    host_name: String,
    #[serde(rename = "DNSName")]
    dns: String,
    #[serde(rename = "TailscaleIPs")]
    ips: Option<Vec<IpAddr>>,
    online: bool,
    expired: bool,
}
impl Machine {
    fn ip(&self) -> Option<IpAddr> {
        self.ips
            .as_deref()
            .unwrap_or_default()
            .iter()
            .copied()
            .filter(|ip| is_tail_ip(*ip))
            .min_by_key(IpAddr::is_ipv6)
    }
    fn public(&self) -> Value {
        json!({"name":self.host_name.chars().filter(|c|!c.is_control()).take(128).collect::<String>(),
               "dns":dns(&self.dns),"ip":self.ip(),"online":self.online && !self.expired,
               "addresses":self.ips.iter().flatten().filter(|ip|is_tail_ip(**ip)).collect::<Vec<_>>()})
    }
}

struct Local(Client);
impl Local {
    fn new() -> Result<Self> {
        let socket = std::env::var_os("SOULSTEADS_TAILSCALE_SOCKET")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/var/run/tailscale/tailscaled.sock"));
        ensure!(
            socket.is_absolute(),
            "Set an absolute Tailscale socket path."
        );
        Ok(Self(
            Client::builder()
                .unix_socket(socket)
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(Duration::from_secs(6))
                .build()?,
        ))
    }
    async fn request(&self, method: Method, path: &str, body: Option<Value>) -> Result<Vec<u8>> {
        let mut req = self.0.request(
            method,
            format!("http://local-tailscaled.sock/localapi/v0/{path}"),
        );
        if let Some(body) = body {
            req = req.json(&body);
        }
        let mut res = req.send().await.map_err(|_| {
            anyhow::anyhow!(
                "Could not reach tailscaled. Check the local daemon and socket permissions."
            )
        })?;
        match res.status().as_u16() {
            200 | 204 => {}
            401 | 403 => {
                bail!("The local daemon denied access. Check the Tailscale operator permissions.")
            }
            _ => bail!("The local daemon declined this operation. Check its current state."),
        }
        let mut data = Vec::new();
        while let Some(chunk) = res
            .chunk()
            .await
            .map_err(|_| anyhow::anyhow!("Incomplete daemon reply"))?
        {
            ensure!(
                data.len() + chunk.len() <= MAX_BODY,
                "Daemon reply too large"
            );
            data.extend_from_slice(&chunk);
        }
        Ok(data)
    }
    async fn status(&self, peers: bool) -> Result<Status> {
        let bytes = self
            .request(
                Method::GET,
                if peers {
                    "status"
                } else {
                    "status?peers=false"
                },
                None,
            )
            .await?;
        serde_json::from_slice(&bytes)
            .map_err(|_| anyhow::anyhow!("Unrecognized tailscaled status."))
    }
    async fn prefs(&self) -> Result<Value> {
        let bytes = self.request(Method::GET, "prefs", None).await?;
        serde_json::from_slice(&bytes)
            .map_err(|_| anyhow::anyhow!("Unrecognized tailscaled preferences."))
    }
    async fn patch(&self, body: Value) -> Result<()> {
        self.request(Method::PATCH, "prefs", Some(body)).await?;
        Ok(())
    }
    async fn post(&self, path: &str, body: Option<Value>) -> Result<()> {
        self.request(Method::POST, path, body).await?;
        Ok(())
    }
}

fn current_control(prefs: &Value) -> Result<String> {
    let raw = prefs["ControlURL"]
        .as_str()
        .context("No control server in daemon preferences")?
        .trim_end_matches('/');
    control(if raw.is_empty() { CLOUD } else { raw })
}
fn pin(status: &Status, server: &str) -> Result<Pin> {
    let node = status.this.as_ref().context("No local node")?;
    ensure!(
        status.backend_state == "Running"
            && !node.id.is_empty()
            && node.id.len() <= 128
            && !node.expired,
        "Connect the local client first."
    );
    Ok(Pin {
        control: server.to_owned(),
        node: node.id.clone(),
        ip: node.ip().context("No tailnet address assigned")?,
    })
}

fn approval_url(server: &str, input: &str) -> Option<String> {
    let url = url::Url::parse(input).ok()?;
    let origin = url.origin().ascii_serialization();
    (input.len() <= 4096
        && url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && (origin == server || (cloud(server) && origin == "https://login.tailscale.com")))
        .then(|| url.to_string())
}

pub(crate) async fn perform(root: &Path, action: Action, interactive: bool) -> Result<Value> {
    let check = matches!(action, Action::Check { .. });
    let _guard = if check || matches!(action, Action::Status) {
        None
    } else {
        Some(lock(root)?)
    };
    let mut config = if check && !root.try_exists()? {
        Config::default()
    } else {
        Config::read(root)?
    };
    if matches!(action, Action::Unbind) {
        config.pin = None;
        config.requested = false;
        config.joining = None;
        config.save(root)?;
        return Ok(json!({"binding":"off"}));
    }
    let local = Local::new()?;
    let status = local.status(true).await?;
    let prefs = local.prefs().await?;
    let server = current_control(&prefs)?;
    let check_name = |name: &str| -> Result<()> {
        ensure!(
            !status.peer.iter().flat_map(|p| p.values()).any(|peer| peer
                .host_name
                .eq_ignore_ascii_case(name)
                || peer
                    .dns
                    .split('.')
                    .next()
                    .is_some_and(|n| n.eq_ignore_ascii_case(name))),
            "Another peer already uses this name."
        );
        Ok(())
    };
    match action {
        Action::Status => {
            let mut peers: Vec<_> = status
                .peer
                .iter()
                .flat_map(|p| p.values())
                .filter(|p| p.ip().is_some())
                .map(Machine::public)
                .collect();
            peers.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
            let auth = if interactive && status.backend_state == "NeedsLogin" {
                approval_url(&server, &status.auth_url)
            } else {
                None
            };
            let active = config.pin.as_ref().is_some_and(|expected| {
                pin(&status, &server).is_ok_and(|actual| actual == *expected)
            });
            return Ok(
                json!({"state":status.backend_state,"provider":if cloud(&server){"Tailscale"}else{"Headscale"},
                "control":server,"network":status.current_tailnet.as_ref().map(|n|&n.name),
                "suffix":status.current_tailnet.as_ref().map(|n|&n.suffix),"device":status.this.as_ref().map(Machine::public),
                "hostname":config.hostname,"peers":peers,"authorization":auth,
                "binding":if active{"configured"}else if config.pin.is_some(){"paused"}else if config.requested{"pending"}else{"off"}}),
            );
        }
        Action::Join {
            login_server,
            hostname,
        } => {
            ensure!(
                matches!(status.backend_state.as_str(), "NeedsLogin" | "NoState"),
                "Sign out of the current network before joining another."
            );
            ensure!(
                config.pin.is_none(),
                "Disable the previous binding before registering again."
            );
            let target = control(login_server.as_deref().unwrap_or(CLOUD))?;
            let name = config.name(hostname)?;
            check_name(&name)?;
            // Start preserves the backend's private Persist field. Never forward
            // daemon keys, profile data or an authentication key from the browser.
            let mut update = prefs;
            let object = update.as_object_mut().context("Invalid preferences.")?;
            object.remove("Config");
            object.remove("Persist");
            object.remove("AuthKey");
            update["ControlURL"] = json!(target);
            update["Hostname"] = json!(name);
            update["WantRunning"] = json!(true);
            update["LoggedOut"] = json!(false);
            config.hostname = Some(name);
            config.pin = None;
            config.joining = None;
            config.save(root)?;
            local
                .post("start", Some(json!({"UpdatePrefs":update})))
                .await?;
            local.post("login-interactive", None).await?;
            if config.requested {
                config.joining = Some(target);
            }
        }
        Action::Rename { hostname } => {
            let name = config.name(Some(hostname))?;
            check_name(&name)?;
            local
                .patch(json!({"HostnameSet":true,"Hostname":name}))
                .await?;
            config.hostname = Some(name);
        }
        Action::Bind { hostname } | Action::Check { hostname } => {
            ensure!(
                std::env::var_os("SOULSTEADS_MANAGER_HTTPS_ORIGIN").is_none(),
                "Use either direct tailnet binding or the HTTPS reverse proxy."
            );
            config.requested = true;
            if status.backend_state == "Running" {
                config.joining = None;
                config.pin = Some(pin(&status, &server)?);
                if let Some(input) = hostname {
                    let name = config.name(Some(input))?;
                    check_name(&name)?;
                    if !check {
                        local
                            .patch(json!({"HostnameSet":true,"Hostname":name}))
                            .await?;
                    }
                    config.hostname = Some(name);
                }
            } else {
                ensure!(
                    matches!(status.backend_state.as_str(), "NeedsLogin" | "NoState"),
                    "Connect the existing profile first."
                );
                config.pin = None;
                let name = config.name(hostname)?;
                check_name(&name)?;
                if config.hostname.as_deref() != Some(&name) {
                    config.joining = None;
                }
                config.hostname = Some(name);
            }
        }
        Action::Connect => {
            ensure!(
                status.backend_state == "Stopped",
                "Choose Join to register a new client."
            );
            local
                .patch(json!({"WantRunningSet":true,"WantRunning":true}))
                .await?;
        }
        Action::Disconnect => {
            local
                .patch(json!({"WantRunningSet":true,"WantRunning":false}))
                .await?;
        }
        Action::Logout => {
            config.pin = None;
            config.requested = false;
            config.joining = None;
            config.save(root)?;
            local.post("logout", None).await?;
        }
        Action::Unbind => unreachable!(),
    }
    if check {
        return Ok(json!({"ready":true}));
    }
    config.save(root)?;
    Ok(
        json!({"changed":true,"hostname":config.hostname,"ip":config.pin.as_ref().map(|p|p.ip),"pending":config.requested && config.pin.is_none()}),
    )
}

pub(crate) async fn run(args: Args) -> Result<()> {
    let root = if matches!(args.command, Action::Check { .. }) {
        args.root
    } else {
        args.root.canonicalize()?
    };
    let result = perform(&root, args.command, false).await?;
    println!("{result}");
    Ok(())
}

// Keep the recovery console on loopback. A second listener belongs only to
// the elected node on the selected control plane, on an assigned overlay IP.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Remote {
    pin: Pin,
    hosts: Vec<String>,
    port: u16,
}
impl Remote {
    pub(crate) fn origin(&self, host: &str) -> Option<String> {
        self.hosts
            .iter()
            .any(|h| h == host)
            .then(|| format!("http://{host}"))
    }
    pub(crate) async fn permits(&self, root: &Path, source: SocketAddr) -> bool {
        // Existing keep-alive connections must fail closed on a profile change,
        // even if the listener watcher has not yet run.
        if !is_tail_ip(source.ip())
            || desired(root, self.port).await.ok().flatten().as_ref() != Some(self)
        {
            return false;
        }
        let Ok(local) = Local::new() else {
            return false;
        };
        let path = format!(
            "whois?{}",
            url::form_urlencoded::Serializer::new(String::new())
                .append_pair("addr", &source.to_string())
                .finish()
        );
        let Ok(reply) = local.request(Method::GET, &path, None).await else {
            return false;
        };
        let Ok(info) = serde_json::from_slice::<Value>(&reply) else {
            return false;
        };
        info["Node"]["Addresses"]
            .as_array()
            .is_some_and(|addresses| {
                addresses.iter().any(|addr| {
                    addr.as_str()
                        .and_then(|text| text.split('/').next()?.parse::<IpAddr>().ok())
                        == Some(source.ip())
                })
            })
    }
}
async fn desired(root: &Path, port: u16) -> Result<Option<Remote>> {
    // Avoid contacting a daemon on installations that never opted in.
    if !root.join(FILE).try_exists()? {
        return Ok(None);
    }
    let mut config = Config::read(root)?;
    if !config.requested
        || (config.pin.is_none() && config.joining.is_none())
        || crate::owner::setup(root)? != crate::owner::Setup::Account
    {
        return Ok(None);
    }
    let local = Local::new()?;
    let status = local.status(false).await?;
    if status.backend_state != "Running" {
        return Ok(None);
    }
    let server = current_control(&local.prefs().await?)?;
    let current = pin(&status, &server)?;
    let machine = status.this.context("Missing node")?;
    if config.pin.is_none() {
        let _guard = lock(root)?;
        config = Config::read(root)?;
        if config.requested
            && config.pin.is_none()
            && config.joining.as_deref() == Some(&server)
            && config.hostname.as_deref() == Some(&machine.host_name)
        {
            config.pin = Some(current.clone());
            config.joining = None;
            config.save(root)?;
        }
    }
    if config.pin.as_ref() != Some(&current) {
        return Ok(None);
    }
    let mut hosts = vec![SocketAddr::new(current.ip, port).to_string()];
    if let Some(name) =
        dns(&machine.dns).filter(|n| n.contains('.') && n.parse::<IpAddr>().is_err())
    {
        hosts.push(format!("{name}:{port}"));
    }
    Ok(Some(Remote {
        pin: current,
        hosts,
        port,
    }))
}

#[derive(Clone, Default)]
pub(crate) struct Listeners(std::sync::Arc<std::sync::Mutex<Vec<String>>>);
impl Listeners {
    pub fn urls(&self) -> Vec<String> {
        self.0.lock().map(|v| v.clone()).unwrap_or_default()
    }
    pub fn watch(&self, root: PathBuf, port: u16, router: axum::Router) {
        let recorded = self.clone();
        tokio::spawn(async move {
            let mut running: Option<(Remote, tokio::task::JoinHandle<()>)> = None;
            loop {
                let wanted = desired(&root, port).await.unwrap_or_default();
                let changed = match (&running, &wanted) {
                    (Some((current, task)), Some(next)) => current != next || task.is_finished(),
                    (None, None) => false,
                    _ => true,
                };
                if changed {
                    if let Some((_, task)) = running.take() {
                        task.abort();
                        let _ = task.await;
                    }
                    if let Ok(mut urls) = recorded.0.lock() {
                        urls.clear();
                    }
                    if let Some(remote) = wanted
                        && let Ok(listener) =
                            tokio::net::TcpListener::bind(SocketAddr::new(remote.pin.ip, port))
                                .await
                    {
                        let app = router.clone().layer(axum::Extension(remote.clone()));
                        if let Ok(mut urls) = recorded.0.lock() {
                            *urls = remote.hosts.iter().map(|h| format!("http://{h}")).collect();
                        }
                        let task = tokio::spawn(async move {
                            let _ = axum::serve(
                                listener,
                                app.into_make_service_with_connect_info::<SocketAddr>(),
                            )
                            .await;
                        });
                        running = Some((remote, task));
                    }
                }
                tokio::time::sleep(Duration::from_secs(4)).await;
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_name_survives_custom_names_and_restarts() {
        let root = tempfile::tempdir().unwrap();
        std::fs::set_permissions(
            root.path(),
            std::os::unix::fs::PermissionsExt::from_mode(0o700),
        )
        .unwrap();
        let mut config = Config::default();
        let first = config.name(None).unwrap();
        assert!(first.starts_with("soulsteads-manager-"));
        assert_ne!(Config::default().name(None).unwrap(), first);
        config.hostname = Some(config.name(Some("Office-1".into())).unwrap());
        config.save(root.path()).unwrap();
        let mut saved = Config::read(root.path()).unwrap();
        assert_eq!(saved.name(None).unwrap(), "office-1");
        assert_eq!(saved.name(Some("auto".into())).unwrap(), first);
        for bad in [
            "",
            "a.b",
            "bad name",
            "-name",
            "name-",
            "a/b",
            &"a".repeat(64),
        ] {
            assert!(saved.name(Some(bad.into())).is_err());
        }
    }

    #[test]
    fn restrict_login_links_and_disallow_command_injection_fields() {
        let server = "https://head.example:8443";
        assert!(control(server).is_ok());
        for bad in [
            "http://head.example",
            "https://user@head.example",
            "https://example/#x",
            "https://example/path",
        ] {
            assert!(control(bad).is_err());
        }
        assert!(approval_url(server, "https://head.example:8443/register/fixture").is_some());
        assert!(approval_url(CLOUD, "https://login.tailscale.com/a/fixture").is_some());
        for bad in [
            "https://head.example/register",
            "https://head.example.evil:8443",
            "https://head.example:8443@other.test",
            "javascript:alert(1)",
            "https://login.tailscale.com",
        ] {
            assert!(approval_url(server, bad).is_none());
        }
        for bad in [
            json!({"op":"check"}),
            json!({"op":"join","auth_key":"no"}),
            json!({"op":"bind","address":"0.0.0.0"}),
        ] {
            assert!(serde_json::from_value::<Action>(bad).is_err());
        }
    }

    #[test]
    fn only_eligible_overlay_addresses_and_active_nodes_can_bind() {
        for bad in [
            "0.0.0.0",
            "::",
            "127.0.0.1",
            "100.63.255.255",
            "100.128.0.0",
            "10.0.0.1",
            "fe80::1",
            "fd7a:115c:a1e1::1",
        ] {
            assert!(!is_tail_ip(bad.parse().unwrap()));
        }
        for ip in ["100.64.0.1", "100.127.255.254", "fd7a:115c:a1e0::2"] {
            assert!(is_tail_ip(ip.parse().unwrap()));
        }
        let mut state:Status = serde_json::from_value(json!({
            "BackendState":"Running","Self":{"ID":"local","TailscaleIPs":["127.0.0.1","fd7a:115c:a1e0::2","100.65.0.5"]}
        })).unwrap();
        let active = pin(&state, CLOUD).unwrap();
        assert_eq!(active.ip.to_string(), "100.65.0.5");
        assert!(pin(&state, "https://other.example").unwrap() != active);
        state.this.as_mut().unwrap().expired = true;
        assert!(pin(&state, CLOUD).is_err());
        state.this.as_mut().unwrap().expired = false;
        state.backend_state = "Stopped".into();
        assert!(pin(&state, CLOUD).is_err());
    }
}
