use crate::{
    config_cli::{Decision, StorageArgs},
    config_store::Store,
    node::product_config::{Operation, Outcome},
    paths::ManagerPaths,
    product_settings::Product,
    transport::Machine,
    vault,
};
use anyhow::{Result, ensure};
use sha2::{Digest, Sha256};

async fn operation(
    paths: &ManagerPaths,
    machine: Option<&Machine>,
    product: Product,
    request: Operation,
) -> Result<Outcome> {
    if let Some(machine) = machine {
        let vault = vault::Vault::configured(paths)?;
        machine
            .product_config(paths, vault::Access::new(&vault, None), product, request)
            .await
    } else {
        crate::manager_preferences::run(paths.state(), request)
    }
}
fn emit<T: serde::Serialize>(value: &T) -> Result<()> {
    println!("{}", serde_json::to_string_pretty(value)?);
    Ok(())
}
pub(crate) async fn run(
    paths: &ManagerPaths,
    machine: Option<&Machine>,
    node: &str,
    product: Product,
    args: &StorageArgs,
) -> Result<()> {
    let store = Store::new(
        paths.state(),
        product,
        if node == "@manager" { "local" } else { node },
    )?;
    let Outcome::Inspected {
        revision,
        snapshot,
        editable,
    } = operation(paths, machine, product, Operation::Inspect).await?
    else {
        anyhow::bail!("invalid settings response")
    };
    // Validate host access and discover the product before asking for a password.
    let Some(intent) = args.request_for(product)? else {
        let status = store.status(&snapshot).await?;
        if args.json {
            emit(&status)?;
        } else {
            println!("{}", crate::config_cli::status_text(&status));
        }
        return Ok(());
    };
    let plan = store.preview(&snapshot, &intent).await?;
    let host_review = if plan.changes.is_empty() {
        None
    } else {
        ensure!(editable, "host settings permit inspection only");
        match operation(
            paths,
            machine,
            product,
            Operation::Preview {
                revision: revision.clone(),
                changes: plan.changes.clone(),
            },
        )
        .await?
        {
            Outcome::Previewed { review, .. } => Some(review),
            _ => anyhow::bail!("invalid host review"),
        }
    };
    let bound = format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&(
            "manager-storage-review-v1",
            node,
            product,
            &revision,
            &plan.confirmation,
            &host_review
        ))?)
    );
    let mut shown = plan.clone();
    shown.confirmation.clone_from(&bound);
    let context = format!("Product {product} · Machine {node}");
    if let Decision::Report(report) = args.decision(&shown, &context)? {
        println!("{report}");
        return Ok(());
    }
    let attempt = uuid::Uuid::new_v4();
    let audit_node = if node == "@manager" {
        "manager-self"
    } else {
        node
    };
    crate::product_config_audit::record(
        paths.state(),
        attempt,
        audit_node,
        product,
        &bound,
        "cli",
        "requested",
    )?;
    let result = async {
        let Outcome::Inspected { revision: now, .. } =
            operation(paths, machine, product, Operation::Inspect).await?
        else {
            anyhow::bail!("invalid settings response")
        };
        ensure!(now == revision, "settings changed");
        let committed = store.commit(&snapshot, &intent, &plan.confirmation).await?;
        ensure!(committed == plan, "storage review changed");
        let expected_revision = if let Some(review) = host_review {
            match operation(
                paths,
                machine,
                product,
                Operation::Apply {
                    review,
                    changes: plan.changes,
                },
            )
            .await?
            {
                Outcome::Applied { revision, .. } => revision,
                _ => anyhow::bail!("host settings unconfirmed"),
            }
        } else {
            revision
        };
        let Outcome::Inspected {
            revision: observed,
            snapshot: next,
            ..
        } = operation(paths, machine, product, Operation::Inspect).await?
        else {
            anyhow::bail!("invalid settings readback")
        };
        ensure!(
            observed == expected_revision,
            "settings changed after storage commit"
        );
        Ok::<_, anyhow::Error>(store.status(&next).await?)
    }
    .await;
    let outcome = if result.is_ok() {
        "applied"
    } else {
        "unconfirmed"
    };
    crate::product_config_audit::record(
        paths.state(),
        attempt,
        audit_node,
        product,
        &bound,
        "cli",
        outcome,
    )
    .map_err(|_| {
        anyhow::anyhow!(
            "audit completion failed; inspect storage and host settings before retrying"
        )
    })?;
    let status = result.map_err(|_| {
        anyhow::anyhow!(
            "storage or host settings may have changed; inspect both copies before retrying"
        )
    })?;
    if args.json {
        emit(&status)?;
    } else {
        println!("{}", crate::config_cli::status_text(&status));
    }
    Ok(())
}
