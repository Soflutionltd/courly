use std::io::{Read, Write};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use iced::Task;
use rust_i18n::t;

use crate::pop_out::PopOutWindow;
use crate::pop_out::compose::{ComposeMode, ComposeState};
use crate::service_client::ServiceClient;
use crate::{Message, ReadyApp};

use service_api::actions::{SendAttachment, SendIntent};

// HTML and provider IDs can change when a server draft is reimported.
// Keep only a digest in memory; no recipient or message history on disk.
fn send_fingerprint(request: &service_api::actions::SendRequest) -> blake3::Hash {
    let mut hash = blake3::Hasher::new();
    let mut field = |value: &str| {
        hash.update(&value.len().to_le_bytes());
        hash.update(value.as_bytes());
    };
    field(&request.account_id);
    for recipients in [&request.to, &request.cc, &request.bcc] {
        let mut sorted: Vec<_> = recipients
            .iter()
            .map(|email| email.trim().to_ascii_lowercase())
            .collect();
        sorted.sort_unstable();
        sorted.dedup();
        for email in sorted {
            field(&email);
        }
        field("");
    }
    field(request.subject.as_deref().unwrap_or_default().trim());
    field(request.body_text.trim());
    for file in &request.attachments {
        if file.content_id.is_none() {
            field(&file.filename);
        }
        field(&file.byte_len().to_string());
        if let Some(path) = &file.file_path {
            field(&path.to_string_lossy());
        } else {
            field(&blake3::hash(&file.data).to_hex());
        }
    }
    hash.finalize()
}

fn allow_submission(
    state: &mut ComposeState,
    fingerprint: blake3::Hash,
    pending: bool,
    recent: bool,
    approved: bool,
) -> bool {
    if pending {
        state.status = Some(t!("compose.duplicate_pending").into_owned());
        return false;
    }
    let matches_approval = approved && state.send_fingerprint == Some(fingerprint);
    state.send_fingerprint = Some(fingerprint);
    if recent && !matches_approval {
        state.send_check_warnings = vec![crate::send_check::SendWarning::RecentlySent];
        return false;
    }
    true
}

fn dispatch_error(error: &crate::service_client::ClientError) -> (String, bool) {
    use crate::service_client::ClientError;
    let uncertain = matches!(
        error,
        ClientError::Io(_) | ClientError::Timeout | ClientError::ServiceCrashed
    );
    (error.to_string(), uncertain)
}

/// Where a send came from, so its outcome reaches the right place.
pub(crate) enum SendOrigin {
    /// A compose still open in this window.
    Window(iced::window::Id),
    /// A compose closed during the undo delay; reopened if the send fails.
    Detached(Box<ComposeState>),
    /// The `mailto:` unsubscribe of the message with this id.
    Unsubscribe((String, String)),
}

/// A sent message held back for the undo delay.
pub(crate) struct DelayedSend {
    clock: UndoClock,
    paused_in_reader: bool,
    send_id: service_api::PlanId,
    request: service_api::actions::SendRequest,
    compose: Box<ComposeState>,
}

#[derive(Debug)]
enum UndoClock {
    Running(Instant),
    Paused(Duration),
}

impl UndoClock {
    fn hover(&mut self, over: bool, now: Instant) -> Option<Duration> {
        match (&*self, over) {
            (Self::Running(end), true) if *end > now => {
                *self = Self::Paused(*end - now);
                None
            }
            (Self::Paused(left), false) => {
                let left = *left;
                *self = Self::Running(now + left);
                Some(left)
            }
            _ => None,
        }
    }

    fn due(&self, now: Instant) -> bool {
        matches!(self, Self::Running(end) if now >= *end)
    }
}

fn wake_send(id: service_api::PlanId, delay: Duration) -> Task<Message> {
    Task::perform(
        async move {
            tokio::time::sleep(delay).await;
            id
        },
        Message::DelayedSendDue,
    )
}

/// The outbox row of a sent message the app still holds, when its account
/// is `only_account` or any account is wanted.
fn held_send_row(
    send_id: service_api::PlanId,
    compose: &ComposeState,
    only_account: Option<&str>,
) -> Option<crate::db::Thread> {
    let account = compose.from_account.as_ref()?;
    if only_account.is_some_and(|only| only != account.id) {
        return None;
    }
    let recipients: Vec<&str> = compose
        .to
        .tokens
        .iter()
        .chain(&compose.cc.tokens)
        .chain(&compose.bcc.tokens)
        .flat_map(crate::ui::token_input::Token::addresses)
        .map(String::as_str)
        .collect();
    let (_, body_text) = compose.outgoing_body();
    Some(crate::db::Thread {
        id: format!("{}{send_id}", crate::db::HELD_SEND_ROW_PREFIX),
        account_id: account.id.clone(),
        subject: Some(compose.full_subject()).filter(|subject| !subject.is_empty()),
        snippet: Some(body_text.split_whitespace().collect::<Vec<_>>().join(" "))
            .filter(|snippet| !snippet.is_empty()),
        last_message_at: Some(jiff::Timestamp::now().as_millisecond()),
        message_count: 1,
        is_read: true,
        is_starred: false,
        is_replied: false,
        is_forwarded: false,
        is_undelivered: false,
        is_pinned: false,
        is_muted: false,
        is_flag_complete: false,
        has_attachments: !compose.attachments.is_empty(),
        label_paints: Vec::new(),
        from_name: account.display_name.clone(),
        from_address: Some(account.email.clone()),
        to_addresses: Some(recipients.join(", ")).filter(|to| !to.is_empty()),
        // Like a draft not yet on the server: no menu, no drag, no detail
        // to load.
        is_local_draft: true,
        match_kind: None,
        also_matched: Vec::new(),
        folder_name: None,
        message_id: None,
        match_message_id: None,
    })
}

impl ReadyApp {
    /// Whether the list shows an outbox: the row that gathers the outbox
    /// of every account, or the outbox folder of one account.
    pub(crate) fn current_view_is_outbox(&self) -> bool {
        let Some(nav_id) = self.sidebar.selection.navigation_folder_id() else {
            return false;
        };
        if nav_id == types::outbox::OUTBOX_VIEW_ID {
            return true;
        }
        self.sidebar.nav_state.as_ref().is_some_and(|nav| {
            nav.folders
                .iter()
                .any(|folder| folder.id == nav_id && types::outbox::is_outbox_name(&folder.name))
        })
    }

    /// Sent messages that have not left yet, as outbox rows of the accounts
    /// in view: those in their undo delay, then those the Service is
    /// sending. Neither is in the database, where the outbox only holds
    /// what the server keeps in its own.
    pub(crate) fn held_send_rows(&self) -> Vec<crate::db::Thread> {
        let only_account = match &self.sidebar.selected_scope {
            rtsk::scope::ViewScope::AllAccounts => None,
            rtsk::scope::ViewScope::Account(account_id) => Some(account_id.as_str()),
            _ => return Vec::new(),
        };
        let waiting = self
            .delayed_sends
            .iter()
            .map(|delayed| (delayed.send_id, delayed.compose.as_ref()));
        let leaving = self
            .in_flight_sends
            .iter()
            .filter_map(|(send_id, origin)| match origin {
                SendOrigin::Detached(compose) => Some((*send_id, compose.as_ref())),
                SendOrigin::Window(_) | SendOrigin::Unsubscribe(_) => None,
            });
        let mut rows: Vec<crate::db::Thread> = waiting
            .chain(leaving)
            .filter_map(|(send_id, compose)| held_send_row(send_id, compose, only_account))
            .collect();
        // Send ids are time-ordered: the latest send first, as in the list.
        rows.sort_by(|a, b| b.id.cmp(&a.id));
        rows
    }

    pub(crate) fn draft_row_in_transit(&self, account: &str, row: &str) -> bool {
        self.delayed_sends
            .iter()
            .any(|held| held.compose.edits_draft_row(account, row))
            || self.in_flight_sends.values().any(|origin| {
                self.dispatch_draft(origin)
                    .is_some_and(|draft| draft.edits_draft_row(account, row))
            })
    }

    pub(crate) fn is_sending_draft(&self, draft: &str) -> bool {
        self.delayed_sends
            .iter()
            .any(|item| item.compose.draft_id == draft)
            || self.in_flight_sends.values().any(|origin| {
                self.dispatch_draft(origin)
                    .is_some_and(|state| state.draft_id == draft)
            })
    }

    /// Give the sidebar the account of every sent message that has not left
    /// yet, the same ones `held_send_rows` lists, for its outbox count.
    pub(crate) fn sync_held_sends(&mut self) {
        let waiting = self
            .delayed_sends
            .iter()
            .map(|delayed| delayed.compose.as_ref());
        let leaving = self
            .in_flight_sends
            .values()
            .filter_map(|origin| match origin {
                SendOrigin::Detached(compose) => Some(compose.as_ref()),
                SendOrigin::Window(_) | SendOrigin::Unsubscribe(_) => None,
            });
        self.sidebar.held_sends = waiting
            .chain(leaving)
            .filter_map(|compose| compose.from_account.as_ref())
            .map(|account| account.id.clone())
            .collect();

        // The message open in the reading pane follows: it can no longer
        // be taken back once the Service sends it, and once sent or taken
        // back it is no longer there to show.
        if let Some(send_id) = self
            .reading_pane
            .held_send
            .as_ref()
            .map(|held| held.send_id.clone())
        {
            let status = self.held_send_source(&send_id).map(|(_, waiting)| waiting);
            if let Some(waiting) = status {
                if let Some(held) = self.reading_pane.held_send.as_mut() {
                    held.cancellable = waiting;
                }
            } else {
                self.reading_pane.held_send = None;
            }
        }
    }

