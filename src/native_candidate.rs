//! Verification of explicitly supported historical native executables.
//!
//! A matching executable is only an artifact identity; it says nothing about
//! service configuration, running processes, application state, or readiness.
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{File, OpenOptions},
    io::{Read, Seek, SeekFrom},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, clap::ValueEnum)]
pub(crate) enum MessagingVersion {
    #[value(name = "v0.6.0")]
    #[serde(rename = "v0.6.0")]
    V060,
    #[value(name = "v0.7.0")]
    #[serde(rename = "v0.7.0")]
    V070,
}

#[derive(Serialize)]
pub(crate) struct VerifiedCandidate {
    product: &'static str,
    release: &'static str,
    architecture: &'static str,
    binary_sha256: &'static str,
    binary_bytes: u64,
    service_checked: bool,
    runtime_checked: bool,
}

impl MessagingVersion {
    #[cfg(target_os = "linux")]
    pub(crate) fn directory(self) -> &'static str {
        match self {
            Self::V060 => "soulsteads-agent-messaging-v0.6.0",
            Self::V070 => "soulsteads-agent-messaging-v0.7.0",
        }
    }

    fn pin(self) -> VerifiedCandidate {
        let (release, binary_sha256, binary_bytes) = match self {
            // Extracted from the historical v0.6.0 x86-64 archive pinned in
            // tests/remote-recovery.py (archive SHA-256 5d44d578…671edf2d).
            Self::V060 => (
                "v0.6.0",
                "9cb4052287d6e23a3cb1627b1dc37c198daf3000439360353c1f3d3fb2f85f69",
                130_951_376,
            ),
            // Extracted from the current x86-64 archive pinned in
            // messaging_artifact.rs (archive SHA-256 700fc449…72d42275).
            Self::V070 => (
                "v0.7.0",
                "836c390c231a69642251e48c38a0fd96c2d7fda26cc0041826188bd490112b77",
                132_056_248,
            ),
        };
        VerifiedCandidate {
            product: "messaging",
            release,
            architecture: "x86_64",
            binary_sha256,
            binary_bytes,
            service_checked: false,
            runtime_checked: false,
        }
    }
}

pub(crate) fn verify_messaging(
    path: &Path,
    version: MessagingVersion,
) -> Result<VerifiedCandidate> {
    ensure!(
        cfg!(all(target_os = "linux", target_arch = "x86_64")),
        "candidate pin supports Linux x86-64 only"
    );
    let pin = version.pin();
    verify(path, pin.binary_bytes, pin.binary_sha256)?;
    Ok(pin)
}

fn verify(path: &Path, length: u64, expected: &str) -> Result<()> {
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let after = verify_file(&mut file, length, expected)?;
    let path_after = std::fs::symlink_metadata(path)?;
    ensure!(
        path_after.is_file() && path_after.dev() == after.dev() && path_after.ino() == after.ino(),
        "candidate path changed during verification"
    );
    Ok(())
}

/// Verify an already opened, no-follow descriptor. The caller must retain and
/// recheck the containing directory and the name before using this for an effect.
#[cfg(target_os = "linux")]
pub(crate) fn verify_descriptor(
    file: &mut File,
    version: MessagingVersion,
) -> Result<std::fs::Metadata> {
    ensure!(
        cfg!(all(target_os = "linux", target_arch = "x86_64")),
        "candidate pin supports Linux x86-64 only"
    );
    let pin = version.pin();
    verify_file(file, pin.binary_bytes, pin.binary_sha256)
}

fn verify_file(file: &mut File, length: u64, expected: &str) -> Result<std::fs::Metadata> {
    let before = file.metadata()?;
    ensure!(
        before.is_file() && before.len() == length,
        "candidate is not the expected regular file"
    );
    let mut hash = Sha256::new();
    file.seek(SeekFrom::Start(0))?;
    let mut reader = (&mut *file).take(length + 1);
    let mut buffer = [0; 65536];
    let mut total = 0u64;
    loop {
        let count = reader.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        total += count as u64;
        hash.update(&buffer[..count]);
    }
    let after = file.metadata()?;
    ensure!(
        total == length
            && format!("{:x}", hash.finalize()) == expected
            && before.dev() == after.dev()
            && before.ino() == after.ino()
            && before.len() == after.len()
            && before.mtime() == after.mtime()
            && before.mtime_nsec() == after.mtime_nsec()
            && before.ctime() == after.ctime()
            && before.ctime_nsec() == after.ctime_nsec(),
        "candidate changed or does not match the reviewed release"
    );
    Ok(after)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn candidate_check_rejects_tampering_and_symlinks() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("candidate");
        std::fs::write(&file, b"abc")?;
        let digest = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        verify(&file, 3, digest)?;
        assert!(verify(&file, 4, digest).is_err());
        std::fs::write(&file, b"abd")?;
        assert!(verify(&file, 3, digest).is_err());
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&file, &link)?;
        assert!(verify(&link, 3, digest).is_err());
        Ok(())
    }
}
