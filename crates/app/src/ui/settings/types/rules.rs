//! Settings > Rules: the rule list as the Service last sent it, and the
//! editor sheet's draft of one rule.
//!
//! The draft holds what the user types (comma-separated words, a size as
//! text) and turns into the engine's `RuleSpec` only on save, so a half
//! typed condition never has to be a valid rule.

use rtsk::sync::rules::{Condition, Field, MatchMode, RuleAction, RuleSpec, TextOp};
use service_api::{RuleRow, RuleTarget, RulesAck};

/// Everything the Rules tab shows, from the last `rules.call` answer.
#[derive(Debug, Clone, Default)]
pub struct RulesState {
    pub rules: Vec<RuleRow>,
    pub accounts: Vec<RuleTarget>,
    pub folders: Vec<RuleTarget>,
    pub labels: Vec<RuleTarget>,
    /// Whether the Service answered once.
    pub loaded: bool,
    /// The rule a "Run now" is under way for.
    pub running: Option<String>,
    /// Why the last call failed, shown above the list.
    pub error: Option<String>,
}

impl RulesState {
    pub fn apply(&mut self, ack: RulesAck) {
        self.rules = ack.rules;
        self.accounts = ack.accounts;
        self.folders = ack.folders;
        self.labels = ack.labels;
        self.loaded = true;
        self.error = None;
    }
}

/// What an action row of the editor does, before its target is chosen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActionChoice {
    Move,
    Label,
    Archive,
    Trash,
    MarkRead,
    Star,
    Pin,
    Mute,
    Spam,
}

impl ActionChoice {
    pub const ALL: [Self; 9] = [
        Self::Move,
        Self::Label,
        Self::MarkRead,
        Self::Star,
        Self::Pin,
        Self::Archive,
        Self::Mute,
        Self::Spam,
        Self::Trash,
    ];

    /// Whether the action names a folder or a label.
    pub fn takes_target(self) -> bool {
        matches!(self, Self::Move | Self::Label)
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::Move => "move",
            Self::Label => "label",
            Self::Archive => "archive",
            Self::Trash => "trash",
            Self::MarkRead => "mark_read",
            Self::Star => "star",
            Self::Pin => "pin",
            Self::Mute => "mute",
            Self::Spam => "spam",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|choice| choice.key() == key)
    }
}

/// One condition or exception as typed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConditionDraft {
    pub field: Field,
    pub op: TextOp,
    /// Comma-separated words or addresses, or a number of kilobytes.
    pub value: String,
}

impl ConditionDraft {
    pub fn new() -> Self {
        Self {
            field: Field::From,
            op: TextOp::Contains,
            value: String::new(),
        }
    }

    fn from_condition(condition: &Condition) -> Self {
        Self {
            field: condition.field,
            op: condition.op,
            value: condition.values.join(", "),
        }
    }

    fn to_condition(&self) -> Condition {
        let values = if self.field.takes_words() {
            self.value
                .split([',', ';', '\n'])
                .map(str::trim)
                .filter(|word| !word.is_empty())
                .map(str::to_string)
                .collect()
        } else if self.field.takes_size() {
            vec![self.value.trim().to_string()]
        } else {
            Vec::new()
        };
        Condition {
            field: self.field,
            op: if self.field.takes_words() {
                self.op
            } else {
                TextOp::Contains
            },
            values,
        }
    }
}

/// One action as chosen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActionDraft {
    pub choice: ActionChoice,
    /// Folder or label id, for the actions that take one.
    pub target: String,
}

impl ActionDraft {
    fn from_action(action: &RuleAction) -> Self {
        let (choice, target) = match action {
            RuleAction::MoveToFolder { folder_id } => (ActionChoice::Move, folder_id.clone()),
            RuleAction::AddLabel { label_id } => (ActionChoice::Label, label_id.clone()),
            RuleAction::Archive => (ActionChoice::Archive, String::new()),
            RuleAction::Trash => (ActionChoice::Trash, String::new()),
            RuleAction::MarkRead => (ActionChoice::MarkRead, String::new()),
            RuleAction::Star => (ActionChoice::Star, String::new()),
            RuleAction::Pin => (ActionChoice::Pin, String::new()),
            RuleAction::Mute => (ActionChoice::Mute, String::new()),
            RuleAction::Spam => (ActionChoice::Spam, String::new()),
        };
        Self { choice, target }
    }

    fn to_action(&self) -> RuleAction {
        match self.choice {
            ActionChoice::Move => RuleAction::MoveToFolder {
                folder_id: self.target.clone(),
            },
            ActionChoice::Label => RuleAction::AddLabel {
                label_id: self.target.clone(),
            },
            ActionChoice::Archive => RuleAction::Archive,
            ActionChoice::Trash => RuleAction::Trash,
            ActionChoice::MarkRead => RuleAction::MarkRead,
            ActionChoice::Star => RuleAction::Star,
            ActionChoice::Pin => RuleAction::Pin,
            ActionChoice::Mute => RuleAction::Mute,
            ActionChoice::Spam => RuleAction::Spam,
        }
    }
}

