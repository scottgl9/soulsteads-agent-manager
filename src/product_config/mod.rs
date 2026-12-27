//! Product-owned, value-only adapters. File authority stays with the node helper.
mod acp;
mod computer;
mod forge;
mod gateway;
mod harness;
mod json_fields;
mod messaging;
mod router;
mod web_listener;
// Other adapters are added only after their product contracts are reviewed.
use crate::product_settings::{Change, Product, Snapshot, validate_changes, validate_snapshot};
use anyhow::{Result, ensure};

pub(crate) fn supported(product: Product) -> bool {
    matches!(
        product,
        Product::Router
            | Product::Harness
            | Product::Messaging
            | Product::Computer
            | Product::Forge
            | Product::Gateway
            | Product::Home
            | Product::Workboard
            | Product::Skillstore
            | Product::Acp
    )
}
pub(crate) fn inspect(product: Product, source: &str) -> Result<Snapshot> {
    let snapshot = match product {
        Product::Acp => acp::inspect(source)?,
        Product::Router => router::inspect(source)?,
        Product::Messaging => messaging::inspect(source)?,
        Product::Computer => computer::inspect(source)?,
        Product::Harness | Product::Home => harness::inspect(source)?,
        Product::Workboard | Product::Skillstore => web_listener::inspect(product, source)?,
        Product::Forge => forge::inspect(source)?,
        Product::Gateway => gateway::inspect(source)?,
        _ => anyhow::bail!("product settings adapter is unavailable"),
    };
    validate_snapshot(&snapshot)?;
    Ok(snapshot)
}
pub(crate) fn patch(
    product: Product,
    source: &str,
    changes: &[Change],
) -> Result<(String, Snapshot)> {
    let before = inspect(product, source)?;
    validate_changes(&before, changes)?;
    let output = match product {
        Product::Acp => acp::patch(source, changes)?,
        Product::Router => router::patch(source, changes)?,
        Product::Messaging => messaging::patch(source, changes)?,
        Product::Computer => computer::patch(source, changes)?,
        Product::Harness | Product::Home => harness::patch(source, changes)?,
        Product::Workboard | Product::Skillstore => web_listener::patch(product, source, changes)?,
        Product::Forge => forge::patch(source, changes)?,
        Product::Gateway => gateway::patch(source, changes)?,
        _ => anyhow::bail!("product settings adapter is unavailable"),
    };
    ensure!(
        output.len() <= 1024 * 1024 && output != source,
        "settings change must alter the document"
    );
    let after = inspect(product, &output)?;
    ensure!(
        before.fields.len() == after.fields.len(),
        "settings projection changed unexpectedly"
    );
    for field in &before.fields {
        let updated = after
            .fields
            .iter()
            .find(|item| item.id == field.id)
            .ok_or_else(|| anyhow::anyhow!("settings projection changed unexpectedly"))?;
        ensure!(
            updated.label == field.label
                && updated.constraint == field.constraint
                && updated.restart_required == field.restart_required,
            "settings contract changed unexpectedly"
        );
        let wanted = changes
            .iter()
            .find(|change| change.field == field.id)
            .map(|change| &change.value)
            .unwrap_or(&field.value);
        ensure!(
            &updated.value == wanted,
            "settings projection did not match the reviewed change"
        );
    }
    Ok((output, after))
}
