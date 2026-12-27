//! Bounded owner-private audit of remote installation confirmations.
use crate::{messaging_artifact::NativeProduct, owner};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    fs::{File, OpenOptions},
    io::{Read, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};
use uuid::Uuid;

const FILE: &str = "remote-install-audit.jsonl";
const LIMIT: u64 = 1024 * 1024;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Entry {
    time_unix: u64,
    attempt: Uuid,
    node: String,
    product: NativeProduct,
    revision: String,
    source: String,
    outcome: String,
}
fn parse(text: &str) -> Result<Vec<Entry>> {
    ensure!(
        text.is_empty() || text.ends_with('\n'),
        "incomplete remote install audit"
    );
    text.lines()
        .map(|line| Ok(serde_json::from_str(line)?))
        .collect()
}
pub(crate) fn read(root: &Path) -> Result<Vec<Entry>> {
    owner::private_root(root)?;
    let path = root.join(FILE);
    match std::fs::symlink_metadata(&path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        result => {
            result?;
        }
    }
    let text = crate::settings::read_private(&path)?;
    let mut entries = parse(&text)?;
    if entries.len() > 200 {
        entries.drain(..entries.len() - 200);
    }
    Ok(entries)
}
pub(crate) fn record(
    root: &Path,
    attempt: Uuid,
    node: &str,
    product: NativeProduct,
    revision: &str,
    source: &str,
    outcome: &str,
) -> Result<()> {
    owner::private_root(root)?;
    ensure!(
        crate::node::valid(node)
            && crate::transport::valid_revision(revision)
            && !attempt.is_nil()
            && ["browser", "cli"].contains(&source)
            && ["requested", "installed", "receipt_matches", "unconfirmed"].contains(&outcome),
        "invalid remote audit entry"
    );
    let mut file = OpenOptions::new()
        .read(true)
        .append(true)
        .create(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(root.join(FILE))?;
    let meta = file.metadata()?;
    ensure!(
        meta.is_file()
            && meta.uid() == unsafe { libc::geteuid() }
            && meta.mode() & 0o077 == 0
            && meta.nlink() == 1
            && meta.len() <= LIMIT,
        "invalid remote install audit file"
    );
    rustix::fs::flock(&file, rustix::fs::FlockOperation::NonBlockingLockExclusive)
        .map_err(|_| anyhow::anyhow!("remote audit is busy; retry shortly"))?;
    let mut old = String::new();
    Read::by_ref(&mut file)
        .take(LIMIT + 1)
        .read_to_string(&mut old)?;
    ensure!(old.len() as u64 <= LIMIT, "remote install audit is full");
    parse(&old)?;
    let entry = Entry {
        time_unix: SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs(),
        attempt,
        node: node.into(),
        product,
        revision: revision.into(),
        source: source.into(),
        outcome: outcome.into(),
    };
    let mut line = serde_json::to_vec(&entry)?;
    line.push(b'\n');
    ensure!(
        old.len() + line.len() <= LIMIT as usize,
        "remote install audit is full"
    );
    file.write_all(&line)?;
    file.sync_all()?;
    File::open(root)?.sync_all()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    #[test]
    fn audit_is_private_bounded_and_rejects_aliases() -> Result<()> {
        let dir = tempfile::tempdir()?;
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700))?;
        let attempt = Uuid::new_v4();
        let revision = "a".repeat(64);
        record(
            dir.path(),
            attempt,
            "local",
            NativeProduct::Messaging,
            &revision,
            "cli",
            "requested",
        )?;
        record(
            dir.path(),
            attempt,
            "local",
            NativeProduct::Messaging,
            &revision,
            "cli",
            "installed",
        )?;
        assert_eq!(read(dir.path())?.len(), 2);
        assert_eq!(
            std::fs::metadata(dir.path().join(FILE))?
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
        std::fs::remove_file(dir.path().join(FILE))?;
        std::os::unix::fs::symlink(dir.path().join("missing"), dir.path().join(FILE))?;
        assert!(read(dir.path()).is_err());
        assert!(
            record(
                dir.path(),
                attempt,
                "local",
                NativeProduct::Messaging,
                &revision,
                "cli",
                "requested"
            )
            .is_err()
        );
        Ok(())
    }
}
