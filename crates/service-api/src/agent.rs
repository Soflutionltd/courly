//! Wire types for what AI agents may do (`agent.call`): the per-account
//! policy, the actions waiting for the user's approval, and the action log.
//!
//! The policy is a level per account (a preset) plus one grant per
//! capability. Picking a preset rewrites the grants; changing one grant by
//! hand makes the level `Custom`. The presets live here, next to the types,
//! so the Service enforcing them and the Settings screen showing them can
//! never disagree.

use serde::{Deserialize, Serialize};

use crate::notification::WithGeneration;

/// A group of tools an agent can be allowed, made to ask, or refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentCapability {
    /// Folders, conversations, messages, attachments, search, templates.
    Read,
    /// New drafts, reply and forward drafts. Nothing is sent.
    Draft,
    /// Move, archive, trash, read and star state, labels.
    Organize,
    /// New folders on the server.
    Folders,
    /// Attachments written to disk.
    SaveFiles,
}

impl AgentCapability {
    pub const ALL: [Self; 5] = [
        Self::Read,
        Self::Draft,
        Self::Organize,
        Self::Folders,
        Self::SaveFiles,
    ];
}

/// What an agent gets when it asks for a capability.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentGrant {
    /// Refused.
    Deny,
    /// Queued until the user approves it in Courly.
    Ask,
    /// Done at once.
    Allow,
}

/// A preset of grants, or `Custom` once a grant was changed by hand.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentLevel {
    /// The account is hidden from agents.
    Off,
    /// Reading only.
    ReadOnly,
    /// Reading and drafting; filing waits for the user's approval.
    Drafts,
    /// Reading, drafting and filing without asking.
    Organize,
    Custom,
}

impl AgentLevel {
    /// The presets, in the order Settings lists them.
    pub const PRESETS: [Self; 4] = [Self::Off, Self::ReadOnly, Self::Drafts, Self::Organize];

    /// What an account gets before the user chooses: agents read and
    /// draft, and every change to the mailbox waits for approval.
    pub const DEFAULT: Self = Self::Drafts;

    /// The grants of a preset; `None` for `Custom`.
    pub fn rights(self) -> Option<AgentRights> {
        use AgentGrant::{Allow, Ask, Deny};
        let (read, draft, organize, folders, save_files) = match self {
            Self::Off => (Deny, Deny, Deny, Deny, Deny),
            Self::ReadOnly => (Allow, Deny, Deny, Deny, Deny),
            Self::Drafts => (Allow, Allow, Ask, Ask, Ask),
            Self::Organize => (Allow, Allow, Allow, Allow, Allow),
            Self::Custom => return None,
        };
        Some(AgentRights {
            read,
            draft,
            organize,
            folders,
            save_files,
        })
    }

    /// The preset these grants match, or `Custom`.
    pub fn of(rights: &AgentRights) -> Self {
        Self::PRESETS
            .into_iter()
            .find(|level| level.rights().as_ref() == Some(rights))
            .unwrap_or(Self::Custom)
    }
}

/// One grant per capability.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct AgentRights {
    pub read: AgentGrant,
    pub draft: AgentGrant,
    pub organize: AgentGrant,
    pub folders: AgentGrant,
    pub save_files: AgentGrant,
}

impl Default for AgentRights {
    fn default() -> Self {
        AgentLevel::Drafts
            .rights()
            .unwrap_or(Self::uniform(AgentGrant::Deny))
    }
}

impl AgentRights {
    const fn uniform(grant: AgentGrant) -> Self {
        Self {
            read: grant,
            draft: grant,
            organize: grant,
            folders: grant,
            save_files: grant,
        }
    }

    pub fn get(&self, capability: AgentCapability) -> AgentGrant {
        match capability {
            AgentCapability::Read => self.read,
            AgentCapability::Draft => self.draft,
            AgentCapability::Organize => self.organize,
            AgentCapability::Folders => self.folders,
            AgentCapability::SaveFiles => self.save_files,
        }
    }

    pub fn set(&mut self, capability: AgentCapability, grant: AgentGrant) {
        let slot = match capability {
            AgentCapability::Read => &mut self.read,
            AgentCapability::Draft => &mut self.draft,
            AgentCapability::Organize => &mut self.organize,
            AgentCapability::Folders => &mut self.folders,
            AgentCapability::SaveFiles => &mut self.save_files,
        };
        *slot = grant;
    }

    /// The grants as enforced. Reading cannot wait for approval (an agent
    /// reads dozens of times per task), so `Ask` on reading means `Allow`.
    /// An account agents may not read is hidden from them, so nothing else
    /// is granted on it either.
    pub fn normalized(mut self) -> Self {
        match self.read {
            AgentGrant::Ask => self.read = AgentGrant::Allow,
            AgentGrant::Deny => return Self::uniform(AgentGrant::Deny),
            AgentGrant::Allow => {}
        }
        self
    }
}

