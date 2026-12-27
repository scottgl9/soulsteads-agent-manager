//! Manager's own portable, non-authority console preferences.
use crate::{
    node::product_config::{Operation, Outcome},
    policy_edit::RetainedPolicy,
    product_settings::{Change, Constraint, Field, FieldValue, Snapshot, validate_changes},
};
use anyhow::{Result, ensure};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use std::{io::Write, path::Path};

const FILE: &str = "console-preferences.json";
const DEFAULT: &str = "{\"version\":1}\n";

fn parse(source: &str) -> Result<Map<String, Value>> {
    let values = crate::strict_json::parse_object(source.as_bytes())
        .map_err(|_| anyhow::anyhow!("invalid console preferences"))?
        .into_map();
    ensure!(
        values.get("version").and_then(Value::as_u64) == Some(1),
        "unsupported console preferences"
    );
    Ok(values)
}
fn snapshot(values: &Map<String, Value>) -> Result<Snapshot> {
    let integer = |id: &str, fallback: i64, min: i64, max: i64| -> Result<i64> {
        match values.get(id) {
            None => Ok(fallback),
            Some(v) => v
                .as_i64()
                .filter(|v| *v >= min && *v <= max)
                .ok_or_else(|| anyhow::anyhow!("invalid console preference")),
        }
    };
    let compact = match values.get("compact") {
        None => false,
        Some(v) => v
            .as_bool()
            .ok_or_else(|| anyhow::anyhow!("invalid console preference"))?,
    };
    Ok(Snapshot {
        fields: vec![
            Field {
                id: "page_size".into(),
                label: "Inventory items per page".into(),
                value: FieldValue::Integer(integer("page_size", 36, 12, 96)?),
                constraint: Constraint::Integer { min: 12, max: 96 },
                restart_required: false,
            },
            Field {
                id: "refresh_seconds".into(),
                label: "Automatic inventory refresh in seconds (0 disables)".into(),
                value: FieldValue::Integer(integer("refresh_seconds", 0, 0, 3600)?),
                constraint: Constraint::Integer { min: 0, max: 3600 },
                restart_required: false,
            },
            Field {
                id: "compact".into(),
                label: "Compact inventory rows".into(),
                value: FieldValue::Boolean(compact),
                constraint: Constraint::Boolean,
                restart_required: false,
            },
        ],
    })
}
fn patch(source: &str, changes: &[Change]) -> Result<(String, Snapshot)> {
    let mut values = parse(source)?;
    let before = snapshot(&values)?;
    validate_changes(&before, changes)?;
    for change in changes {
        let value = match change.value {
            FieldValue::Integer(n) => Value::from(n),
            FieldValue::Boolean(b) => Value::from(b),
            _ => anyhow::bail!("invalid console preference"),
        };
        values.insert(change.field.clone(), value);
    }
    let after = snapshot(&values)?;
    ensure!(
        before
            .fields
            .iter()
            .zip(&after.fields)
            .any(|(a, b)| a.value != b.value),
        "settings change must alter a value"
    );
    Ok((
        format!("{}\n", serde_json::to_string_pretty(&values)?),
        after,
    ))
}
fn digest(value: &impl serde::Serialize) -> Result<String> {
    Ok(format!("{:x}", Sha256::digest(serde_json::to_vec(value)?)))
}

