//! Manager's allowlisted settings for an Agent Harness TOML profile.

use crate::product_settings::{Change, Constraint, Field, FieldValue, Snapshot, validate_changes};
use anyhow::{Result, anyhow, ensure};
use serde::Deserialize;
use std::collections::BTreeMap;
use toml::{Spanned, Table, Value};

const MAX_SAFE_INTEGER: i64 = (1 << 53) - 1;
const INT_FIELDS: [(&str, &str, i64, i64, i64); 4] = [
    (
        "provider.connect_timeout_secs",
        "Connection timeout (seconds)",
        10,
        0,
        MAX_SAFE_INTEGER,
    ),
    (
        "limits.max_turns",
        "Maximum model turns per run (0 disables the limit)",
        16,
        0,
        u32::MAX as i64,
    ),
    (
        "limits.max_tool_calls",
        "Maximum tool calls per run",
        64,
        1,
        u32::MAX as i64,
    ),
    (
        "limits.deadline_secs",
        "Run deadline (seconds)",
        300,
        1,
        MAX_SAFE_INTEGER,
    ),
];

type TableSpans = Spanned<BTreeMap<String, Spanned<Value>>>;

#[derive(Deserialize)]
struct ProfileSpans {
    provider: Option<TableSpans>,
    limits: Option<TableSpans>,
}

pub(super) fn inspect(source: &str) -> Result<Snapshot> {
    snapshot(&parse(source)?)
}

pub(super) fn patch(source: &str, changes: &[Change]) -> Result<String> {
    let mut expected = parse(source)?;
    validate_changes(&snapshot(&expected)?, changes)?;
    let mut edited = source.to_owned();
    let newline = if source.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };

    for change in changes {
        let (section, key) = split_field(&change.field)?;
        let (value, literal) = match change.value {
            FieldValue::Boolean(value) => (Value::Boolean(value), value.to_string()),
            FieldValue::Integer(value) => (Value::Integer(value), value.to_string()),
            _ => return Err(anyhow!("invalid Harness setting value")),
        };
        let spans: ProfileSpans =
            toml::from_str(&edited).map_err(|_| anyhow!("invalid Harness TOML"))?;
        let table = match section {
            "provider" => spans.provider,
            "limits" => spans.limits,
            _ => return Err(anyhow!("unknown Harness settings table")),
        };
        if let Some(existing) = table.as_ref().and_then(|table| table.get_ref().get(key)) {
            if existing.get_ref() == &value {
                continue;
            }
            edited.replace_range(existing.span(), &literal);
        } else {
            edited = insert(&edited, newline, section, key, &literal, table.as_ref());
        }
        let table = expected
            .entry(section)
            .or_insert_with(|| Value::Table(Table::new()))
            .as_table_mut()
            .ok_or_else(|| anyhow!("invalid Harness settings table"))?;
        table.insert(key.into(), value);
    }

    ensure!(
        parse(&edited)? == expected,
        "could not isolate the Harness settings edit"
    );
    Ok(edited)
}

fn parse(source: &str) -> Result<Table> {
    let profile: Table = toml::from_str(source).map_err(|_| anyhow!("invalid Harness TOML"))?;
    let id = profile
        .get("agent")
        .and_then(Value::as_table)
        .and_then(|agent| agent.get("id"))
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("expected a Harness profile with an agent id"))?;
    ensure!(
        !id.is_empty()
            && id.len() <= 64
            && id
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'-' | b'_')),
        "invalid Harness agent id"
    );
    Ok(profile)
}

fn snapshot(profile: &Table) -> Result<Snapshot> {
    let value = match setting(profile, "provider.stream")? {
        Some(value) => value
            .as_bool()
            .ok_or_else(|| anyhow!("invalid Harness streaming setting"))?,
        None => false,
    };
    let mut fields = vec![Field {
        id: "provider.stream".into(),
        label: "Stream model responses".into(),
        value: FieldValue::Boolean(value),
        constraint: Constraint::Boolean,
        restart_required: true,
    }];
    for (id, label, default, min, max) in INT_FIELDS {
        let value = match setting(profile, id)? {
            Some(value) => value
                .as_integer()
                .ok_or_else(|| anyhow!("invalid Harness setting type"))?,
            None => default,
        };
        ensure!(
            (min..=max).contains(&value),
            "Harness setting is outside its supported range"
        );
        fields.push(Field {
            id: id.into(),
            label: label.into(),
            value: FieldValue::Integer(value),
            constraint: Constraint::Integer { min, max },
            restart_required: true,
        });
    }
    Ok(Snapshot { fields })
}

fn setting<'a>(profile: &'a Table, field: &str) -> Result<Option<&'a Value>> {
    let (section, key) = split_field(field)?;
    match profile.get(section) {
        Some(table) => Ok(table
            .as_table()
            .ok_or_else(|| anyhow!("invalid Harness settings table"))?
            .get(key)),
        None => Ok(None),
    }
}

