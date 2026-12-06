//! Settings > Rules: the editor draft and the requests the tab sends.

use iced::time::Instant;
use rust_i18n::t;
use service_api::{RulesAck, RulesParams};

use crate::ui::settings::types::*;

/// The folder "Run now" goes over: the account's inbox.
const RUN_NOW_FOLDER: &str = "INBOX";

impl Settings {
    pub(super) fn update_rules(&mut self, message: RulesMsg) -> Option<SettingsEvent> {
        match message {
            RulesMsg::Open(rule_id) => {
                let editor = match rule_id {
                    Some(id) => self
                        .rules
                        .rules
                        .iter()
                        .find(|row| row.id == id)
                        .map(RuleEditorState::from_row)?,
                    None => RuleEditorState::new_create(
                        self.rules
                            .accounts
                            .first()
                            .map(|account| account.id.clone())
                            .unwrap_or_default(),
                    ),
                };
                self.rule_editor = Some(editor);
                self.active_sheet = Some(SettingsSheetPage::EditRule);
                self.sheet_anim.go_mut(true, Instant::now());
                None
            }
            RulesMsg::SetEnabled { rule_id, enabled } => {
                // Shown at once; the answer brings the stored state back.
                if let Some(row) = self.rules.rules.iter_mut().find(|row| row.id == rule_id) {
                    row.is_enabled = enabled;
                }
                if let Some(editor) = self.rule_editor.as_mut()
                    && editor.id.as_deref() == Some(rule_id.as_str())
                {
                    editor.is_enabled = enabled;
                }
                Some(SettingsEvent::RulesCall(RulesParams::SetEnabled {
                    rule_id,
                    enabled,
                }))
            }
            RulesMsg::Move { rule_id, up } => self.move_rule(&rule_id, up),
            RulesMsg::RunNow(rule_id) => {
                if self.rules.running.is_some() {
                    return None;
                }
                self.rules.running = Some(rule_id.clone());
                Some(SettingsEvent::RulesCall(RulesParams::RunNow {
                    rule_id,
                    folder_id: RUN_NOW_FOLDER.into(),
                }))
            }
            other => self.update_rule_editor(other),
        }
    }

