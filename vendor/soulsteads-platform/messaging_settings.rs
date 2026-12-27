//! The portable Messaging settings contract shared with Manager. Supply
//! strictly parsed, unexpanded JSON and a host-authorized selection. No I/O,
//! environment resolution, owner authorization or startup logic lives here.
#![forbid(unsafe_code)]
use crate::product_settings::{
    self, validate_changes, validate_snapshot, Change, ChoiceOption, Constraint, Field, FieldValue,
    Snapshot,
};
use serde_json::{json, Value};
use std::{collections::HashSet, fmt};

/// Document is for a host that has explicitly admitted the whole file. A
/// Workspace owner can only edit agents listed in the running enrollment.
#[derive(Clone, Copy)]
pub enum Selection<'a> {
    Document,
    Agents(&'a [String]),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Document,
    NoAgents,
    TooManyFields,
    InvalidText,
    Settings(product_settings::Error),
}

impl From<product_settings::Error> for Error {
    fn from(error: product_settings::Error) -> Self {
        Self::Settings(error)
    }
}
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Document => f.write_str("Check the Messaging JSON and its agent list."),
            Self::NoAgents => f.write_str("Complete Messaging setup before editing an agent."),
            Self::TooManyFields => {
                f.write_str("Select fewer agents to stay within 256 portable settings.")
            }
            Self::InvalidText => f.write_str(
                "Use 1 to 64 characters without outer spaces or environment references.",
            ),
            Self::Settings(error) => error.fmt(f),
        }
    }
}
impl std::error::Error for Error {}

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