/// Which menu of the editor is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuleMenu {
    Account,
    Match,
    Field { exception: bool, index: usize },
    Op { exception: bool, index: usize },
    Action(usize),
    Target(usize),
}

/// Why a draft cannot be saved yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DraftProblem {
    NoName,
    NoAccount,
    NoCondition,
    EmptyWords,
    BadSize,
    NoAction,
    NoTarget,
}

/// The editor sheet's draft of one rule.
#[derive(Debug, Clone)]
pub struct RuleEditorState {
    /// None while creating.
    pub id: Option<String>,
    pub account_id: String,
    pub name: String,
    pub is_enabled: bool,
    pub match_all: bool,
    pub conditions: Vec<ConditionDraft>,
    pub exceptions: Vec<ConditionDraft>,
    pub actions: Vec<ActionDraft>,
    pub stop_processing: bool,
    pub menu: Option<RuleMenu>,
    pub show_delete_confirmation: bool,
    pub dirty: bool,
    /// A save or delete is on its way to the Service.
    pub pending: bool,
    pub error: Option<String>,
}

impl RuleEditorState {
    pub fn new_create(account_id: String) -> Self {
        Self {
            id: None,
            account_id,
            name: String::new(),
            is_enabled: true,
            match_all: true,
            conditions: vec![ConditionDraft::new()],
            exceptions: Vec::new(),
            actions: vec![ActionDraft {
                choice: ActionChoice::Move,
                target: String::new(),
            }],
            // Outlook stops at the first matching rule by default.
            stop_processing: true,
            menu: None,
            show_delete_confirmation: false,
            dirty: false,
            pending: false,
            error: None,
        }
    }

    /// The draft of a stored rule. A rule whose documents the engine
    /// cannot read opens empty, keeping its name and account.
    pub fn from_row(row: &RuleRow) -> Self {
        let mut editor = Self::new_create(row.account_id.clone());
        editor.id = Some(row.id.clone());
        editor.name.clone_from(&row.name);
        editor.is_enabled = row.is_enabled;
        match RuleSpec::from_json(&row.criteria_json, &row.actions_json) {
            Ok(spec) => {
                editor.match_all = spec.match_mode == MatchMode::All;
                editor.conditions = spec
                    .conditions
                    .iter()
                    .map(ConditionDraft::from_condition)
                    .collect();
                editor.exceptions = spec
                    .exceptions
                    .iter()
                    .map(ConditionDraft::from_condition)
                    .collect();
                editor.actions = spec.actions.iter().map(ActionDraft::from_action).collect();
                editor.stop_processing = spec.stop_processing;
            }
            Err(error) => {
                log::warn!("rule {} could not be read: {error}", row.id);
                editor.error = Some(error);
            }
        }
        editor
    }

    /// The first thing that keeps the draft from being a rule.
    pub fn problem(&self) -> Option<DraftProblem> {
        if self.name.trim().is_empty() {
            return Some(DraftProblem::NoName);
        }
        if self.account_id.is_empty() {
            return Some(DraftProblem::NoAccount);
        }
        if self.conditions.is_empty() {
            return Some(DraftProblem::NoCondition);
        }
        for draft in self.conditions.iter().chain(&self.exceptions) {
            let condition = draft.to_condition();
            if draft.field.takes_words() && condition.values.is_empty() {
                return Some(DraftProblem::EmptyWords);
            }
            if draft.field.takes_size() && draft.value.trim().parse::<u32>().is_err() {
                return Some(DraftProblem::BadSize);
            }
        }
        if self.actions.is_empty() && !self.stop_processing {
            return Some(DraftProblem::NoAction);
        }
        if self
            .actions
            .iter()
            .any(|action| action.choice.takes_target() && action.target.is_empty())
        {
            return Some(DraftProblem::NoTarget);
        }
        None
    }

    /// The two documents to store, once `problem` is `None`.
    pub fn to_json(&self) -> (String, String) {
        RuleSpec {
            match_mode: if self.match_all {
                MatchMode::All
            } else {
                MatchMode::Any
            },
            conditions: self
                .conditions
                .iter()
                .map(ConditionDraft::to_condition)
                .collect(),
            exceptions: self
                .exceptions
                .iter()
                .map(ConditionDraft::to_condition)
                .collect(),
            actions: self.actions.iter().map(ActionDraft::to_action).collect(),
            stop_processing: self.stop_processing,
        }
        .to_json()
    }

