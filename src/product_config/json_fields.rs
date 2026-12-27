//! Span edits for settings in an already validated JSON object.

use anyhow::{Result, anyhow};
use serde_json::value::RawValue;
use std::{collections::BTreeMap, ops::Range};

/// Replace an integer or insert an absent field in a fixed product-owned section.
/// The caller validates duplicate keys and the full result with `strict_json`.
pub(super) fn put_integer(source: &mut String, section: &str, key: &str, value: i64) -> Result<()> {
    let root: &RawValue = serde_json::from_str(source).map_err(|_| invalid_json())?;
    let root_members = members(root)?;
    let (range, replacement) = if let Some(table) = root_members.get(section) {
        let fields = members(table)?;
        if let Some(field) = fields.get(key) {
            let start = offset(source, field);
            (start..start + field.get().len(), value.to_string())
        } else {
            insert_member(source, table, &format!("\"{key}\": {value}"))
        }
    } else {
        insert_member(
            source,
            root,
            &format!("\"{section}\": {{\"{key}\": {value}}}"),
        )
    };
    source.replace_range(range, &replacement);
    Ok(())
}

fn members<'a>(object: &'a RawValue) -> Result<BTreeMap<String, &'a RawValue>> {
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
