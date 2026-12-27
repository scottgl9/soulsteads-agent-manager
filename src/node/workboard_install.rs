//! Fixed native package operations for the restricted SSH helper.
//! The original Workboard request remains compatible with older consoles.
use super::parse_policy;
use crate::{
    messaging_artifact::{self, InstallBinding, NativeProduct, Observation, Status},
    policy_edit::RetainedPolicy,
    transport::valid_revision,
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::Path;

const PRODUCT: NativeProduct = NativeProduct::Workboard;

#[derive(Clone, Deserialize, Serialize)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
pub enum Operation {
    Status,
    Preview,
    Confirm { revision: String },
    Reconcile { revision: String },
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Reply {
    pub(crate) node: String,
    pub(crate) result: Outcome,
}

#[derive(Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Outcome {
    Status {
        status: Status,
    },
    Ready {
        revision: String,
        archive_sha256: String,
        install_directory: String,
    },
    Installed {
        revision: String,
    },
    Reconciled {
        revision: String,
    },
}

impl Reply {
    pub(crate) fn valid_for(
        &self,
        node: &str,
        product: NativeProduct,
        operation: &Operation,
    ) -> bool {
        self.node == node
            && match (operation, &self.result) {
                (Operation::Status, Outcome::Status { status }) => {
                    status.release == product.version()
                        && !status.runtime_checked
                        && match status.outcome {
                            Observation::ArchiveVerified => {
                                status.archive_sha256.as_deref().is_some_and(|digest| {
                                    messaging_artifact::is_pinned_product(product, digest)
                                })
                            }
                            _ => status.archive_sha256.is_none() && !status.install_granted,
                        }
                }
                (
                    Operation::Preview,
                    Outcome::Ready {
                        revision,
                        archive_sha256,
                        install_directory,
                    },
                ) => {
                    valid_revision(revision)
                        && messaging_artifact::is_pinned_product(product, archive_sha256)
                        && valid_install_directory(install_directory, product)
                }
                (Operation::Confirm { revision }, Outcome::Installed { revision: actual }) => {
                    actual == revision && valid_revision(actual)
                }
                (Operation::Reconcile { revision }, Outcome::Reconciled { revision: actual }) => {
                    actual == revision && valid_revision(actual)
                }
                _ => false,
            }
    }
}

fn valid_install_directory(value: &str, product: NativeProduct) -> bool {
    let path = Path::new(value);
    path.is_absolute()
        && path
            .components()
            .collect::<std::path::PathBuf>()
            .as_os_str()
            == path.as_os_str()
        && path.parent().is_some_and(|parent| parent != Path::new("/"))
        && !path
            .components()
            .any(|part| part == std::path::Component::ParentDir)
        && path
            .file_name()
            .is_some_and(|name| name == product.directory())
        && !value.chars().any(char::is_control)
}

fn revision(
    node: &str,
    product: NativeProduct,
    policy: &str,
    binding: &InstallBinding,
    legacy: bool,
) -> Result<String> {
    // The binding includes the canonical install parent identity and the pinned
    // artifact digest. Nothing in this response authorizes a browser-supplied path.
    let bytes = if legacy {
        serde_json::to_vec(&("workboard-ssh-install-v1", node, policy, binding))?
    } else {
        serde_json::to_vec(&("remote-install-v1", node, product, policy, binding))?
    };
    Ok(format!("{:x}", Sha256::digest(bytes)))
}

pub(crate) fn run(file: &Path, node: &str, operation: Operation) -> Result<Reply> {
    run_inner(file, node, PRODUCT, operation, true)
}

pub(crate) fn run_remote(
    file: &Path,
    node: &str,
    product: NativeProduct,
    operation: Operation,
) -> Result<Reply> {
    run_inner(file, node, product, operation, false)
}

fn run_inner(
    file: &Path,
    node: &str,
    product: NativeProduct,
    operation: Operation,
    legacy: bool,
) -> Result<Reply> {
    let retained = if matches!(operation, Operation::Confirm { .. }) {
        RetainedPolicy::for_operation(file, true)?
    } else {
        RetainedPolicy::backup(file)?
    };
    let policy = parse_policy(&retained.text, node)?;
    let grant = if legacy {
        policy.workboard_ssh_install.as_ref()
    } else {
        policy.remote_install.get(&product)
    };
    let result = match operation {
        Operation::Status => Outcome::Status {
            status: grant.map_or_else(
                || Status::new(product, Observation::NotEnrolled, None),
                |grant| messaging_artifact::observe(product, grant),
            ),
        },
        Operation::Preview => {
            let grant = grant.context("remote installation not enrolled")?;
            let binding = messaging_artifact::review_install(product, grant)?;
            let destination = grant.install_directory(product);
            let install_directory = destination
                .to_str()
                .context("install directory is not UTF-8")?;
            ensure!(
                valid_install_directory(install_directory, product),
                "invalid install directory for review"
            );
            Outcome::Ready {
                revision: revision(node, product, &retained.text, &binding, legacy)?,
                archive_sha256: binding.archive_sha256,
                install_directory: install_directory.into(),
            }
        }
        Operation::Confirm { revision: expected } => {
            ensure!(valid_revision(&expected), "invalid remote review revision");
            let grant = grant.context("remote installation not enrolled")?;
            let binding = messaging_artifact::review_install(product, grant)?;
            ensure!(
                revision(node, product, &retained.text, &binding, legacy)? == expected,
                "remote review is stale"
            );
            messaging_artifact::confirm_install(product, grant, &binding, || retained.recheck())?;
            Outcome::Installed { revision: expected }
        }
        Operation::Reconcile { revision: expected } => {
            ensure!(valid_revision(&expected), "invalid remote review revision");
            let grant = grant.context("remote installation not enrolled")?;
            ensure!(
                messaging_artifact::reconcile_install(product, grant, |binding| {
                    Ok(revision(node, product, &retained.text, binding, legacy)? == expected)
                })?,
                "cannot verify receipt for the reviewed destination"
            );
            Outcome::Reconciled { revision: expected }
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
    fn remote_reply_must_match_product_digest_and_destination() {
        let revision = "a".repeat(64);
        let reply = Reply {
            node: "remote".into(),
            result: Outcome::Ready {
                revision,
                archive_sha256: "700fc449de731091f72675c21985e68a0847ce11c74e040301b8b49a72d42275"
                    .into(),
                install_directory: "/private/soulsteads-agent-messaging-v0.7.0".into(),
            },
        };
        assert!(reply.valid_for("remote", NativeProduct::Messaging, &Operation::Preview));
        assert!(!reply.valid_for("remote", NativeProduct::Workboard, &Operation::Preview));
        assert!(!reply.valid_for("other", NativeProduct::Messaging, &Operation::Preview));
        assert!(!reply.valid_for("remote", NativeProduct::Messaging, &Operation::Status));
        assert!(!valid_install_directory(
            "/private/../soulsteads-agent-messaging-v0.7.0",
            NativeProduct::Messaging
        ));
    }
}
