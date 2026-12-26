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
    /// Mail sent in the user's name.
    Send,
    /// Standing changes: mail rules, the automatic reply, leaving mailing
    /// lists.
    Automate,
    /// Events added to the user's calendars and answers to invitations.
    /// Reading the calendar is `Read`.
    Calendar,
}

impl AgentCapability {
    pub const ALL: [Self; 8] = [
        Self::Read,
        Self::Draft,
        Self::Send,
        Self::Organize,
        Self::Folders,
        Self::SaveFiles,
        Self::Automate,
        Self::Calendar,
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
    /// Reading and drafting; filing and sending wait for the user's
    /// approval.
    Drafts,
    /// Reading, drafting and filing without asking; sending waits for the
    /// user's approval.
    Organize,
    Custom,
}

impl AgentLevel {
    /// The presets, in the order Settings lists them.
    pub const PRESETS: [Self; 4] = [Self::Off, Self::ReadOnly, Self::Drafts, Self::Organize];

    /// What an account gets before the user chooses: agents read and
    /// draft, and every change to the mailbox and every send waits for
    /// approval.
    pub const DEFAULT: Self = Self::Drafts;

    /// The grants of a preset; `None` for `Custom`.
    pub fn rights(self) -> Option<AgentRights> {
        use AgentGrant::{Allow, Ask, Deny};
        // No preset sends, automates or commits the user's time without
        // asking: sending in the user's name, standing changes (rules,
        // automatic reply, leaving a list) and the calendar (an answer
        // reaches the organizer) are allowed only by changing that grant by
        // hand.
        let (read, draft, send, organize, folders, save_files, automate, calendar) = match self {
            Self::Off => (Deny, Deny, Deny, Deny, Deny, Deny, Deny, Deny),
            Self::ReadOnly => (Allow, Deny, Deny, Deny, Deny, Deny, Deny, Deny),
            Self::Drafts => (Allow, Allow, Ask, Ask, Ask, Ask, Ask, Ask),
            Self::Organize => (Allow, Allow, Ask, Allow, Allow, Allow, Ask, Ask),
            Self::Custom => return None,
        };
        Some(AgentRights {
            read,
            draft,
            send,
            organize,
            folders,
            save_files,
            automate,
            calendar,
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
#[serde(from = "StoredRights")]
pub struct AgentRights {
    pub read: AgentGrant,
    pub draft: AgentGrant,
    pub send: AgentGrant,
    pub organize: AgentGrant,
    pub folders: AgentGrant,
    pub save_files: AgentGrant,
    pub automate: AgentGrant,
    pub calendar: AgentGrant,
}

/// Grants as stored. Rows written before sending, automating or the
/// calendar existed have no `send`, `automate` or `calendar`: none is ever
/// `Allow` then. An account
/// agents could draft on asks first, one they could not draft on refuses.
#[derive(Deserialize)]
struct StoredRights {
    read: AgentGrant,
    draft: AgentGrant,
    #[serde(default)]
    send: Option<AgentGrant>,
    organize: AgentGrant,
    folders: AgentGrant,
    save_files: AgentGrant,
    #[serde(default)]
    automate: Option<AgentGrant>,
    #[serde(default)]
    calendar: Option<AgentGrant>,
}

impl From<StoredRights> for AgentRights {
    fn from(stored: StoredRights) -> Self {
        let missing = match stored.draft {
            AgentGrant::Deny => AgentGrant::Deny,
            AgentGrant::Ask | AgentGrant::Allow => AgentGrant::Ask,
        };
        let send = stored.send.unwrap_or(missing);
        let automate = stored.automate.unwrap_or(missing);
        let calendar = stored.calendar.unwrap_or(missing);
        Self {
            read: stored.read,
            draft: stored.draft,
            send,
            organize: stored.organize,
            folders: stored.folders,
            save_files: stored.save_files,
            automate,
            calendar,
        }
    }
}

impl Default for AgentRights {
    fn default() -> Self {
        AgentLevel::Drafts
            .rights()
            .unwrap_or(Self::uniform(AgentGrant::Deny))
    }
}

impl AgentRights {
    pub const fn uniform(grant: AgentGrant) -> Self {
        Self {
            read: grant,
            draft: grant,
            send: grant,
            organize: grant,
            folders: grant,
            save_files: grant,
            automate: grant,
            calendar: grant,
        }
    }

    pub fn get(&self, capability: AgentCapability) -> AgentGrant {
        match capability {
            AgentCapability::Read => self.read,
            AgentCapability::Draft => self.draft,
            AgentCapability::Send => self.send,
            AgentCapability::Organize => self.organize,
            AgentCapability::Folders => self.folders,
            AgentCapability::SaveFiles => self.save_files,
            AgentCapability::Automate => self.automate,
            AgentCapability::Calendar => self.calendar,
        }
    }

    pub fn set(&mut self, capability: AgentCapability, grant: AgentGrant) {
        let slot = match capability {
            AgentCapability::Read => &mut self.read,
            AgentCapability::Draft => &mut self.draft,
            AgentCapability::Send => &mut self.send,
            AgentCapability::Organize => &mut self.organize,
            AgentCapability::Folders => &mut self.folders,
            AgentCapability::SaveFiles => &mut self.save_files,
            AgentCapability::Automate => &mut self.automate,
            AgentCapability::Calendar => &mut self.calendar,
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
    Undo {
        action_id: i64,
    },
    /// Store an account's grants. The Service derives the level from them.
    SetPolicy {
        account_id: String,
        rights: AgentRights,
    },
    /// One verified installation, on one mailbox. None restores inheritance.
    SetAssistantPolicy {
        account_id: String,
        access_id: String,
        policy: Option<AssistantPolicy>,
    },
    /// Approve (run it now) or refuse a waiting action.
    Decide {
        approval_id: i64,
        approve: bool,
    },
}

/// Ordinary grants are kept intact while trust is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssistantPolicy {
    pub rights: AgentRights,
    pub trusted: bool,
}

impl AssistantPolicy {
    pub fn effective(self) -> AgentRights {
        if self.trusted {
            AgentRights::uniform(AgentGrant::Allow)
        } else {
            self.rights.normalized()
        }
    }
}

/// One account's policy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentPolicyRow {
    #[serde(default)]
    pub assistants: std::collections::BTreeMap<String, AssistantPolicy>,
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
    /// The whole text of a mail or automatic reply that would go out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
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
    #[serde(default)]
    pub can_undo: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub undo_draft_id: Option<String>,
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
        let back: AgentRights = serde_json::from_value(rights).expect("rights back");
        assert_eq!(back, rights_of(AgentLevel::Drafts));
    }

    #[test]
    fn no_preset_sends_automates_or_books_without_asking() {
        for level in AgentLevel::PRESETS {
            assert_ne!(rights_of(level).send, AgentGrant::Allow, "{level:?}");
            assert_ne!(rights_of(level).automate, AgentGrant::Allow, "{level:?}");
            assert_ne!(rights_of(level).calendar, AgentGrant::Allow, "{level:?}");
        }
    }

    #[test]
    fn grants_stored_before_sending_existed_never_allow_it() {
        let organize = serde_json::json!({
            "read": "allow", "draft": "allow", "organize": "allow",
            "folders": "allow", "save_files": "allow",
        });
        let rights: AgentRights = serde_json::from_value(organize).expect("old row");
        assert_eq!(rights.send, AgentGrant::Ask);
        assert_eq!(rights.automate, AgentGrant::Ask);
        assert_eq!(rights.calendar, AgentGrant::Ask);
        assert_eq!(AgentLevel::of(&rights), AgentLevel::Organize);
        let read_only = serde_json::json!({
            "read": "allow", "draft": "deny", "organize": "deny",
            "folders": "deny", "save_files": "deny",
        });
        let rights: AgentRights = serde_json::from_value(read_only).expect("old row");
        assert_eq!(rights.send, AgentGrant::Deny);
        assert_eq!(rights.automate, AgentGrant::Deny);
        assert_eq!(rights.calendar, AgentGrant::Deny);
        assert_eq!(AgentLevel::of(&rights), AgentLevel::ReadOnly);
    }
}