    fn held_send_source(&self, send_id: &str) -> Option<(&ComposeState, bool)> {
        self.delayed_sends
            .iter()
            .find(|delayed| delayed.send_id.to_string() == send_id)
            .map(|delayed| (delayed.compose.as_ref(), true))
            .or_else(|| {
                self.in_flight_sends
                    .iter()
                    .find(|(id, _)| id.to_string() == send_id)
                    .and_then(|(_, origin)| match origin {
                        SendOrigin::Detached(compose) => Some((compose.as_ref(), false)),
                        SendOrigin::Window(_) | SendOrigin::Unsubscribe(_) => None,
                    })
            })
    }

    /// The reading pane's view of a message still in its undo delay or being sent.
    fn held_send_preview(&self, send_id: &str) -> Option<crate::ui::reading_pane::HeldSendPreview> {
        let (compose, cancellable) = self.held_send_source(send_id)?;
        let to: Vec<&str> = compose
            .to
            .tokens
            .iter()
            .chain(&compose.cc.tokens)
            .chain(&compose.bcc.tokens)
            .flat_map(crate::ui::token_input::Token::addresses)
            .map(String::as_str)
            .collect();
        Some(crate::ui::reading_pane::HeldSendPreview {
            send_id: send_id.to_owned(),
            subject: Some(compose.full_subject()).filter(|subject| !subject.is_empty()),
            to: Some(to.join(", ")).filter(|to| !to.is_empty()),
            body: compose.outgoing_body().into(),
            cancellable,
        })
    }

    /// A message entered or left the outbox: recount it, and reload it when
    /// it is on screen.
    pub(crate) fn refresh_outbox(&mut self) -> Task<Message> {
        self.sync_held_sends();
        if self.current_view_is_outbox() {
            self.reload_after_server_change()
        } else {
            Task::none()
        }
    }

    /// A row of the outbox was opened. `None` when it is no held send.
    /// Opening it only reads it: the send goes on. The reading pane offers
    /// to take it back while its undo delay runs.
    pub(crate) fn show_held_send(&mut self, row_id: &str) -> Option<Task<Message>> {
        let send_id = row_id.strip_prefix(crate::db::HELD_SEND_ROW_PREFIX)?;
        self.reading_pane.set_thread(None);
        self.reading_pane.held_send = self.held_send_preview(send_id);
        Some(Task::none())
    }

    /// Take back the sent message `send_id` into its compose, from the
    /// reading pane's "Cancel Sending". One the Service is already sending
    /// cannot be taken back.
    pub(crate) fn cancel_held_send(&mut self, send_id: &str) -> Task<Message> {
        self.reading_pane.held_send = None;
        let Some(index) = self
            .delayed_sends
            .iter()
            .position(|delayed| delayed.send_id.to_string() == send_id)
        else {
            return Task::none();
        };
        let delayed = self.delayed_sends.remove(index);
        if self.delayed_sends.is_empty() {
            self.status_bar.clear_pending_send();
        }
        let reopen = self.restore_compose(delayed.compose, None);
        Task::batch([reopen, self.refresh_outbox()])
    }

    /// Build a MIME message from the compose state, save it to the draft row
    /// as base64url in the `attachments` column, mark the draft `'queued'`,
    /// Validate compose state, run pre-send checks, build a SendRequest, and
    /// dispatch to the action service.
    pub(crate) fn handle_compose_send(&mut self, window_id: iced::window::Id) -> Task<Message> {
        if let Some(PopOutWindow::Compose(state)) = self.pop_out_windows.get_mut(&window_id)
            && !state.sending
        {
            state.archive_after_send = None;
        }
        self.handle_compose_send_inner(window_id, false)
    }

    /// Proceed with sending after the user confirmed the pre-send warning dialog.
    pub(crate) fn handle_compose_send_confirmed(
        &mut self,
        window_id: iced::window::Id,
    ) -> Task<Message> {
        if let Some(PopOutWindow::Compose(state)) = self.pop_out_windows.get_mut(&window_id)
            && !state.sending
            && !state.send_check_warnings.is_empty()
            && let Some(at) = state.scheduling.take()
        {
            return self.schedule_after_check(window_id, at, true);
        }
        self.handle_compose_send_inner(window_id, true)
    }

    /// Schedule the compose message for delivery at `scheduled_at`.
    ///
    /// Graph and JMAP accounts delegate scheduling to the server via
    /// `action.send` (`scheduled_at: Some(...)`); IMAP and Gmail accounts
    /// persist into `scheduled_emails` (`delegation = 'local'`) via
    /// `action.schedule_local_send` so the Service's `scheduled_runner`
    /// dispatches them automatically when due.
    pub(crate) fn handle_compose_send_scheduled(
        &mut self,
        window_id: iced::window::Id,
        scheduled_at: std::time::SystemTime,
    ) -> Task<Message> {
        self.schedule_after_check(window_id, scheduled_at, false)
    }

    fn check_duplicate(
        &mut self,
        window_id: iced::window::Id,
        send_req: &service_api::actions::SendRequest,
        approved_duplicate: bool,
        schedule: Option<std::time::SystemTime>,
    ) -> Option<&mut ComposeState> {
        let fingerprint = send_fingerprint(send_req);
        let now = Instant::now();
        self.recent_sends.retain(|_, until| *until > now);
        let pending = self
            .delayed_sends
            .iter()
            .any(|held| held.compose.send_fingerprint == Some(fingerprint))
            || self.in_flight_sends.values().any(|origin| {
                self.dispatch_draft(origin)
                    .is_some_and(|held| held.send_fingerprint == Some(fingerprint))
            });
        let Some(PopOutWindow::Compose(state)) = self.pop_out_windows.get_mut(&window_id) else {
            return None;
        };
        if !allow_submission(
            state,
            fingerprint,
            pending,
            self.recent_sends.contains_key(&fingerprint),
            approved_duplicate,
        ) {
            if !state.send_check_warnings.is_empty() {
                state.scheduling = schedule;
            }
            return None;
        }
        Some(state)
    }

    fn schedule_after_check(
        &mut self,
        window_id: iced::window::Id,
        scheduled_at: std::time::SystemTime,
        confirmed: bool,
    ) -> Task<Message> {
        let Some(PopOutWindow::Compose(state)) = self.pop_out_windows.get_mut(&window_id) else {
            return Task::none();
        };

        if !state.sending {
            state.archive_after_send = None;
        }
        let approved_duplicate = confirmed
            && state
                .send_check_warnings
                .contains(&crate::send_check::SendWarning::RecentlySent);
        let send_req =
            match prepare_compose_send(state, self.settings.compose_send_check, confirmed) {
                Ok(request) => request,
                Err(ComposeSendBlock::AlreadySending | ComposeSendBlock::ValidationFailed) => {
                    return Task::none();
                }
                Err(ComposeSendBlock::NeedsConfirmation) => {
                    state.scheduling = Some(scheduled_at);
                    return Task::none();
                }
            };

        let account_id = send_req.account_id.clone();
        let server_delegated = self
            .sidebar
            .accounts
            .iter()
            .find(|a| a.id == account_id)
            .is_some_and(|a| matches!(a.provider.as_str(), "graph" | "jmap"));

        let Some(state) =
            self.check_duplicate(window_id, &send_req, approved_duplicate, Some(scheduled_at))
        else {
            return Task::none();
        };
        if crate::APP_DATA_DIR.get().is_none() {
            state.schedule_error = Some(t!("compose.service_not_ready").into_owned());
            return Task::none();
        }
        state.sending = true;
        state.scheduling = Some(scheduled_at);
        state.status = Some(t!("compose.sending").into_owned());
        self.dispatch_send(
            SendOrigin::Window(window_id),
            service_api::PlanId::new_v7(),
            send_req,
            Some((scheduled_at, server_delegated)),
        )
    }

