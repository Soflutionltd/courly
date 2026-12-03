//! Settings > Rules: hand the tab's `rules.call` requests to the Service
//! and its answers back to the Settings panel.

use iced::Task;
use rust_i18n::t;
use service_api::RulesParams;

use crate::ui::settings::RulesOp;
use crate::{Message, ReadyApp};

impl ReadyApp {
    /// List the rules, with the accounts, folders and labels they can name.
    pub(crate) fn load_rules(&self) -> Task<Message> {
        self.rules_call(RulesParams::List)
    }

    pub(crate) fn rules_call(&self, params: RulesParams) -> Task<Message> {
        let op = RulesOp::of(&params);
        let Some(client) = self.service_client.clone() else {
            let error = t!("main.side_panel.templates.service_unavailable").into_owned();
            return Task::done(Message::RulesAnswered(op, Err(error)));
        };
        Task::perform(
            async move { client.rules_call(params).await.map_err(|e| e.to_string()) },
            move |result| Message::RulesAnswered(op, result),
        )
    }

    pub(crate) fn handle_rules_answered(
        &mut self,
        op: RulesOp,
        result: Result<service_api::RulesAck, String>,
    ) -> Task<Message> {
        let failed_switch = result.is_err() && matches!(op, RulesOp::Toggle | RulesOp::Reorder);
        if let Some(note) = self.settings.apply_rules_ack(op, result) {
            self.status_bar.show_confirmation(note);
        }
        // A switch moved before the answer: read the stored state back.
        if failed_switch {
            return self.load_rules();
        }
        Task::none()
    }
}
