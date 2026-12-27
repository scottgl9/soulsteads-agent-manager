//! Strict, host-authorized wrapper around the shared Messaging projection.
use crate::{
    messaging_settings::{self, Selection},
    product_settings::{Change, Snapshot},
    strict_json,
};
use anyhow::Result;
use serde_json::Value;

fn parse(source: &str) -> Result<Value> {
    Ok(Value::Object(
        strict_json::parse_object(source.as_bytes())?.into_map(),
    ))
}

pub(super) fn inspect(source: &str) -> Result<Snapshot> {
    Ok(messaging_settings::snapshot(
        &parse(source)?,
        Selection::Document,
    )?)
}

pub(super) fn patch(source: &str, changes: &[Change]) -> Result<String> {
    let root = parse(source)?;
    let candidate = messaging_settings::candidate(&root, Selection::Document, changes)?;
    if candidate == root {
        return Ok(source.to_owned());
    }
    Ok(format!("{}\n", serde_json::to_string_pretty(&candidate)?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::product_settings::FieldValue;
    use serde_json::json;

    fn change(field: &str, value: FieldValue) -> Change {
        Change {
            field: field.into(),
            value,
        }
    }
    #[test]
    fn scopes_to_agent_and_never_projects_secrets_or_inherited_values() {
        let source = r#"{"stateDir":"/tmp/state","agents":[
            {"id":"dev","config":{"telegram":{"token":"secret-marker"},"acp":{"command":"secret-marker"}}},
            {"id":"ops","config":{"botName":"{env:SECRET_NAME}","rateLimitSeconds":"{env:SECRET_TIME}","toolMessages":"{env:SECRET_TOOLS}"}}]}"#;
        let view = serde_json::to_string(&inspect(source).unwrap()).unwrap();
        assert!(!view.contains("SECRET") && !view.contains("secret-marker"));
        let edit = change("dev:rateLimitSeconds", FieldValue::Integer(10));
        let mode = change("dev:toolMessages.mode", FieldValue::Choice("trace".into()));
        let output = patch(source, &[edit, mode]).unwrap();
        let mut expected = parse(source).unwrap();
        expected["agents"][0]["config"]["rateLimitSeconds"] = 10.into();
        expected["agents"][0]["config"]["toolMessages"] = json!({"mode":"trace"});
        assert_eq!(parse(&output).unwrap(), expected);
        for key in [
            "dev:acp.command",
            "ops:rateLimitSeconds",
            "dev:telegram.token",
            "ops:botName",
            "ops:toolMessages.mode",
        ] {
            assert!(patch(source, &[change(key, FieldValue::Text("changed".into()))]).is_err());
        }
    }

    #[test]
    fn validates_standalone_values_and_rejects_ambiguous_files() {
        let source = r#"{"unknown":42}"#;
        let edit = change("rateLimitSeconds", FieldValue::Integer(5));
        assert_eq!(patch(source, &[edit]).unwrap(), source);
        let edit = change("trigger", FieldValue::Text("!ask".into()));
        assert_eq!(
            parse(&patch(source, &[edit]).unwrap()).unwrap(),
            json!({"unknown":42,"trigger":"!ask"})
        );
        for edit in [
            change("web.attachments.maxFilesPerMessage", FieldValue::Integer(5)),
            change("trigger", FieldValue::Text("{env:SECRET}".into())),
            change("trigger", FieldValue::Text("x".repeat(65))),
            change("toolMessages.mode", FieldValue::Choice("custom".into())),
            change("rateLimitSeconds", FieldValue::Integer(-1)),
        ] {
            assert!(patch(source, &[edit]).is_err());
        }
        for bad in [
            r#"{"agents":[]}"#,
            r#"{"agents":null}"#,
            r#"{"trigger":"a","tr\u0069gger":"b"}"#,
            r#"{"stateDir":"x","agents":[{"id":"a","config":{}},{"id":"a","config":{}}]}"#,
        ] {
            assert!(inspect(bad).is_err());
        }
    }
}