    pub(super) fn handle_compose_send_inner(
        &mut self,
        window_id: iced::window::Id,
        confirmed: bool,
    ) -> Task<Message> {
        let Some(PopOutWindow::Compose(state)) = self.pop_out_windows.get_mut(&window_id) else {
            return Task::none();
        };

        let approved_duplicate = confirmed
            && state
                .send_check_warnings
                .contains(&crate::send_check::SendWarning::RecentlySent);
        let send_req =
            match prepare_compose_send(state, self.settings.compose_send_check, confirmed) {
                Ok(request) => request,
                Err(ComposeSendBlock::AlreadySending | ComposeSendBlock::ValidationFailed) => {
                    return Task::none();
                }
                Err(ComposeSendBlock::NeedsConfirmation) => {
                    return Task::none();
                }
            };

        let delay = crate::ui::settings::types::undo_send_delay(&self.settings.undo_delay);
        let Some(state) = self.check_duplicate(window_id, &send_req, approved_duplicate, None)
        else {
            return Task::none();
        };
        let account_id = send_req.account_id.clone();

        let send_id = service_api::PlanId::new_v7();
        let preview = state
            .archive_target()
            .filter(|(account, _)| account == &account_id);
        if delay.is_zero() && preview.is_none() {
            // The compose stays open until the Service answers; its saved
            // copy leaves Drafts with it, in `handle_send_completed`.
            state.sending = true;
            state.status = Some(t!("compose.sending").into_owned());
            return self.dispatch_send(SendOrigin::Window(window_id), send_id, send_req, None);
        }

        let Some(PopOutWindow::Compose(compose)) = self.pop_out_windows.remove(&window_id) else {
            return Task::none();
        };
        let close = if self.inline_compose == Some(window_id) {
            self.inline_compose = None;
            Task::none()
        } else {
            iced::window::close(window_id)
        };
        // Once sent, the message is no draft: its saved copy leaves Drafts
        // at the click. Only now, with the compose held in the outbox: hiding
        // the row shown moves the reading pane to the next draft, and doing
        // that while the compose was still open closed it as a draft and the
        // send found nothing to send.
        let saved_draft = (account_id, compose.draft_id.clone());
        if let Some((account, thread)) = preview
            && let Some(sender) = &compose.from_account
        {
            self.reading_pane.preview_reply(
                compose.draft_id.clone(),
                send_id.to_string(),
                account,
                thread,
                sender.email.clone(),
                &compose,
            );
        }
        let resumed = self.resume_send_clocks();
        if delay.is_zero() {
            let hide = self.hide_local_draft(saved_draft.0, saved_draft.1);
            let dispatch =
                self.dispatch_send(SendOrigin::Detached(compose), send_id, send_req, None);
            return Task::batch([resumed, close, hide, dispatch, self.refresh_outbox()]);
        }
        self.delayed_sends.push(DelayedSend {
            clock: UndoClock::Running(Instant::now() + delay),
            paused_in_reader: false,
            send_id,
            request: send_req,
            compose,
        });
        let hide = self.hide_local_draft(saved_draft.0, saved_draft.1);
        self.status_bar
            .show_pending_send(t!("compose.waiting_to_send").into_owned());
        Task::batch([
            close,
            hide,
            self.refresh_outbox(),
            resumed,
            wake_send(send_id, delay),
        ])
    }

    pub(crate) fn hover_send(&mut self, id: Option<&str>, over: bool) -> Task<Message> {
        let now = Instant::now();
        let pending = match id {
            Some(id) => self
                .delayed_sends
                .iter_mut()
                .find(|item| item.send_id.to_string() == id),
            None => self.delayed_sends.last_mut(),
        };
        let Some(pending) = pending else {
            return Task::none();
        };
        pending.paused_in_reader = over && id.is_some();
        match pending.clock.hover(over, now) {
            Some(left) => wake_send(pending.send_id, left),
            None => Task::none(),
        }
    }

    // A keyboard shortcut can remove a hovered button without a pointer exit.
    pub(crate) fn resume_hidden_send_buttons(&mut self) -> Task<Message> {
        if !self
            .delayed_sends
            .iter()
            .any(|item| matches!(item.clock, UndoClock::Paused(_)))
        {
            return Task::none();
        }
        let reader = !self.show_settings
            && self.app_mode == crate::app::AppMode::Mail
            && !self.side_panel.studio.open
            && !self.side_panel.library_open
            && self.visible_reader().is_none()
            && self.active_chat.is_none()
            && self.inline_compose_for_selected_thread().is_none();
        let status = self.status_bar.has_pending_send()
            && matches!(
                self.service_health,
                crate::service_client::ServiceHealth::Healthy
            )
            && (!self.side_panel.library_open || crate::ui::theme::azur::workspace(&self.theme()));
        let now = Instant::now();
        Task::batch(self.delayed_sends.iter_mut().filter_map(|pending| {
            if !matches!(pending.clock, UndoClock::Paused(_)) {
                return None;
            }
            let visible = if pending.paused_in_reader {
                reader
                    && self
                        .reading_pane
                        .has_cancel_button(&pending.send_id.to_string())
            } else {
                status
            };
            if visible {
                return None;
            }
            pending.paused_in_reader = false;
            pending
                .clock
                .hover(false, now)
                .map(|left| wake_send(pending.send_id, left))
        }))
    }

    pub(crate) fn resume_send_clocks(&mut self) -> Task<Message> {
        let now = Instant::now();
        Task::batch(self.delayed_sends.iter_mut().filter_map(|pending| {
            pending
                .clock
                .hover(false, now)
                .map(|left| wake_send(pending.send_id, left))
        }))
    }

    /// The undo delay ran out; a cancelled send is no longer queued.
    pub(crate) fn dispatch_delayed_send(&mut self, send_id: service_api::PlanId) -> Task<Message> {
        let Some(index) = self.delayed_sends.iter().position(|d| d.send_id == send_id) else {
            return Task::none();
        };
        // A timer scheduled before a hover can finish after the pointer left.
        if !self.delayed_sends[index].clock.due(Instant::now()) {
            return Task::none();
        }
        let delayed = self.delayed_sends.remove(index);
        if self.delayed_sends.is_empty() {
            self.status_bar.clear_pending_send();
        }
        let dispatched = self.dispatch_send(
            SendOrigin::Detached(delayed.compose),
            delayed.send_id,
            delayed.request,
            None,
        );
        // Now being sent, or back in its compose when it could not be.
        self.sync_held_sends();
        dispatched
    }

    /// Cancel the most recent message still in its undo delay and reopen it.
    pub(crate) fn undo_delayed_send(&mut self) -> Task<Message> {
        let Some(delayed) = self.delayed_sends.pop() else {
            return Task::none();
        };
        if self.delayed_sends.is_empty() {
            self.status_bar.clear_pending_send();
        }
        let reopen = self.restore_compose(delayed.compose, None);
        Task::batch([reopen, self.refresh_outbox()])
    }

    /// Messages still in their undo delay when the app quits: they were
    /// sent, so they go to the Service before it stops.
    pub(crate) fn take_delayed_sends_for_shutdown(&mut self) -> Vec<service_api::SendWireRequest> {
        let Some(app_data_dir) = crate::APP_DATA_DIR.get() else {
            return Vec::new();
        };
        self.status_bar.clear_pending_send();
        std::mem::take(&mut self.delayed_sends)
            .into_iter()
            .filter_map(|delayed| {
                stage_and_build_wire(app_data_dir, delayed.send_id, delayed.request)
                    .map(|mut wire| {
                        wire.message.archive_after_send = delayed.compose.archive_after_send;
                        wire
                    })
                    .inspect_err(|error| log::error!("held send could not be staged: {error}"))
                    .ok()
            })
            .collect()
    }

    /// An undo or failed send always comes back to the main window.
    ///
    /// The message it holds was sent, then taken back or refused: it has
    /// not reached the server and may be newer than any saved draft. It is
    /// marked as changed, so that leaving it files it in Drafts; left
    /// unmarked, opening another folder closed it and the message was gone.
    fn restore_compose(
        &mut self,
        mut compose: Box<ComposeState>,
        status: Option<String>,
    ) -> Task<Message> {
        self.reading_pane.settle_reply(&compose.draft_id, false);
        compose.sending = false;
        compose.status = status;
        compose.draft_dirty = true;
        if let Some(account) = compose.from_account.as_ref() {
            self.show_local_draft_again(&account.id, &compose.draft_id);
        }
        compose.inline = true;
        self.waiting_composes.push_back(compose);
        if self.release_inline_compose() {
            self.resume_waiting_compose();
        } else {
            // Keep the other editor and its unsaved text on screen.
            self.save_waiting_composes();
        }
        self.show_mail_view()
    }

    pub(crate) fn resume_waiting_compose(&mut self) {
        if self.inline_compose.is_none()
            && self.main_close == crate::app::MainClose::NotAsked
            && let Some(compose) = self.waiting_composes.pop_front()
        {
            let id = iced::window::Id::unique();
            self.pop_out_windows
                .insert(id, PopOutWindow::Compose(compose));
            self.inline_compose = Some(id);
        }
    }

    pub(crate) fn uncertain_send(&mut self, mut origin: SendOrigin) -> Task<Message> {
        let status = t!("compose.uncertain").into_owned();
        match &mut origin {
            SendOrigin::Window(id) => {
                if let Some(PopOutWindow::Compose(state)) = self.pop_out_windows.get_mut(id) {
                    state.send_uncertain = true;
                    state.draft_dirty = true;
                }
            }
            SendOrigin::Detached(state) => state.send_uncertain = true,
            SendOrigin::Unsubscribe(_) => {}
        }
        self.status_bar.show_confirmation(status.clone());
        let restore = self.fail_send(origin, status);
        Task::batch([restore, self.refresh_outbox()])
    }

