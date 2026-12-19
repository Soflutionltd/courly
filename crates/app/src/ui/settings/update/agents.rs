//! Settings > AI assistants: turn clicks into `agent.call` requests and the
//! Service's answers back into the screen.

use rust_i18n::t;
use service_api::{AgentAck, AgentParams, ApprovalStatus};

use crate::ui::settings::types::*;

impl Settings {
    pub(super) fn update_agents(&mut self, message: AgentsMsg) -> Option<SettingsEvent> {
        let agents = &mut self.agents;
        match message {
            AgentsMsg::ToggleMenu(menu) => {
                agents.menu = if agents.menu.as_ref() == Some(&menu) {
                    None
                } else {
                    Some(menu)
                };
                None
            }
            AgentsMsg::Expand(account_id) => {
                agents.expanded = if agents.expanded.as_deref() == Some(account_id.as_str()) {
                    None
                } else {
                    Some(account_id)
                };
                None
            }
            AgentsMsg::SetLevel { account_id, level } => {
                agents.menu = None;
                // `Custom` is not a preset: it is reached by changing a grant.
                let rights = level.rights()?;
                agents.expanded = None;
                Some(SettingsEvent::AgentCall(AgentParams::SetPolicy {
                    account_id,
                    rights,
                }))
            }
            AgentsMsg::SetGrant {
                account_id,
                capability,
                grant,
            } => {
                agents.menu = None;
                let mut rights = agents.policy(&account_id)?.rights;
                rights.set(capability, grant);
                Some(SettingsEvent::AgentCall(AgentParams::SetPolicy {
                    account_id,
                    rights,
                }))
            }
            AgentsMsg::Decide {
                approval_id,
                approve,
            } => {
                if agents.deciding.is_some() {
                    return None;
                }
                agents.deciding = Some(approval_id);
                Some(SettingsEvent::AgentCall(AgentParams::Decide {
                    approval_id,
                    approve,
                }))
            }
            AgentsMsg::Undo(action_id) => {
                let row = agents
                    .ack
                    .log
                    .iter_mut()
                    .find(|row| row.id == action_id && row.can_undo)?;
                row.can_undo = false;
                Some(SettingsEvent::AgentCall(AgentParams::Undo { action_id }))
            }
            AgentsMsg::Refresh => Some(SettingsEvent::AgentCall(AgentParams::Overview)),
        }
    }

    /// Take the Service's answer to an `agent.call`. Returns a line for the
    /// status bar when there is something to tell.
    pub fn apply_agents_ack(
        &mut self,
        op: AgentOp,
        seq: u64,
        result: Result<AgentAck, String>,
    ) -> Option<String> {
        if matches!(op, AgentOp::Decide { .. }) {
            self.agents.deciding = None;
        }
        match result {
            Ok(ack) => {
                let decided = ack.decided;
                self.agents.apply_answer(seq, ack);
                match (op, decided) {
                    (AgentOp::Decide { .. }, Some(ApprovalStatus::Done)) => {
                        Some(t!("settings.assistants.approved").into_owned())
                    }
                    (AgentOp::Decide { .. }, Some(ApprovalStatus::Failed)) => {
                        Some(t!("settings.assistants.approve_failed").into_owned())
                    }
                    (AgentOp::Decide { .. }, Some(ApprovalStatus::Denied)) => {
                        Some(t!("settings.assistants.denied").into_owned())
                    }
                    (AgentOp::Decide { .. }, Some(ApprovalStatus::Expired)) => {
                        Some(t!("settings.assistants.expired_note").into_owned())
                    }
                    (AgentOp::Undo, _) => Some(t!("settings.assistants.undone").into_owned()),
                    (AgentOp::SetPolicy, _) => Some(t!("settings.assistants.saved").into_owned()),
                    _ => None,
                }
            }
            Err(_) if op == AgentOp::Undo => {
                Some(t!("settings.assistants.undo_failed").into_owned())
            }
            Err(error) => {
                self.agents.error = Some(error.clone());
                Some(t!("settings.assistants.failed", error = error).into_owned())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::component::Component;
    use crate::ui::settings::types::*;
    use service_api::{
        AgentAck, AgentCapability, AgentGrant, AgentLevel, AgentParams, AgentPolicyRow,
        ApprovalStatus,
    };

    fn settings() -> Settings {
        let mut settings = Settings::default();
        let rights = AgentLevel::Drafts.rights().expect("preset");
        settings.agents.apply(AgentAck {
            policies: vec![AgentPolicyRow {
                account_id: "acc".into(),
                email: "me@example.com".into(),
                level: AgentLevel::Drafts,
                rights,
            }],
            ..AgentAck::default()
        });
        settings
    }

    #[test]
    fn changing_one_grant_sends_the_whole_set() {
        let mut settings = settings();
        let (_, event) = settings.update(SettingsMessage::Agents(AgentsMsg::SetGrant {
            account_id: "acc".into(),
            capability: AgentCapability::Organize,
            grant: AgentGrant::Allow,
        }));
        let Some(SettingsEvent::AgentCall(AgentParams::SetPolicy { rights, .. })) = event else {
            panic!("expected a policy change");
        };
        assert_eq!(rights.organize, AgentGrant::Allow);
        assert_eq!(rights.read, AgentGrant::Allow);
        assert_eq!(rights.save_files, AgentGrant::Ask);
    }

    #[test]
    fn custom_is_not_a_level_one_picks_and_a_decision_waits_for_its_answer() {
        let mut settings = settings();
        let (_, event) = settings.update(SettingsMessage::Agents(AgentsMsg::SetLevel {
            account_id: "acc".into(),
            level: AgentLevel::Custom,
        }));
        assert!(event.is_none());

        let decide = |approve| {
            SettingsMessage::Agents(AgentsMsg::Decide {
                approval_id: 4,
                approve,
            })
        };
        let (_, first) = settings.update(decide(true));
        assert!(first.is_some());
        let (_, second) = settings.update(decide(false));
        assert!(
            second.is_none(),
            "a second click waits for the first answer"
        );
        let seq = settings.agents.next_call();
        let note = settings.apply_agents_ack(
            AgentOp::Decide { approve: true },
            seq,
            Ok(AgentAck {
                decided: Some(ApprovalStatus::Done),
                ..AgentAck::default()
            }),
        );
        assert!(note.is_some());
        assert!(settings.agents.deciding.is_none());
    }
}
