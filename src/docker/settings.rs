//! Local owner edits. Leave other products, comments and sibling grants intact.
use super::{Action, Enrollment, Report, Status, exact_id, unique_actions};
use anyhow::{Result, ensure};
use serde::Deserialize;
use toml_edit::{Array, ArrayOfTables, DocumentMut, Item, Table, value};

#[derive(Deserialize)]
pub(crate) struct Policy {
    pub docker: Option<Enrollment>,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Change {
    Observe { socket: String },
    Disable,
    Control { id: String, actions: Vec<Action> },
}

pub(crate) fn sockets() -> [String; 3] {
    let uid = crate::policy_edit::owner_uid();
    [
        format!("/run/user/{uid}/docker.sock"),
        "/run/docker.sock".into(),
        "/var/run/docker.sock".into(),
    ]
}

impl Change {
    pub(crate) fn needs_inventory(&self) -> bool {
        matches!(self, Self::Control {actions,..} if !actions.is_empty())
    }

    pub(crate) fn apply(&self, source: &str, report: Option<&Report>) -> Result<String> {
        let current = toml::from_str::<Policy>(source)?.docker;
        let mut doc = source.parse::<DocumentMut>()?;
        let table = doc
            .entry("docker")
            .or_insert(Item::Table(Table::new()))
            .as_table_mut()
            .ok_or_else(|| anyhow::anyhow!("Use Advanced for inline Docker policies."))?;
        match self {
            Self::Observe { socket } => {
                ensure!(sockets().contains(socket), "Choose a local Docker socket.");
                ensure!(
                    current
                        .as_ref()
                        .is_none_or(|d| !d.observe && d.control.is_empty()),
                    "Disable the current enrollment first."
                );
                table["socket"] = value(socket.as_str());
                table["observe"] = value(true);
            }
            Self::Disable => {
                ensure!(
                    current.is_some_and(|d| d.observe && d.control.is_empty()),
                    "Revoke all container grants first."
                );
                table["observe"] = value(false);
            }
            Self::Control { id, actions } => {
                ensure!(
                    current.is_some_and(|d| d.observe) && exact_id(id) && unique_actions(actions),
                    "Check observation, ID and actions."
                );
                let grants = table
                    .entry("control")
                    .or_insert(Item::ArrayOfTables(ArrayOfTables::new()))
                    .as_array_of_tables_mut()
                    .ok_or_else(|| anyhow::anyhow!("Use Advanced for inline Docker controls."))?;
                let index = grants
                    .iter()
                    .position(|g| g.get("id").and_then(Item::as_str) == Some(id));
                if actions.is_empty() {
                    grants.remove(index.ok_or_else(|| anyhow::anyhow!("No matching grant."))?);
                    if grants.is_empty() {
                        table.remove("control");
                    }
                } else {
                    ensure!(
                        report.is_some_and(|r| r.status == Status::Ready
                            && r.containers.iter().any(|c| c.id == *id)),
                        "Container no longer visible. Reload Docker settings."
                    );
                    let names = actions
                        .iter()
                        .map(|a| a.receipt_action().trim_start_matches("container_"))
                        .collect::<Array>();
                    if let Some(i) = index {
                        grants.get_mut(i).unwrap()["actions"] = value(names);
                    } else {
                        let mut grant = Table::new();
                        grant["id"] = value(id.as_str());
                        grant["actions"] = value(names);
                        grants.push(grant);
                    }
                }
            }
        }
        Ok(doc.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn observation_is_local_and_revocation_does_not_need_a_live_container() {
        let source =
            "id='local' # preserve\n[[resource]]\nid='service'\nkind='manager'\nport=7810\n";
        let enable = |socket: &str| {
            Change::Observe {
                socket: socket.into(),
            }
            .apply(source, None)
        };
        assert!(enable("tcp://other:2375").is_err());
        assert!(enable("/tmp/other.sock").is_err());
        let observed = enable("/run/docker.sock").unwrap();
        assert!(observed.starts_with(source));
        let id = "a".repeat(64);
        let sibling = "b".repeat(64);
        let grant = Change::Control {
            id: id.clone(),
            actions: vec![Action::Start],
        };
        assert!(grant.apply(&observed, None).is_err());
        let mut report = Report::unavailable(Status::Ready);
        report.containers.push(
            serde_json::from_value(serde_json::json!({
                "id": sibling, "name":"worker", "image_id":"example", "state":"running",
                "created_at":"2026-01-01T00:00:00Z", "revision":"c".repeat(64), "actions":[]
            }))
            .unwrap(),
        );
        assert!(grant.apply(&observed, Some(&report)).is_err());
        let first = Change::Control {
            id: sibling.clone(),
            actions: vec![Action::Stop],
        }
        .apply(&observed, Some(&report))
        .unwrap();
        report.containers[0].id = id.clone();
        let both = grant.apply(&first, Some(&report)).unwrap();
        assert!(Change::Disable.apply(&both, None).is_err());
        let next = Change::Control {
            id: id.clone(),
            actions: vec![Action::Restart],
        }
        .apply(&both, Some(&report))
        .unwrap();
        let parsed = toml::from_str::<Policy>(&next).unwrap().docker.unwrap();
        assert_eq!(parsed.control.len(), 2);
        assert_eq!(parsed.control[1].actions, [Action::Restart]);
        let revoke = |id| Change::Control {
            id,
            actions: vec![],
        };
        let one = revoke(id).apply(&next, None).unwrap();
        assert!(one.starts_with(source));
        assert_eq!(
            toml::from_str::<Policy>(&one)
                .unwrap()
                .docker
                .unwrap()
                .control[0]
                .id,
            sibling
        );
        let none = revoke(sibling).apply(&one, None).unwrap();
        let off = Change::Disable.apply(&none, None).unwrap();
        assert!(
            !toml::from_str::<Policy>(&off)
                .unwrap()
                .docker
                .unwrap()
                .observe
        );
    }
}
