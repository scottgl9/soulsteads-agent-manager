//! Check a reviewed change against an authoritative product projection.
//!
//! This module is also embeddable as a sibling of the product settings contract.

use crate::product_settings::{self, validate_changes, validate_snapshot, Change, Snapshot};
use std::{error::Error as StdError, fmt};

pub const MAX_DOCUMENT_BYTES: usize = 1024 * 1024;

/// Fixed diagnostics never contain source material, field identifiers or values.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    DocumentTooLarge,
    Settings(product_settings::Error),
    NoEffect,
    ProjectionChanged,
    ProjectionMismatch,
}

impl From<product_settings::Error> for Error {
    fn from(error: product_settings::Error) -> Self {
        Self::Settings(error)
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DocumentTooLarge => f.write_str("settings document exceeds the input limit"),
            Self::Settings(error) => error.fmt(f),
            Self::NoEffect => f.write_str("settings change must alter the document"),
            Self::ProjectionChanged => f.write_str("settings projection changed unexpectedly"),
            Self::ProjectionMismatch => {
                f.write_str("settings projection did not match the reviewed change")
            }
        }
    }
}

impl StdError for Error {}

/// Read an already admitted document with the caller's pure, product-specific
/// projection. The projection must expose only safe, editable values.
pub fn inspect<E>(
    source: &str,
    project: impl FnOnce(&str) -> Result<Snapshot, E>,
) -> Result<Snapshot, E>
where
    E: From<Error>,
{
    if source.len() > MAX_DOCUMENT_BYTES {
        return Err(Error::DocumentTooLarge.into());
    }
    let snapshot = project(source)?;
    validate_snapshot(&snapshot).map_err(Error::from)?;
    Ok(snapshot)
}

/// Propose a source replacement and verify its resulting typed projection.
/// Product code must also preserve unrelated document semantics and sanitize
/// its own errors. This function performs no I/O and retains no review state.
pub fn patch<E>(
    source: &str,
    changes: &[Change],
    project: impl Fn(&str) -> Result<Snapshot, E>,
    update: impl FnOnce(&str, &[Change]) -> Result<String, E>,
) -> Result<(String, Snapshot), E>
where
    E: From<Error>,
{
    let before = inspect(source, &project)?;
    validate_changes(&before, changes).map_err(Error::from)?;
    let output = update(source, changes)?;
    if output == source {
        return Err(Error::NoEffect.into());
    }
    let after = inspect(&output, project)?;
    verify_projection(&before, &after, changes)?;
    Ok((output, after))
}

fn verify_projection(before: &Snapshot, after: &Snapshot, changes: &[Change]) -> Result<(), Error> {
    if before.fields.len() != after.fields.len() {
        return Err(Error::ProjectionChanged);
    }
    for field in &before.fields {
        let updated = after
            .fields
            .iter()
            .find(|item| item.id == field.id)
            .ok_or(Error::ProjectionChanged)?;
        if updated.label != field.label
            || updated.constraint != field.constraint
            || updated.restart_required != field.restart_required
        {
            return Err(Error::ProjectionChanged);
        }
        let wanted = changes
            .iter()
            .find(|change| change.field == field.id)
            .map(|change| &change.value)
            .unwrap_or(&field.value);
        if &updated.value != wanted {
            return Err(Error::ProjectionMismatch);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::product_settings::{Constraint, Field, FieldValue};

    fn snapshot(source: &str) -> Result<Snapshot, Error> {
        let (value, description) = match source {
            "before" => (2, "Concurrent jobs"),
            "after" => (3, "Concurrent jobs"),
            "wrong" => (4, "Concurrent jobs"),
            "drift" => (3, "Other label"),
            "missing" => return Ok(Snapshot { fields: Vec::new() }),
            _ => return Err(Error::ProjectionMismatch),
        };
        Ok(Snapshot {
            fields: vec![Field {
                id: "jobs".into(),
                label: description.into(),
                value: FieldValue::Integer(value),
                constraint: Constraint::Integer { min: 1, max: 8 },
                restart_required: true,
            }],
        })
    }

    #[test]
    fn review_requires_the_requested_value_and_unchanged_projection_metadata() {
        let change = Change {
            field: "jobs".into(),
            value: FieldValue::Integer(3),
        };
        let cases = [
            ("before", Error::NoEffect),
            ("wrong", Error::ProjectionMismatch),
            ("drift", Error::ProjectionChanged),
            ("missing", Error::ProjectionChanged),
        ];
        for (candidate, error) in cases {
            assert_eq!(
                patch(
                    "before",
                    std::slice::from_ref(&change),
                    snapshot,
                    |_, _| Ok(candidate.into())
                ),
                Err(error)
            );
        }
        let (document, projection) =
            patch("before", &[change], snapshot, |_, _| Ok("after".into())).unwrap();
        assert_eq!(document, "after");
        assert_eq!(projection.fields[0].value, FieldValue::Integer(3));
    }

    #[test]
    fn refuses_invalid_changes_before_calling_the_updater_and_bounds_each_document() {
        let change = Change {
            field: "jobs".into(),
            value: FieldValue::Integer(9),
        };
        assert_eq!(
            patch("before", &[change], snapshot, |_, _| panic!(
                "unreviewed edit"
            )),
            Err(Error::Settings(product_settings::Error::Value))
        );
        let large = "x".repeat(MAX_DOCUMENT_BYTES + 1);
        assert_eq!(inspect(&large, snapshot), Err(Error::DocumentTooLarge));
        let change = Change {
            field: "jobs".into(),
            value: FieldValue::Integer(3),
        };
        assert_eq!(
            patch("before", &[change], snapshot, |_, _| Ok(large)),
            Err(Error::DocumentTooLarge)
        );
    }
}
