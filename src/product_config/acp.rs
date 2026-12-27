//! Allowlisted port for the native Soulsteads ACP network listener.

use crate::product_json_fields::put_field;
use crate::{
    product_settings::{Change, Constraint, Field, FieldValue, Snapshot, validate_changes},
    strict_json,
};
use anyhow::{Result, anyhow, ensure};
use serde_json::{Map, Value};
use std::net::SocketAddr;

const PORT: &str = "listen_port";

pub(super) fn inspect(source: &str) -> Result<Snapshot> {
    Ok(snapshot(read_address(&parse(source)?)?))
}

pub(super) fn patch(source: &str, changes: &[Change]) -> Result<String> {
    let mut expected = parse(source)?;
    let mut address = read_address(&expected)?;
    validate_changes(&snapshot(address), changes)?;
    let [change] = changes else {
        return Err(anyhow!("expected one ACP listener setting change"));
    };
    let FieldValue::Integer(port) = change.value else {
        return Err(anyhow!("invalid ACP listener port"));
    };
    let port = u16::try_from(port).map_err(|_| anyhow!("invalid ACP listener port"))?;
    if address.port() == port {
        return Ok(source.to_owned());
    }
    address.set_port(port);
    let value = Value::from(address.to_string());
    let mut edited = source.to_owned();
    put_field(&mut edited, &["listen"], &value)?;
    expected.insert("listen".into(), value);
    ensure!(
        parse(&edited)? == expected,
        "could not isolate the ACP listener edit"
    );
    Ok(edited)
}

fn parse(source: &str) -> Result<Map<String, Value>> {
    ensure!(
        source.len() <= 64 * 1024,
        "ACP configuration exceeds its size limit"
    );
    let document = strict_json::parse_object(source.as_bytes())?.into_map();
    ensure!(
        ["token_file", "workspace", "program"]
            .into_iter()
            .all(|key| document.get(key).and_then(Value::as_str).is_some()),
        "expected an ACP server document"
    );
    Ok(document)
}

fn read_address(document: &Map<String, Value>) -> Result<SocketAddr> {
    document
        .get("listen")
        .and_then(Value::as_str)
        .and_then(|value| value.parse().ok())
        .ok_or_else(|| anyhow!("invalid ACP listener address"))
}

fn snapshot(address: SocketAddr) -> Snapshot {
    Snapshot {
        fields: vec![Field {
            id: PORT.into(),
            label: "ACP network listener port".into(),
            value: FieldValue::Integer(address.port().into()),
            constraint: Constraint::Integer { min: 0, max: 65535 },
            restart_required: true,
        }],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edits_only_the_port_and_never_exposes_address_tls_or_command_settings() {
        let source = r#"{
  "listen":"[::1]:8218",
  "token_file":"/owner/private-token",
  "workspace":"/owner/project",
  "program":"/owner/program",
  "args":["--trusted"],
  "tls":{"cert_file":"/owner/cert","key_file":"/owner/key"}
}
"#;
        let before = inspect(source).unwrap();
        assert_eq!(before.fields[0].value, FieldValue::Integer(8218));
        for private in ["::1", "private-token", "/owner", "--trusted"] {
            assert!(!format!("{before:?}").contains(private));
        }
        let edited = patch(
            source,
            &[Change {
                field: PORT.into(),
                value: FieldValue::Integer(8219),
            }],
        )
        .unwrap();
        assert_eq!(edited, source.replace("[::1]:8218", "[::1]:8219"));
        assert!(
            patch(
                source,
                &[Change {
                    field: "allow_approval".into(),
                    value: FieldValue::Boolean(true),
                }]
            )
            .is_err()
        );
    }
}
