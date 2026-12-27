//! Manager's allowlisted database and queue capacity settings for Agent Forge.

use crate::product_json_fields::put_field;
use crate::{
    product_settings::{Change, Constraint, Field, FieldValue, Snapshot, validate_changes},
    strict_json,
};
use anyhow::{Result, anyhow, ensure};
use serde_json::{Map, Value};

const FIELDS: [(&str, &str, i64, i64, i64); 5] = [
    (
        "database.max_connections",
        "Maximum database connections",
        8,
        2,
        100,
    ),
    (
        "database.connect_timeout_seconds",
        "Database connection timeout (seconds)",
        5,
        1,
        300,
    ),
    (
        "dbos.work_concurrency",
        "Concurrent worker jobs",
        2,
        1,
        i32::MAX as i64,
    ),
    (
        "dbos.model_concurrency",
        "Concurrent model jobs",
        2,
        1,
        i32::MAX as i64,
    ),
    (
        "dbos.server_concurrency",
        "Concurrent server model jobs",
        1,
        1,
        i32::MAX as i64,
    ),
];

pub(super) fn inspect(source: &str) -> Result<Snapshot> {
    snapshot(&parse(source)?)
}

pub(super) fn patch(source: &str, changes: &[Change]) -> Result<String> {
    let mut expected = parse(source)?;
    validate_changes(&snapshot(&expected)?, changes)?;
    let mut edited = source.to_owned();
    for change in changes {
        let (section, key) = split_field(&change.field)?;
        let FieldValue::Integer(value) = change.value else {
            return Err(anyhow!("invalid Forge setting value"));
        };
        let table = expected
            .entry(section)
            .or_insert_with(|| Value::Object(Map::new()))
            .as_object_mut()
            .ok_or_else(|| anyhow!("invalid Forge settings section"))?;
        if table.get(key).and_then(Value::as_i64) == Some(value) {
            continue;
        }
        put_field(&mut edited, &[section, key], &Value::from(value))?;
        table.insert(key.into(), Value::from(value));
    }
    snapshot(&expected)?;
    ensure!(
        parse(&edited)? == expected,
        "could not isolate the Forge settings edit"
    );
    Ok(edited)
}

fn parse(source: &str) -> Result<Map<String, Value>> {
    let policy = strict_json::parse_object(source.as_bytes())?.into_map();
    ensure!(
        policy.get("home_id").and_then(Value::as_str).is_some()
            && policy.get("actors").and_then(Value::as_object).is_some(),
        "expected a Forge policy with a home id and actors"
    );
    Ok(policy)
}

fn snapshot(policy: &Map<String, Value>) -> Result<Snapshot> {
    let fields = FIELDS
        .into_iter()
        .map(|(id, label, default, min, max)| {
            let value = setting(policy, id)?.unwrap_or(default);
            ensure!(
                (min..=max).contains(&value),
                "Forge setting is outside its supported range"
            );
            Ok(Field {
                id: id.into(),
                label: label.into(),
                value: FieldValue::Integer(value),
                constraint: Constraint::Integer { min, max },
                restart_required: true,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    ensure!(
        setting(policy, "dbos.server_concurrency")?.unwrap_or(1)
            <= setting(policy, "dbos.model_concurrency")?.unwrap_or(2),
        "Forge server model concurrency cannot exceed model concurrency"
    );
    Ok(Snapshot { fields })
}

fn setting(source: &Map<String, Value>, field: &str) -> Result<Option<i64>> {
    let (section, key) = split_field(field)?;
    let Some(table) = source.get(section) else {
        return Ok(None);
    };
    let table = table
        .as_object()
        .ok_or_else(|| anyhow!("invalid Forge settings section"))?;
    match table.get(key) {
        Some(Value::Null) | None => Ok(None),
        Some(value) => value
            .as_i64()
            .map(Some)
            .ok_or_else(|| anyhow!("invalid Forge setting type")),
    }
}

fn split_field(field: &str) -> Result<(&str, &str)> {
    field
        .split_once('.')
        .ok_or_else(|| anyhow!("invalid Forge setting id"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn change(field: &str, value: i64) -> Change {
        Change {
            field: field.into(),
            value: FieldValue::Integer(value),
        }
    }

    #[test]
    fn only_updates_allowed_values_without_reformatting() {
        let source = r#"{
  "home_id": "fixture",
  "actors": {"owner":{"token":"PRIVATE_TOKEN"}},
  "database": {
    "url": "postgresql://PRIVATE_DATABASE",
    "max_connections": 5
  }
}
"#;
        let edited = patch(
            source,
            &[
                change("database.max_connections", 12),
                change("database.connect_timeout_seconds", 15),
                change("dbos.work_concurrency", 4),
            ],
        )
        .unwrap();
        assert_eq!(
            edited,
            source
                .replace("\"max_connections\": 5", "\"max_connections\": 12")
                .replace(
                    "\"database\": {\n    ",
                    "\"database\": {\n    \"connect_timeout_seconds\": 15,\n    "
                )
                .replace(
                    "{\n  \"home_id\"",
                    "{\n  \"dbos\": {\"work_concurrency\": 4},\n  \"home_id\""
                )
        );
        let snapshot = inspect(&edited).unwrap();
        assert_eq!(snapshot.fields[2].value, FieldValue::Integer(4));
        assert!(!format!("{snapshot:?}").contains("PRIVATE"));
    }

    #[test]
    fn validates_final_concurrency_and_refuses_secret_paths_and_duplicate_keys() {
        let source = r#"{"home_id":"fixture","actors":{},"dbos":{}}"#;
        assert!(patch(source, &[change("dbos.server_concurrency", 3)]).is_err());
        assert!(
            patch(
                source,
                &[
                    change("dbos.server_concurrency", 3),
                    change("dbos.model_concurrency", 4),
                ]
            )
            .is_ok()
        );
        assert!(patch(source, &[change("database.url", 5)]).is_err());
        assert!(inspect(r#"{"home_id":"fixture","actors":{},"actors":{}}"#).is_err());
    }
}
