//! Host-authorized typed product configuration, with no browser-provided path.
use super::parse_policy;
use crate::{
    policy_edit::RetainedPolicy,
    product_settings::{Change, Product, Snapshot},
};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Grant {
    pub(super) path: PathBuf,
    pub(super) inspect: bool,
    #[serde(default)]
    pub(super) edit: bool,
}
impl Grant {
    pub(super) fn validate(&self) -> Result<()> {
        ensure!(
            self.inspect && self.path.is_absolute() && self.path.file_name().is_some(),
            "product settings grant needs an absolute file path and inspection permission"
        );
        Ok(())
    }
}

/// Host-local, read-only example of the existing Messaging settings grant.
/// The browser and restricted helper do not expose this path-selection step.
pub(crate) fn messaging_grant_example(
    policy_path: &Path,
    node: &str,
    path: &Path,
) -> Result<(usize, String)> {
    let policy = RetainedPolicy::backup(policy_path)?;
    let parsed = parse_policy(&policy.text, node)?;
    let resources = parsed.resource.len();
    ensure!(
        !parsed.product_config.contains_key(&Product::Messaging),
        "Messaging settings are already enrolled; inspect the existing grant instead"
    );
    let file = RetainedPolicy::backup(path)?;
    ensure!(
        std::fs::canonicalize(policy_path)? != std::fs::canonicalize(path)?,
        "policy and Messaging settings must be distinct files"
    );
    let snapshot = crate::product_config::inspect(Product::Messaging, &file.text)?;
    crate::product_settings::validate_snapshot(&snapshot)?;
    let name = path
        .to_str()
        .ok_or_else(|| anyhow::anyhow!("use a UTF-8 Messaging file path"))?;
    let quoted = serde_json::to_string(name)?;
    let mut output = format!(
        "\nMessaging settings on {node}: {} supported field(s). Values and credentials are not shown.\n",
        snapshot.fields.len()
    );
    for field in snapshot.fields {
        output.push_str(&format!("- {}\n", field.label));
    }
    output.push_str(&format!("\nRead-only example; no files were changed:\n[product_config.messaging]\npath = {quoted}\ninspect = true\nedit = false\n"));
    output.push_str("\nAdd the example to a private staged policy. Change edit to true only if the host owner permits reviewed edits, then run check-policy again.\n");
    policy.recheck()?;
    file.recheck()?;
    Ok((resources, output))
}
#[derive(Clone, Deserialize, Serialize)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Operation {
    Inspect,
    Preview {
        revision: String,
        changes: Vec<Change>,
    },
    Apply {
        review: String,
        changes: Vec<Change>,
    },
}
#[derive(Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Outcome {
    Inspected {
        editable: bool,
        revision: String,
        snapshot: Snapshot,
    },
    Previewed {
        revision: String,
        review: String,
        snapshot: Snapshot,
    },
    Applied {
        revision: String,
        snapshot: Snapshot,
    },
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Reply {
    pub(crate) node: String,
    pub(crate) product: Product,
    pub(crate) result: Outcome,
}
impl Reply {
    pub(crate) fn valid_for(&self, node: &str, product: Product, request: &Operation) -> bool {
        if self.node != node || self.product != product {
            return false;
        }
        let (revision, snapshot, changes) = match (&self.result, request) {
            (
                Outcome::Inspected {
                    revision, snapshot, ..
                },
                Operation::Inspect,
            ) => (revision, snapshot, None),
            (
                Outcome::Previewed {
                    revision,
                    review,
                    snapshot,
                },
                Operation::Preview {
                    revision: expected,
                    changes,
                },
            ) if revision == expected && crate::transport::valid_revision(review) => {
                (revision, snapshot, Some(changes))
            }
            (Outcome::Applied { revision, snapshot }, Operation::Apply { changes, .. }) => {
                (revision, snapshot, Some(changes))
            }
            _ => return false,
        };
        crate::transport::valid_revision(revision)
            && crate::product_settings::validate_snapshot(snapshot).is_ok()
            && serde_json::to_vec(snapshot).is_ok_and(|bytes| bytes.len() <= 128 * 1024)
            && changes.is_none_or(|changes| {
                changes.iter().all(|change| {
                    snapshot
                        .fields
                        .iter()
                        .any(|field| field.id == change.field && field.value == change.value)
                })
            })
    }
}
fn hash(value: &impl Serialize) -> Result<String> {
    Ok(format!("{:x}", Sha256::digest(serde_json::to_vec(value)?)))
}
fn source_revision(
    node: &str,
    product: Product,
    policy: &RetainedPolicy,
    file: &RetainedPolicy,
) -> Result<String> {
    hash(&(
        "product-settings-v1",
        node,
        product,
        policy.revision_identity(),
        &policy.text,
        file.revision_identity(),
        &file.text,
    ))
}
fn review_revision(revision: &str, changes: &[Change], candidate: &str) -> Result<String> {
    hash(&(
        "product-settings-review-v1",
        revision,
        changes,
        format!("{:x}", Sha256::digest(candidate.as_bytes())),
    ))
}
pub(crate) fn run(
    policy_path: &Path,
    node: &str,
    product: Product,
    operation: Operation,
) -> Result<Reply> {
    ensure!(
        crate::product_config::supported(product),
        "product settings adapter is unavailable"
    );
    let effect = matches!(operation, Operation::Apply { .. });
    let policy = if effect {
        RetainedPolicy::for_operation(policy_path, true)?
    } else {
        RetainedPolicy::backup(policy_path)?
    };
    let parsed = parse_policy(&policy.text, node)?;
    let grant = parsed
        .product_config
        .get(&product)
        .ok_or_else(|| anyhow::anyhow!("product settings are not enrolled"))?;
    grant.validate()?;
    ensure!(
        !effect || grant.edit,
        "product settings permit inspection only"
    );
    ensure!(
        std::fs::canonicalize(policy_path)? != std::fs::canonicalize(&grant.path)?,
        "policy and product settings must be distinct files"
    );
    let file = if effect {
        RetainedPolicy::for_operation(&grant.path, true)?
    } else {
        RetainedPolicy::backup(&grant.path)?
    };
    let revision = source_revision(node, product, &policy, &file)?;
    let result = match operation {
        Operation::Inspect => Outcome::Inspected {
            editable: grant.edit,
            revision,
            snapshot: crate::product_config::inspect(product, &file.text)?,
        },
        Operation::Preview {
            revision: expected,
            changes,
        } => {
            ensure!(
                crate::transport::valid_revision(&expected) && revision == expected,
                "settings changed; inspect again"
            );
            ensure!(grant.edit, "product settings permit inspection only");
            let (candidate, snapshot) =
                crate::product_config::patch(product, &file.text, &changes)?;
            let review = review_revision(&revision, &changes, &candidate)?;
            Outcome::Previewed {
                revision,
                review,
                snapshot,
            }
        }
        Operation::Apply { review, changes } => {
            ensure!(
                crate::transport::valid_revision(&review),
                "invalid settings review"
            );
            let (candidate, snapshot) =
                crate::product_config::patch(product, &file.text, &changes)?;
            ensure!(
                review_revision(&revision, &changes, &candidate)? == review,
                "settings review is stale"
            );
            file.replace(&candidate, || policy.recheck())?;
            let installed = RetainedPolicy::backup(&grant.path)?;
            ensure!(installed.text == candidate, "settings write is unconfirmed");
            let next = source_revision(node, product, &policy, &installed)?;
            Outcome::Applied {
                revision: next,
                snapshot,
            }
        }
    };
    policy.recheck()?;
    if !effect {
        file.recheck()?;
    }
    Ok(Reply {
        node: node.into(),
        product,
        result,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::product_settings::FieldValue;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn messaging_grant_example_quotes_paths_redacts_values_and_writes_nothing() -> Result<()> {
        let dir = tempfile::tempdir()?;
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700))?;
        let path = dir.path().join("workspace \"quoted\" \\ draft.json");
        let policy = dir.path().join("node.toml");
        let source = r#"{"stateDir":"/private/STATE_MARKER","agents":[{"id":"local","config":{"botName":"VALUE_MARKER","telegram":{"token":"SECRET_MARKER"}}}]}"#;
        std::fs::write(&path, source)?;
        std::fs::write(&policy, "id = \"local\"\n")?;
        for file in [&path, &policy] {
            std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o600))?;
        }
        let (resources, example) = messaging_grant_example(&policy, "local", &path)?;
        assert_eq!(resources, 0);
        assert!(
            !example.contains("STATE_MARKER")
                && !example.contains("VALUE_MARKER")
                && !example.contains("SECRET_MARKER")
        );
        assert!(example.contains("local · Bot name"));
        let snippet = example
            .split("Read-only example; no files were changed:\n")
            .nth(1)
            .unwrap()
            .split("\n\n")
            .next()
            .unwrap();
        let value: toml::Value = toml::from_str(snippet)?;
        assert_eq!(
            value["product_config"]["messaging"]["path"].as_str(),
            path.to_str()
        );
        assert_eq!(
            value["product_config"]["messaging"]["inspect"].as_bool(),
            Some(true)
        );
        assert_eq!(
            value["product_config"]["messaging"]["edit"].as_bool(),
            Some(false)
        );
        assert_eq!(std::fs::read_to_string(&path)?, source);
        assert_eq!(std::fs::read_to_string(&policy)?, "id = \"local\"\n");
        let symlink = dir.path().join("alias.json");
        std::os::unix::fs::symlink(&path, &symlink)?;
        assert!(messaging_grant_example(&policy, "local", &symlink).is_err());
        assert!(messaging_grant_example(&policy, "local", &policy).is_err());
        assert!(messaging_grant_example(&policy, "other", &path).is_err());
        std::fs::write(&policy, format!("id = \"local\"\n{snippet}\n"))?;
        assert!(messaging_grant_example(&policy, "local", &path).is_err());
        Ok(())
    }

    #[test]
    fn reviewed_change_is_scoped_private_and_stale_safe() -> Result<()> {
        let dir = tempfile::tempdir()?;
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700))?;
        let config = dir.path().join("router.yaml");
        let policy = dir.path().join("node.toml");
        let source = "# retained comment\nbind: 127.0.0.1\nport: 8080\nroutes: []\naliases: {}\nrefresh_seconds: 60\nsecret: synthetic-secret\n";
        std::fs::write(&config, source)?;
        std::fs::set_permissions(&config, std::fs::Permissions::from_mode(0o600))?;
        let grant = format!(
            "id = \"local\"\n[product_config.router]\npath = {:?}\ninspect = true\nedit = true\n",
            config.to_str().unwrap()
        );
        std::fs::write(&policy, &grant)?;
        std::fs::set_permissions(&policy, std::fs::Permissions::from_mode(0o600))?;
        let inspected = run(&policy, "local", Product::Router, Operation::Inspect)?;
        let json = serde_json::to_string(&inspected)?;
        assert!(!json.contains("synthetic-secret") && !json.contains(config.to_str().unwrap()));
        let Outcome::Inspected {
            revision, editable, ..
        } = inspected.result
        else {
            panic!()
        };
        assert!(editable);
        let changes = vec![Change {
            field: "refresh_seconds".into(),
            value: FieldValue::Integer(90),
        }];
        let preview = run(
            &policy,
            "local",
            Product::Router,
            Operation::Preview {
                revision: revision.clone(),
                changes: changes.clone(),
            },
        )?;
        let Outcome::Previewed { review, .. } = preview.result else {
            panic!()
        };
        assert!(run(&policy, "local", Product::Messaging, Operation::Inspect).is_err());
        let wrong = vec![Change {
            field: "refresh_seconds".into(),
            value: FieldValue::Integer(100),
        }];
        assert!(
            run(
                &policy,
                "local",
                Product::Router,
                Operation::Apply {
                    review: review.clone(),
                    changes: wrong
                }
            )
            .is_err()
        );
        std::fs::write(&policy, format!("{grant}# host policy changed\n"))?;
        assert!(
            run(
                &policy,
                "local",
                Product::Router,
                Operation::Apply {
                    review: review.clone(),
                    changes: changes.clone()
                }
            )
            .is_err()
        );
        std::fs::write(&policy, &grant)?;
        let alias = dir.path().join("alias.yaml");
        std::fs::hard_link(&config, &alias)?;
        assert!(run(&policy, "local", Product::Router, Operation::Inspect).is_err());
        std::fs::remove_file(&alias)?;
        std::fs::write(&config, format!("{source}# external\n"))?;
        assert!(
            run(
                &policy,
                "local",
                Product::Router,
                Operation::Apply {
                    review: review.clone(),
                    changes: changes.clone()
                }
            )
            .is_err()
        );
        std::fs::write(&config, source)?;
        let Outcome::Inspected { revision, .. } =
            run(&policy, "local", Product::Router, Operation::Inspect)?.result
        else {
            panic!()
        };
        let Outcome::Previewed { review, .. } = run(
            &policy,
            "local",
            Product::Router,
            Operation::Preview {
                revision,
                changes: changes.clone(),
            },
        )?
        .result
        else {
            panic!()
        };
        run(
            &policy,
            "local",
            Product::Router,
            Operation::Apply {
                review: review.clone(),
                changes: changes.clone(),
            },
        )?;
        let output = std::fs::read_to_string(&config)?;
        assert_eq!(
            output,
            source.replace("refresh_seconds: 60", "refresh_seconds: 90")
        );
        assert!(
            run(
                &policy,
                "local",
                Product::Router,
                Operation::Apply { review, changes }
            )
            .is_err()
        );
        std::fs::write(&policy, grant.replace("edit = true", "edit = false"))?;
        let Outcome::Inspected {
            revision, editable, ..
        } = run(&policy, "local", Product::Router, Operation::Inspect)?.result
        else {
            panic!()
        };
        assert!(!editable);
        assert!(
            run(
                &policy,
                "local",
                Product::Router,
                Operation::Preview {
                    revision,
                    changes: vec![Change {
                        field: "refresh_seconds".into(),
                        value: FieldValue::Integer(100)
                    }]
                }
            )
            .is_err()
        );
        Ok(())
    }
}
