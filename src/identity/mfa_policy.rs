//! Installation policy lives with the private owner account, outside enrollment
//! records. A new generation invalidates sessions, including old product grants.
use super::{Binding, Error, Result, Role};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use uuid::Uuid;

#[derive(Clone, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Policy {
    pub owner: bool,
    pub roles: BTreeSet<Role>,
    pub applications: BTreeSet<String>,
    pub administrators: BTreeSet<Uuid>,
    pub purchase_approvers: BTreeSet<Uuid>,
}

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct State {
    pub revision: Uuid,
    pub policy: Policy,
}

impl State {
    pub fn tag(&self, provider: String) -> String {
        if self.revision.is_nil() {
            return provider;
        }
        use sha2::{Digest, Sha256};
        format!(
            "{:x}",
            Sha256::digest(format!("{provider}/{}", self.revision))
        )
    }
}

impl Policy {
    pub fn validate(&self) -> Result<()> {
        if self.applications.len() > 128
            || self.applications.iter().any(|a| !super::name(a))
            || self.administrators.len() > 1000
            || self.purchase_approvers.len() > 1000
            || self
                .administrators
                .union(&self.purchase_approvers)
                .any(Uuid::is_nil)
        {
            return Err(Error::Invalid);
        }
        Ok(())
    }

    pub fn required(&self, account: &str, grants: &[Binding]) -> Result<bool> {
        let id = Uuid::parse_str(account).map_err(|_| Error::Unavailable)?;
        Ok(self.administrators.contains(&id)
            || self.purchase_approvers.contains(&id)
            || grants.iter().filter(|g| g.account == account).any(|g| {
                g.role_mfa
                    || self.roles.contains(&g.role)
                    || (g.role == Role::Member
                        && g.scope
                            .strip_prefix("app:")
                            .is_some_and(|a| self.applications.contains(a)))
            }))
    }
}

#[derive(clap::Args)]
pub(crate) struct Args {
    /// Inspect the active policy or replace it with all supplied targets.
    root: std::path::PathBuf,
    #[arg(long, conflicts_with = "clear")]
    owner: bool,
    #[arg(long, value_enum, conflicts_with = "clear")]
    role: Vec<Role>,
    #[arg(long, conflicts_with = "clear")]
    application: Vec<String>,
    /// Immutable Manager account ID. This grants no product rights.
    #[arg(long, conflicts_with = "clear")]
    administrator: Vec<Uuid>,
    /// Immutable Manager account ID. This grants no purchase rights.
    #[arg(long, conflicts_with = "clear")]
    purchase_approver: Vec<Uuid>,
    /// Remove policy requirements. Existing enrollments still apply.
    #[arg(long)]
    clear: bool,
}

pub(crate) async fn run(args: Args) -> anyhow::Result<()> {
    let root = args.root.canonicalize()?;
    crate::owner::private_root(&root)?;
    let old =
        crate::owner::mfa_state(&root).map_err(|_| anyhow::anyhow!("owner account unavailable"))?;
    let policy = Policy {
        owner: args.owner,
        roles: args.role.into_iter().collect(),
        applications: args.application.into_iter().collect(),
        administrators: args.administrator.into_iter().collect(),
        purchase_approvers: args.purchase_approver.into_iter().collect(),
    };
    let result = if args.clear || policy != Policy::default() {
        if !policy.applications.is_empty()
            || !policy.administrators.is_empty()
            || !policy.purchase_approvers.is_empty()
            || !policy.roles.is_empty()
        {
            super::Service::configured(&root)?
                .ok_or_else(|| anyhow::anyhow!("configure team access first"))?
                .validate_policy(&policy)
                .await
                .map_err(|_| {
                    anyhow::anyhow!("check the application and account IDs and identity store")
                })?;
        }
        crate::owner::save_mfa_policy(&root, None, old.revision, policy).map_err(|_| {
            anyhow::anyhow!("could not change the MFA policy, check the current settings")
        })?
    } else {
        old
    };
    println!("{}", serde_json::to_string(&result)?);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roles_apply_only_to_the_assigned_account_and_any_matching_grant_wins() {
        let id = Uuid::new_v4().to_string();
        let other = Uuid::new_v4().to_string();
        let binding = |role, scope: &str| Binding {
            id: Uuid::new_v4().to_string(),
            account: id.clone(),
            team: "alpha".into(),
            scope: scope.into(),
            role,
            policy: String::new(),
            product_role: None,
            directory_rule: None,
            role_mfa: false,
        };
        let grants = [
            binding(Role::Viewer, "local/unit"),
            binding(Role::Operator, "local/second"),
            binding(Role::Member, "app:gateway"),
        ];
        let mut policy = Policy::default();
        assert!(!policy.required(&id, &grants).unwrap());
        policy.roles.insert(Role::Operator);
        assert!(policy.required(&id, &grants).unwrap());
        assert!(!policy.required(&other, &grants).unwrap());
        assert!(!policy.required(&id, &grants[..1]).unwrap());
        policy.roles.clear();
        policy.applications.insert("board".into());
        assert!(!policy.required(&id, &grants).unwrap());
        policy.applications.insert("gateway".into());
        assert!(policy.required(&id, &grants).unwrap());
        policy.applications.clear();
        policy
            .purchase_approvers
            .insert(Uuid::parse_str(&id).unwrap());
        assert!(policy.required(&id, &grants).unwrap());
        assert!(!policy.required(&other, &grants).unwrap());
        policy
            .administrators
            .insert(Uuid::parse_str(&other).unwrap());
        assert!(policy.required(&other, &grants).unwrap());
    }

    #[test]
    fn changing_policy_does_not_resurrect_a_previous_session() {
        let original = State::default().tag("provider".into());
        assert_eq!(original, "provider");
        let reset = State {
            revision: Uuid::new_v4(),
            policy: Policy::default(),
        };
        assert_ne!(reset.tag("provider".into()), original);
        assert_ne!(reset.tag("provider".into()), reset.tag("other".into()));
    }
}