    fn update_rule_editor(&mut self, message: RulesMsg) -> Option<SettingsEvent> {
        let editor = self.rule_editor.as_mut()?;
        if editor.pending {
            return None;
        }
        let edits = !matches!(
            message,
            RulesMsg::ToggleMenu(_)
                | RulesMsg::Save
                | RulesMsg::AskDelete
                | RulesMsg::CancelDelete
                | RulesMsg::Delete
        );
        if edits {
            editor.dirty = true;
            editor.error = None;
            editor.menu = None;
        }
        match message {
            RulesMsg::Name(name) => editor.name = name,
            RulesMsg::Account(account_id) => {
                // Folders and labels belong to one account.
                if account_id != editor.account_id {
                    for action in &mut editor.actions {
                        action.target.clear();
                    }
                }
                editor.account_id = account_id;
            }
            RulesMsg::Enabled(enabled) => editor.is_enabled = enabled,
            RulesMsg::MatchAll(all) => editor.match_all = all,
            RulesMsg::AddCondition { exception } => {
                editor.list_mut(exception).push(ConditionDraft::new());
            }
            RulesMsg::RemoveCondition { exception, index } => {
                let list = editor.list_mut(exception);
                if index < list.len() {
                    list.remove(index);
                }
            }
            RulesMsg::ConditionField {
                exception,
                index,
                field,
            } => {
                if let Some(draft) = editor.list_mut(exception).get_mut(index) {
                    if draft.field.takes_size() != field.takes_size() {
                        draft.value.clear();
                    }
                    draft.field = field;
                }
            }
            RulesMsg::ConditionOp {
                exception,
                index,
                op,
            } => {
                if let Some(draft) = editor.list_mut(exception).get_mut(index) {
                    draft.op = op;
                }
            }
            RulesMsg::ConditionValue {
                exception,
                index,
                value,
            } => {
                if let Some(draft) = editor.list_mut(exception).get_mut(index) {
                    draft.value = value;
                }
            }
            RulesMsg::AddAction => editor.actions.push(ActionDraft {
                choice: ActionChoice::MarkRead,
                target: String::new(),
            }),
            RulesMsg::RemoveAction(index) => {
                if index < editor.actions.len() {
                    editor.actions.remove(index);
                }
            }
            RulesMsg::ActionChoice { index, choice } => {
                if let Some(action) = editor.actions.get_mut(index) {
                    if action.choice != choice {
                        action.target.clear();
                    }
                    action.choice = choice;
                }
            }
            RulesMsg::ActionTarget { index, target } => {
                if let Some(action) = editor.actions.get_mut(index) {
                    action.target = target;
                }
            }
            RulesMsg::Stop(stop) => editor.stop_processing = stop,
            RulesMsg::ToggleMenu(menu) => {
                editor.menu = if editor.menu == Some(menu) {
                    None
                } else {
                    Some(menu)
                };
            }
            RulesMsg::Save => {
                editor.menu = None;
                if let Some(problem) = editor.problem() {
                    editor.error = Some(problem_text(problem));
                    return None;
                }
                let (criteria_json, actions_json) = editor.to_json();
                editor.pending = true;
                editor.error = None;
                return Some(SettingsEvent::RulesCall(RulesParams::Save {
                    id: editor.id.clone(),
                    account_id: editor.account_id.clone(),
                    name: editor.name.trim().to_string(),
                    is_enabled: editor.is_enabled,
                    criteria_json,
                    actions_json,
                }));
            }
            RulesMsg::AskDelete => editor.show_delete_confirmation = true,
            RulesMsg::CancelDelete => editor.show_delete_confirmation = false,
            RulesMsg::Delete => {
                let rule_id = editor.id.clone()?;
                editor.pending = true;
                return Some(SettingsEvent::RulesCall(RulesParams::Delete { rule_id }));
            }
            RulesMsg::Open(_)
            | RulesMsg::SetEnabled { .. }
            | RulesMsg::Move { .. }
            | RulesMsg::RunNow(_) => {}
        }
        None
    }

    /// Swap a rule with its neighbour among its account's rules.
    fn move_rule(&mut self, rule_id: &str, up: bool) -> Option<SettingsEvent> {
        let account_id = self
            .rules
            .rules
            .iter()
            .find(|row| row.id == rule_id)?
            .account_id
            .clone();
        let mut rule_ids: Vec<String> = self
            .rules
            .rules
            .iter()
            .filter(|row| row.account_id == account_id)
            .map(|row| row.id.clone())
            .collect();
        let position = rule_ids.iter().position(|id| id == rule_id)?;
        let other = if up {
            position.checked_sub(1)?
        } else {
            let next = position + 1;
            (next < rule_ids.len()).then_some(next)?
        };
        rule_ids.swap(position, other);
        Some(SettingsEvent::RulesCall(RulesParams::Reorder {
            account_id,
            rule_ids,
        }))
    }

    /// Take the Service's answer to a `rules.call`. Returns a line for the
    /// status bar when there is something to tell.
    pub fn apply_rules_ack(
        &mut self,
        op: RulesOp,
        result: Result<RulesAck, String>,
    ) -> Option<String> {
        if op == RulesOp::RunNow {
            self.rules.running = None;
        }
        match result {
            Ok(ack) => {
                let acted = ack.acted;
                self.rules.apply(ack);
                if matches!(op, RulesOp::Save | RulesOp::Delete) {
                    self.rule_editor = None;
                    self.active_sheet = None;
                    self.sheet_anim.go_mut(false, Instant::now());
                }
                match op {
                    RulesOp::RunNow => {
                        Some(t!("settings.rules.ran", count = acted.unwrap_or(0)).into_owned())
                    }
                    RulesOp::Save => Some(t!("settings.rules.saved").into_owned()),
                    RulesOp::Delete => Some(t!("settings.rules.deleted").into_owned()),
                    RulesOp::List | RulesOp::Toggle | RulesOp::Reorder => None,
                }
            }
            Err(error) => {
                if matches!(op, RulesOp::Save | RulesOp::Delete)
                    && let Some(editor) = self.rule_editor.as_mut()
                {
                    editor.pending = false;
                    editor.error =
                        Some(t!("settings.rules.write_failed", error = error).into_owned());
                    return None;
                }
                self.rules.error = Some(error.clone());
                Some(t!("settings.rules.failed", error = error).into_owned())
            }
        }
    }
}

