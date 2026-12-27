//! Span edits for settings in an already validated JSON object.

use anyhow::{Result, anyhow};
use serde_json::{Value, value::RawValue};
use std::{collections::BTreeMap, ops::Range};

/// Replace a value or insert an absent field in a fixed product-owned object.
/// The caller validates duplicate keys and the full result with `strict_json`.
pub(super) fn put_field(
    source: &mut String,
    section: Option<&str>,
    key: &str,
    value: &Value,
) -> Result<()> {
    let root: &RawValue = serde_json::from_str(source).map_err(|_| invalid_json())?;
    let fields = members(root)?;
    let value = value.to_string();
    let (range, replacement) = match section {
        Some(section) => match fields.get(section) {
            Some(table) => edit_object(source, table, &members(table)?, key, &value),
            None => insert_member(
                source,
                root,
                &format!("\"{section}\": {{\"{key}\": {value}}}"),
            ),
        },
        None => edit_object(source, root, &fields, key, &value),
    };
    source.replace_range(range, &replacement);
    Ok(())
}

fn edit_object(
    source: &str,
    object: &RawValue,
    fields: &BTreeMap<String, &RawValue>,
    key: &str,
    value: &str,
) -> (Range<usize>, String) {
    if let Some(field) = fields.get(key) {
        let start = offset(source, field);
        (start..start + field.get().len(), value.to_owned())
    } else {
        insert_member(source, object, &format!("\"{key}\": {value}"))
    }
}

fn members(object: &RawValue) -> Result<BTreeMap<String, &RawValue>> {
    serde_json::from_str(object.get()).map_err(|_| invalid_json())
}

fn offset(source: &str, part: &RawValue) -> usize {
    // A borrowed RawValue points into the source used by serde_json to parse it.
    part.get().as_ptr().addr() - source.as_ptr().addr()
}

fn insert_member(source: &str, object: &RawValue, entry: &str) -> (Range<usize>, String) {
    let raw = object.get();
    let contents = &raw[1..raw.len() - 1];
    let start = offset(source, object) + 1;
    let first = contents.trim_ascii_start();
    let leading = &contents[..contents.len() - first.len()];
    if first.is_empty() {
        if leading.contains('\n') {
            let line_indent = leading.rsplit('\n').next().unwrap_or("");
            let newline = if leading.contains("\r\n") {
                "\r\n"
            } else {
                "\n"
            };
            return (start..start, format!("{newline}{line_indent}  {entry}"));
        }
        let start = start + leading.len();
        return (start..start, entry.to_owned());
    }
    let start = start + leading.len();
    (start..start, format!("{entry},{leading}"))
}

fn invalid_json() -> anyhow::Error {
    anyhow!("invalid settings JSON object")
}