    fn dispatch_draft<'a>(&'a self, origin: &'a SendOrigin) -> Option<&'a ComposeState> {
        match origin {
            SendOrigin::Window(id) => match self.pop_out_windows.get(id) {
                Some(PopOutWindow::Compose(state)) => Some(state),
                _ => None,
            },
            SendOrigin::Detached(state) => Some(state),
            SendOrigin::Unsubscribe(_) => None,
        }
    }

    fn clear_rejected_submission(&self, origin: &SendOrigin) {
        if let Some(draft) = self.dispatch_draft(origin)
            && !draft.send_uncertain
            && let Some(root) = crate::APP_DATA_DIR.get()
        {
            crate::draft_files::clear_submission(root, &draft.draft_id);
            if let Some(id) = &draft.send_draft_id {
                crate::draft_files::clear_submission(root, id);
            }
        }
    }

    /// Report a send that could not be handed to the Service.
    fn fail_send(&mut self, origin: SendOrigin, status: String) -> Task<Message> {
        self.clear_rejected_submission(&origin);
        match origin {
            SendOrigin::Window(window_id) => {
                self.compose_send_failed(window_id, status);
                Task::none()
            }
            SendOrigin::Detached(compose) => self.restore_compose(compose, Some(status)),
            SendOrigin::Unsubscribe((account_id, message_id)) => self.finish_unsubscribe(
                &account_id,
                &message_id,
                crate::unsubscribe::UnsubscribeStatus::Failed(status),
            ),
        }
    }

    /// Send a `mailto:` unsubscribe message; its outcome settles the
    /// reading pane bar of the message with this id.
    pub(crate) fn dispatch_unsubscribe_send(
        &mut self,
        message_id: String,
        request: service_api::actions::SendRequest,
    ) -> Task<Message> {
        self.dispatch_send(
            SendOrigin::Unsubscribe((request.account_id.clone(), message_id)),
            service_api::PlanId::new_v7(),
            request,
            None,
        )
    }

    pub(crate) fn handle_send_dispatch_failed(
        &mut self,
        send_id: service_api::PlanId,
        error: &str,
        uncertain: bool,
    ) -> Task<Message> {
        let Some(origin) = self.in_flight_sends.remove(&send_id) else {
            return Task::none();
        };
        if uncertain {
            return self.uncertain_send(origin);
        }
        let failed = self.fail_send(
            origin,
            t!("compose.send_failed", error = error).into_owned(),
        );
        Task::batch([failed, self.refresh_outbox()])
    }

    /// Route the Service's verdict on a send to where it came from.
    pub(crate) fn finish_send(
        &mut self,
        origin: SendOrigin,
        outcome: &service_api::actions::ActionOutcome,
    ) -> Task<Message> {
        if matches!(
            outcome,
            service_api::actions::ActionOutcome::Failed { .. }
                | service_api::actions::ActionOutcome::LocalOnly { .. }
        ) {
            self.clear_rejected_submission(&origin);
        }
        if matches!(outcome, service_api::actions::ActionOutcome::Success)
            && let Some(fingerprint) = self
                .dispatch_draft(&origin)
                .and_then(|draft| draft.send_fingerprint)
        {
            self.recent_sends
                .insert(fingerprint, Instant::now() + Duration::from_secs(600));
        }
        // Use the source account and conversation captured at reply time.
        // Selection and the sending identity can both change during the undo delay.
        let archive = self
            .dispatch_draft(&origin)
            .filter(|_| matches!(outcome, service_api::actions::ActionOutcome::Success))
            .and_then(|draft| draft.archive_after_send.clone());
        let settled = match origin {
            SendOrigin::Window(window_id) => self.handle_send_completed(window_id, outcome),
            SendOrigin::Detached(compose) => {
                self.reading_pane.settle_reply(
                    &compose.draft_id,
                    matches!(
                        outcome,
                        service_api::actions::ActionOutcome::Success
                            | service_api::actions::ActionOutcome::NoOp
                    ),
                );
                let settled = match outcome {
                    service_api::actions::ActionOutcome::Success
                    | service_api::actions::ActionOutcome::NoOp => {
                        self.status_bar
                            .show_confirmation(t!("compose.message_sent").into_owned());
                        self.delete_sent_draft(&compose)
                    }
                    service_api::actions::ActionOutcome::Failed { error }
                    | service_api::actions::ActionOutcome::LocalOnly { reason: error, .. } => {
                        let status =
                            t!("compose.send_failed", error = error.user_message()).into_owned();
                        self.restore_compose(compose, Some(status))
                    }
                };
                // The message left the outbox, sent or back in its compose.
                Task::batch([settled, self.refresh_outbox()])
            }
            SendOrigin::Unsubscribe((account_id, message_id)) => {
                let status = match outcome {
                    service_api::actions::ActionOutcome::Success
                    | service_api::actions::ActionOutcome::NoOp => {
                        crate::unsubscribe::UnsubscribeStatus::Done
                    }
                    service_api::actions::ActionOutcome::Failed { error }
                    | service_api::actions::ActionOutcome::LocalOnly { reason: error, .. } => {
                        crate::unsubscribe::UnsubscribeStatus::Failed(error.user_message())
                    }
                };
                self.finish_unsubscribe(&account_id, &message_id, status)
            }
        };
        let settled = if matches!(outcome, service_api::actions::ActionOutcome::Success) {
            Task::batch([settled, self.reload_daily_items()])
        } else {
            settled
        };
        if let Some(target) = archive {
            Task::batch([settled, self.track_queued_archive(target)])
        } else {
            settled
        }
    }

    /// The local worker has already queued this action. Register its result
    /// with the normal undo/error handling without submitting a second copy.
    fn track_queued_archive(&mut self, archive: service_api::ArchiveAfterSend) -> Task<Message> {
        use crate::action_resolve as ar;
        let intent = ar::MailActionIntent::Archive;
        let threads = vec![(archive.account_id, archive.thread_id)];
        let messages = ar::MessageTargets::new();
        let resolved = ar::resolve_intent(
            intent.clone(),
            &ar::UiContext {
                selection: self.sidebar.selection.clone(),
            },
        );
        let Some(mut plan) =
            ar::build_execution_plan(resolved, &threads, &messages, &mut self.thread_list)
        else {
            return Task::none();
        };
        plan.replay = ar::Replay::Fresh(ar::RedoAction {
            intent,
            threads,
            messages,
        });
        let advance = plan.hidden.held_selection;
        let _ = self.nav_generation.next();
        let _ = self.thread_generation.next();
        self.pending_action_plans.insert(
            archive.plan_id,
            crate::app::PendingActionPlan {
                plan,
                outcomes: Vec::new(),
                state: crate::app::PlanState::Acked,
                applied_outcomes: Default::default(),
                undo_description: None,
            },
        );
        if advance {
            self.handle_thread_list(crate::ui::thread_list::ThreadListMessage::AutoAdvance)
        } else {
            Task::none()
        }
    }

    /// Dispatch send through the Service via `action.send` IPC.
    ///
    /// Phase 2 task 13. UI writes attachment bytes to
    /// `<app_data>/staging/<send_id>/<index>.bin` (UI-owned), then
    /// issues the IPC. Service handler verifies SHA-256, atomically
    /// renames into the Service-owned vault, journals the send, and
    /// returns `SendAck`. The compose window stays in "sending"
    /// until the eventual `ActionCompleted` notification (matching
    /// `send_id`) fires `Message::SendCompleted`.
    fn dispatch_send(
        &mut self,
        origin: SendOrigin,
        send_id: service_api::PlanId,
        request: service_api::actions::SendRequest,
        schedule: Option<(std::time::SystemTime, bool)>,
    ) -> Task<Message> {
        let Some(client) = self.service_client.as_ref().cloned() else {
            return self.fail_send(origin, t!("compose.send_unavailable").into_owned());
        };
        let app_data_dir = crate::APP_DATA_DIR
            .get()
            .expect("APP_DATA_DIR set before send")
            .clone();

        if let Some(draft) = self.dispatch_draft(&origin)
            && let Err(error) = crate::draft_files::mark_submission(&app_data_dir, &draft.draft_id)
                .and_then(|()| {
                    crate::draft_files::mark_submission(&app_data_dir, &request.draft_id)
                })
        {
            return self.fail_send(
                origin,
                t!("compose.send_failed", error = error.to_string()).into_owned(),
            );
        }

        // Track the in-flight send so the ActionCompleted notification
        // reaches where it came from.
        let archive = self
            .dispatch_draft(&origin)
            .and_then(|draft| draft.archive_after_send.clone());
        if let SendOrigin::Detached(compose) = &origin {
            self.reading_pane.sending_reply(&compose.draft_id);
        }
        self.in_flight_sends.insert(send_id, origin);

        let staging_dir = app_data_dir.join("staging").join(send_id.to_string());
        Task::perform(
            async move {
                // Stage off the UI thread so streaming multi-gigabyte files
                // into `<app_data>/staging/<send_id>/` never stalls rendering.
                let staged = tokio::task::spawn_blocking(move || {
                    stage_and_build_wire(&app_data_dir, send_id, request)
                })
                .await
                .map_err(|e| format!("stage task panicked: {e}"))
                .and_then(|res| res);
                let result = match staged {
                    Ok(mut wire) => {
                        wire.message.archive_after_send = archive;
                        if let Some((at, delegated)) = schedule {
                            wire.scheduled_at = Some(at);
                            wire.message.scheduled_at = Some(at);
                            if delegated {
                                client
                                    .send_email(wire)
                                    .await
                                    .map(|_| false)
                                    .map_err(|error| dispatch_error(&error))
                            } else {
                                client
                                    .schedule_local_send(wire)
                                    .await
                                    .map(|_| true)
                                    .map_err(|error| dispatch_error(&error))
                            }
                        } else {
                            client
                                .send_email(wire)
                                .await
                                .map(|_| false)
                                .map_err(|error| dispatch_error(&error))
                        }
                    }
                    Err(error) => Err((error, false)),
                };
                (send_id, staging_dir, result)
            },
            move |(send_id, staging_dir, result)| {
                // Cleanup the staging directory regardless of ack
                // outcome: on success the bytes are now in the
                // Service vault, on failure they're not in the
                // vault and the user will retry from compose state.
                let _ = std::fs::remove_dir_all(&staging_dir);
                match result {
                    // Ack received: the Service journaled the send. The
                    // worker will dispatch SMTP and emit ActionCompleted;
                    // the in_flight_sends entry routes that to the
                    // compose window. Nothing to do at the UI layer
                    // here.
                    Ok(false) => Message::Noop,
                    Ok(true) => Message::LocalScheduleAccepted(send_id),
                    // Staging or IPC failure: back to the compose.
                    Err((error, uncertain)) => Message::SendDispatchFailed {
                        send_id,
                        error,
                        uncertain,
                    },
                }
            },
        )
    }

