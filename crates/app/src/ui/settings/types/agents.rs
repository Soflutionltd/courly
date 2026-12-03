//! Settings > AI assistants: what agents may do per account, the actions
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
    /// Account whose grants are shown one by one.
    pub expanded: Option<String>,
    /// Approval being carried out, so its buttons wait.
    pub deciding: Option<i64>,
}

impl AgentsState {
    pub fn apply(&mut self, ack: AgentAck) {
        self.ack = ack;
        self.loaded = true;
        self.error = None;
    }

    pub fn policy(&self, account_id: &str) -> Option<&AgentPolicyRow> {
        self.ack
            .policies
            .iter()
            .find(|policy| policy.account_id == account_id)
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
    Grant(String, AgentCapability),
}

#[derive(Debug, Clone)]
pub enum AgentsMsg {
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
    /// Show or hide one account's grants.
    Expand(String),
    Decide {
        approval_id: i64,
        approve: bool,
    },
    Refresh,
}

/// What an `agent.call` was for, so its answer is reported right.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentOp {
    Overview,
    SetPolicy,
    Decide { approve: bool },
}

impl AgentOp {
    pub fn of(params: &AgentParams) -> Self {
        match params {
            AgentParams::Overview => Self::Overview,
            AgentParams::SetPolicy { .. } => Self::SetPolicy,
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
}
