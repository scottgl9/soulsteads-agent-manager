//! User service installation and host-local controls for Manager.
use anyhow::{Context, Result, bail};
use clap::Subcommand;
use std::{
    env,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

#[derive(Subcommand)]
pub(crate) enum Action {
    /// Install a fresh Manager user service using the bundled installer.
    Install {
        #[arg(long, default_value_t = 7810, value_parser = clap::value_parser!(u16).range(1024..))]
        port: u16,
        #[arg(long)]
        require_setup_code: bool,
        /// Also listen on this host's Tailscale or Headscale address after owner setup.
        #[arg(long)]
        bind_tailnet: bool,
        /// Set the device hostname. Use auto for a stable generated name.
        #[arg(long, requires = "bind_tailnet")]
        tailnet_hostname: Option<String>,
    },
    Start,
    Stop,
    Restart,
    Status {
        #[arg(long)]
        json: bool,
    },
    Enable,
    Disable,
    Uninstall {
        #[arg(long)]
        yes: bool,
    },
}

// Only an in-place upgrade at the original v0.2.0 path selects that
// service. A package or shared CLI always targets the shared installation.
fn service_paths(home: &Path, cli: &Path) -> (PathBuf, PathBuf) {
    let legacy = home.join(".soulsteads-agent-manager");
    let executable = legacy.join("bin/soulsteads-agent-manager");
    if cli == executable {
        return (legacy, executable);
    }
    (
        home.join(".soulsteads/manager"),
        home.join(".soulsteads/bin/soulsteads-agent-manager"),
    )
}

pub(crate) fn run(action: Action) -> Result<()> {
    let home = PathBuf::from(env::var_os("HOME").context("HOME is required")?);
    if !home.is_absolute() {
        bail!("HOME must be absolute");
    }
    let cli = env::current_exe()?.canonicalize()?;
    let (existing, executable) = service_paths(&home, &cli);
    if let Action::Install {
        port,
        require_setup_code,
        bind_tailnet,
        tailnet_hostname,
    } = action
    {
        let mut command = Command::new("/bin/bash");
        command
            .arg("-s")
            .arg("--")
            .arg("--binary")
            .arg(cli)
            .arg("--port")
            .arg(port.to_string());
        if existing.exists() || existing.is_symlink() {
            command.arg("--reuse-state");
        }
        if require_setup_code {
            command.arg("--require-setup-code");
        }
        if bind_tailnet {
            command.arg("--bind-tailnet");
        }
        if let Some(name) = tailnet_hostname {
            command.arg("--tailnet-hostname").arg(name);
        }
        let mut child = command
            .stdin(Stdio::piped())
            .spawn()
            .context("start the Manager installer")?;
        child
            .stdin
            .take()
            .context("open installer input")?
            .write_all(include_bytes!("../install.sh"))?;
        if !child.wait()?.success() {
            bail!("Manager service installation did not complete");
        }
        return Ok(());
    }
    let (name, json) = match action {
        Action::Start => ("start", false),
        Action::Stop => ("stop", false),
        Action::Restart => ("restart", false),
        Action::Status { json } => ("status", json),
        Action::Enable => ("enable", false),
        Action::Disable => ("disable", false),
        Action::Uninstall { yes: true } => ("uninstall", false),
        Action::Uninstall { yes: false } => {
            bail!("Use service uninstall --yes to remove the user service definition.")
        }
        Action::Install { .. } => unreachable!(),
    };
    let path = if cfg!(target_os = "macos") {
        home.join("Library/LaunchAgents/com.soulsteads.agent-manager.plist")
    } else {
        env::var_os("XDG_CONFIG_HOME")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".config"))
            .join("systemd/user/soulsteads-agent-manager.service")
    };
    let output = crate::user_service::control(
        "soulsteads-agent-manager.service",
        Some("com.soulsteads.agent-manager"),
        &path,
        &executable,
        name,
        json,
    )?;
    println!("{output}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_in_place_upgrade_controls_the_legacy_service() {
        let home = Path::new("/home/example");
        let legacy = home.join(".soulsteads-agent-manager/bin/soulsteads-agent-manager");
        let shared = home.join(".soulsteads/bin/soulsteads-agent-manager");
        assert_eq!(
            service_paths(home, &legacy),
            (home.join(".soulsteads-agent-manager"), legacy)
        );
        for cli in [
            shared.clone(),
            PathBuf::from("/usr/bin/soulsteads-agent-manager"),
            home.join(".soulsteads-agent-manager/bin/other"),
        ] {
            assert_eq!(
                service_paths(home, &cli),
                (home.join(".soulsteads/manager"), shared.clone())
            );
        }
    }
}
