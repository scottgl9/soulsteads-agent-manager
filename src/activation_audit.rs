//! Owner-private, bounded audit of Messaging activation confirmations.
use crate::{native_candidate::MessagingVersion, node, owner, transport::valid_revision};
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

const FILE: &str = "messaging-activation-audit.jsonl";
const LIMIT: u64 = 1024 * 1024;

fn lock(file: &File) -> Result<()> {
    // A concurrent fork can briefly inherit an audit descriptor before exec
    // closes it. Retry only acquisition, never the audited remote operation.
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(250);
    loop {
        match rustix::fs::flock(file, rustix::fs::FlockOperation::NonBlockingLockExclusive) {
            Ok(()) => return Ok(()),
            Err(error)
                if error == rustix::io::Errno::AGAIN && std::time::Instant::now() < deadline =>
            {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            Err(_) => anyhow::bail!("activation audit is busy or unavailable"),
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Entry {
    time_unix: u64,
    attempt: Uuid,
    node: String,
    previous: MessagingVersion,
    target: MessagingVersion,
    unit: String,
    revision: String,
    source: String,
    outcome: String,
}
fn parse(text: &str) -> Result<Vec<Entry>> {
    ensure!(
        text.is_empty() || text.ends_with('\n'),
        "incomplete activation audit"
    );
    text.lines()
        .map(|line| Ok(serde_json::from_str(line)?))
        .collect()
}
pub(crate) fn read(root: &Path) -> Result<Vec<Entry>> {
    owner::private_root(root)?;
    let path = root.join(FILE);
    let text = match std::fs::symlink_metadata(&path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        result => {
            result?;
            crate::settings::read_private(&path)?
        }
    };
    let mut entries = parse(&text)?;
    if entries.len() > 200 {
        entries.drain(..entries.len() - 200);
    }
    Ok(entries)
}
#[allow(clippy::too_many_arguments)]
pub(crate) fn record(
    root: &Path,
    attempt: Uuid,
    node: &str,
    previous: MessagingVersion,
    target: MessagingVersion,
    unit: &str,
    revision: &str,
    source: &str,
    outcome: &str,
) -> Result<()> {
    owner::private_root(root)?;
    ensure!(
        node::valid(node)
            && previous != target
            && node::messaging_activation::valid_unit(unit)
            && valid_revision(revision)
            && !attempt.is_nil()
            && ["browser", "cli"].contains(&source)
            && ["requested", "activated", "unconfirmed"].contains(&outcome),
        "invalid activation audit entry"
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
        "invalid activation audit file"
    );
    lock(&file)?;
    let mut old = String::new();
    Read::by_ref(&mut file)
        .take(LIMIT + 1)
        .read_to_string(&mut old)?;
    ensure!(old.len() as u64 <= LIMIT, "activation audit is full");
    parse(&old)?;
    let entry = Entry {
        time_unix: SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs(),
        attempt,
        node: node.into(),
        previous,
        target,
        unit: unit.into(),
        revision: revision.into(),
        source: source.into(),
        outcome: outcome.into(),
    };
    let mut line = serde_json::to_vec(&entry)?;
    line.push(b'\n');
    ensure!(
        old.len() + line.len() <= LIMIT as usize,
        "activation audit is full"
    );
    file.write_all(&line)?;
    file.sync_all()?;
    File::open(root)?.sync_all()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn requested_and_unconfirmed_attempts_are_durable() -> Result<()> {
        let root = owner::private_test_directory()?;
        let attempt = Uuid::new_v4();
        let revision = "a".repeat(64);
        record(
            root.path(),
            attempt,
            "remote",
            MessagingVersion::V060,
            MessagingVersion::V070,
            "messaging.service",
            &revision,
            "browser",
            "requested",
        )?;
        record(
            root.path(),
            attempt,
            "remote",
            MessagingVersion::V060,
            MessagingVersion::V070,
            "messaging.service",
            &revision,
            "browser",
            "unconfirmed",
        )?;
        let entries = read(root.path())?;
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].attempt, attempt);
        assert_eq!(entries[1].outcome, "unconfirmed");
        assert!(
            record(
                root.path(),
                Uuid::new_v4(),
                "remote",
                MessagingVersion::V060,
                MessagingVersion::V060,
                "messaging.service",
                &revision,
                "browser",
                "requested"
            )
            .is_err()
        );
        Ok(())
    }

    #[test]
    fn transient_lock_contention_is_retried() -> Result<()> {
        let root = owner::private_test_directory()?;
        let held = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(root.path().join(FILE))?;
        rustix::fs::flock(&held, rustix::fs::FlockOperation::NonBlockingLockExclusive)?;
        let release = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(30));
            drop(held);
        });
        let result = record(
            root.path(),
            Uuid::new_v4(),
            "remote",
            MessagingVersion::V060,
            MessagingVersion::V070,
            "messaging.service",
            &"a".repeat(64),
            "cli",
            "requested",
        );
        release
            .join()
            .map_err(|_| anyhow::anyhow!("lock release thread failed"))?;
        result?;
        assert_eq!(read(root.path())?.len(), 1);
        Ok(())
    }

    #[test]
    fn persistent_lock_contention_refuses_the_append() -> Result<()> {
        let root = owner::private_test_directory()?;
        let held = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(root.path().join(FILE))?;
        rustix::fs::flock(&held, rustix::fs::FlockOperation::NonBlockingLockExclusive)?;
        assert!(
            record(
                root.path(),
                Uuid::new_v4(),
                "remote",
                MessagingVersion::V060,
                MessagingVersion::V070,
                "messaging.service",
                &"a".repeat(64),
                "cli",
                "requested"
            )
            .is_err()
        );
        assert_eq!(held.metadata()?.len(), 0);
        Ok(())
    }
}