/// What Settings asks of `agent.call`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum AgentParams {
    /// Policies, approvals and the recent log.
    Overview,
    /// Store an account's grants. The Service derives the level from them.
    SetPolicy {
        account_id: String,
        rights: AgentRights,
    },
    /// Approve (run it now) or refuse a waiting action.
    Decide { approval_id: i64, approve: bool },
}

/// One account's policy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentPolicyRow {
    pub account_id: String,
    pub email: String,
    pub level: AgentLevel,
    pub rights: AgentRights,
}

/// Where an action waiting for approval stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalStatus {
    Pending,
    /// Approved and being carried out.
    Running,
    /// Approved and carried out.
    Done,
    /// Approved, but carrying it out failed.
    Failed,
    Denied,
    /// Nobody decided within a day.
    Expired,
}

/// An action an agent asked for that needs the user's approval. The
/// description fields are filled by the Service for the user to decide on:
/// they name folders and quote subjects, which never reach the action log.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentApprovalRow {
    pub id: i64,
    /// Unix milliseconds.
    pub created_at: i64,
    /// The agent's name ("Cursor", "Claude Code").
    pub client: String,
    pub tool: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_email: Option<String>,
    /// Conversations, recipients or files the action touches.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub count: Option<u32>,
    /// Destination folder, label names, new folder name, directory.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    /// A few subjects, recipients or file names, for the user to recognize
    /// what is meant.
    #[serde(default)]
    pub items: Vec<String>,
    /// The tool's own option, such as `move`, `archive` or `trash`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub variant: Option<String>,
    pub status: ApprovalStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decided_at: Option<i64>,
    /// Why carrying it out failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// One agent tool call as the log keeps it: identifiers and counts, never
/// mail content.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentLogRow {
    pub id: i64,
    /// Unix milliseconds.
    pub created_at: i64,
    pub client: String,
    pub tool: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_id: Option<String>,
    pub summary: String,
    /// `ok`, `error`, `rate_limited`, `rejected`, `forbidden` or `pending`.
    pub outcome: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub duration_ms: i64,
}

/// Answer to every `agent.call`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentAck {
    pub policies: Vec<AgentPolicyRow>,
    /// Waiting actions first, then the latest decided ones.
    #[serde(default)]
    pub approvals: Vec<AgentApprovalRow>,
    /// Newest first.
    #[serde(default)]
    pub log: Vec<AgentLogRow>,
    /// After `Decide`: what became of the action.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decided: Option<ApprovalStatus>,
}

/// An agent asked for an action that waits for the user's approval.
/// Coalesced: only the latest count matters to the UI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentApprovalPending {
    /// Actions waiting, this one included.
    pub pending: u32,
    pub client: String,
    pub tool: String,
    /// Cross-respawn drop tag. Service emits 0; UI's reader task
    /// overwrites at enqueue with `current_generation()`.
    pub service_generation: u32,
}

impl WithGeneration for AgentApprovalPending {
    fn generation(&self) -> u32 {
        self.service_generation
    }
    fn set_generation(&mut self, generation: u32) {
        self.service_generation = generation;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_preset_is_recognized_from_its_grants_and_a_change_makes_it_custom() {
        for level in AgentLevel::PRESETS {
            let rights = level.rights().expect("preset");
            assert_eq!(AgentLevel::of(&rights), level);
        }
        let mut rights = AgentLevel::Drafts.rights().expect("preset");
        rights.set(AgentCapability::Organize, AgentGrant::Allow);
        assert_eq!(AgentLevel::of(&rights), AgentLevel::Custom);
        assert_eq!(AgentRights::default(), rights_of(AgentLevel::DEFAULT));
    }

    fn rights_of(level: AgentLevel) -> AgentRights {
        level.rights().expect("preset")
    }

    #[test]
    fn reading_never_waits_and_a_hidden_account_grants_nothing() {
        let mut rights = rights_of(AgentLevel::Organize);
        rights.read = AgentGrant::Ask;
        assert_eq!(rights.normalized().read, AgentGrant::Allow);
        rights.read = AgentGrant::Deny;
        let hidden = rights.normalized();
        for capability in AgentCapability::ALL {
            assert_eq!(hidden.get(capability), AgentGrant::Deny);
        }
    }

    #[test]
    fn operations_travel_tagged_by_name() {
        let params = AgentParams::Decide {
            approval_id: 7,
            approve: true,
        };
        let json = serde_json::to_value(&params).expect("serialize");
        assert_eq!(json["op"], "decide");
        let back: AgentParams = serde_json::from_value(json).expect("deserialize");
        assert_eq!(back, params);
        let rights = serde_json::to_value(rights_of(AgentLevel::Drafts)).expect("rights");
        assert_eq!(rights["organize"], "ask");
    }
}
