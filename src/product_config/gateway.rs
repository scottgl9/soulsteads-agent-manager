//! Manager settings for an existing Gateway decision model.

use super::json_fields::put_field;
use crate::{
    product_settings::{Change, Constraint, Field, FieldValue, Snapshot, validate_changes},
    strict_json,
};
use anyhow::{Result, anyhow, ensure};
use serde_json::{Map, Value};

const FIELD: &str = "decision_model.timeout_ms";

pub(super) fn inspect(source: &str) -> Result<Snapshot> {
    snapshot(&parse(source)?)
}

pub(super) fn patch(source: &str, changes: &[Change]) -> Result<String> {
    let mut expected = parse(source)?;
    validate_changes(&snapshot(&expected)?, changes)?;
    let [change] = changes else {
        return Err(anyhow!("expected one Gateway setting change"));
    };
    let FieldValue::Integer(value) = change.value else {
        return Err(anyhow!("invalid Gateway setting value"));
    };
    let model = expected
        .get_mut("decision_model")
        .and_then(Value::as_object_mut)
        .ok_or_else(|| anyhow!("a Gateway decision model is unavailable"))?;
    if model.get("timeout_ms").and_then(Value::as_i64) == Some(value) {
        return Ok(source.to_owned());
    }
    model.insert("timeout_ms".into(), Value::from(value));
    let mut edited = source.to_owned();
    put_field(
        &mut edited,
        Some("decision_model"),
        "timeout_ms",
        &Value::from(value),
    )?;
    ensure!(
        parse(&edited)? == expected,
        "could not isolate the Gateway settings edit"
    );
    Ok(edited)
}

fn parse(source: &str) -> Result<Map<String, Value>> {
    let policy = strict_json::parse_object(source.as_bytes())?.into_map();
    ensure!(
        policy.get("routes").and_then(Value::as_object).is_some()
            && policy.get("agents").and_then(Value::as_object).is_some(),
        "expected a Gateway policy with routes and agents"
    );
    Ok(policy)
}

fn snapshot(policy: &Map<String, Value>) -> Result<Snapshot> {
    let model = match policy.get("decision_model") {
        None | Some(Value::Null) => return Ok(Snapshot { fields: Vec::new() }),
        Some(value) => value
            .as_object()
            .ok_or_else(|| anyhow!("invalid Gateway decision model"))?,
    };
    ensure!(
        model.get("endpoint").and_then(Value::as_str).is_some()
            && model.get("model").and_then(Value::as_str).is_some(),
        "expected an existing Gateway decision model endpoint and model"
    );
    let value = match model.get("timeout_ms") {
        None => 2000,
        Some(value) => value
            .as_i64()
            .ok_or_else(|| anyhow!("invalid Gateway decision model timeout"))?,
    };
    ensure!(
        (100..=5000).contains(&value),
        "Gateway decision model timeout is outside its supported range"
    );
    Ok(Snapshot {
        fields: vec![Field {
            id: FIELD.into(),
            label: "Decision model timeout (milliseconds)".into(),
            value: FieldValue::Integer(value),
            constraint: Constraint::Integer {
                min: 100,
                max: 5000,
            },
            restart_required: true,
        }],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn timeout(value: i64) -> Change {
        Change {
            field: FIELD.into(),
            value: FieldValue::Integer(value),
        }
    }

    #[test]
    fn edits_the_existing_timeout_without_reformatting_or_exposing_other_values() {
        let policy = r#"{"routes":{},"agents":{},"decision_model":{ "endpoint":"PRIVATE_ENDPOINT", "model":"fixture" }}"#;
        let fields = inspect(policy).unwrap().fields;
        assert_eq!(fields[0].value, FieldValue::Integer(2000));
        assert!(!format!("{fields:?}").contains("PRIVATE_ENDPOINT"));
        let first = patch(policy, &[timeout(3500)]).unwrap();
        assert_eq!(
            first,
            policy.replace("\"endpoint\"", "\"timeout_ms\": 3500, \"endpoint\"")
        );
        assert_eq!(
            patch(&first, &[timeout(4500)]).unwrap(),
            first.replace("3500", "4500")
        );
        assert!(patch(&first, &[timeout(5001)]).is_err());
    }

    #[test]
    fn an_unconfigured_decision_model_offers_no_editable_fields() {
        let policy = r#"{"routes":{},"agents":{},"decision_model":null}"#;
        assert!(inspect(policy).unwrap().fields.is_empty());
        assert!(patch(policy, &[timeout(3500)]).is_err());
    }
}
