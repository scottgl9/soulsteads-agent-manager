//! Narrow activation of two pinned Messaging binaries in a host-owned root.
//! The browser supplies only a version and a review revision, never a path or command.
use crate::{native_candidate::MessagingVersion, transport::valid_revision};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

const LINK: &str = "messaging-current";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Grant {
    root: PathBuf,
    unit: String,
    activate: bool,
}
impl Grant {
    pub(crate) fn validate(&self) -> Result<()> {
        let root = self
            .root
            .to_str()
            .context("activation root must be UTF-8")?;
        let lexical: PathBuf = self.root.components().collect();
        ensure!(
            self.activate
                && self.root.is_absolute()
                && self.root != Path::new("/")
                && lexical.as_os_str() == self.root.as_os_str()
                && !self
                    .root
                    .components()
                    .any(|part| part == std::path::Component::ParentDir)
                && root
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"/._-".contains(&b)),
            "activation needs an explicit grant and an absolute physical root without spaces"
        );
        ensure!(
            self.unit
                .strip_suffix(".service")
                .is_some_and(|s| !s.is_empty()
                    && s.len() < 200
                    && s.as_bytes()[0].is_ascii_alphanumeric()
                    && s.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"._@-".contains(&b))),
            "invalid activation unit"
        );
        Ok(())
    }
}
pub(crate) fn plan(root: PathBuf, unit: String) -> Result<String> {
    let grant = Grant {
        root,
        unit,
        activate: true,
    };
    grant.validate()?;
    Ok(format!(
        "# Review both pinned Messaging binaries and the direct user service before enabling.\n# The service must directly execute {}/{}.\n[messaging_activation]\nroot = \"{}\"\nunit = \"{}\"\nactivate = true\n",
        grant.root.display(),
        LINK,
        grant.root.display(),
        grant.unit
    ))
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Operation {
    Status,
    Preview {
        target: MessagingVersion,
    },
    Confirm {
        target: MessagingVersion,
        revision: String,
    },
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Reply {
    pub(crate) node: String,
    pub(crate) result: Outcome,
}
#[derive(Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Outcome {
    Status {
        current: MessagingVersion,
        unit: String,
        service_state: String,
    },
    Ready {
        current: MessagingVersion,
        target: MessagingVersion,
        unit: String,
        service_state: String,
        revision: String,
    },
    Activated {
        previous: MessagingVersion,
        target: MessagingVersion,
        unit: String,
        service_state: String,
        runtime_checked: bool,
        revision: String,
    },
}
impl Reply {
    pub(crate) fn valid_for(&self, node: &str, operation: &Operation) -> bool {
        self.node == node
            && match (operation, &self.result) {
                (
                    Operation::Status,
                    Outcome::Status {
                        unit,
                        service_state,
                        ..
                    },
                ) => valid_unit(unit) && valid_state(service_state),
                (
                    Operation::Preview { target },
                    Outcome::Ready {
                        current,
                        target: actual,
                        unit,
                        service_state,
                        revision,
                    },
                ) => {
                    target == actual
                        && current != actual
                        && valid_unit(unit)
                        && service_state == "inactive"
                        && valid_revision(revision)
                }
                (
                    Operation::Confirm { target, revision },
                    Outcome::Activated {
                        previous,
                        target: actual,
                        unit,
                        service_state,
                        runtime_checked,
                        revision: got,
                    },
                ) => {
                    target == actual
                        && previous != actual
                        && valid_unit(unit)
                        && service_state == "active"
                        && *runtime_checked
                        && revision == got
                        && valid_revision(got)
                }
                _ => false,
            }
    }
}
pub(crate) fn valid_unit(unit: &str) -> bool {
    unit.strip_suffix(".service").is_some_and(|s| {
        !s.is_empty()
            && s.len() < 200
            && s.as_bytes()[0].is_ascii_alphanumeric()
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._@-".contains(&b))
    })
}
fn valid_state(s: &str) -> bool {
    [
        "active",
        "inactive",
        "failed",
        "activating",
        "deactivating",
        "reloading",
    ]
    .contains(&s)
}

#[cfg(target_os = "linux")]
mod host {
    use super::*;
    use crate::{
        native_candidate,
        node::parse_policy,
        policy_edit::{RetainedPolicy, owner_uid},
    };
    use rustix::fs::{self as at, AtFlags, Mode, OFlags, RenameFlags};
    use sha2::{Digest, Sha256};
    use std::{
        fs::File,
        io::{Read, Write},
        os::unix::fs::MetadataExt,
        path::Component,
        process::Stdio,
        time::Duration,
    };
    use tokio::{process::Command, time::timeout};
    const BINARY: &str = "soulsteads-messaging";

    #[derive(Clone, Serialize, PartialEq, Eq)]
    struct Identity {
        dev: u64,
        ino: u64,
        uid: u32,
        mode: u32,
        len: u64,
        mtime: i64,
        mtime_nsec: i64,
        ctime: i64,
        ctime_nsec: i64,
    }
    fn identity(m: &std::fs::Metadata) -> Identity {
        Identity {
            dev: m.dev(),
            ino: m.ino(),
            uid: m.uid(),
            mode: m.mode(),
            len: m.len(),
            mtime: m.mtime(),
            mtime_nsec: m.mtime_nsec(),
            ctime: m.ctime(),
            ctime_nsec: m.ctime_nsec(),
        }
    }
    #[derive(Clone, Serialize, PartialEq, Eq)]
    struct DirectoryIdentity {
        dev: u64,
        ino: u64,
        uid: u32,
        mode: u32,
    }
    fn directory_identity(m: &std::fs::Metadata) -> DirectoryIdentity {
        DirectoryIdentity {
            dev: m.dev(),
            ino: m.ino(),
            uid: m.uid(),
            mode: m.mode(),
        }
    }
    struct Root {
        path: PathBuf,
        file: File,
        chain: Vec<DirectoryIdentity>,
        uid: u32,
    }
    struct Candidate {
        version: MessagingVersion,
        directory: File,
        file: File,
        directory_identity: Identity,
        identity: Identity,
    }
    impl Candidate {
        fn recheck(&self, root: &Root) -> Result<()> {
            let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
            let directory = File::from(at::openat(
                &root.file,
                self.version.directory(),
                flags,
                Mode::empty(),
            )?);
            let file = File::from(at::openat(
                &directory,
                BINARY,
                OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
                Mode::empty(),
            )?);
            ensure!(
                identity(&self.directory.metadata()?) == self.directory_identity
                    && identity(&directory.metadata()?) == self.directory_identity
                    && identity(&self.file.metadata()?) == self.identity
                    && identity(&file.metadata()?) == self.identity,
                "candidate changed after review"
            );
            Ok(())
        }
    }
    impl Root {
        fn open(path: &Path) -> Result<Self> {
            let uid = owner_uid();
            ensure!(uid != 0, "run as the host owner, not root");
            let lexical: PathBuf = path.components().collect();
            ensure!(
                path.is_absolute() && lexical.as_os_str() == path.as_os_str(),
                "use an absolute physical activation root"
            );
            let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
            let mut file = File::from(at::openat(at::CWD, "/", flags, Mode::empty())?);
            let mut chain = vec![directory_identity(&file.metadata()?)];
            ensure!(chain[0].mode & 0o022 == 0, "unsafe namespace root");
            for component in path.components().skip(1) {
                let Component::Normal(part) = component else {
                    anyhow::bail!("invalid root component")
                };
                file = File::from(at::openat(&file, part, flags, Mode::empty())?);
                let entry = directory_identity(&file.metadata()?);
                ensure!(
                    (entry.uid == 0 || entry.uid == uid)
                        && (entry.mode & 0o022 == 0
                            || (entry.uid == 0 && entry.mode & 0o1000 != 0)),
                    "unsafe activation ancestor"
                );
                chain.push(entry);
            }
            let leaf = chain.last().context("missing activation root")?;
            ensure!(
                chain.len() > 1 && leaf.uid == uid && leaf.mode & 0o7777 == 0o700,
                "activation root must be owned and private (0700)"
            );
            at::flock(&file, at::FlockOperation::NonBlockingLockExclusive)
                .map_err(|_| anyhow::anyhow!("activation root is busy"))?;
            Ok(Self {
                path: path.into(),
                file,
                chain,
                uid,
            })
        }
        fn recheck(&self) -> Result<()> {
            // Reopen without taking a second lock: opening the same directory and
            // re-locking it would conflict with our retained descriptor.
            let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
            let mut file = File::from(at::openat(at::CWD, "/", flags, Mode::empty())?);
            let mut chain = vec![directory_identity(&file.metadata()?)];
            for component in self.path.components().skip(1) {
                let Component::Normal(part) = component else {
                    anyhow::bail!("invalid root component")
                };
                file = File::from(at::openat(&file, part, flags, Mode::empty())?);
                chain.push(directory_identity(&file.metadata()?));
            }
            // Directory mtime/ctime can change when our temporary link is made;
            // identity and safety fields, not timestamps, anchor each ancestor.
            ensure!(
                chain.len() == self.chain.len()
                    && chain.iter().zip(&self.chain).all(|(a, b)| a.dev == b.dev
                        && a.ino == b.ino
                        && a.uid == b.uid
                        && a.mode == b.mode),
                "activation root changed"
            );
            Ok(())
        }
        fn link(&self) -> Result<(MessagingVersion, Identity)> {
            let stat = at::statat(&self.file, LINK, AtFlags::SYMLINK_NOFOLLOW)?;
            ensure!(
                at::FileType::from_raw_mode(stat.st_mode) == at::FileType::Symlink
                    && stat.st_uid == self.uid,
                "activation binding is not an owner symlink"
            );
            let value = at::readlinkat(&self.file, LINK, Vec::new())?;
            let version = [MessagingVersion::V060, MessagingVersion::V070]
                .into_iter()
                .find(|version| {
                    value.to_bytes() == format!("{}/{}", version.directory(), BINARY).as_bytes()
                })
                .context("binding is not a supported Messaging release")?;
            // Convert stat through O_PATH so the revision binds the symlink inode.
            let fd = File::from(at::openat(
                &self.file,
                LINK,
                OFlags::PATH | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::empty(),
            )?);
            let meta = fd.metadata()?;
            ensure!(
                meta.dev() == stat.st_dev && meta.ino() == stat.st_ino,
                "binding changed during inspection"
            );
            Ok((version, identity(&meta)))
        }
        fn candidate(&self, version: MessagingVersion) -> Result<Candidate> {
            let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
            let directory = File::from(at::openat(
                &self.file,
                version.directory(),
                flags,
                Mode::empty(),
            )?);
            let dir = directory.metadata()?;
            ensure!(
                dir.uid() == self.uid && dir.mode() & 0o7777 == 0o700,
                "candidate directory must be owner-private"
            );
            let mut binary = File::from(at::openat(
                &directory,
                BINARY,
                OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
                Mode::empty(),
            )?);
            let before = binary.metadata()?;
            ensure!(
                before.uid() == self.uid && before.mode() & 0o7777 == 0o700 && before.nlink() == 1,
                "candidate executable must be owner-private"
            );
            let verified = native_candidate::verify_descriptor(&mut binary, version)?;
            let current_dir = File::from(at::openat(
                &self.file,
                version.directory(),
                flags,
                Mode::empty(),
            )?);
            let current_bin = File::from(at::openat(
                &current_dir,
                BINARY,
                OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
                Mode::empty(),
            )?);
            ensure!(
                identity(&dir) == identity(&current_dir.metadata()?)
                    && identity(&verified) == identity(&current_bin.metadata()?),
                "candidate path changed during verification"
            );
            Ok(Candidate {
                version,
                directory,
                file: binary,
                directory_identity: identity(&dir),
                identity: identity(&verified),
            })
        }
        fn consume(&self, revision: &str) -> Result<()> {
            const LIMIT: u64 = 1024 * 1024;
            let mut file = File::from(at::openat(
                &self.file,
                ".messaging-activation-used",
                OFlags::RDWR
                    | OFlags::APPEND
                    | OFlags::CREATE
                    | OFlags::NOFOLLOW
                    | OFlags::NONBLOCK
                    | OFlags::CLOEXEC,
                Mode::from_bits_truncate(0o600),
            )?);
            let meta = file.metadata()?;
            ensure!(
                meta.is_file()
                    && meta.uid() == self.uid
                    && meta.mode() & 0o7777 == 0o600
                    && meta.nlink() == 1
                    && meta.len() <= LIMIT,
                "invalid activation history"
            );
            let mut history = String::new();
            (&mut file).take(LIMIT + 1).read_to_string(&mut history)?;
            ensure!(
                (history.is_empty() || history.ends_with('\n'))
                    && history.lines().all(valid_revision)
                    && history.len() as u64 + 65 <= LIMIT,
                "activation history is invalid or full"
            );
            ensure!(
                !history.lines().any(|old| old == revision),
                "activation review already consumed"
            );
            writeln!(file, "{revision}")?;
            file.sync_all()?;
            self.file.sync_all()?;
            Ok(())
        }
        fn link_identity(&self, name: &str) -> Result<Identity> {
            let fd = File::from(at::openat(
                &self.file,
                name,
                OFlags::PATH | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::empty(),
            )?);
            let meta = fd.metadata()?;
            ensure!(
                meta.file_type().is_symlink() && meta.uid() == self.uid,
                "activation link changed"
            );
            Ok(identity(&meta))
        }
    }

    #[derive(Serialize, PartialEq, Eq)]
    struct Service {
        state: String,
        sub: String,
        pid: u32,
        invocation: String,
        exec: String,
    }
    fn parse_service(output: &str, unit: &str, executable: &str) -> Result<Service> {
        let get = |name: &str| -> Result<&str> {
            let prefix = format!("{name}=");
            let mut fields = output.lines().filter_map(|line| line.strip_prefix(&prefix));
            let value = fields.next().context("missing service property")?;
            ensure!(fields.next().is_none(), "duplicate service property");
            Ok(value)
        };
        ensure!(
            get("Id")? == unit && get("LoadState")? == "loaded",
            "wrong or unloaded service"
        );
        ensure!(
            get("Type")? == "simple",
            "activation requires a simple direct service"
        );
        let state = get("ActiveState")?;
        ensure!(valid_state(state), "unknown service state");
        let exec = get("ExecStart")?;
        let prefix = format!("{{ path={executable} ; argv[]=");
        ensure!(
            exec.starts_with(&prefix)
                && exec.matches("{ path=").count() == 1
                && exec.ends_with(" }"),
            "service must directly execute the enrolled binding"
        );
        Ok(Service {
            state: state.into(),
            sub: get("SubState")?.into(),
            pid: get("MainPID")?.parse()?,
            invocation: get("InvocationID")?.into(),
            exec: exec.into(),
        })
    }
    async fn service(unit: &str, executable: &str) -> Result<Service> {
        let output = timeout(
            Duration::from_secs(8),
            Command::new(crate::node::systemctl_program())
                .args([
                    "--user",
                    "--no-pager",
                    "--no-ask-password",
                    "--full",
                    "show",
                    "-p",
                    "Id,LoadState,Type,ActiveState,SubState,MainPID,InvocationID,ExecStart",
                    "--",
                    unit,
                ])
                .stdin(Stdio::null())
                .stderr(Stdio::null())
                .kill_on_drop(true)
                .output(),
        )
        .await??;
        ensure!(
            output.status.success() && output.stdout.len() <= 65536,
            "service status unavailable"
        );
        parse_service(std::str::from_utf8(&output.stdout)?, unit, executable)
    }

    #[derive(Serialize)]
    struct Binding {
        root: Vec<DirectoryIdentity>,
        link: Identity,
        old: Identity,
        new: Identity,
        current: MessagingVersion,
        target: MessagingVersion,
        unit: String,
        service: Service,
    }
    struct Reviewed {
        binding: Binding,
        old: Candidate,
        new: Candidate,
    }
    fn revision(node: &str, policy: &str, binding: &Binding) -> Result<String> {
        Ok(format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&(
                "messaging-activation-v1",
                node,
                policy,
                binding
            ))?)
        ))
    }
    async fn review(root: &Root, grant: &Grant, target: MessagingVersion) -> Result<Reviewed> {
        let (current, link) = root.link()?;
        ensure!(current != target, "selected release is already bound");
        let old = root.candidate(current)?;
        let new = root.candidate(target)?;
        let executable = grant.root.join(LINK);
        let state = service(
            &grant.unit,
            executable.to_str().context("invalid binding path")?,
        )
        .await?;
        ensure!(
            state.state == "inactive" && state.pid == 0,
            "stop the enrolled service before review"
        );
        root.recheck()?;
        ensure!(
            root.link()? == (current, link.clone()),
            "binding changed during review"
        );
        let binding = Binding {
            root: root.chain.clone(),
            link,
            old: old.identity.clone(),
            new: new.identity.clone(),
            current,
            target,
            unit: grant.unit.clone(),
            service: state,
        };
        Ok(Reviewed { binding, old, new })
    }

    pub(crate) async fn run(file: &Path, node: &str, operation: Operation) -> Result<Reply> {
        let retained = if matches!(operation, Operation::Confirm { .. }) {
            RetainedPolicy::for_operation(file, true)?
        } else {
            RetainedPolicy::backup(file)?
        };
        let policy = parse_policy(&retained.text, node)?;
        let grant = policy
            .messaging_activation
            .as_ref()
            .context("Messaging activation is not granted")?;
        grant.validate()?;
        let root = Root::open(&grant.root)?;
        let result = match operation {
            Operation::Status => {
                let (current, _) = root.link()?;
                root.candidate(current)?;
                let state = service(
                    &grant.unit,
                    grant.root.join(LINK).to_str().context("invalid binding")?,
                )
                .await?;
                root.recheck()?;
                Outcome::Status {
                    current,
                    unit: grant.unit.clone(),
                    service_state: state.state,
                }
            }
            Operation::Preview { target } => {
                let reviewed = review(&root, grant, target).await?;
                let binding = reviewed.binding;
                Outcome::Ready {
                    current: binding.current,
                    target,
                    unit: grant.unit.clone(),
                    service_state: binding.service.state.clone(),
                    revision: revision(node, &retained.text, &binding)?,
                }
            }
            Operation::Confirm {
                target,
                revision: expected,
            } => {
                ensure!(valid_revision(&expected), "invalid activation revision");
                let reviewed = review(&root, grant, target).await?;
                let binding = &reviewed.binding;
                ensure!(
                    revision(node, &retained.text, binding)? == expected,
                    "activation review is stale"
                );
                retained.recheck()?;
                // Recheck the service immediately before the first effect.
                ensure!(
                    service(
                        &grant.unit,
                        grant.root.join(LINK).to_str().context("invalid binding")?
                    )
                    .await?
                        == binding.service,
                    "service changed during confirmation"
                );
                ensure!(
                    root.link()? == (binding.current, binding.link.clone()),
                    "binding changed during confirmation"
                );
                root.recheck()?;
                reviewed.old.recheck(&root)?;
                reviewed.new.recheck(&root)?;
                root.consume(&expected)?;
                let temporary = format!(".messaging-activation-{}", uuid::Uuid::new_v4());
                at::symlinkat(
                    format!("{}/{}", target.directory(), BINARY),
                    &root.file,
                    temporary.as_str(),
                )?;
                let staged = root.link_identity(&temporary)?;
                // The durable one-use record and staged link are not authority to
                // switch if the host policy, candidates, binding, or service
                // changed while they were being prepared.
                root.recheck()?;
                reviewed.old.recheck(&root)?;
                reviewed.new.recheck(&root)?;
                ensure!(
                    root.link()? == (binding.current, binding.link.clone()),
                    "binding changed before switch"
                );
                ensure!(
                    service(
                        &grant.unit,
                        grant.root.join(LINK).to_str().context("invalid binding")?
                    )
                    .await?
                        == binding.service,
                    "service changed before switch"
                );
                retained.recheck()?;
                if let Err(error) = at::renameat_with(
                    &root.file,
                    temporary.as_str(),
                    &root.file,
                    LINK,
                    RenameFlags::EXCHANGE,
                ) {
                    // Leave the uniquely named private link for owner inspection.
                    // Removing a path after a failed exchange could delete a
                    // concurrently substituted file.
                    return Err(error.into());
                }
                root.file.sync_all()?;
                // From here on any error means the effect is unconfirmed. Never
                // retry or automatically reverse an exchanged binding.
                let old = at::readlinkat(&root.file, temporary.as_str(), Vec::new())?;
                let old_identity = root.link_identity(&temporary)?;
                ensure!(
                    old.to_bytes()
                        == format!("{}/{}", binding.current.directory(), BINARY).as_bytes()
                        && old_identity.dev == binding.link.dev
                        && old_identity.ino == binding.link.ino,
                    "previous binding changed during switch"
                );
                // Retain the old binding under the unique name. The owner can
                // inspect it after an uncertain operation without our cleanup
                // unlinking a concurrently substituted path.
                root.recheck()?;
                let (selected, selected_identity) = root.link()?;
                ensure!(
                    selected == target
                        && selected_identity.dev == staged.dev
                        && selected_identity.ino == staged.ino,
                    "selected binding changed after switch"
                );
                reviewed.new.recheck(&root)?;
                retained.recheck()?;
                ensure!(
                    service(
                        &grant.unit,
                        grant.root.join(LINK).to_str().context("invalid binding")?
                    )
                    .await?
                        == binding.service,
                    "service changed after switch"
                );
                let output = timeout(
                    Duration::from_secs(20),
                    Command::new(crate::node::systemctl_program())
                        .args([
                            "--user",
                            "--no-pager",
                            "--no-ask-password",
                            "start",
                            "--",
                            &grant.unit,
                        ])
                        .stdin(Stdio::null())
                        .stdout(Stdio::null())
                        .stderr(Stdio::null())
                        .kill_on_drop(true)
                        .status(),
                )
                .await??;
                ensure!(output.success(), "service start failed after switch");
                let after = service(
                    &grant.unit,
                    grant.root.join(LINK).to_str().context("invalid binding")?,
                )
                .await?;
                ensure!(
                    after.state == "active"
                        && after.sub == "running"
                        && after.pid > 0
                        && after.invocation.len() == 32
                        && after
                            .invocation
                            .bytes()
                            .all(|byte| byte.is_ascii_hexdigit())
                        && after.invocation != binding.service.invocation,
                    "service start is unconfirmed"
                );
                let running = std::fs::metadata(format!("/proc/{}/exe", after.pid))?;
                ensure!(
                    running.dev() == binding.new.dev && running.ino() == binding.new.ino,
                    "service process does not match selected binary"
                );
                root.recheck()?;
                ensure!(
                    root.link()?.0 == target,
                    "binding changed after service start"
                );
                reviewed.new.recheck(&root)?;
                Outcome::Activated {
                    previous: binding.current,
                    target,
                    unit: grant.unit.clone(),
                    service_state: after.state,
                    runtime_checked: true,
                    revision: expected,
                }
            }
        };
        retained.recheck()?;
        Ok(Reply {
            node: node.into(),
            result,
        })
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        #[test]
        fn service_parser_requires_the_exact_direct_simple_unit() -> Result<()> {
            let path = "/private/installs/messaging-current";
            let output = format!(
                "Id=messaging.service\nLoadState=loaded\nType=simple\nActiveState=inactive\nSubState=dead\nMainPID=0\nInvocationID=\nExecStart={{ path={path} ; argv[]={path} --serve ; ignore_errors=no }}\n"
            );
            assert_eq!(
                parse_service(&output, "messaging.service", path)?.state,
                "inactive"
            );
            assert!(parse_service(&output, "other.service", path).is_err());
            assert!(parse_service(&output, "messaging.service", "/other/binary").is_err());
            assert!(
                parse_service(
                    &output.replace("Type=simple", "Type=oneshot"),
                    "messaging.service",
                    path
                )
                .is_err()
            );
            assert!(
                parse_service(
                    &output.replace("ExecStart={", "ExecStart={ path=/other ; argv[]=x } {"),
                    "messaging.service",
                    path
                )
                .is_err()
            );
            assert!(
                parse_service(
                    &(output.clone() + "Id=messaging.service\n"),
                    "messaging.service",
                    path
                )
                .is_err()
            );
            Ok(())
        }
        #[test]
        fn consumed_review_cannot_be_replayed() -> Result<()> {
            let dir = crate::owner::private_test_directory()?;
            let root = Root::open(dir.path())?;
            let revision = "a".repeat(64);
            root.consume(&revision)?;
            assert!(root.consume(&revision).is_err());
            root.consume(&"b".repeat(64))?;
            assert_eq!(
                std::fs::read_to_string(dir.path().join(".messaging-activation-used"))?
                    .lines()
                    .count(),
                2
            );
            Ok(())
        }
    }
}

#[cfg(target_os = "linux")]
pub(crate) use host::run;

#[cfg(not(target_os = "linux"))]
pub(crate) async fn run(_file: &Path, _node: &str, _operation: Operation) -> Result<Reply> {
    anyhow::bail!("Messaging activation is supported only on Linux x86-64")
}

#[cfg(test)]
mod contract_tests {
    use super::*;
    #[test]
    fn grant_plan_rejects_ambiguous_paths_and_units() {
        assert!(plan("/private/installs".into(), "messaging.service".into()).is_ok());
        assert!(plan("/private/../other".into(), "messaging.service".into()).is_err());
        assert!(plan("/private/with space".into(), "messaging.service".into()).is_err());
        assert!(plan("/private/installs".into(), "other.service;command".into()).is_err());
    }
    #[test]
    fn protocol_rejects_browser_supplied_path_or_command() {
        assert!(
            serde_json::from_str::<Operation>(
                r#"{"operation":"preview","target":"v0.7.0","path":"/tmp/binary"}"#
            )
            .is_err()
        );
        assert!(
            serde_json::from_str::<Operation>(
                r#"{"operation":"confirm","target":"v0.7.0","revision":"x","command":"restart"}"#
            )
            .is_err()
        );
    }
}
