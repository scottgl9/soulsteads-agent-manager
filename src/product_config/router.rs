//! Manager's allowlisted settings for Model Router's YAML policy.

use crate::product_settings::{Change, Constraint, Field, FieldValue, Snapshot, validate_changes};
use anyhow::{Result, anyhow, ensure};
use std::ops::Range;
use yaml_rust2::{
    Yaml, YamlLoader,
    parser::{Event, Parser},
    yaml::Hash,
};

const SETTINGS: [(&str, &str, i64, i64); 2] = [
    (
        "refresh_seconds",
        "Route health poll interval (seconds)",
        60,
        30,
    ),
    (
        "affinity_lease_seconds",
        "Route affinity lease (seconds)",
        900,
        1,
    ),
];

pub(super) fn inspect(source: &str) -> Result<Snapshot> {
    snapshot(&parse(source)?)
}

pub(super) fn patch(source: &str, changes: &[Change]) -> Result<String> {
    let mut expected = parse(source)?;
    validate_changes(&snapshot(&expected)?, changes)?;
    if let Ok(fields) = serde_json::from_str::<
        std::collections::BTreeMap<String, &serde_json::value::RawValue>,
    >(source)
    {
        let mut edits = Vec::new();
        let mut additions = Vec::new();
        for change in changes {
            let FieldValue::Integer(value) = change.value else {
                return Err(anyhow!("invalid Router setting value"));
            };
            if let Some(raw) = fields.get(&change.field) {
                let start = raw.get().as_ptr() as usize - source.as_ptr() as usize;
                edits.push((start..start + raw.get().len(), value.to_string()));
            } else {
                additions.push(format!(
                    "{}: {}",
                    serde_json::to_string(&change.field)?,
                    value
                ));
            }
            expected.insert(Yaml::String(change.field.clone()), Yaml::Integer(value));
        }
        if !additions.is_empty() {
            let end = source
                .rfind('}')
                .ok_or_else(|| anyhow!("invalid Router JSON"))?;
            let prefix = if fields.is_empty() { "" } else { "," };
            edits.push((
                end..end,
                format!("{prefix}\n  {}\n", additions.join(",\n  ")),
            ));
        }
        edits.sort_by_key(|(span, _)| std::cmp::Reverse(span.start));
        let mut edited = source.to_owned();
        for (span, value) in edits {
            edited.replace_range(span, &value);
        }
        ensure!(
            parse(&edited)? == expected,
            "could not isolate the Router settings edit"
        );
        return Ok(edited);
    }
    let mut edited = source.to_owned();

    for change in changes {
        let FieldValue::Integer(requested) = &change.value else {
            return Err(anyhow!("invalid Router setting value"));
        };
        let key = Yaml::String(change.field.clone());
        if let Some(existing) = expected.get_mut(&key) {
            if existing.as_i64() == Some(*requested) {
                continue;
            }
            let span = scalar_span(&edited, &change.field)
                .filter(|span| edited[span.clone()].parse::<i64>().ok() == existing.as_i64())
                .ok_or_else(|| anyhow!("Router setting requires a plain top-level YAML integer"))?;
            edited.replace_range(span, &requested.to_string());
            *existing = Yaml::Integer(*requested);
        } else {
            let newline = if edited.contains("\r\n") {
                "\r\n"
            } else {
                "\n"
            };
            let entry = format!("{}: {}{newline}", change.field, requested);
            let end = document_end(&edited);
            if end != 0 && !edited[..end].ends_with('\n') {
                edited.insert_str(end, newline);
                edited.insert_str(end + newline.len(), &entry);
            } else {
                edited.insert_str(end, &entry);
            }
            expected.insert(key, Yaml::Integer(*requested));
        }
    }

    ensure!(
        parse(&edited)? == expected,
        "could not isolate the Router settings edit"
    );
    Ok(edited)
}

fn parse(source: &str) -> Result<Hash> {
    // The loader expands aliases. Reject them before building a value tree, and
    // bound nesting so parse, equality and drop all stay within the same budget.
    let mut parser = Parser::new_from_str(source);
    let mut depth = 0;
    loop {
        let (event, _) = parser
            .next_token()
            .map_err(|_| anyhow!("invalid Router YAML"))?;
        match event {
            Event::Scalar(_, _, 0, None)
            | Event::StreamStart
            | Event::DocumentStart
            | Event::DocumentEnd => {}
            Event::MappingStart(0, None) | Event::SequenceStart(0, None) => {
                depth += 1;
                ensure!(depth <= 64, "Router YAML is too deeply nested");
            }
            Event::MappingEnd | Event::SequenceEnd => depth -= 1,
            Event::StreamEnd => break,
            _ => {
                return Err(anyhow!(
                    "Router settings require YAML without aliases or custom tags"
                ));
            }
        }
    }
    let mut documents =
        YamlLoader::load_from_str(source).map_err(|_| anyhow!("invalid Router YAML"))?;
    ensure!(documents.len() == 1, "expected one Router YAML document");
    let Some(Yaml::Hash(mapping)) = documents.pop() else {
        return Err(anyhow!("expected a Router YAML mapping"));
    };
    ensure!(
        mapping
            .get(&Yaml::String("bind".into()))
            .and_then(Yaml::as_str)
            .is_some()
            && mapping
                .get(&Yaml::String("port".into()))
                .and_then(Yaml::as_i64)
                .is_some()
            && mapping
                .get(&Yaml::String("routes".into()))
                .and_then(Yaml::as_vec)
                .is_some()
            && mapping
                .get(&Yaml::String("aliases".into()))
                .and_then(Yaml::as_hash)
                .is_some(),
        "expected a Router policy with bind, port, routes and aliases"
    );
    Ok(mapping)
}

