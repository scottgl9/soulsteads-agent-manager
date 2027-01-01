//! Only the exact local resource selected by a current assignment can be inspected.
//! Re-reading the policy before dispatch also detects in-place edits and replacements.
use super::{Action, Item, Kind, Outcome, Resource, parse_policy};
use crate::{settings, transport::Fleet};
use anyhow::{Result, ensure};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{fs::File, path::Path};

#[derive(Serialize)]
pub(crate) struct Target {
    scope: String,
    kind: Kind,
    pub control: bool,
    pub policy: String,
}

fn fingerprint(path: &Path, text: &str) -> String {
    let mut hash = Sha256::new();
    hash.update(path.as_os_str().as_encoded_bytes());
    hash.update([0]);
    hash.update(text.as_bytes());
    format!("{:x}", hash.finalize())
}

fn describe(node: &str, resource: &Resource, policy: String) -> Target {
    Target {
        scope: format!("{node}/{}", resource.id),
        kind: resource.kind,
        control: resource.control && resource.unit.is_some(),
        policy,
    }
}

/// Owner only. Reading a policy does not start probes or open a remote transport.
pub(crate) fn targets(fleet: &Fleet) -> Vec<Target> {
    let mut targets = Vec::new();
    for machine in &fleet.machine {
        if let Some(path) = &machine.local
            && let Ok(text) = settings::read_private(path)
            && let Ok(policy) = parse_policy(&text, &machine.id)
        {
            let stamp = fingerprint(path, &text);
            targets.extend(
                policy
                    .resource
                    .iter()
                    .map(|r| describe(&machine.id, r, stamp.clone())),
            );
        }
    }
    targets
}

pub(crate) struct Selected<'a> {
    path: &'a Path,
    text: String,
    resource: Resource,
    pub target: Target,
    _lock: Option<File>,
}

pub(crate) fn select<'a>(fleet: &'a Fleet, scope: &str, lock: bool) -> Result<Selected<'a>> {
    let (node, id) = scope
        .split_once('/')
        .ok_or_else(|| anyhow::anyhow!("unknown scope"))?;
    let path = fleet
        .machine
        .iter()
        .find(|m| m.id == node)
        .and_then(|m| m.local.as_deref())
        .ok_or_else(|| anyhow::anyhow!("local resource unavailable"))?;
    let guard = if lock {
        let file = super::open_regular_file(path, "node policy")?;
        file.try_lock()?;
        Some(file)
    } else {
        None
    };
    let text = settings::read_private(path)?;
    let policy = parse_policy(&text, node)?;
    let resource = policy
        .resource
        .into_iter()
        .find(|r| r.id == id)
        .ok_or_else(|| anyhow::anyhow!("unknown resource"))?;
    let target = describe(node, &resource, fingerprint(path, &text));
    Ok(Selected {
        path,
        text,
        resource,
        target,
        _lock: guard,
    })
}

pub(crate) fn target(fleet: &Fleet, scope: &str) -> Result<Target> {
    Ok(select(fleet, scope, false)?.target)
}

impl Selected<'_> {
    pub async fn inspect(&self) -> Item {
        self.resource.inspect(&self.text).await
    }
    pub fn current(&self) -> Result<()> {
        ensure!(
            settings::read_private(self.path)? == self.text,
            "policy changed"
        );
        Ok(())
    }
    pub async fn control(&self, item: &Item, action: Action, revision: &str) -> Outcome {
        if self._lock.is_none()
            || !self.target.control
            || action == Action::Check
            || item.id != self.resource.id
            || !item.actions.contains(&action)
            || item.revision != revision
            || self.current().is_err()
        {
            return Outcome::Refused;
        }
        self.resource.execute(item, action).await
    }
}
