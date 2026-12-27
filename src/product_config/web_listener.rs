//! Workboard and Skillstore each consume a product-marked web settings file.

use crate::product_json_fields::put_field;
use crate::{
    product_settings::{
        Change, Constraint, Field, FieldValue, Product, Snapshot, validate_changes,
    },
    strict_json,
};
use anyhow::{Result, anyhow, ensure};
use serde_json::Value;

const PORT: &str = "listen_port";

pub(super) fn inspect(product: Product, source: &str) -> Result<Snapshot> {
    ensure!(
        matches!(product, Product::Workboard | Product::Skillstore),
        "web listener settings adapter is unavailable"
    );
    ensure!(source.len() <= 4096, "web settings exceed 4096 bytes");
    let document = strict_json::parse_object(source.as_bytes())?;
    let fields = document.as_map();
    ensure!(
        fields.len() == 3
            && fields.get("schema_version").and_then(Value::as_u64) == Some(1)
            && fields.get("product").and_then(Value::as_str) == Some(product.as_str()),
        "expected a matching version 1 web settings document"
    );
    let value = fields
        .get(PORT)
        .and_then(Value::as_i64)
        .filter(|value| (1024..=65535).contains(value))
        .ok_or_else(|| anyhow!("web settings require a port between 1024 and 65535"))?;
    Ok(Snapshot {
        fields: vec![Field {
            id: PORT.into(),
            label: "Loopback web port".into(),
            value: FieldValue::Integer(value),
            constraint: Constraint::Integer {
                min: 1024,
                max: 65535,
            },
            restart_required: true,
        }],
    })
}

pub(super) fn patch(product: Product, source: &str, changes: &[Change]) -> Result<String> {
    let snapshot = inspect(product, source)?;
    validate_changes(&snapshot, changes)?;
    let [change] = changes else {
        return Err(anyhow!("expected one web listener setting change"));
    };
    let FieldValue::Integer(port) = change.value else {
        return Err(anyhow!("invalid web listener port"));
    };
    if snapshot.fields[0].value == change.value {
        return Ok(source.to_owned());
    }
    let mut edited = source.to_owned();
    put_field(&mut edited, &[PORT], &Value::from(port))?;
    inspect(product, &edited)?;
    Ok(edited)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn updates_only_the_port_in_matching_product_settings() {
        for product in [Product::Workboard, Product::Skillstore] {
            let source = format!(
                "{{ \"listen_port\": 8765, \"schema_version\": 1, \"product\": \"{}\" }}\n",
                product.as_str()
            );
            let change = Change {
                field: PORT.into(),
                value: FieldValue::Integer(8767),
            };
            let edited = patch(product, &source, &[change]).unwrap();
            assert_eq!(edited, source.replace("8765", "8767"));
            assert_eq!(
                inspect(product, &edited).unwrap().fields[0].value,
                FieldValue::Integer(8767)
            );
            assert!(inspect(product, &source.replace(product.as_str(), "router")).is_err());
            assert!(inspect(product, &source.replace("\"listen_port\"", "\"registry\"")).is_err());
            assert!(inspect(product, &source.replace("8765", "80")).is_err());
        }
    }
}
