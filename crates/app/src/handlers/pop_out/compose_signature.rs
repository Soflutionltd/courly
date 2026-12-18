use std::sync::Arc;

use iced::Task;

use crate::pop_out::compose::{ComposeMessage, ComposeMode};
use crate::pop_out::{PopOutMessage, PopOutWindow};
use crate::{Message, ReadyApp};

pub(super) fn single_recipient(state: &crate::pop_out::compose::ComposeState) -> Option<&str> {
    match state.to.tokens.as_slice() {
        [person]
            if !person.is_group && state.cc.tokens.is_empty() && state.bcc.tokens.is_empty() =>
        {
            Some(&person.email)
        }
        _ => None,
    }
}

impl ReadyApp {
    /// When the user changes the "From" account, update the compose state
    /// and dispatch a signature resolution task for the new account.
    pub(crate) fn handle_compose_from_account_changed(
        &mut self,
        window_id: iced::window::Id,
        msg: ComposeMessage,
    ) -> Task<Message> {
        let Some(PopOutWindow::Compose(state)) = self.pop_out_windows.get_mut(&window_id) else {
            return Task::none();
        };

        // Let the standard update handler process the account change first
        // (sets state.from_account to the new account).
        crate::pop_out::compose::update_compose(state, msg);
        // A sender picked for a reply answers that thread; only a new
        // message says which address the next new message should use.
        if matches!(state.mode, ComposeMode::New)
            && let Some(account) = state.from_account.as_ref()
        {
            self.last_new_message_from = Some((account.id.clone(), account.email.clone()));
        }

        self.resolve_compose_signature(window_id)
    }

    pub(crate) fn set_draft_signature(
        &mut self,
        window_id: iced::window::Id,
        account: &str,
        email: &str,
        signature_id: Option<String>,
        signature_html: Option<String>,
    ) -> Task<Message> {
        let Some(PopOutWindow::Compose(state)) = self.pop_out_windows.get_mut(&window_id) else {
            return Task::none();
        };
        if state.sending
            || !state
                .from_account
                .as_ref()
                .is_some_and(|a| a.id == account && a.email.eq_ignore_ascii_case(email))
        {
            return Task::none();
        }
        let request = uuid::Uuid::new_v4();
        state.from_dropdown_open = false;
        state.manual_signature = true;
        state.pending_signature = Some(request);
        self.handle_pop_out_message(
            window_id,
            PopOutMessage::Compose(ComposeMessage::SignatureResolved {
                request,
                signature_id,
                signature_html,
            }),
        )
    }
    /// Resolve the default signature for the current From account of a
    /// compose window and dispatch a `SignatureResolved` message.
    ///
    /// Used both on initial compose window open and when the user switches
    /// the From account.
    pub(crate) fn resolve_compose_signature(
        &mut self,
        window_id: iced::window::Id,
    ) -> Task<Message> {
        let Some(PopOutWindow::Compose(state)) = self.pop_out_windows.get_mut(&window_id) else {
            return Task::none();
        };

        if state.manual_signature {
            return Task::none();
        }
        state.signature = None;
        state.active_signature_id = None;
        state.pending_signature = None;
        let Some(ref account) = state.from_account else {
            return Task::none();
        };

        let account_id = account.id.clone();
        let from_email = Some(account.email.clone());
        let is_reply = matches!(
            state.mode,
            ComposeMode::Reply { .. } | ComposeMode::ReplyAll { .. } | ComposeMode::Forward { .. }
        );

        let recipient = single_recipient(state).map(str::to_owned);
        let request = uuid::Uuid::new_v4();
        state.pending_signature = Some(request);
        let db = Arc::clone(&self.db);

        Task::perform(
            async move {
                let core_db = db.read_db_state();
                if let Some(address) = recipient
                    && let Some(signature) = rtsk::db::queries_extra::db_recipient_signature(
                        &core_db,
                        account_id.clone(),
                        address,
                    )
                    .await?
                {
                    return Ok(Some(signature));
                }
                let sig = rtsk::db::queries_extra::db_resolve_signature_for_compose(
                    &core_db, account_id, from_email, is_reply,
                )
                .await?;
                Ok::<_, String>(sig)
            },
            move |result| {
                let (sig_id, sig_html) = match result {
                    Ok(Some(sig)) => (Some(sig.id), Some(sig.body_html)),
                    Ok(None) => (None, None),
                    Err(e) => {
                        log::error!("Signature resolution failed: {e}");
                        (None, None)
                    }
                };
                Message::PopOut(
                    window_id,
                    PopOutMessage::Compose(ComposeMessage::SignatureResolved {
                        request,
                        signature_id: sig_id,
                        signature_html: sig_html,
                    }),
                )
            },
        )
    }
}