fn fields(config: &Value, agent: Option<&str>, result: &mut Vec<Field>) -> Result<(), Error> {
    if !config.is_object() {
        return Err(Error::Document);
    }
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

/// Produce only approved, editable values. Missing leaves use the product
/// defaults. An explicit null, a reference or a non-object parent is omitted.
pub fn snapshot(root: &Value, selection: Selection<'_>) -> Result<Snapshot, Error> {
    let mut output = Vec::new();
    if let Some(agents) = root.get("agents") {
        let agents = agents.as_array().ok_or(Error::Document)?;
        if root["stateDir"].as_str().is_none_or(str::is_empty) {
            return Err(Error::Document);
        }
        if agents.is_empty() {
            return Err(Error::NoAgents);
        }
        let mut names = HashSet::new();
        let mut selected = 0;
        for agent in agents {
            let id = agent["id"].as_str().ok_or(Error::Document)?;
            if !(1..=64).contains(&id.len())
                || id.starts_with('-')
                || !id
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
                || !names.insert(id)
            {
                return Err(Error::Document);
            }
            if matches!(selection,Selection::Agents(list) if !list.iter().any(|item| item==id)) {
                continue;
            }
            fields(&agent["config"], Some(id), &mut output)?;
            selected += 1;
            if output.len() > 256 {
                return Err(Error::TooManyFields);
            }
        }
        if selected == 0 || matches!(selection,Selection::Agents(list) if list.len()!=selected) {
            return Err(Error::Document);
        }
    } else {
        if !matches!(selection, Selection::Document)
            || root.get("stateDir").is_some()
            || root.get("privateWorkspace").is_some()
        {
            return Err(Error::Document);
        }
        fields(root, None, &mut output)?;
    }
    let snapshot = Snapshot { fields: output };
    validate_snapshot(&snapshot)?;
    Ok(snapshot)
}

/// Build a candidate without modifying the source. The caller must verify
/// the full document with the product and recheck its revision before saving.
pub fn candidate(
    root: &Value,
    selection: Selection<'_>,
    changes: &[Change],
) -> Result<Value, Error> {
    let initial = snapshot(root, selection)?;
    validate_changes(&initial, changes)?;
    let mut next = root.clone();
    for change in changes {
        if initial
            .fields
            .iter()
            .any(|field| field.id == change.field && field.value == change.value)
        {
            continue;
        }
        let (mut target, path) = if let Some((agent, path)) = change.field.split_once(':') {
            let row = next["agents"]
                .as_array_mut()
                .and_then(|rows| rows.iter_mut().find(|a| a["id"] == agent))
                .ok_or(Error::Document)?;
            (&mut row["config"], path)
        } else {
            (&mut next, change.field.as_str())
        };
        let value = match &change.value {
            FieldValue::Integer(v) => json!(v),
            FieldValue::Choice(v) => json!(v),
            FieldValue::Text(v) if valid_text(v) => json!(v),
            _ => return Err(Error::InvalidText),
        };
        for part in path.split('.') {
            target = target
                .as_object_mut()
                .ok_or(Error::Document)?
                .entry(part)
                .or_insert_with(|| json!({}));
        }
        *target = value;
    }
    let verified = snapshot(&next, selection)?;
    if !changes.iter().all(|change| {
        verified
            .fields
            .iter()
            .any(|field| field.id == change.field && field.value == change.value)
    }) {
        return Err(Error::Document);
    }
    Ok(next)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn change(key: &str, value: FieldValue) -> Change {
        Change {
            field: key.into(),
            value,
        }
    }

    #[test]
    fn enrollment_cannot_expand_to_another_agent_or_a_single_config() {
        let root = json!({"stateDir":"state","agents":[
            {"id":"owner","config":{"botName":"My name","telegram":{"token":"opaque"}}},
            {"id":"private","config":{"botName":"unrelated","rateLimitSeconds":55}}
        ]});
        let allowed = ["owner".to_string()];
        let selection = Selection::Agents(&allowed);
        let projection = snapshot(&root, selection).unwrap();
        assert_eq!(projection.fields.len(), 9);
        assert!(projection
            .fields
            .iter()
            .all(|field| field.id.starts_with("owner:")));
        let projected = serde_json::to_string(&projection).unwrap();
        assert!(!projected.contains("opaque") && !projected.contains("unrelated"));
        assert_eq!(
            snapshot(&root, Selection::Document).unwrap().fields.len(),
            18
        );
        for requested in [
            vec![],
            vec!["missing".into()],
            vec!["owner".into(), "owner".into()],
        ] {
            assert!(snapshot(&root, Selection::Agents(&requested)).is_err());
        }
        assert!(snapshot(&json!({}), selection).is_err());
        let edit = change("private:rateLimitSeconds", FieldValue::Integer(8));
        assert!(candidate(&root, selection, &[edit]).is_err());
        let next = candidate(
            &root,
            selection,
            &[
                change("owner:rateLimitSeconds", FieldValue::Integer(8)),
                change(
                    "owner:web.attachments.maxFilesPerMessage",
                    FieldValue::Integer(2),
                ),
            ],
        )
        .unwrap();
        let mut expected = root.clone();
        expected["agents"][0]["config"]["rateLimitSeconds"] = 8.into();
        expected["agents"][0]["config"]["web"] = json!({"attachments":{"maxFilesPerMessage":2}});
        assert_eq!(next, expected);
    }

    #[test]
    fn never_interpolate_or_replace_references_and_invalid_parents() {
        let source = json!({"botName":"{env:PRIVATE}","toolMessages":"{env:TOOLS}","rateLimitSeconds":null,"web":{"attachments":[]},
            "telegram":{"token":"secret-marker","attachments":{"maxFileBytes":0}}});
        let selection = Selection::Document;
        let fields = snapshot(&source, selection).unwrap().fields;
        assert_eq!(
            fields.iter().map(|f| f.id.as_str()).collect::<Vec<_>>(),
            ["telegram.attachments.maxFilesPerMessage", "trigger"]
        );
        for key in [
            "botName",
            "toolMessages.mode",
            "web.attachments.maxFileBytes",
            "telegram.token",
            "acp.defaultBackend",
        ] {
            assert!(candidate(
                &source,
                selection,
                &[change(key, FieldValue::Text("new".into()))]
            )
            .is_err());
        }
        for value in ["{env:SECRET}".into(), " ".into(), "h".repeat(65)] {
            assert!(candidate(
                &source,
                selection,
                &[change("trigger", FieldValue::Text(value))]
            )
            .is_err());
        }
        let no_effect = change("trigger", FieldValue::Text("!oc".into()));
        assert_eq!(candidate(&source, selection, &[no_effect]).unwrap(), source);
    }

    #[test]
    fn reject_ambiguous_documents_and_only_touch_the_named_values() {
        for bad in [
            json!({"agents":[]}),
            json!({"agents":null}),
            json!({"privateWorkspace":{}}),
            json!({"stateDir":"x","agents":[{"id":"a","config":{}},{"id":"a","config":{}}]}),
        ] {
            assert!(snapshot(&bad, Selection::Document).is_err());
        }
        let source = json!({"other":4});
        let trace = change("toolMessages.mode", FieldValue::Choice("trace".into()));
        let edited = candidate(&source, Selection::Document, &[trace]).unwrap();
        assert_eq!(edited, json!({"toolMessages":{"mode":"trace"},"other":4}));
        for invalid in [
            change("web.attachments.maxFilesPerMessage", FieldValue::Integer(5)),
            change("toolMessages.mode", FieldValue::Choice("unknown".into())),
            change("rateLimitSeconds", FieldValue::Integer(601)),
        ] {
            assert!(candidate(&source, Selection::Document, &[invalid]).is_err());
        }
    }
}