    /// A compose that was sent is no longer a draft: drop the copy saved
    /// while it was being written. The send travels under its own id, so
    /// the Service only clears that one, and the saved copy would otherwise
    /// stay in Drafts.
    fn delete_sent_draft(&mut self, compose: &ComposeState) -> Task<Message> {
        if let (Some(root), Some(id)) = (crate::APP_DATA_DIR.get(), &compose.send_draft_id) {
            crate::draft_files::clear_submission(root, id);
        }
        match compose.from_account.as_ref() {
            Some(account) => self.delete_draft(account.id.clone(), compose.draft_id.clone()),
            None => Task::none(),
        }
    }

    /// Handle send completion: close compose on success, restore on failure.
    pub(crate) fn handle_send_completed(
        &mut self,
        window_id: iced::window::Id,
        outcome: &service_api::actions::ActionOutcome,
    ) -> Task<Message> {
        match outcome {
            service_api::actions::ActionOutcome::Success
            | service_api::actions::ActionOutcome::NoOp => {
                let confirmation =
                    match self
                        .pop_out_windows
                        .get(&window_id)
                        .and_then(|window| match window {
                            PopOutWindow::Compose(state) => state.scheduling,
                            _ => None,
                        }) {
                        Some(at) => {
                            let time =
                                crate::pop_out::compose::schedule::format_scheduled_confirmation(
                                    at,
                                );
                            t!("compose.schedule.scheduled_toast", time = time).into_owned()
                        }
                        _ => t!("compose.message_sent").into_owned(),
                    };
                self.status_bar.show_confirmation(confirmation);
                if let Some(PopOutWindow::Compose(state)) = self.pop_out_windows.get(&window_id)
                    && let (Some(root), Some(id)) =
                        (crate::APP_DATA_DIR.get(), &state.send_draft_id)
                {
                    crate::draft_files::clear_submission(root, id);
                }
                let saved_draft = match self.pop_out_windows.get(&window_id) {
                    Some(PopOutWindow::Compose(compose)) => compose
                        .from_account
                        .as_ref()
                        .map(|account| (account.id.clone(), compose.draft_id.clone())),
                    _ => None,
                };
                // Closed first: hiding the row shown moves the reading pane
                // to the next draft, which must not find this compose open.
                let close = self.close_compose(window_id);
                let forget = match saved_draft {
                    Some((account_id, draft_id)) => {
                        let hide = self.hide_local_draft(account_id.clone(), draft_id.clone());
                        Task::batch([hide, self.delete_draft(account_id, draft_id)])
                    }
                    None => Task::none(),
                };
                Task::batch([close, forget])
            }
            // LocalOnly should not occur for send (send uses Failed for all
            // failures), but handle it defensively as failure for safety.
            service_api::actions::ActionOutcome::Failed { error }
            | service_api::actions::ActionOutcome::LocalOnly { reason: error, .. } => {
                self.compose_send_failed(
                    window_id,
                    t!("compose.send_failed", error = error.user_message()).into_owned(),
                );
                Task::none()
            }
        }
    }

    /// A send from a compose still open did not go: the compose says why,
    /// and its saved copy is a draft again.
    fn compose_send_failed(&mut self, window_id: iced::window::Id, status: String) {
        let Some(PopOutWindow::Compose(state)) = self.pop_out_windows.get_mut(&window_id) else {
            return;
        };
        state.sending = false;
        state.scheduling = None;
        state.status = Some(status);
        let saved_draft = state
            .from_account
            .as_ref()
            .map(|account| (account.id.clone(), state.draft_id.clone()));
        if let Some((account_id, draft_id)) = saved_draft {
            self.show_local_draft_again(&account_id, &draft_id);
        }
    }
}

/// Hand messages held for their undo delay to the Service at quit. The
/// Service journals each one, so it goes out even if it stops right after.
pub(crate) async fn submit_held_sends(
    client: &ServiceClient,
    held: Vec<service_api::SendWireRequest>,
) {
    let Some(app_data_dir) = crate::APP_DATA_DIR.get() else {
        return;
    };
    for wire in held {
        let staging_dir = app_data_dir.join("staging").join(wire.send_id.to_string());
        if let Err(error) = client.send_email(wire).await {
            log::error!("held send was not handed to the Service: {error}");
        }
        let _ = std::fs::remove_dir_all(&staging_dir);
    }
}

/// Stage every attachment under `<app_data>/staging/<send_id>/`,
/// SHA-256 the bytes, and assemble a `SendWireRequest` referencing
/// the staged paths. Removes the staging directory and returns the
/// first error if any per-attachment write fails - the caller
/// surfaces the error in the compose status line.
///
/// Synchronous. Attachments are typically small (the dev fixtures
/// cap at ~50 MB) and the staging write happens on the iced runtime
/// only when the user clicks Send; the brief blocking is
/// indistinguishable from the existing in-process MIME build.
fn stage_and_build_wire(
    app_data_dir: &std::path::Path,
    send_id: service_api::PlanId,
    request: service_api::actions::SendRequest,
) -> Result<service_api::SendWireRequest, String> {
    let staging_dir: PathBuf = app_data_dir.join("staging").join(send_id.to_string());
    if let Err(error) = std::fs::create_dir_all(&staging_dir) {
        return Err(format!(
            "create staging dir {}: {error}",
            staging_dir.display()
        ));
    }

    let mut wire_attachments = Vec::with_capacity(request.attachments.len());
    for (index, att) in request.attachments.into_iter().enumerate() {
        let relative = format!("{index}.bin");
        let staged_path = staging_dir.join(&relative);
        let (content_hash, size) = if let Some(src_path) = att.file_path {
            match copy_and_hash_file(&src_path, &staged_path) {
                Ok(pair) => pair,
                Err(error) => {
                    let _ = std::fs::remove_dir_all(&staging_dir);
                    return Err(format!(
                        "stage {} -> {}: {error}",
                        src_path.display(),
                        staged_path.display()
                    ));
                }
            }
        } else {
            if let Err(error) = write_atomic(&staged_path, &att.data) {
                let _ = std::fs::remove_dir_all(&staging_dir);
                return Err(format!("write staging {}: {error}", staged_path.display()));
            }
            (
                *rtsk::blob_hash::BlobHash::hash(&att.data).as_bytes(),
                att.data.len() as u64,
            )
        };
        wire_attachments.push(service_api::SendWireAttachment {
            source: service_api::SendAttachmentSource::StagingFile {
                relative_path: relative,
                content_hash,
            },
            size,
            mime: att.mime_type,
            filename: att.filename,
            content_id: att.content_id,
            delivery: att.delivery,
            cloud_host: att.cloud_host,
        });
    }

    Ok(service_api::SendWireRequest {
        send_id,
        from_account_id: request.account_id,
        message: service_api::SendWireMessage {
            archive_after_send: None,
            draft_id: request.draft_id,
            from: request.from,
            to: request.to,
            cc: request.cc,
            bcc: request.bcc,
            subject: request.subject,
            body_html: request.body_html,
            body_text: request.body_text,
            in_reply_to: request.in_reply_to,
            references: request.references,
            thread_id: request.thread_id,
            source_message_id: request.source_message_id,
            intent: wire_send_intent(request.intent),
            scheduled_at: None,
            request_read_receipt: request.request_read_receipt,
            importance: request.importance,
        },
        attachments: wire_attachments,
        scheduled_at: None,
    })
}