fn problem_text(problem: DraftProblem) -> String {
    match problem {
        DraftProblem::NoName => t!("settings.rules.problem_name"),
        DraftProblem::NoAccount => t!("settings.rules.problem_account"),
        DraftProblem::NoCondition => t!("settings.rules.problem_condition"),
        DraftProblem::EmptyWords => t!("settings.rules.problem_words"),
        DraftProblem::BadSize => t!("settings.rules.problem_size"),
        DraftProblem::NoAction => t!("settings.rules.problem_action"),
        DraftProblem::NoTarget => t!("settings.rules.problem_target"),
    }
    .into_owned()
}

#[cfg(test)]
mod tests {
    use crate::component::Component;
    use crate::ui::settings::types::*;
    use service_api::{RuleRow, RuleTarget, RulesAck, RulesParams};

    fn row(id: &str) -> RuleRow {
        RuleRow {
            id: id.into(),
            account_id: "acc".into(),
            name: id.into(),
            is_enabled: true,
            criteria_json: String::new(),
            actions_json: String::new(),
            hit_count: 0,
            last_hit_at: None,
        }
    }

    fn settings_with_rules() -> Settings {
        let mut settings = Settings::default();
        settings.rules.apply(RulesAck {
            rules: vec![row("r1"), row("r2"), row("r3")],
            accounts: vec![RuleTarget {
                account_id: "acc".into(),
                id: "acc".into(),
                name: "me@example.com".into(),
            }],
            ..RulesAck::default()
        });
        settings
    }

    #[test]
    fn moving_a_rule_swaps_it_with_its_neighbour() {
        let mut settings = settings_with_rules();
        let (_, event) = settings.update(SettingsMessage::Rules(RulesMsg::Move {
            rule_id: "r2".into(),
            up: true,
        }));
        let Some(SettingsEvent::RulesCall(RulesParams::Reorder { rule_ids, .. })) = event else {
            panic!("expected a reorder");
        };
        assert_eq!(rule_ids, ["r2", "r1", "r3"]);
        let (_, event) = settings.update(SettingsMessage::Rules(RulesMsg::Move {
            rule_id: "r1".into(),
            up: true,
        }));
        assert!(event.is_none(), "the first rule cannot go higher");
    }

    #[test]
    fn an_incomplete_rule_is_not_sent_and_a_saved_one_closes_the_editor() {
        let mut settings = settings_with_rules();
        let _ = settings.update(SettingsMessage::Rules(RulesMsg::Open(None)));
        let (_, event) = settings.update(SettingsMessage::Rules(RulesMsg::Save));
        assert!(event.is_none());
        assert!(
            settings
                .rule_editor
                .as_ref()
                .is_some_and(|e| e.error.is_some())
        );

        for message in [
            RulesMsg::Name("Invoices".into()),
            RulesMsg::ConditionValue {
                exception: false,
                index: 0,
                value: "billing@example.com".into(),
            },
            RulesMsg::ActionTarget {
                index: 0,
                target: "folder-1".into(),
            },
        ] {
            let _ = settings.update(SettingsMessage::Rules(message));
        }
        let (_, event) = settings.update(SettingsMessage::Rules(RulesMsg::Save));
        assert!(matches!(
            event,
            Some(SettingsEvent::RulesCall(RulesParams::Save { .. }))
        ));
        let note = settings.apply_rules_ack(RulesOp::Save, Ok(RulesAck::default()));
        assert!(note.is_some());
        assert!(settings.rule_editor.is_none());
        assert!(settings.active_sheet.is_none());
    }
}