fn split_field(field: &str) -> Result<(&str, &str)> {
    field
        .split_once('.')
        .ok_or_else(|| anyhow!("invalid Harness setting id"))
}

fn insert(
    source: &str,
    newline: &str,
    section: &str,
    key: &str,
    literal: &str,
    table: Option<&TableSpans>,
) -> String {
    let entry = format!("{key} = {literal}");
    if let Some(table) = table {
        let table_start = table.span().start;
        if source[table_start..].starts_with('{') {
            let separator = if table.get_ref().is_empty() { " " } else { "," };
            let mut edited = source.to_owned();
            edited.insert_str(table_start + 1, &format!(" {entry}{separator}"));
            return edited;
        }
        if let Some(end) = header_end(source, section) {
            let (first, last) = source.split_at(end);
            let prefix = if first.ends_with('\n') { "" } else { newline };
            return format!("{first}{prefix}{entry}{newline}{last}");
        }
        // A profile can put its provider or limits in top-level dotted keys.
        let dotted = format!("{section}.{entry}{newline}{source}");
        if parse(&dotted).is_ok() {
            return dotted;
        }
        // An implicit parent of a child table can be declared explicitly below.
    }
    let prefix = if source.ends_with('\n') { "" } else { newline };
    format!("{source}{prefix}{newline}[{section}]{newline}{entry}{newline}")
}

fn header_end(source: &str, section: &str) -> Option<usize> {
    let mut offset = 0;
    let mut headers = source.split_inclusive('\n').filter_map(|line| {
        offset += line.len();
        let header = line.split('#').next()?.trim();
        let name = header.strip_prefix('[')?.strip_suffix(']')?.trim();
        let name = name
            .strip_prefix('"')
            .and_then(|name| name.strip_suffix('"'))
            .or_else(|| {
                name.strip_prefix('\'')
                    .and_then(|name| name.strip_suffix('\''))
            })
            .unwrap_or(name);
        (name == section).then_some(offset)
    });
    let first = headers.next()?;
    headers.next().is_none().then_some(first)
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
    fn preserves_the_other_profile_fields_and_comments() {
        let profile = "# profile\r\n[agent]\r\nid = 'demo'\r\n[provider] # owner\r\napi_key_env = 'PRIVATE_TOKEN'\r\nstream = false # keep\r\n";
        let edited = patch(
            profile,
            &[
                change("provider.stream", FieldValue::Boolean(true)),
                change("provider.connect_timeout_secs", FieldValue::Integer(30)),
                change("limits.max_tool_calls", FieldValue::Integer(128)),
                change("limits.deadline_secs", FieldValue::Integer(480)),
            ],
        )
        .unwrap();
        let mut expected = profile
            .replace(
                "[provider] # owner\r\n",
                "[provider] # owner\r\nconnect_timeout_secs = 30\r\n",
            )
            .replace("stream = false", "stream = true");
        expected.push_str("\r\n[limits]\r\ndeadline_secs = 480\r\nmax_tool_calls = 128\r\n");
        assert_eq!(edited, expected);
        let fields = inspect(&edited).unwrap().fields;
        assert_eq!(fields[0].value, FieldValue::Boolean(true));
        assert_eq!(fields[1].value, FieldValue::Integer(30));
        assert_eq!(fields[4].value, FieldValue::Integer(480));
        assert!(!format!("{fields:?}").contains("PRIVATE_TOKEN"));
    }

    #[test]
    fn supports_inline_and_dotted_provider_tables() {
        for profile in [
            "provider = { model = 'selected' } # inline\n[agent]\nid = 'demo'\n",
            "provider.model = 'selected' # dotted\n[agent]\nid = 'demo'\n",
            "[provider.extra_body]\ntop_k = 3\n[agent]\nid = 'demo'\n",
        ] {
            let edited = patch(
                profile,
                &[change("provider.stream", FieldValue::Boolean(true))],
            )
            .unwrap();
            assert_eq!(
                inspect(&edited).unwrap().fields[0].value,
                FieldValue::Boolean(true)
            );
            assert!(edited.contains("selected") || edited.contains("top_k = 3"));
        }
    }

    #[test]
    fn rejects_unauthorized_and_malformed_settings_without_echoing_values() {
        let valid = "[agent]\nid = 'demo'\n";
        for invalid in [
            change("grants.workspace", FieldValue::Text("/tmp".into())),
            change("provider.api_key_env", FieldValue::Text("SENSITIVE".into())),
            change("limits.max_tool_calls", FieldValue::Integer(0)),
        ] {
            assert!(patch(valid, &[invalid]).is_err());
        }
        let invalid = format!("{valid}\n[provider]\nstream = 'SENSITIVE'\n");
        assert!(
            !inspect(&invalid)
                .unwrap_err()
                .to_string()
                .contains("SENSITIVE")
        );
    }
}
