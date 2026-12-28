//! Host-only review and narrow application of a Messaging settings grant.
use crate::{node, policy_edit::RetainedPolicy, product_settings::Product};
use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, path::Path};
use toml::Value;

fn sha(text: &str) -> String {
    format!("{:x}", Sha256::digest(text.as_bytes()))
}
fn quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

pub(crate) fn run(
    node: &str,
    policy_path: &Path,
    settings_path: &Path,
    edit: bool,
    confirm: Option<&str>,
) -> Result<()> {
    let policy = RetainedPolicy::for_operation(policy_path, confirm.is_some())?;
    let settings = RetainedPolicy::backup(settings_path)?;
    ensure!(
        std::fs::canonicalize(policy_path)? != std::fs::canonicalize(settings_path)?,
        "Choose a Messaging settings file separate from the policy."
    );
    node::validate_plan(&policy.text, node)?;
    let snapshot = crate::product_config::inspect(Product::Messaging, &settings.text)?;
    crate::product_settings::validate_snapshot(&snapshot)?;
    let path = settings_path
        .to_str()
        .context("Use a UTF-8 Messaging settings path.")?;
    let mut expected: Value = toml::from_str(&policy.text)?;
    let root = expected
        .as_table_mut()
        .context("Expected a policy table.")?;
    let product = root
        .entry("product_config")
        .or_insert_with(|| Value::Table(Default::default()))
        .as_table_mut()
        .context("Expected a product_config table.")?;
    ensure!(
        !product.contains_key("messaging"),
        "Messaging settings are already enrolled; inspect the existing grant instead."
    );
    let mut grant = BTreeMap::new();
    grant.insert("path".to_string(), Value::String(path.to_string()));
    grant.insert("inspect".to_string(), Value::Boolean(true));
    grant.insert("edit".to_string(), Value::Boolean(edit));
    product.insert(
        "messaging".to_string(),
        Value::Table(grant.into_iter().collect()),
    );
    let quoted = serde_json::to_string(path)?;
    let mut staged = policy.text.clone();
    if !staged.ends_with('\n') {
        staged.push('\n');
    }
    staged.push_str(&format!(
        "\n[product_config.messaging]\npath = {quoted}\ninspect = true\nedit = {edit}\n"
    ));
    node::validate_plan(&staged, node)?;
    ensure!(
        toml::from_str::<Value>(&staged)? == expected,
        "The proposed policy has unexpected changes."
    );
    let policy_hash = sha(&policy.text);
    let settings_hash = sha(&settings.text);
    let review = sha(&serde_json::to_string(&(
        "messaging-settings-grant-v1",
        node,
        policy_path.to_str().context("Use a UTF-8 policy path.")?,
        path,
        edit,
        &policy_hash,
        &policy.revision_identity(),
        &settings_hash,
        &settings.revision_identity(),
    ))?);
    if let Some(confirmation) = confirm {
        ensure!(
            confirmation == review,
            "The reviewed policy, settings file or permissions changed. Preview again."
        );
        policy
            .replace(&staged, || settings.recheck())
            .context("Grant application was not confirmed; inspect the policy before retrying.")?;
        drop(policy);
        let saved = RetainedPolicy::backup(policy_path)
            .context("Grant may have been applied; inspect the policy before retrying.")?;
        ensure!(
            saved.text == staged && toml::from_str::<Value>(&saved.text)? == expected,
            "Policy update could not be verified; inspect it before retrying."
        );
        saved
            .recheck()
            .context("Grant may have been applied; inspect the policy before retrying.")?;
        settings.recheck().context(
            "Grant was applied, but settings changed before verification; inspect before retrying.",
        )?;
        println!(
            "Messaging settings grant applied on {node} and verified. Inspection: enabled; reviewed editing: {}.",
            if edit { "enabled" } else { "disabled" }
        );
    } else {
        policy.recheck()?;
        settings.recheck()?;
        println!(
            "Machine: {node}\nPolicy: {}\nMessaging settings: {path}\nInspection: enabled\nReviewed editing: {}\nSupported fields:",
            policy_path.display(),
            if edit { "enabled" } else { "disabled" }
        );
        for field in snapshot.fields {
            println!("- {}", field.label);
        }
        let exe = std::env::current_exe()?;
        let exe = exe.to_str().context("Use a UTF-8 executable path.")?;
        println!(
            "\nNo files changed. To apply exactly this reviewed grant on this host:\n  {} grant-messaging-settings {} {} {}{} --confirm {}",
            quote(exe),
            quote(node),
            quote(policy_path.to_str().context("Use a UTF-8 policy path.")?),
            quote(path),
            if edit { " --edit" } else { "" },
            review
        );
    }
    Ok(())
}
