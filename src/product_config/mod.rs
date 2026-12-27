//! Product-owned, value-only adapters. File authority stays with the node helper.
mod acp;
mod computer;
mod forge;
mod gateway;
mod harness;
mod messaging;
mod router;
mod web_listener;
// Other adapters are added only after their product contracts are reviewed.
use crate::{
    product_adapter,
    product_settings::{Change, Product, Snapshot},
};
use anyhow::Result;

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
    product_adapter::inspect(source, |source| project(product, source))
}
fn project(product: Product, source: &str) -> Result<Snapshot> {
    match product {
        Product::Acp => acp::inspect(source),
        Product::Router => router::inspect(source),
        Product::Messaging => messaging::inspect(source),
        Product::Computer => computer::inspect(source),
        Product::Harness | Product::Home => harness::inspect(source),
        Product::Workboard | Product::Skillstore => web_listener::inspect(product, source),
        Product::Forge => forge::inspect(source),
        Product::Gateway => gateway::inspect(source),
        _ => anyhow::bail!("product settings adapter is unavailable"),
    }
}
pub(crate) fn patch(
    product: Product,
    source: &str,
    changes: &[Change],
) -> Result<(String, Snapshot)> {
    product_adapter::patch(
        source,
        changes,
        |source| project(product, source),
        |source, changes| match product {
            Product::Acp => acp::patch(source, changes),
            Product::Router => router::patch(source, changes),
            Product::Messaging => messaging::patch(source, changes),
            Product::Computer => computer::patch(source, changes),
            Product::Harness | Product::Home => harness::patch(source, changes),
            Product::Workboard | Product::Skillstore => {
                web_listener::patch(product, source, changes)
            }
            Product::Forge => forge::patch(source, changes),
            Product::Gateway => gateway::patch(source, changes),
            _ => anyhow::bail!("product settings adapter is unavailable"),
        },
    )
}