    pub fn list_mut(&mut self, exception: bool) -> &mut Vec<ConditionDraft> {
        if exception {
            &mut self.exceptions
        } else {
            &mut self.conditions
        }
    }
}

/// Which operation a `rules.call` answer belongs to, so the answer can
/// close the editor or report a run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RulesOp {
    List,
    Save,
    Delete,
    Toggle,
    Reorder,
    RunNow,
}

impl RulesOp {
    pub fn of(params: &service_api::RulesParams) -> Self {
        use service_api::RulesParams;
        match params {
            RulesParams::List => Self::List,
            RulesParams::Save { .. } => Self::Save,
            RulesParams::Delete { .. } => Self::Delete,
            RulesParams::SetEnabled { .. } => Self::Toggle,
            RulesParams::Reorder { .. } => Self::Reorder,
            RulesParams::RunNow { .. } => Self::RunNow,
        }
    }
}

/// Everything the Rules tab and its editor send to `Settings::update`.
#[derive(Debug, Clone)]
pub enum RulesMsg {
    /// Open the editor on a stored rule, or on a new one (`None`).
    Open(Option<String>),
    Name(String),
    Account(String),
    Enabled(bool),
    MatchAll(bool),
    AddCondition {
        exception: bool,
    },
    RemoveCondition {
        exception: bool,
        index: usize,
    },
    ConditionField {
        exception: bool,
        index: usize,
        field: Field,
    },
    ConditionOp {
        exception: bool,
        index: usize,
        op: TextOp,
    },
    ConditionValue {
        exception: bool,
        index: usize,
        value: String,
    },
    AddAction,
    RemoveAction(usize),
    ActionChoice {
        index: usize,
        choice: ActionChoice,
    },
    ActionTarget {
        index: usize,
        target: String,
    },
    Stop(bool),
    ToggleMenu(RuleMenu),
    Save,
    AskDelete,
    CancelDelete,
    Delete,
    /// Switch a rule on or off from the list.
    SetEnabled {
        rule_id: String,
        enabled: bool,
    },
    /// Move a rule one place up or down among its account's rules.
    Move {
        rule_id: String,
        up: bool,
    },
    /// Run a rule now over its account's inbox.
    RunNow(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(criteria: &str, actions: &str) -> RuleRow {
        RuleRow {
            id: "r1".into(),
            account_id: "acc".into(),
            name: "Invoices".into(),
            is_enabled: true,
            criteria_json: criteria.into(),
            actions_json: actions.into(),
            hit_count: 0,
            last_hit_at: None,
        }
    }

    #[test]
    fn a_new_draft_says_what_is_missing_first() {
        let mut editor = RuleEditorState::new_create("acc".into());
        assert_eq!(editor.problem(), Some(DraftProblem::NoName));
        editor.name = "Invoices".into();
        assert_eq!(editor.problem(), Some(DraftProblem::EmptyWords));
        editor.conditions[0].value = "billing@example.com, invoices@example.com".into();
        assert_eq!(editor.problem(), Some(DraftProblem::NoTarget));
        editor.actions[0].target = "folder-1".into();
        assert_eq!(editor.problem(), None);
        editor.conditions.push(ConditionDraft {
            field: Field::SizeOver,
            op: TextOp::Contains,
            value: "big".into(),
        });
        assert_eq!(editor.problem(), Some(DraftProblem::BadSize));
    }

    #[test]
    fn a_saved_draft_reads_back_the_same() {
        let mut editor = RuleEditorState::new_create("acc".into());
        editor.name = "Invoices".into();
        editor.match_all = false;
        editor.conditions[0].value = "billing@example.com; invoices@example.com".into();
        editor.exceptions.push(ConditionDraft {
            field: Field::Subject,
            op: TextOp::Is,
            value: "Newsletter".into(),
        });
        editor.actions = vec![
            ActionDraft {
                choice: ActionChoice::Label,
                target: "lab-1".into(),
            },
            ActionDraft {
                choice: ActionChoice::MarkRead,
                target: String::new(),
            },
        ];
        let (criteria, actions) = editor.to_json();
        let back = RuleEditorState::from_row(&row(&criteria, &actions));
        assert!(back.error.is_none());
        assert!(!back.match_all);
        assert_eq!(
            back.conditions[0].value,
            "billing@example.com, invoices@example.com"
        );
        assert_eq!(back.exceptions, editor.exceptions);
        assert_eq!(back.actions, editor.actions);
        assert!(back.stop_processing);
    }

    #[test]
    fn an_unreadable_rule_opens_with_its_error() {
        let editor = RuleEditorState::from_row(&row("not json", "{}"));
        assert_eq!(editor.name, "Invoices");
        assert!(editor.error.is_some());
    }
}