fn snapshot(mapping: &Hash) -> Result<Snapshot> {
    let fields = SETTINGS
        .into_iter()
        .map(|(id, label, default, min)| {
            let value = match mapping.get(&Yaml::String(id.into())) {
                Some(value) => value
                    .as_i64()
                    .ok_or_else(|| anyhow!("invalid Router setting type"))?,
                None => default,
            };
            ensure!(
                (min..=3600).contains(&value),
                "Router setting is outside its supported range"
            );
            Ok(Field {
                id: id.into(),
                label: label.into(),
                value: FieldValue::Integer(value),
                constraint: Constraint::Integer { min, max: 3600 },
                restart_required: true,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(Snapshot { fields })
}

fn scalar_span(source: &str, name: &str) -> Option<Range<usize>> {
    let mut offset = 0;
    let mut spans = source.split_inclusive('\n').filter_map(|line| {
        let start = offset;
        offset += line.len();
        let (key, tail) = line.split_once(':')?;
        if key.trim_end() != name {
            return None;
        }
        let value = tail.trim_start();
        let scalar = value.split_whitespace().next()?;
        let start = start + key.len() + 1 + tail.len() - value.len();
        Some(start..start + scalar.len())
    });
    let span = spans.next()?;
    spans.next().is_none().then_some(span)
}

fn document_end(source: &str) -> usize {
    let mut offset = 0;
    for line in source.split_inclusive('\n') {
        if let Some(tail) = line.strip_prefix("...") {
            let tail = tail.trim();
            if tail.is_empty() || tail.starts_with('#') {
                return offset;
            }
        }
        offset += line.len();
    }
    source.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    const POLICY: &str = "# operator notes\nbind: 127.0.0.1\nport: 8743\nrefresh_seconds: 120 # polling\nroutes: []\naliases: {}\ncredentials:\n  - token: private-value\n... # end\n";

    #[test]
    fn edits_router_setup_json_without_rewriting_other_values() -> Result<()> {
        let change = |field: &str, value| Change {
            field: field.into(),
            value: FieldValue::Integer(value),
        };
        let source = "{\n  \"bind\": \"127.0.0.1\",\n  \"port\": 8743,\n  \"routes\": [],\n  \"aliases\": {},\n  \"credentials\": [{\"secret\": \"private-value\"}]\n}\n";
        let first = patch(source, &[change("refresh_seconds", 90)])?;
        assert!(first.contains("\"credentials\": [{\"secret\": \"private-value\"}]"));
        assert_eq!(inspect(&first)?.fields[0].value, FieldValue::Integer(90));
        let second = patch(
            &first,
            &[
                change("refresh_seconds", 120),
                change("affinity_lease_seconds", 500),
            ],
        )?;
        assert_eq!(inspect(&second)?.fields[0].value, FieldValue::Integer(120));
        assert!(second.contains("\"credentials\": [{\"secret\": \"private-value\"}]"));
        serde_json::from_str::<serde_json::Value>(&second)?;
        Ok(())
    }

    #[test]
    fn modifies_only_settings_and_keeps_comments_credentials_and_end_marker() {
        let change = |field: &str, value| Change {
            field: field.into(),
            value: FieldValue::Integer(value),
        };
        let result = patch(
            POLICY,
            &[
                change("refresh_seconds", 45),
                change("affinity_lease_seconds", 60),
            ],
        )
        .unwrap();
        assert_eq!(
            result,
            POLICY
                .replace("120 # polling", "45 # polling")
                .replace("... # end", "affinity_lease_seconds: 60\n... # end")
        );
        let fields = inspect(&result).unwrap().fields;
        assert_eq!(fields[0].value, FieldValue::Integer(45));
        assert_eq!(fields[1].value, FieldValue::Integer(60));
        assert!(!format!("{fields:?}").contains("private-value"));
    }

    #[test]
    fn refuses_reserved_fields_out_of_range_and_ambiguous_yaml() {
        for (field, value) in [
            ("port", 4001),
            ("refresh_seconds", 29),
            ("affinity_lease_seconds", 0),
        ] {
            assert!(
                patch(
                    POLICY,
                    &[Change {
                        field: field.into(),
                        value: FieldValue::Integer(value),
                    }]
                )
                .is_err()
            );
        }
        assert!(inspect(&POLICY.replace("120 # polling", "&anchor 120 # polling")).is_err());
        assert!(inspect(&POLICY.replace("120 # polling", "120\nrefresh_seconds: 60")).is_err());
    }
}
