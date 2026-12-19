//! Settings > AI assistants: hand the tab's `agent.call` requests to the
//! Service and its answers back to the Settings panel, and tell the user
//! when an assistant waits for their approval.

use iced::Task;
use rust_i18n::t;
use service_api::{AgentAck, AgentApprovalPending, AgentParams};

use crate::ui::settings::AgentOp;
use crate::{Message, ReadyApp};

impl ReadyApp {
    /// Policies, approvals and the recent log.
    pub(crate) fn load_agents(&mut self) -> Task<Message> {
        self.agent_call(AgentParams::Overview)
    }

    /// Send an `agent.call`, numbered so a late answer never replaces the
    /// answer to a later call.
    pub(crate) fn agent_call(&mut self, params: AgentParams) -> Task<Message> {
        let op = AgentOp::of(&params);
        let seq = self.settings.agents.next_call();
        if let AgentParams::Undo {action_id} = &params
            && let Some(draft) = self.settings.agents.ack.log.iter().find(|entry| entry.id == *action_id).and_then(|entry| entry.undo_draft_id.as_deref())
            && (self.pop_out_windows.values().any(|window| matches!(window, crate::pop_out::PopOutWindow::Compose(state) if state.draft_id==draft))
                || self.is_sending_draft(draft))
        {
            self.status_bar.show_confirmation(t!("settings.assistants.undo_open").into_owned());
            return self.load_agents();
        }
        let Some(client) = self.service_client.clone() else {
            let error = t!("main.side_panel.templates.service_unavailable").into_owned();
            return Task::done(Message::AgentsAnswered(op, seq, Err(error)));
        };
        Task::perform(
            async move { client.agent_call(params).await.map_err(|e| e.to_string()) },
            move |result| Message::AgentsAnswered(op, seq, result),
        )
    }

    pub(crate) fn handle_agents_answered(
        &mut self,
        op: AgentOp,
        seq: u64,
        result: Result<AgentAck, String>,
    ) -> Task<Message> {
        // A change or a decision that failed (a timeout, the Service
        // restarting) leaves the screen unsure of what was stored: read it
        // back rather than show a dropdown or a queue that may be wrong.
        let reload = result.is_err() && op != AgentOp::Overview;
        if let Some(note) = self.settings.apply_agents_ack(op, seq, result) {
            self.status_bar.show_confirmation(note);
        }
        if reload {
            return self.load_agents();
        }
        Task::none()
    }

    /// An assistant asked for something the account's policy holds for
    /// approval: say so in the status bar and refresh the list.
    pub(crate) fn handle_agent_approval_pending(
        &mut self,
        pending: &AgentApprovalPending,
    ) -> Task<Message> {
        let note = if pending.pending > 1 {
            t!(
                "settings.assistants.pending_many",
                app = pending.client,
                count = pending.pending
            )
        } else {
            t!("settings.assistants.pending_one", app = pending.client)
        };
        self.status_bar.show_confirmation(note.into_owned());
        self.load_agents()
    }
}
