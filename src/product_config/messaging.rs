//! Messaging edits are confined to the reviewed presentation, pacing and
//! attachment limits. The delivery backend, access grants, credential references,
//! agent selection, provider and executable settings are never projected.
use crate::product_settings::{
    Change, ChoiceOption, Constraint, Field, FieldValue, Snapshot, validate_changes,
    validate_snapshot,
};
use crate::strict_json;
use anyhow::{Result, anyhow, ensure};
use serde_json::{Value, json};
use std::collections::HashSet;

const INVALID: &str = "Check the Messaging JSON and its agent list.";
const LIMITS: &[(&str, &str, i64, i64, i64)] = &[
    ("rateLimitSeconds", "Message cooldown (seconds)", 5, 0, 600),
    (
        "toolMessages.maxTraceEntries",
        "Maximum trace entries",
        20,
        1,
        1_073_741_824,
    ),
    (
        "web.attachments.maxFileBytes",
        "Web image limit (bytes)",
        5_242_880,
        1,
        5_242_880,
    ),
    (
        "web.attachments.maxFilesPerMessage",
        "Web images per message",
        1,
        1,
        4,
    ),
    (
        "telegram.attachments.maxFileBytes",
        "Telegram attachment limit (bytes)",
        20_971_520,
        1,
        20_971_520,
    ),
    (
        "telegram.attachments.maxFilesPerMessage",
        "Telegram attachments per message",
        4,
        1,
        16,
    ),
];
const MODES: &[(&str, &str)] = &[
    ("events", "Events"),
    ("status", "Status"),
    ("trace", "Trace"),
    ("hermes", "Hermes style"),
    ("off", "Off"),
];

fn parse(source: &str) -> Result<Value> {
    Ok(Value::Object(
        strict_json::parse_object(source.as_bytes())?.into_map(),
    ))
}

// Distinguish absent defaults from a parent that is a host-managed reference.
// The latter cannot be safely changed here, even for an unrelated leaf.
fn saved<'a>(config: &'a Value, path: &str) -> Option<&'a Value> {
    let mut current = config;
    for segment in path.split('.') {
        let Some(child) = current.as_object()?.get(segment) else {
            return Some(&Value::Null);
        };
        if child.is_null() {
            return None;
        }
        current = child;
    }
    Some(current)
}

fn fields(config: &Value, agent: Option<&str>, result: &mut Vec<Field>) -> Result<()> {
    ensure!(config.is_object(), INVALID);
    let mut add = |key: &str, label: &str, value, constraint| {
        result.push(Field {
            id: agent.map_or_else(|| key.to_owned(), |id| format!("{id}:{key}")),
            label: agent.map_or_else(|| label.to_owned(), |id| format!("{id} · {label}")),
            value,
            constraint,
            restart_required: true,
        });
    };
    for &(key, label, default, min, max) in LIMITS {
        let Some(current) = saved(config, key) else {
            continue;
        };
        let Some(value) = current
            .as_i64()
            .or_else(|| current.is_null().then_some(default))
        else {
            continue;
        };
        if (min..=max).contains(&value) {
            add(
                key,
                label,
                FieldValue::Integer(value),
                Constraint::Integer { min, max },
            );
        }
    }
    if let Some(mode) = saved(config, "toolMessages.mode")
        .and_then(|v| v.as_str().or_else(|| v.is_null().then_some("events")))
        .filter(|mode| MODES.iter().any(|(id, _)| id == mode))
    {
        add(
            "toolMessages.mode",
            "Tool activity style",
            FieldValue::Choice(mode.into()),
            Constraint::Choice {
                options: MODES
                    .iter()
                    .map(|&(id, label)| ChoiceOption {
                        id: id.into(),
                        label: label.into(),
                    })
                    .collect(),
            },
        );
    }
    for (key, label, default) in [
        ("botName", "Bot name", "oc"),
        ("trigger", "Message prefix", "!oc"),
    ] {
        let Some(text) = saved(config, key)
            .and_then(|v| v.as_str().or_else(|| v.is_null().then_some(default)))
            .filter(|text| valid_text(text))
        else {
            continue;
        };
        add(
            key,
            label,
            FieldValue::Text(text.into()),
            Constraint::Text {
                min_bytes: 1,
                max_bytes: 256,
            },
        );
    }
    Ok(())
}

fn valid_text(value: &str) -> bool {
    value.trim() == value
        && (1..=64).contains(&value.chars().count())
        && !value.contains("{env:")
        && !value
            .chars()
            .any(|c| c.is_control() || matches!(c, '\u{2028}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
}

fn snapshot(root: &Value) -> Result<Snapshot> {
    let mut output = Vec::new();
    if let Some(agents) = root.get("agents") {
        let agents = agents.as_array().ok_or_else(|| anyhow!(INVALID))?;
        ensure!(
            root["stateDir"].as_str().is_some_and(|s| !s.is_empty()),
            INVALID
        );
        ensure!(
            !agents.is_empty(),
            "Complete Messaging setup before editing an agent."
        );
        let mut names = HashSet::new();
        for agent in agents {
            let id = agent["id"].as_str().ok_or_else(|| anyhow!(INVALID))?;
            ensure!(
                (1..=64).contains(&id.len())
                    && !id.starts_with('-')
                    && id
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
                    && names.insert(id),
                INVALID
            );
            fields(&agent["config"], Some(id), &mut output)?;
            ensure!(
                output.len() <= 256,
                "Too many settings for one projection. Edit this deployment in Messaging."
            );
        }
    } else {
        ensure!(
            root.get("stateDir").is_none() && root.get("privateWorkspace").is_none(),
            INVALID
        );
        fields(root, None, &mut output)?;
    }
    let snapshot = Snapshot { fields: output };
    validate_snapshot(&snapshot)?;
    Ok(snapshot)
}

pub(super) fn inspect(source: &str) -> Result<Snapshot> {
    snapshot(&parse(source)?)
}

pub(super) fn patch(source: &str, changes: &[Change]) -> Result<String> {
    let mut root = parse(source)?;
    let initial = snapshot(&root)?;
    validate_changes(&initial, changes)?;
    let mut changed = false;
    for change in changes {
        if initial
            .fields
            .iter()
            .any(|field| field.id == change.field && field.value == change.value)
        {
            continue;
        }
        let (mut target, path) = if let Some((agent, path)) = change.field.split_once(':') {
            let row = root["agents"]
                .as_array_mut()
                .and_then(|agents| agents.iter_mut().find(|a| a["id"] == agent))
                .ok_or_else(|| anyhow!(INVALID))?;
            (&mut row["config"], path)
        } else {
            (&mut root, change.field.as_str())
        };
        let replacement = match &change.value {
            FieldValue::Integer(v) => json!(v),
            FieldValue::Choice(v) => json!(v),
            FieldValue::Text(v) if valid_text(v) => json!(v),
            _ => {
                return Err(anyhow!(
                    "Use 1 to 64 characters without outer spaces or environment references."
                ));
            }
        };
        for part in path.split('.') {
            target = target
                .as_object_mut()
                .ok_or_else(|| anyhow!(INVALID))?
                .entry(part)
                .or_insert_with(|| json!({}));
        }
        *target = replacement;
        changed = true;
    }
    if !changed {
        return Ok(source.to_owned());
    }
    let mut result = serde_json::to_string_pretty(&root).map_err(|_| anyhow!(INVALID))?;
    result.push('\n');
    let verified = inspect(&result)?;
    ensure!(
        changes.iter().all(|change| verified
            .fields
            .iter()
            .any(|field| field.id == change.field && field.value == change.value)),
        INVALID
    );
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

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