fn wire_send_intent(intent: SendIntent) -> service_api::SendIntent {
    match intent {
        SendIntent::New => service_api::SendIntent::New,
        SendIntent::Reply => service_api::SendIntent::Reply,
        SendIntent::Forward => service_api::SendIntent::Forward,
    }
}

/// Write bytes to a file. Uses `File::create` + `write_all` rather
/// than tempfile-rename: the staging directory is freshly created
/// for each send_id, so there is no concurrent-writer concern.
fn write_atomic(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut file = std::fs::File::create(path)?;
    file.write_all(bytes)?;
    Ok(())
}

/// Stream a disk-backed file into staging while computing its BLAKE3 hash
/// in a single 256 KiB buffered pass, avoiding gigabyte RAM allocations.
fn copy_and_hash_file(
    src: &std::path::Path,
    dst: &std::path::Path,
) -> std::io::Result<([u8; 32], u64)> {
    let mut reader = std::fs::File::open(src)?;
    let mut writer = std::fs::File::create(dst)?;
    let mut hasher = blake3::Hasher::new();
    let mut buf = vec![0u8; 256 * 1024];
    let mut total = 0u64;
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        writer.write_all(&buf[..n])?;
        total = total.saturating_add(n as u64);
    }
    Ok((*hasher.finalize().as_bytes(), total))
}

fn send_intent_from_mode(mode: &ComposeMode) -> SendIntent {
    match mode {
        ComposeMode::New => SendIntent::New,
        ComposeMode::Reply { .. } | ComposeMode::ReplyAll { .. } => SendIntent::Reply,
        ComposeMode::Forward { .. } => SendIntent::Forward,
    }
}

#[derive(Debug, PartialEq, Eq)]
enum ComposeSendBlock {
    AlreadySending,
    ValidationFailed,
    NeedsConfirmation,
}

