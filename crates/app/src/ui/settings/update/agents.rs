//! Settings > AI: turn clicks into `agent.call` requests and the
//! Service's answers back into the screen.

use rust_i18n::t;
use service_api::{
    AgentAck, AgentGrant, AgentParams, AgentRights, ApprovalStatus, AssistantPolicy,
};

use crate::ui::settings::types::*;

impl Settings {
    pub(super) fn update_agents(&mut self, message: AgentsMsg) -> Option<SettingsEvent> {
        let agents = &mut self.agents;
        let set = |account_id, rights, access: Option<String>, trusted| {
            let params = match access {
                Some(access_id) => AgentParams::SetAssistantPolicy {
                    account_id,
                    access_id,
                    policy: Some(AssistantPolicy { rights, trusted }),
                },
                None => AgentParams::SetPolicy { account_id, rights },
            };
            Some(SettingsEvent::AgentCall(params))
        };
        let available = |id: &str| {
            self.agent_server.as_ref().is_some_and(|server| {
                server
                    .accesses
                    .iter()
                    .any(|access| access.id == id && access.is_individual())
            })
        };
        if !matches!(&message, AgentsMsg::ConfirmTrust(..)) {
            agents.confirming = None;
        }
        let event = match message {
            AgentsMsg::ToggleMenu(menu) => {
                agents.menu = if agents.menu.as_ref() == Some(&menu) {
                    None
                } else {
                    Some(menu)
                };
                None
            }
            AgentsMsg::Page(page) => {
                agents.page = page;
                agents.menu = None;
                None
            }
            AgentsMsg::Mailbox(account_id) => {
                agents.policy(&account_id)?;
                agents.mailbox = Some(account_id);
                agents.menu = None;
                None
            }
            AgentsMsg::Assistant(id) => {
                agents.menu = None;
                if id.is_empty() || available(&id) {
                    agents.access = (!id.is_empty()).then_some(id);
                }
                None
            }
            AgentsMsg::Trust(account_id, active) => {
                let id = agents.access.clone().filter(|id| available(id))?;
                let scope = agents.scoped(agents.policy(&account_id)?);
                if active && !scope.trusted {
                    agents.confirming = Some((account_id, id));
                    return None;
                }
                if !scope.trusted || active {
                    return None;
                }
                set(account_id, scope.rights, Some(id), false)
            }
            AgentsMsg::ConfirmTrust(account_id, id) => {
                if agents.confirming.take() != Some((account_id.clone(), id.clone()))
                    || agents.access.as_ref() != Some(&id)
                    || !available(&id)
                {
                    return None;
                }
                let scope = agents.scoped(agents.policy(&account_id)?);
                set(account_id, scope.rights, Some(id), true)
            }
            AgentsMsg::CancelTrust => None,
            AgentsMsg::AllowAll(account_id) => {
                agents.policy(&account_id)?;
                set(
                    account_id,
                    AgentRights::uniform(AgentGrant::Allow),
                    agents.access.clone(),
                    false,
                )
            }
            AgentsMsg::Inherit(account_id) => {
                Some(SettingsEvent::AgentCall(AgentParams::SetAssistantPolicy {
                    account_id,
                    access_id: agents.access.clone()?,
                    policy: None,
                }))
            }
            AgentsMsg::SetLevel { account_id, level } => {
                agents.menu = None;
                set(account_id, level.rights()?, agents.access.clone(), false)
            }
            AgentsMsg::SetGrant {
                account_id,
                capability,
                grant,
            } => {
                agents.menu = None;
                let mut rights = agents.scoped(agents.policy(&account_id)?).effective();
                rights.set(capability, grant);
                set(account_id, rights, agents.access.clone(), false)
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
        };
        if let Some(SettingsEvent::AgentCall(
            AgentParams::SetPolicy { .. } | AgentParams::SetAssistantPolicy { .. },
        )) = &event
        {
            if agents.saving {
                return None;
            }
            agents.saving = true;
        }
        event
    }

    /// Take the Service's answer to an `agent.call`. Returns a line for the
    /// status bar when there is something to tell.
    pub fn apply_agents_ack(
        &mut self,
        op: AgentOp,
        seq: u64,
        result: Result<AgentAck, String>,
    ) -> Option<String> {
        if op == AgentOp::SetPolicy {
            self.agents.saving = false;
        }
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
                    (AgentOp::Decide { approve: true }, Some(ApprovalStatus::Pending)) => {
                        Some(t!("settings.assistants.changed_note").into_owned())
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
                let error = if error.contains("An active individual assistant access is required.")
                    || error.contains("This assistant access is no longer active.")
                {
                    t!("settings.assistants.access_gone").into_owned()
                } else {
                    error
                };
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
                assistants: Default::default(),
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
    fn trust_must_be_confirmed_for_the_same_pair_and_can_be_switched_off() {
        let mut settings = settings();
        settings.agent_server = Some(service_api::McpStatusAck {
            enabled: true,
            state: service_api::McpServerState::Running,
            port: 47831,
            url: "http://127.0.0.1:47831/mcp".into(),
            shared_token: false,
            last_call_at: None,
            new_token: None,
            last_client: None,
            accesses: ["codex", "cursor", "hub"]
                .into_iter()
                .map(|name| service_api::McpAccess {
                    id: name.into(),
                    name: name.into(),
                    client: Some(name.into()),
                    created_at: 0,
                    last_used_at: None,
                })
                .collect(),
        });
        let select = |name: &str| AgentsMsg::Assistant(name.into());
        let trust = || AgentsMsg::Trust("acc".into(), true);
        let confirm = || AgentsMsg::ConfirmTrust("acc".into(), "codex".into());
        settings.update_agents(select("hub"));
        assert!(settings.agents.access.is_none());
        settings.update_agents(select("codex"));
        assert!(settings.update_agents(trust()).is_none());
        settings.update_agents(select("cursor"));
        assert!(settings.update_agents(confirm()).is_none());
        settings.update_agents(select("codex"));
        assert!(settings.update_agents(trust()).is_none());
        let Some(SettingsEvent::AgentCall(AgentParams::SetAssistantPolicy {
            policy: Some(policy),
            access_id,
            account_id,
        })) = settings.update_agents(confirm())
        else {
            panic!("expected a scoped confirmation")
        };
        assert_eq!((access_id.as_str(), account_id.as_str()), ("codex", "acc"));
        assert!(policy.trusted);
        let mut ack = settings.agents.ack.clone();
        let before = ack.policies[0].rights;
        ack.policies[0].assistants.insert(access_id, policy);
        settings.apply_agents_ack(AgentOp::SetPolicy, 1, Ok(ack));
        let Some(SettingsEvent::AgentCall(AgentParams::SetAssistantPolicy {
            policy: Some(restored),
            ..
        })) = settings.update_agents(AgentsMsg::Trust("acc".into(), false))
        else {
            panic!("expected a restore")
        };
        assert_eq!(restored.effective(), before);
        assert!(!restored.trusted);
    }

    #[test]
    fn allow_all_does_not_enable_trust_or_approve_queued_calls() {
        let mut settings = settings();
        settings.agents.access = Some("individual".into());
        let event = settings.update_agents(AgentsMsg::AllowAll("acc".into()));
        let Some(SettingsEvent::AgentCall(AgentParams::SetAssistantPolicy {
            account_id,
            access_id,
            policy: Some(policy),
        })) = event
        else {
            panic!("missing scoped change")
        };
        assert_eq!(account_id, "acc");
        assert_eq!(access_id, "individual");
        assert!(!policy.trusted);
        assert_eq!(policy.rights.send, AgentGrant::Allow);
        assert!(settings.agents.deciding.is_none());
        assert!(
            settings
                .update_agents(AgentsMsg::ConfirmTrust("acc".into(), "individual".into()))
                .is_none()
        );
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
