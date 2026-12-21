//! What agents may do on each account, checked before every tool runs.
//!
//! Each tool belongs to one capability (`catalog::ToolSpec::capability`).
//! The account's grant for it decides: `Allow` runs the tool, `Ask` holds
//! the call for the user's approval (`approvals.rs`), `Deny` refuses it.
//! An account whose reading is denied is hidden: list tools leave it out
//! and calls naming it are refused, so an agent cannot even learn its
//! folders. Tools that name no account read across every visible one.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use db::db::queries_extra::agent::{list_agent_accounts, list_agent_policies};
use service_api::{AgentCapability, AgentGrant, AgentRights};

use crate::boot::BootSharedState;

/// Told to an agent refused by the policy, so it explains rather than
/// retries.
const WHERE_TO_CHANGE: &str =
    "The user can change what AI assistants may do in Courly: Settings > AI.";

/// The grants in force for this call.
pub(crate) struct Access {
    /// Grants per account, normalized. Accounts missing here get the
    /// default preset.
    rights: HashMap<String, AgentRights>,
    hidden: HashSet<String>,
    accounts: Vec<String>,
    trusted: HashSet<String>,
    pub(super) access_id: Option<String>,
}

/// What the gate decided.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Gate {
    Run,
    Hold,
    Forbidden(String),
}

/// Every capability denied: what an unreadable stored row means.
const NOTHING: AgentRights = AgentRights {
    read: AgentGrant::Deny,
    draft: AgentGrant::Deny,
    send: AgentGrant::Deny,
    organize: AgentGrant::Deny,
    folders: AgentGrant::Deny,
    save_files: AgentGrant::Deny,
    automate: AgentGrant::Deny,
    calendar: AgentGrant::Deny,
};

/// Old builds see only the ordinary grants. An installation ID is never a display name.
#[derive(Default, serde::Serialize, serde::Deserialize)]
pub(super) struct StoredPolicy {
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub assistants: std::collections::BTreeMap<String, service_api::AssistantPolicy>,
    #[serde(flatten)]
    pub base: AgentRights,
}

impl StoredPolicy {
    pub fn parse(json: &str) -> Self {
        serde_json::from_str(json).unwrap_or_else(|_| {
            log::warn!("agent policy: stored grants unreadable, account hidden");
            Self {
                base: NOTHING,
                ..Self::default()
            }
        })
    }

    fn resolve(&self, individual: Option<&str>) -> (AgentRights, bool) {
        individual
            .and_then(|id| self.assistants.get(id))
            .map_or((self.base.normalized(), false), |scope| {
                (scope.effective(), scope.trusted)
            })
    }
}

#[cfg(test)]
fn parse_rights(json: &str) -> AgentRights {
    StoredPolicy::parse(json).base
}

pub(super) fn individual_id(
    boot_state: &Arc<BootSharedState>,
    id: &str,
) -> Result<Option<String>, String> {
    let (accesses, _) = boot_state.mcp().accesses.list();
    let access = accesses
        .iter()
        .find(|item| item.id == id)
        .ok_or_else(|| "This assistant access is no longer active.".to_string())?;
    Ok(access.is_individual().then(|| access.id.clone()))
}

impl Access {
    pub(crate) fn new(accounts: Vec<String>, stored: Vec<(String, AgentRights)>) -> Self {
        let rights: HashMap<String, AgentRights> = stored
            .into_iter()
            .map(|(account_id, rights)| (account_id, rights.normalized()))
            .collect();
        let hidden = accounts
            .iter()
            .filter(|id| {
                rights
                    .get(*id)
                    .is_some_and(|rights| rights.read == AgentGrant::Deny)
            })
            .cloned()
            .collect();
        Self {
            rights,
            hidden,
            trusted: HashSet::new(),
            access_id: None,
            accounts,
        }
    }

    pub(super) fn is_trusted(&self, account: Option<&str>) -> bool {
        account.is_some_and(|id| {
            self.trusted.contains(id) && self.accounts.iter().any(|known| known == id)
        })
    }

    pub(crate) fn rights(&self, account_id: &str) -> AgentRights {
        self.rights
            .get(account_id)
            .copied()
            .unwrap_or_default()
            .normalized()
    }

    pub(crate) fn is_hidden(&self, account_id: &str) -> bool {
        self.hidden.contains(account_id)
    }

    /// Whether some account is hidden, so cross-account reads must name
    /// the visible ones instead of reading everything.
    pub(crate) fn hides_any(&self) -> bool {
        !self.hidden.is_empty()
    }

    pub(crate) fn hidden(&self) -> Vec<String> {
        self.hidden.iter().cloned().collect()
    }

    pub(crate) fn visible(&self) -> Vec<String> {
        self.accounts
            .iter()
            .filter(|id| !self.hidden.contains(*id))
            .cloned()
            .collect()
    }