fn prepare_compose_send(
    state: &mut ComposeState,
    send_check_enabled: bool,
    confirmed: bool,
) -> Result<service_api::actions::SendRequest, ComposeSendBlock> {
    if state.sending {
        return Err(ComposeSendBlock::AlreadySending);
    }

    if state.loading_original {
        return Err(ComposeSendBlock::ValidationFailed);
    }
    if state.pending_signature.is_some() {
        state.status = Some(
            crate::studio::surface::tr(
                "Selecting a signature. Try sending again in a moment.",
                "Choix de la signature en cours. Réessayez dans un instant.",
            )
            .into(),
        );
        return Err(ComposeSendBlock::ValidationFailed);
    }
    if !state.attachments_ready() {
        state.missing_files_dialog_open = state.missing_draft_files && state.pending_drops == 0;
        return Err(ComposeSendBlock::ValidationFailed);
    }
    if state.has_unresolved_group() {
        state.status = Some(t!("compose.unresolved_group").into_owned());
        return Err(ComposeSendBlock::ValidationFailed);
    }
    let to = crate::ui::token_input::recipient_addresses(&state.to.tokens);
    let cc = crate::ui::token_input::recipient_addresses(&state.cc.tokens);
    let bcc = crate::ui::token_input::recipient_addresses(&state.bcc.tokens);
    if to.is_empty() && cc.is_empty() && bcc.is_empty() {
        state.status = Some(t!("compose.add_recipient_status").into_owned());
        return Err(ComposeSendBlock::ValidationFailed);
    }

    if !confirmed {
        let mut warnings = if send_check_enabled {
            crate::send_check::check_before_send(
                &state.authored_plain_text(),
                &state.subject,
                state.attachments.len(),
            )
        } else {
            Vec::new()
        };
        if state.send_uncertain {
            warnings.insert(0, crate::send_check::SendWarning::DeliveryUncertain);
        }
        if !warnings.is_empty() {
            state.send_check_warnings = warnings;
            return Err(ComposeSendBlock::NeedsConfirmation);
        }
    }
    state.send_check_warnings.clear();

    let Some(account_info) = state.from_account.as_ref().cloned() else {
        state.status = Some(t!("compose.no_sending_account").into_owned());
        return Err(ComposeSendBlock::ValidationFailed);
    };

    let from = if let Some(ref name) = account_info.display_name {
        format!("{name} <{}>", account_info.email)
    } else {
        account_info.email.clone()
    };

    let subject = Some(state.full_subject()).filter(|subject| !subject.is_empty());

    let (body_html, body_text) = state.outgoing_body();
    let mail_token = uuid::Uuid::new_v4().simple().to_string();
    let (body_html, inline_images) =
        crate::signature_html::extract_data_images(&body_html, &mail_token);
    let body_html = crate::signature_html::pin_image_sizes(&body_html);

    let attachments: Vec<SendAttachment> = state
        .attachments
        .iter()
        .map(|a| {
            if let Some(path) = a.data.file_path() {
                SendAttachment {
                    filename: a.name.clone(),
                    mime_type: a.mime_type.clone(),
                    data: Default::default(),
                    file_path: Some(path.to_path_buf()),
                    size: a.size_bytes(),
                    content_id: None,
                    delivery: a.delivery,
                    cloud_host: a.cloud_host.clone(),
                }
            } else {
                let raw = state
                    .attachment_bytes(a)
                    .map(|arc| arc.as_ref().clone())
                    .unwrap_or_default();
                let size = raw.len() as u64;
                SendAttachment {
                    filename: a.name.clone(),
                    mime_type: a.mime_type.clone(),
                    data: raw.into(),
                    file_path: None,
                    size,
                    content_id: None,
                    delivery: a.delivery,
                    cloud_host: a.cloud_host.clone(),
                }
            }
        })
        .chain(inline_images.into_iter().map(|image| {
            let size = image.data.len() as u64;
            SendAttachment {
                filename: image.filename,
                mime_type: image.mime_type,
                data: image.data.into(),
                file_path: None,
                size,
                content_id: Some(image.content_id),
                delivery: service_api::AttachmentDelivery::Attached,
                cloud_host: service_api::CloudAttachmentHost::Auto,
            }
        }))
        .collect();

    // Reuse draft_id on retry so the action updates the existing
    // 'failed' row instead of creating a new one.
    let draft_id = state
        .send_draft_id
        .get_or_insert_with(|| uuid::Uuid::new_v4().to_string())
        .clone();

    Ok(service_api::actions::SendRequest {
        draft_id,
        account_id: account_info.id,
        from,
        to,
        cc,
        bcc,
        subject,
        body_html,
        body_text,
        attachments,
        in_reply_to: state.reply_message_id.clone(),
        references: state.reply_message_id.clone(),
        thread_id: state.reply_thread_id.clone(),
        source_message_id: state.reply_source_message_id.clone(),
        intent: send_intent_from_mode(&state.mode),
        request_read_receipt: state.request_read_receipt,
        importance: state.importance,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hovering_keeps_only_the_unused_undo_time_and_ignores_stale_timers() {
        let start = Instant::now();
        let at = |seconds| start + Duration::from_secs(seconds);
        let mut clock = UndoClock::Running(at(10));
        assert_eq!(clock.hover(true, at(7)), None);
        assert!(!clock.due(at(10)));
        assert_eq!(clock.hover(false, at(20)), Some(Duration::from_secs(3)));
        assert_eq!(clock.hover(false, at(21)), None);
        assert!(!clock.due(at(22)));
        clock.hover(true, at(23));
        assert!(clock.due(at(23)));
    }
    use crate::pop_out::compose::{AccountInfo, ComposeMessage, HtmlBlock, update_compose};
    use crate::send_check::SendWarning;

    fn sample_compose(subject: &str, body_html: &str) -> ComposeState {
        let mut state = ComposeState::new(&[]).with_recipient("alice@example.com".to_string());
        state.from_account = Some(AccountInfo {
            id: "acc-1".to_string(),
            email: "me@example.com".to_string(),
            display_name: Some("Me".to_string()),
            account_name: None,
            provider: "microsoft".to_string(),
        });
        state.subject = subject.to_string();
        state.body = rte::EditorState::from_html(body_html);
        state
    }

    #[test]
    fn a_reopened_copy_requires_specific_approval_after_a_successful_send() {
        let mut state = sample_compose("Test", "<p>Text</p>");
        let mut request = prepare_compose_send(&mut state, false, false).expect("first");
        let sent = send_fingerprint(&request);
        request.draft_id = "server-copy-2".into();
        request.body_html = "<div>Text</div>".into();
        request.to.push("ALICE@example.com".into());
        assert_eq!(sent, send_fingerprint(&request));
        assert!(!allow_submission(&mut state, sent, true, false, true));
        assert!(allow_submission(&mut state, sent, false, false, false));
        assert!(!allow_submission(&mut state, sent, false, true, false));
        assert_eq!(state.send_check_warnings, vec![SendWarning::RecentlySent]);
        assert!(allow_submission(&mut state, sent, false, true, true));
        request.attachments.push(SendAttachment {
            filename: "report.txt".into(),
            mime_type: "text/plain".into(),
            data: vec![1u8].into(),
            file_path: None,
            size: 1,
            content_id: None,
            delivery: service_api::AttachmentDelivery::Attached,
            cloud_host: service_api::CloudAttachmentHost::Auto,
        });
        let attached = send_fingerprint(&request);
        assert_ne!(sent, attached);
        request.attachments[0].data = vec![2u8].into();
        assert_ne!(attached, send_fingerprint(&request));
        request.attachments.clear();
        request.body_text.push_str("changed");
        let changed = send_fingerprint(&request);
        assert_ne!(sent, changed);
        assert!(!allow_submission(&mut state, changed, false, true, true));
        request.account_id = "other".into();
        assert_ne!(changed, send_fingerprint(&request));
    }

    #[test]
    fn closing_after_switching_accounts_writes_a_separate_draft_for_the_sender() {
        let mut state = sample_compose("Test", "<p>Message</p>");
        state.saved_draft = true;
        state.source_draft_thread = Some(("acc-1".into(), "original".into()));
        let original = state.draft_id.clone();
        let mut sender = state.from_account.clone().expect("sender");
        update_compose(
            &mut state,
            ComposeMessage::FromAccountChanged(sender.clone()),
        );
        assert_eq!(state.draft_id, original);
        sender.id = "acc-2".into();
        sender.email = "work@example.org".into();
        update_compose(&mut state, ComposeMessage::FromAccountChanged(sender));
        state.prepare_tab_close();
        let saved = super::super::compose_draft::draft_params_from_compose(&state);
        assert!(state.draft_dirty && !state.saved_draft);
        assert_ne!(saved.id, original);
        assert_eq!(saved.account_id, "acc-2");
        assert_eq!(saved.from_email.as_deref(), Some("work@example.org"));
        assert!(!state.edits_draft_row("acc-1", "original"));
    }

    #[test]
    fn a_newly_saved_group_keeps_all_members_in_the_original_field() {
        use crate::pop_out::compose::{BulkPasteBanner, GroupSaveSuccess, RecipientField};
        let mut state = sample_compose("Test", "<p>Message</p>")
            .with_recipient("second@example.invalid".into());
        state.bcc = std::mem::take(&mut state.to);
        state.bulk_paste_banner = Some(BulkPasteBanner {
            field: RecipientField::Bcc,
            count: 2,
            token_ids: state.bcc.tokens.iter().map(|t| t.id).collect(),
        });
        update_compose(
            &mut state,
            ComposeMessage::GroupSaveResult(Ok(GroupSaveSuccess {
                group_id: "group".into(),
                name: "Team".into(),
                member_count: 2,
            })),
        );
        assert_eq!(state.bcc.tokens.len(), 1);
        assert!(state.bcc.tokens[0].is_group);
        let saved = super::super::compose_draft::draft_params_from_compose(&state);
        assert_eq!(
            saved.bcc_addresses.as_deref(),
            Some("alice@example.com,second@example.invalid")
        );
        let request = prepare_compose_send(&mut state, false, false).expect("two valid recipients");
        assert!(request.to.is_empty() && request.cc.is_empty());
        assert_eq!(request.bcc, ["alice@example.com", "second@example.invalid"]);
    }

    #[test]
    fn dropping_ends_hover_before_io_and_blocks_sending_until_every_read_finishes() {
        let mut state = sample_compose("Test", "<p>Message</p>");
        let first = std::time::Instant::now();
        let second = first + std::time::Duration::from_millis(1);
        update_compose(&mut state, ComposeMessage::FileHover(Some(first)));
        state.begin_drop();
        assert!(state.file_hover.is_none());
        state.begin_drop();
        let failed = || ComposeMessage::FileDropped {
            file: crate::pop_out::compose::DroppedFile::Unreadable {
                name: "test".into(),
                error: "offline".into(),
            },
            limit: 500,
        };
        update_compose(&mut state, ComposeMessage::FileHover(Some(second)));
        update_compose(&mut state, failed());
        update_compose(&mut state, ComposeMessage::HoverExpired(first));
        assert_eq!(state.file_hover, Some(second));
        assert_eq!(
            prepare_compose_send(&mut state, false, true).err(),
            Some(ComposeSendBlock::ValidationFailed)
        );
        update_compose(&mut state, ComposeMessage::HoverExpired(second));
        assert!(state.file_hover.is_none());
        update_compose(&mut state, failed());
        assert!(state.rejected_file.is_some());
        assert!(state.attachments_ready());
    }

    #[test]
    fn importance_survives_local_drafts_without_becoming_part_of_the_message() {
        for priority in [
            None,
            Some(types::ImportanceLevel::High),
            Some(types::ImportanceLevel::Low),
        ] {
            let mut compose = sample_compose("Priority", "<p>Text</p>");
            compose.importance = priority;
            compose.manual_signature = true;
            let draft: rtsk::db::types::DbLocalDraft = serde_json::from_value(serde_json::json!({
                "id":"draft","account_id":"acc-1","body_html":compose.draft_html(),
                "created_at":0,"updated_at":0,"sync_status":"local"
            }))
            .expect("local draft");
            let restored = ComposeState::from_local_draft(&[], &[], &draft);
            assert_eq!(restored.importance, priority);
            assert!(restored.manual_signature);
            let (html, _) = restored.outgoing_body();
            assert!(html.contains("Text") && !html.contains("courly-importance"));
            let request = prepare_compose_send(&mut compose, false, false).expect("prepared");
            assert_eq!(request.importance, priority);
        }
    }

    #[test]
    fn missing_files_need_explicit_acceptance_before_a_draft_can_be_sent() {
        let mut state = sample_compose("Test", "<p>Message</p>");
        state.missing_draft_files = true;
        assert_eq!(
            prepare_compose_send(&mut state, false, true).err(),
            Some(ComposeSendBlock::ValidationFailed)
        );
        assert!(state.missing_files_dialog_open);
        assert!(!state.can_send_from_keyboard());
        update_compose(&mut state, ComposeMessage::DismissMissingDraftFiles);
        assert!(!state.missing_files_dialog_open);
        assert!(!state.attachments_ready());
        assert!(state.can_send_from_keyboard());
        assert_eq!(
            prepare_compose_send(&mut state, false, false).err(),
            Some(ComposeSendBlock::ValidationFailed)
        );
        assert!(state.missing_files_dialog_open);
        update_compose(&mut state, ComposeMessage::AcceptMissingDraftFiles);
        assert!(!state.missing_files_dialog_open);
        assert!(prepare_compose_send(&mut state, false, true).is_ok());
    }

    #[test]
    fn replacing_a_manual_signature_rejects_stale_results_and_preserves_the_body() {
        let mut state = sample_compose("Test", "<p>Message</p>");
        let old = uuid::Uuid::new_v4();
        let pick = |request, value: &str| ComposeMessage::SignatureResolved {
            request,
            signature_id: Some(value.into()),
            signature_html: Some(format!("<div>{value}</div>")),
        };
        state.manual_signature = true;
        state.pending_signature = Some(old);
        update_compose(&mut state, pick(old, "Previous"));
        let current = uuid::Uuid::new_v4();
        state.pending_signature = Some(current);
        update_compose(&mut state, pick(current, "Selected"));
        update_compose(&mut state, pick(old, "Previous"));
        let (body, _) = state.outgoing_body();
        assert_eq!(body.matches("Selected").count(), 1);
        assert!(body.contains("Message") && !body.contains("Previous"));
        assert!(state.manual_signature);
        let draft:rtsk::db::types::DbLocalDraft=serde_json::from_value(serde_json::json!({
            "id":"draft","account_id":"acc-1","from_email":"desk@example.com","body_html":state.draft_html(),
            "created_at":0,"updated_at":0,"sync_status":"local"
        })).expect("local draft");
        let accounts = [crate::db::Account {
            id: "acc-1".into(),
            email: "parent@example.com".into(),
            display_name: None,
            provider: "graph".into(),
            account_name: None,
            account_color: None,
            last_sync_at: None,
            token_expires_at: None,
            is_active: true,
            sort_order: 0,
            is_deleting: false,
        }];
        let mut shared = [crate::db::SharedMailbox {
            account_id: "acc-1".into(),
            mailbox_id: "desk@example.com".into(),
            display_name: None,
            is_sync_enabled: true,
            revoked_at: None,
        }];
        let restored = ComposeState::from_local_draft(&accounts, &shared, &draft);
        assert_eq!(
            restored.from_account.as_ref().expect("shared sender").email,
            "desk@example.com"
        );
        shared[0].revoked_at = Some(1);
        assert!(
            ComposeState::from_local_draft(&accounts, &shared, &draft)
                .from_account
                .is_none()
        );
        assert!(restored.manual_signature);
        let (mail, _) = restored.outgoing_body();
        assert!(!mail.contains("courly-manual-signature"));
        assert_eq!(mail.matches("Selected").count(), 1);
        let mut other = state.from_account.clone().expect("sender");
        other.id = "other".into();
        update_compose(&mut state, ComposeMessage::FromAccountChanged(other));
        assert!(!state.manual_signature);
    }

    #[test]
    fn a_stale_signature_cannot_unblock_a_new_recipient() {
        let mut state = sample_compose("Test", "<p>Message</p>");
        let current = uuid::Uuid::new_v4();
        state.pending_signature = Some(current);
        let resolve = |request| ComposeMessage::SignatureResolved {
            request,
            signature_id: None,
            signature_html: None,
        };
        update_compose(&mut state, resolve(uuid::Uuid::new_v4()));
        assert_eq!(
            prepare_compose_send(&mut state, false, true).err(),
            Some(ComposeSendBlock::ValidationFailed)
        );
        update_compose(&mut state, resolve(current));
        assert!(prepare_compose_send(&mut state, false, true).is_ok());
    }

    #[test]
    fn an_unresolved_group_blocks_the_whole_send_even_when_confirmed() {
        let mut state = sample_compose("Test", "<p>Message</p>").with_recipient(String::new());
        state.to.tokens[1].is_group = true;
        assert_eq!(
            prepare_compose_send(&mut state, false, true).err(),
            Some(ComposeSendBlock::ValidationFailed)
        );
        assert!(state.status.is_some());
        assert!(!state.sending);
    }

    #[test]
    fn send_is_blocked_until_confirmed_and_proceeds_after_send_anyway() {
        let mut state = sample_compose("", "<p>Voici la pièce jointe.</p>");

        let blocked = prepare_compose_send(&mut state, true, false);
        assert_eq!(blocked.err(), Some(ComposeSendBlock::NeedsConfirmation));
        assert_eq!(
            state.send_check_warnings,
            vec![SendWarning::MissingAttachment, SendWarning::EmptySubject]
        );

        // Returning to the message dismisses the modal without sending.
        update_compose(&mut state, ComposeMessage::DismissSendCheck);
        assert!(state.send_check_warnings.is_empty());

        // Sending again without fixing still blocks.
        let still_blocked = prepare_compose_send(&mut state, true, false);
        assert_eq!(
            still_blocked.err(),
            Some(ComposeSendBlock::NeedsConfirmation)
        );

        // Confirming "Send anyway" clears warnings and builds the request.
        let request = prepare_compose_send(&mut state, true, true)
            .expect("confirmed send should build SendRequest");
        assert!(state.send_check_warnings.is_empty());
        assert_eq!(request.to, vec!["alice@example.com".to_string()]);
    }

    #[test]
    fn uncertainty_always_requires_explicit_confirmation() {
        let mut state = sample_compose("Hello", "<p>Message</p>");
        state.send_uncertain = true;
        assert!(matches!(
            prepare_compose_send(&mut state, false, false),
            Err(ComposeSendBlock::NeedsConfirmation)
        ));
        assert_eq!(
            state.send_check_warnings,
            vec![SendWarning::DeliveryUncertain]
        );
        assert!(prepare_compose_send(&mut state, false, true).is_ok());
    }

    #[test]
    fn recovered_reply_sends_one_original_after_the_signature() {
        let mut state = sample_compose("Re: Project", "<p>New answer</p>");
        state.signature = HtmlBlock::signature("<p>My signature</p>");
        state.reply_message_id = Some("<original@example.com>".into());
        state.quote = HtmlBlock::quote(&crate::pop_out::compose::ReplySource {
            snippet: Some("Partial preview"),
            ..Default::default()
        });
        state.context_only = true;
        state.loading_original = true;
        assert_eq!(
            prepare_compose_send(&mut state, false, true).err(),
            Some(ComposeSendBlock::ValidationFailed)
        );
        let quote = HtmlBlock::quote(&crate::pop_out::compose::ReplySource {
            from_address: Some("alice@example.com"),
            to_addresses: Some("me@example.com"),
            date: Some(1_793_624_400_000),
            subject: Some("Project"),
            body_text: Some("Earlier message"),
            ..Default::default()
        })
        .expect("original");
        let event = ComposeMessage::OriginalLoaded {
            complete: true,
            draft_id: state.draft_id.clone(),
            message_id: "source".into(),
            quote: Box::new(quote),
        };
        update_compose(&mut state, event.clone());
        update_compose(&mut state, event);
        assert_eq!(state.draft_html().matches("Earlier message").count(), 1);
        let draft: rtsk::db::types::DbLocalDraft = serde_json::from_value(serde_json::json!({
            "id":"draft","account_id":"acc-1","body_html":state.draft_html(),
            "created_at":0,"updated_at":0,"sync_status":"local","reply_to_message_id":state.reply_message_id
        })).expect("draft");
        let mut restored = ComposeState::from_local_draft(&[], &[], &draft)
            .with_recipient("alice@example.com".into());
        restored.from_account = state.from_account.clone();
        let mail = prepare_compose_send(&mut restored, false, false).expect("send");
        assert!(mail.body_text.contains("________________________________"));
        assert!(!mail.body_html.contains("Partial preview"));
        assert_eq!(mail.in_reply_to.as_deref(), Some("<original@example.com>"));
        assert_eq!(mail.references, mail.in_reply_to);
        for body in [&mail.body_html, &mail.body_text] {
            assert_eq!(body.matches("Earlier message").count(), 1);
            let (_, rest) = body.split_once("New answer").expect("answer");
            let (_, rest) = rest.split_once("My signature").expect("signature");
            assert!(rest.contains("Earlier message"));
        }
        assert!(mail.body_html.contains("<hr "));
        assert!(mail.body_html.contains("divRplyFwdMsg"));
        let rendered = mail_html::render(mail_html::RenderRequest {
            html: mail.body_html,
            width: 600.0,
            zoom: 1.0,
            inline_images: Default::default(),
            remote: None,
            appearance: Default::default(),
            quote_only: false,
        });
        assert_eq!(rendered.quote_starts.len(), 1);
    }

    #[test]
    fn quote_and_signature_do_not_trigger_attachment_warning() {
        let mut state = sample_compose("Suivi", "<p>Merci pour votre retour.</p>");
        state.signature = HtmlBlock::signature("<p>Best, see attachment policy.</p>");
        state.quote = HtmlBlock::quote(&crate::pop_out::compose::ReplySource {
            from_address: Some("bob@example.com"),
            subject: Some("Devis"),
            body_text: Some("Veuillez trouver ci-joint le devis."),
            ..Default::default()
        });

        let result = prepare_compose_send(&mut state, true, false);
        assert!(
            result.is_ok(),
            "quote or signature must not trigger send-check: {:?}",
            state.send_check_warnings
        );
    }

    #[test]
    fn pasted_inline_image_does_not_count_as_attachment() {
        let tiny_png = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP4z8DwHwAFAAH/iZk9HQAAAABJRU5ErkJggg==";
        let html = format!(
            "<p>Please find attached the screenshot.</p><p><img src=\"data:image/png;base64,{tiny_png}\"></p>"
        );
        let mut state = sample_compose("Screenshot", &html);
        assert!(state.attachments.is_empty());

        let blocked = prepare_compose_send(&mut state, true, false);
        assert_eq!(blocked.err(), Some(ComposeSendBlock::NeedsConfirmation));
        assert_eq!(
            state.send_check_warnings,
            vec![SendWarning::MissingAttachment]
        );
    }

    #[test]
    fn disabled_send_check_setting_allows_immediate_send() {
        let mut state = sample_compose("", "<p>En PJ le contrat.</p>");
        let result = prepare_compose_send(&mut state, false, false);
        assert!(result.is_ok());
        assert!(state.send_check_warnings.is_empty());
    }

    #[test]
    fn stage_streams_disk_backed_attachment_with_matching_blake3_hash() {
        let dir = tempfile::tempdir().expect("tempdir");
        let src_path = dir.path().join("big.bin");
        let content = vec![0xABu8; 600 * 1024];
        std::fs::write(&src_path, &content).expect("write source");
        let expected_hash = *blake3::hash(&content).as_bytes();

        let mut state = sample_compose("Big file", "<p>Link attached.</p>");
        state
            .attachments
            .push(crate::pop_out::compose::ComposeAttachment {
                name: "big.bin".to_string(),
                mime_type: "application/octet-stream".to_string(),
                data: crate::pop_out::compose::AttachmentData::File {
                    path: src_path,
                    size: content.len() as u64,
                },
                delivery: service_api::AttachmentDelivery::CloudLink,
                cloud_host: service_api::CloudAttachmentHost::Gofile,
            });

        let req = prepare_compose_send(&mut state, false, true).expect("prepare");
        assert!(req.attachments[0].data.is_empty());
        assert!(req.attachments[0].file_path.is_some());
        assert_eq!(req.attachments[0].byte_len(), content.len() as u64);

        let send_id = service_api::PlanId::new_v7();
        let wire = stage_and_build_wire(dir.path(), send_id, req).expect("stage");
        assert_eq!(wire.attachments.len(), 1);
        assert_eq!(wire.attachments[0].size, content.len() as u64);
        let service_api::SendAttachmentSource::StagingFile {
            relative_path,
            content_hash,
        } = &wire.attachments[0].source;
        assert_eq!(content_hash, &expected_hash);
        let staged_bytes = std::fs::read(
            dir.path()
                .join("staging")
                .join(send_id.to_string())
                .join(relative_path),
        )
        .expect("read staged");
        assert_eq!(staged_bytes, content);
    }
}
