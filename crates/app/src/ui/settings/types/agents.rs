//! Settings > AI: what agents may do per account, the actions
//! waiting for the user's approval, and the action log. The Service owns
//! all of it; this state is the last `agent.call` answer plus which menu is
//! open.

use service_api::{
    AgentAck, AgentApprovalRow, AgentCapability, AgentGrant, AgentLevel, AgentParams,
    AgentPolicyRow, ApprovalStatus,
};

/// The last answer from the Service, and what the screen has open.
#[derive(Debug, Clone, Default)]
pub struct AgentsState {
    pub ack: AgentAck,
    pub loaded: bool,
    pub error: Option<String>,
    pub menu: Option<AgentMenu>,
    pub page: AssistantPage,
    pub mailbox: Option<String>,
    pub access: Option<String>,
    pub confirming: Option<(String, String)>,
    pub saving: bool,
    /// Approval being carried out, so its buttons wait.
    pub deciding: Option<i64>,
    /// Number of the last `agent.call` sent. Every answer carries the
    /// whole state, so one that arrives after a later one is stale.
    pub issued: u64,
    /// Number of the call whose answer is shown.
    pub shown: u64,
}

impl AgentsState {
    /// Number the next `agent.call`.
    pub fn next_call(&mut self) -> u64 {
        self.issued += 1;
        self.issued
    }

    pub fn apply(&mut self, ack: AgentAck) {
        self.ack = ack;
        self.loaded = true;
        self.error = None;
    }

    /// Show the answer to call `seq`, unless a later call's answer is
    /// already shown.
    pub fn apply_answer(&mut self, seq: u64, ack: AgentAck) {
        if seq < self.shown {
            return;
        }
        self.shown = seq;
        self.apply(ack);
    }

    pub fn policy(&self, account_id: &str) -> Option<&AgentPolicyRow> {
        self.ack
            .policies
            .iter()
            .find(|policy| policy.account_id == account_id)
    }

    pub fn scoped(&self, row: &AgentPolicyRow) -> service_api::AssistantPolicy {
        self.access
            .as_ref()
            .and_then(|id| row.assistants.get(id))
            .copied()
            .unwrap_or(service_api::AssistantPolicy {
                rights: row.rights,
                trusted: false,
            })
    }

    pub fn waiting(&self) -> impl Iterator<Item = &AgentApprovalRow> {
        self.ack.approvals.iter().filter(|row| {
            matches!(
                row.status,
                ApprovalStatus::Pending | ApprovalStatus::Running
            )
        })
    }

    pub fn decided(&self) -> impl Iterator<Item = &AgentApprovalRow> {
        self.ack.approvals.iter().filter(|row| {
            !matches!(
                row.status,
                ApprovalStatus::Pending | ApprovalStatus::Running
            )
        })
    }
}

/// Which dropdown is open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgentMenu {
    Level(String),
    Mailbox,
    Assistant,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum AssistantPage {
    #[default]
    Permissions,
    Connections,
    Requests,
    Activity,
}

#[derive(Debug, Clone)]
pub enum AgentsMsg {
    Page(AssistantPage),
    Mailbox(String),
    Assistant(String),
    Trust(String, bool),
    ConfirmTrust(String, String),
    CancelTrust,
    AllowAll(String),
    Inherit(String),
    SetLevel {
        account_id: String,
        level: AgentLevel,
    },
    SetGrant {
        account_id: String,
        capability: AgentCapability,
        grant: AgentGrant,
    },
    ToggleMenu(AgentMenu),
    Decide {
        approval_id: i64,
        approve: bool,
    },
    Undo(i64),
    Refresh,
}

/// What an `agent.call` was for, so its answer is reported right.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentOp {
    Undo,
    Overview,
    SetPolicy,
    Decide { approve: bool },
}

impl AgentOp {
    pub fn of(params: &AgentParams) -> Self {
        match params {
            AgentParams::Undo { .. } => Self::Undo,
            AgentParams::Overview => Self::Overview,
            AgentParams::SetPolicy { .. } | AgentParams::SetAssistantPolicy { .. } => {
                Self::SetPolicy
            }
            AgentParams::Decide { approve, .. } => Self::Decide { approve: *approve },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approval(id: i64, status: ApprovalStatus) -> AgentApprovalRow {
        AgentApprovalRow {
            id,
            created_at: 0,
            client: "Cursor".into(),
            tool: "move_messages".into(),
            account_email: None,
            count: None,
            target: None,
            items: Vec::new(),
            body: None,
            variant: None,
            status,
            decided_at: None,
            error: None,
        }
    }

    #[test]
    fn waiting_and_decided_approvals_are_told_apart() {
        let mut state = AgentsState::default();
        state.apply(AgentAck {
            approvals: vec![
                approval(1, ApprovalStatus::Pending),
                approval(2, ApprovalStatus::Running),
                approval(3, ApprovalStatus::Done),
            ],
            ..AgentAck::default()
        });
        assert_eq!(state.waiting().count(), 2);
        assert_eq!(state.decided().map(|row| row.id).collect::<Vec<_>>(), [3]);
        assert!(state.loaded);
    }

    #[test]
    fn a_late_answer_does_not_replace_a_newer_one() {
        let mut state = AgentsState::default();
        let first = state.next_call();
        let second = state.next_call();
        state.apply_answer(
            second,
            AgentAck {
                approvals: vec![approval(2, ApprovalStatus::Denied)],
                ..AgentAck::default()
            },
        );
        state.apply_answer(
            first,
            AgentAck {
                approvals: vec![approval(2, ApprovalStatus::Pending)],
                ..AgentAck::default()
            },
        );
        assert_eq!(state.waiting().count(), 0, "the stale answer was dropped");
    }
}
