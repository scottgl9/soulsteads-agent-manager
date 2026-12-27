//! Manager's allowlisted viewer and local decision preferences for Agent Computer.

use crate::product_settings::{Change, Constraint, Field, FieldValue, Snapshot, validate_changes};
use anyhow::{Result, anyhow, ensure};
use serde_json::{Map, Value};

const SETTINGS: [(&str, &str, i64, i64, i64); 2] = [
    (
        "viewer_refresh_ms",
        "Browser viewer refresh interval (milliseconds)",
        850,
        250,
        5000,
    ),
    (
        "decision_timeout_ms",
        "Local decision timeout (milliseconds)",
        3000,
        100,
        12000,
    ),
];

pub(super) fn inspect(source: &str) -> Result<Snapshot> {
    snapshot(&parse(source)?)
}

pub(super) fn patch(source: &str, changes: &[Change]) -> Result<String> {
    let mut expected = parse(source)?;
    let known = snapshot(&expected)?;
    validate_changes(&known, changes)?;
    let mut changed = false;
    for change in changes {
        let FieldValue::Integer(value) = change.value else {
            return Err(anyhow!("invalid Computer setting value"));
        };
        if known
            .fields
            .iter()
            .any(|field| field.id == change.field && field.value == change.value)
        {
            continue;
        }
        expected.insert(change.field.clone(), value.into());
        changed = true;
    }
    if !changed {
        return Ok(source.to_owned());
    }
    let mut edited = serde_json::to_string_pretty(&expected)
        .map_err(|_| anyhow!("could not encode Computer settings"))?;
    edited.push('\n');
    ensure!(
        parse(&edited)? == expected,
        "could not isolate the Computer settings edit"
    );
    snapshot(&expected)?;
    Ok(edited)
}

fn parse(source: &str) -> Result<Map<String, Value>> {
    let parsed = crate::strict_json::parse_object(source.as_bytes())
        .map_err(|_| anyhow!("invalid Computer settings JSON"))?
        .into_map();
    ensure!(
        parsed.get("version").and_then(Value::as_u64) == Some(1),
        "expected Computer settings version 1"
    );
    Ok(parsed)
}

fn snapshot(config: &Map<String, Value>) -> Result<Snapshot> {
    let fields = SETTINGS
        .iter()
        .map(|&(id, label, fallback, min, max)| {
            let value = match config.get(id) {
                None => fallback,
                Some(value) => value
                    .as_i64()
                    .filter(|value| (*value >= min) && (*value <= max))
                    .ok_or_else(|| anyhow!("Computer setting is outside its permitted range"))?,
            };
            Ok(Field {
                id: id.into(),
                label: label.into(),
                value: FieldValue::Integer(value),
                constraint: Constraint::Integer { min, max },
                restart_required: true,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(Snapshot { fields })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_known_preferences_are_returned_and_other_values_survive() {
        let source = r#"{"version":1,"viewer_refresh_ms":600,"extra":{"key":"private sentinel"}}"#;
        let edit = Change {
            field: "decision_timeout_ms".into(),
            value: FieldValue::Integer(1500),
        };
        let current = inspect(source).unwrap();
        assert_eq!(current.fields[0].value, FieldValue::Integer(600));
        assert_eq!(current.fields[1].value, FieldValue::Integer(3000));
        assert!(
            !serde_json::to_string(&current)
                .unwrap()
                .contains("private sentinel")
        );
        let edited = patch(source, std::slice::from_ref(&edit)).unwrap();
        assert_eq!(
            parse(&edited).unwrap()["extra"],
            parse(source).unwrap()["extra"]
        );
        assert_eq!(inspect(&edited).unwrap().fields[1].value, edit.value);
        assert_eq!(patch(&edited, &[edit]).unwrap(), edited);
    }

    #[test]
    fn invalid_ranges_duplicates_and_grants_are_refused() {
        assert!(inspect(r#"{"version":1,"viewer_refresh_ms":100}"#).is_err());
        assert!(
            inspect(r#"{"version":1,"viewer_refresh_ms":1000,"viewer_refresh_ms":2000}"#).is_err()
        );
        for field in ["allow_browser", "viewer_refresh_ms"] {
            let edit = Change {
                field: field.into(),
                value: FieldValue::Integer(100),
            };
            assert!(patch(r#"{"version":1}"#, &[edit]).is_err());
        }
    }
}