    /// Decide on a call of a tool of `capability`, naming `account_id` or
    /// no account.
    pub(crate) fn gate(&self, capability: AgentCapability, account_id: Option<&str>) -> Gate {
        let Some(account_id) = account_id else {
            // Only reading tools name no account; they read the visible
            // accounts, so they need at least one.
            let all_hidden = !self.accounts.is_empty() && self.hidden.len() == self.accounts.len();
            return if all_hidden {
                Gate::Forbidden(format!(
                    "No mail account is shared with AI assistants. {WHERE_TO_CHANGE}"
                ))
            } else {
                Gate::Run
            };
        };
        if self.is_hidden(account_id) {
            return Gate::Forbidden(format!(
                "Account \"{account_id}\" is not shared with AI assistants. {WHERE_TO_CHANGE}"
            ));
        }
        match self.rights(account_id).get(capability) {
            AgentGrant::Allow => Gate::Run,
            AgentGrant::Ask => Gate::Hold,
            AgentGrant::Deny => Gate::Forbidden(format!(
                "This action is not allowed on this account. {WHERE_TO_CHANGE}"
            )),
        }
    }
}

/// Read the grants of every account.
pub(crate) async fn load(
    boot_state: &Arc<BootSharedState>,
    access_id: Option<&str>,
) -> Result<Access, String> {
    let individual = access_id
        .map(|id| individual_id(boot_state, id))
        .transpose()?
        .flatten();
    let authenticated = access_id.map(str::to_owned);
    let read_db = boot_state
        .read_db_state()
        .ok_or_else(|| "Courly is still starting. Retry in a few seconds.".to_string())?;
    read_db
        .with_read(move |conn| {
            let accounts = list_agent_accounts(conn)?
                .into_iter()
                .map(|account| account.id)
                .collect();
            let mut trusted = HashSet::new();
            let stored = list_agent_policies(conn)?
                .into_iter()
                .map(|(id, json)| {
                    let (rights, trust) = StoredPolicy::parse(&json).resolve(individual.as_deref());
                    if trust {
                        trusted.insert(id.clone());
                    }
                    (id, rights)
                })
                .collect();
            let mut access = Access::new(accounts, stored);
            access.trusted = trusted;
            access.access_id = authenticated;
            Ok(access)
        })
        .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use service_api::AgentLevel;

    fn preset(level: AgentLevel) -> AgentRights {
        level.rights().expect("preset")
    }

    fn access() -> Access {
        Access::new(
            vec!["work".into(), "home".into(), "fresh".into()],
            vec![
                ("work".into(), preset(AgentLevel::Organize)),
                ("home".into(), preset(AgentLevel::Off)),
            ],
        )
    }

    #[test]
    fn each_grant_decides_the_call() {
        let access = access();
        assert_eq!(
            access.gate(AgentCapability::Organize, Some("work")),
            Gate::Run
        );
        // No stored row: the default preset holds filing for approval.
        assert_eq!(
            access.gate(AgentCapability::Organize, Some("fresh")),
            Gate::Hold
        );
        assert_eq!(
            access.gate(AgentCapability::Draft, Some("fresh")),
            Gate::Run
        );
        assert!(matches!(
            access.gate(AgentCapability::Read, Some("home")),
            Gate::Forbidden(_)
        ));
    }

    #[test]
    fn a_hidden_account_is_left_out_of_cross_account_reads() {
        let access = access();
        assert!(access.hides_any());
        assert_eq!(access.visible(), ["work", "fresh"]);
        assert_eq!(access.gate(AgentCapability::Read, None), Gate::Run);
        let all_hidden = Access::new(
            vec!["home".into()],
            vec![("home".into(), preset(AgentLevel::Off))],
        );
        assert!(matches!(
            all_hidden.gate(AgentCapability::Read, None),
            Gate::Forbidden(_)
        ));
    }

    #[test]
    fn trust_is_opt_in_and_bound_to_one_installation_and_mailbox() {
        let rights = preset(AgentLevel::ReadOnly);
        let mut stored =
            StoredPolicy::parse(&serde_json::to_string(&rights).expect("serialize legacy grants"));
        assert_eq!(stored.resolve(Some("a")), (rights, false));
        stored.assistants.insert(
            "a".into(),
            service_api::AssistantPolicy {
                rights,
                trusted: true,
            },
        );
        let saved = serde_json::to_string(&stored).expect("serialize scoped grants");
        assert_eq!(
            serde_json::from_str::<AgentRights>(&saved).expect("read old format"),
            rights
        );
        let mut roundtrip = StoredPolicy::parse(&saved);
        assert_eq!(roundtrip.resolve(None), (rights, false));
        assert_eq!(roundtrip.resolve(Some("b")), (rights, false));
        assert_eq!(
            roundtrip.resolve(Some("a")),
            (AgentRights::uniform(AgentGrant::Allow), true)
        );
        roundtrip
            .assistants
            .get_mut("a")
            .expect("saved access")
            .trusted = false;
        assert_eq!(roundtrip.resolve(Some("a")), (rights, false));
        let mut scope = access();
        scope.trusted.insert("work".into());
        assert!(scope.is_trusted(Some("work")));
        assert!(!scope.is_trusted(Some("fresh")));
        assert!(!scope.is_trusted(None));
    }

    #[test]
    fn unreadable_grants_fail_closed() {
        assert_eq!(parse_rights("not json"), preset(AgentLevel::Off));
    }
}