pub(crate) fn run(root: &Path, operation: Operation) -> Result<Outcome> {
    crate::owner::private_root(root)?;
    let path = root.join(FILE);
    crate::settings::check_ancestors(&path)?;
    let effect = matches!(operation, Operation::Apply { .. });
    let file = match std::fs::symlink_metadata(&path) {
        Ok(_) => Some(if effect {
            RetainedPolicy::for_operation(&path, true)?
        } else {
            RetainedPolicy::backup(&path)?
        }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e.into()),
    };
    let source = file.as_ref().map_or(DEFAULT, |f| f.text.as_str());
    let identity = file.as_ref().map(RetainedPolicy::revision_identity);
    let revision = digest(&("manager-preferences-v1", &identity, source))?;
    let current = snapshot(&parse(source)?)?;
    let result = match operation {
        Operation::Inspect => Outcome::Inspected {
            editable: true,
            revision,
            snapshot: current,
        },
        Operation::Preview {
            revision: expected,
            changes,
        } => {
            ensure!(
                revision == expected && crate::transport::valid_revision(&expected),
                "settings changed; inspect again"
            );
            let (candidate, snapshot) = patch(source, &changes)?;
            let review = digest(&(
                "manager-preferences-review-v1",
                &revision,
                &changes,
                &candidate,
            ))?;
            Outcome::Previewed {
                revision,
                review,
                snapshot,
            }
        }
        Operation::Apply { review, changes } => {
            let (candidate, snapshot) = patch(source, &changes)?;
            ensure!(
                crate::transport::valid_revision(&review)
                    && digest(&(
                        "manager-preferences-review-v1",
                        &revision,
                        &changes,
                        &candidate
                    ))? == review,
                "settings review is stale"
            );
            if let Some(file) = &file {
                file.replace(&candidate, || crate::owner::private_root(root))?;
            } else {
                let mut temp = tempfile::NamedTempFile::new_in(root)?;
                temp.write_all(candidate.as_bytes())?;
                temp.as_file().sync_all()?;
                crate::owner::private_root(root)?;
                crate::settings::check_ancestors(&path)?;
                temp.persist_noclobber(&path)
                    .map_err(|_| anyhow::anyhow!("settings changed during review"))?;
                std::fs::File::open(root)?.sync_all()?;
            }
            let installed = RetainedPolicy::backup(&path)?;
            ensure!(installed.text == candidate, "settings write is unconfirmed");
            let next = digest(&(
                "manager-preferences-v1",
                Some(installed.revision_identity()),
                &installed.text,
            ))?;
            Outcome::Applied {
                revision: next,
                snapshot,
            }
        }
    };
    if !effect {
        if let Some(file) = file {
            file.recheck()?;
        } else {
            ensure!(
                matches!(std::fs::symlink_metadata(&path), Err(e) if e.kind() == std::io::ErrorKind::NotFound),
                "settings changed during inspection"
            );
        }
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Context;
    use std::os::unix::fs::PermissionsExt;
    #[test]
    fn defaults_are_inert_and_reviewed_changes_are_bound() -> Result<()> {
        let root = tempfile::tempdir()?;
        std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700))?;
        let Outcome::Inspected {
            revision,
            snapshot,
            editable,
        } = run(root.path(), Operation::Inspect).context("initial preferences inspection")?
        else {
            panic!()
        };
        assert!(editable && !root.path().join(FILE).exists());
        assert_eq!(snapshot.fields[0].value, FieldValue::Integer(36));
        let changes = vec![Change {
            field: "page_size".into(),
            value: FieldValue::Integer(24),
        }];
        let Outcome::Previewed { review, .. } = run(
            root.path(),
            Operation::Preview {
                revision: revision.clone(),
                changes: changes.clone(),
            },
        )
        .context("preferences preview")?
        else {
            panic!()
        };
        assert!(!root.path().join(FILE).exists());
        assert!(
            run(
                root.path(),
                Operation::Apply {
                    review: "0".repeat(64),
                    changes: changes.clone()
                }
            )
            .is_err()
        );
        run(
            root.path(),
            Operation::Apply {
                review: review.clone(),
                changes: changes.clone(),
            },
        )
        .context("first preferences apply")?;
        assert!(root.path().join(FILE).exists());
        assert!(run(root.path(), Operation::Apply { review, changes }).is_err());
        let Outcome::Inspected { snapshot, .. } =
            run(root.path(), Operation::Inspect).context("final preferences inspection")?
        else {
            panic!()
        };
        assert_eq!(snapshot.fields[0].value, FieldValue::Integer(24));
        Ok(())
    }
}
