use iced::{Size, Task};

use crate::pop_out::PopOutWindow;
use crate::pop_out::compose::{ComposeMode, ComposeState, ReplySource};
use crate::pop_out::message_view::{MessageViewMessage, MessageViewState};
use crate::ui::layout::{
    COMPOSE_DEFAULT_HEIGHT, COMPOSE_DEFAULT_WIDTH, COMPOSE_MIN_HEIGHT, COMPOSE_MIN_WIDTH,
    MESSAGE_VIEW_DEFAULT_HEIGHT, MESSAGE_VIEW_DEFAULT_WIDTH, MESSAGE_VIEW_MIN_HEIGHT,
    MESSAGE_VIEW_MIN_WIDTH,
};
use crate::ui::thread_list::ThreadListMessage;
use crate::{AppMode, Message, ReadyApp};

impl ReadyApp {
    // A detached view has its own message target. Never fall back to the
    // inbox selection when there is no equivalent action in that view.
    pub(crate) fn reader_command(
        id: iced::window::Id,
        command: cmdk::CommandId,
    ) -> Option<Message> {
        use cmdk::CommandId as Command;
        let action = match command {
            Command::ComposeNew => return Some(Message::Compose),
            Command::AppSearch => return Some(Message::FocusSearch),
            Command::ComposeReply => MessageViewMessage::Reply,
            Command::ComposeReplyAll => MessageViewMessage::ReplyAll,
            Command::ComposeForward => MessageViewMessage::Forward,
            Command::EmailTrash => MessageViewMessage::Delete,
            Command::EmailArchive => MessageViewMessage::Archive,
            Command::EmailPrint => MessageViewMessage::Print,
            _ => return None,
        };
        Some(Message::PopOut(
            id,
            crate::pop_out::PopOutMessage::MessageView(action),
        ))
    }

    // A reader shares the detached view's loading, actions and attachment logic.
    // Its unique ID never names a native window.
    pub(crate) fn open_reading_tab(&mut self) -> Task<Message> {
        let Some(msg) = self.reading_pane.thread_messages.first().cloned() else {
            return Task::none();
        };
        if let Some(id) = self.side_panel.reading_tabs.iter().copied().find(|id| {
            matches!(self.pop_out_windows.get(id), Some(PopOutWindow::MessageView(view))
                if view.account_id == msg.account_id && view.message_id == msg.id)
        }) {
            return self.select_reading_tab(id);
        }
        if !self.release_inline_compose() {
            return Task::none();
        }
        let generation = self.next_pop_out_generation();
        let state = MessageViewState::from_thread_message(
            &msg,
            generation,
            Some(self.sidebar.selection.clone()),
            self.settings.default_rendering_mode,
            self.reading_pane.sender_warning_of(&msg.id).cloned(),
        );
        let id = iced::window::Id::unique();
        self.pop_out_windows
            .insert(id, PopOutWindow::MessageView(Box::new(state)));
        self.side_panel.reading_tabs.push(id);
        let show = self.select_reading_tab(id);
        let load =
            self.dispatch_message_view_loads(id, generation, msg.account_id, msg.id, Task::none());
        Task::batch([show, load])
    }

    pub(crate) fn select_reading_tab(&mut self, id: iced::window::Id) -> Task<Message> {
        if !self.side_panel.reading_tabs.contains(&id)
            || !matches!(
                self.pop_out_windows.get(&id),
                Some(PopOutWindow::MessageView(_))
            )
            || !self.release_inline_compose()
        {
            return Task::none();
        }
        let show = self.show_mail_view();
        self.side_panel.active_reader = Some(id);
        show
    }

    pub(crate) fn close_reading_tab(&mut self, id: iced::window::Id) -> Task<Message> {
        if self.side_panel.remove_reader(id) {
            self.pop_out_windows.remove(&id);
        }
        Task::none()
    }

    /// Open a message view pop-out for the message at `message_index` in the
    /// reading pane's thread messages list.
    pub(crate) fn open_message_view_window(&mut self, message_index: usize) -> Task<Message> {
        let Some(msg) = self
            .reading_pane
            .thread_messages
            .get(message_index)
            .cloned()
        else {
            return Task::none();
        };
        self.open_message_view_for(&msg, true)
    }

    /// Open a message view pop-out on `msg`. With `stored` its body and
    /// attachments are loaded from the stores; a message rebuilt from a
    /// quote the mailbox no longer holds shows the text it carries.
    pub(crate) fn open_message_view_for(
        &mut self,
        msg: &crate::db::ThreadMessage,
        stored: bool,
    ) -> Task<Message> {
        let generation = self.next_pop_out_generation();
        let source_selection = Some(self.sidebar.selection.clone());
        let state = MessageViewState::from_thread_message(
            msg,
            generation,
            source_selection,
            self.settings.default_rendering_mode,
            self.reading_pane.sender_warning_of(&msg.id).cloned(),
        );
        let account_id = state.account_id.clone();
        let message_id = state.message_id.clone();

        let settings = iced::window::Settings {
            size: Size::new(MESSAGE_VIEW_DEFAULT_WIDTH, MESSAGE_VIEW_DEFAULT_HEIGHT),
            min_size: Some(Size::new(MESSAGE_VIEW_MIN_WIDTH, MESSAGE_VIEW_MIN_HEIGHT)),
            exit_on_close_request: false,
            ..Default::default()
        };

        let (window_id, open_task) = iced::window::open(settings);
        self.pop_out_windows
            .insert(window_id, PopOutWindow::MessageView(Box::new(state)));

        if !stored {
            return open_task.discard();
        }
        self.dispatch_message_view_loads(window_id, generation, account_id, message_id, open_task)
    }

    /// Open a message-view pop-out for a chat-timeline message.
    ///
    /// This is the "View as email" path from chat view: the user wants to
    /// see one of the bubbles rendered in classic email format (full
    /// headers, signatures, quoted history) without leaving the chat
    /// timeline. Works the same as `open_message_view_window` from the
    /// thread reading pane, but pulls header data off `ChatMessage`
    /// rather than `reading_pane.thread_messages`.
    pub(crate) fn open_chat_message_view_window(
        &mut self,
        msg: &rtsk::chat::ChatMessage,
    ) -> Task<Message> {
        let generation = self.next_pop_out_generation();
        // Chat view has no sidebar selection of its own (active_chat sits
        // outside ViewScope), so we pass through whatever was selected
        // before the user entered chat. That keeps any subsequent
        // pop-out-initiated action (archive, etc.) resolving against the
        // user's last folder context, not nothing.
        let source_selection = Some(self.sidebar.selection.clone());
        let state = MessageViewState::from_chat_message(
            msg,
            generation,
            source_selection,
            self.settings.default_rendering_mode,
        );
        let account_id = state.account_id.clone();
        let message_id = state.message_id.clone();

        let settings = iced::window::Settings {
            size: Size::new(MESSAGE_VIEW_DEFAULT_WIDTH, MESSAGE_VIEW_DEFAULT_HEIGHT),
            min_size: Some(Size::new(MESSAGE_VIEW_MIN_WIDTH, MESSAGE_VIEW_MIN_HEIGHT)),
            exit_on_close_request: false,
            ..Default::default()
        };

        let (window_id, open_task) = iced::window::open(settings);
        self.pop_out_windows
            .insert(window_id, PopOutWindow::MessageView(Box::new(state)));

        self.dispatch_message_view_loads(window_id, generation, account_id, message_id, open_task)
    }

    /// Start a new message in the reading pane.
    pub(crate) fn open_new_message(&mut self) -> Task<Message> {
        let state = ComposeState::new(&self.sidebar.accounts)
            .with_from(self.last_new_message_from.as_ref());
        self.open_new_message_with(state)
    }

    /// Start a new message to `address`, from a link's menu.
    pub(crate) fn open_new_message_to(&mut self, address: String) -> Task<Message> {
        let state = ComposeState::new(&self.sidebar.accounts)
            .with_from(self.last_new_message_from.as_ref())
            .with_recipient(address);
        self.open_new_message_with(state)
    }

    fn open_new_message_with(&mut self, state: ComposeState) -> Task<Message> {
        let show = self.show_mail_view();
        let compose = self.open_inline_compose(state, ComposeMode::New);
        Task::batch([show, compose, iced::window::gain_focus(self.main_window_id)])
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn open_mailto(&mut self, draft: crate::mailto::Draft) -> Task<Message> {
        let state = ComposeState::new(&self.sidebar.accounts)
            .with_from(self.last_new_message_from.as_ref());
        self.open_external_draft(draft.populate(state), Task::none())
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn open_localvault_draft(
        &mut self,
        request: crate::localvault::Request,
    ) -> Task<Message> {
        if self.sidebar.accounts.is_empty() || request.reply.is_closed() {
            return Task::none();
        }
        let state = ComposeState::new(&self.sidebar.accounts)
            .with_from(self.last_new_message_from.as_ref());
        let state = request.draft.populate(state);
        let ready = Task::perform(
            async move {
                let _ = request.reply.send(()).await;
            },
            |()| Message::Noop,
        );
        self.open_external_draft(state, ready)
    }

    // Keep the main window as the only editor. Acknowledge LocalVault only
    // after the new draft actually replaced any previous inline compose.
    #[cfg(target_os = "macos")]
    fn open_external_draft(
        &mut self,
        mut state: ComposeState,
        ready: Task<Message>,
    ) -> Task<Message> {
        state.draft_dirty = true;
        let show = self.show_mail_view();
        let previous = self.inline_compose;
        let compose = self.insert_inline_compose(state);
        if self.inline_compose == previous {
            return show;
        }
        // The link takes precedence over restoring the previous session.
        self.resume_point = None;
        let main = self.main_window_id;
        Task::batch([
            show,
            compose,
            iced::window::minimize(main, false)
                .chain(iced::window::gain_focus(main))
                .chain(iced::window::size(main).discard())
                .chain(ready),
        ])
    }

    /// Start a new message whose subject and body come from a template.
    pub(crate) fn open_compose_from_template(
        &mut self,
        subject: Option<&str>,
        body_html: &str,
    ) -> Task<Message> {
        let sender = self
            .template_account()
            .and_then(|id| self.sidebar.accounts.iter().find(|a| a.id == id))
            .map(|a| (a.id.clone(), a.email.clone()));
        let mut state = ComposeState::new(&self.sidebar.accounts)
            .with_from(sender.as_ref().or(self.last_new_message_from.as_ref()));
        self.prepare_compose_state(&mut state, ComposeMode::New);
        if let Some(subject) = subject {
            state.subject = subject.to_string();
        }
        state.body = rte::EditorState::from_template(body_html);
        state.draft_dirty = true;
        let show = self.show_mail_view();
        Task::batch([show, self.insert_inline_compose(state)])
    }

    /// Reopen a saved local draft in the reading pane, as it was saved.
    pub(crate) fn open_local_draft(&mut self, state: ComposeState) -> Task<Message> {
        self.insert_inline_compose(state)
    }

    /// Reply or forward in the main window, in place of the reading pane,
    /// the way Outlook does. A reply already open for another conversation
    /// is kept as a draft.
    pub(crate) fn open_inline_compose(
        &mut self,
        mut state: ComposeState,
        mode: ComposeMode,
    ) -> Task<Message> {
        if let Some(existing) = self.compose_for_thread(&state) {
            if self.inline_compose == Some(existing) {
                return Task::none();
            }
            return self.dock_compose_window(existing);
        }
        self.prepare_compose_state(&mut state, mode);
        self.insert_inline_compose(state)
    }

    fn insert_inline_compose(&mut self, mut state: ComposeState) -> Task<Message> {
        if !self.release_inline_compose() {
            return Task::none();
        }
        self.side_panel.active_reader = None;
        state.inline = true;
        state.show_cc |= self.settings.compose_always_show_cc;
        state.request_read_receipt = self.settings.compose_request_read_receipt;
        state.ai_enabled = self.settings.ai_enabled;
        state.cloud_storage_accounts = self.settings.cloud_storage_accounts.clone();
        state.cloud_default_host = self.settings.cloud_default_host.clone();
        let id = iced::window::Id::unique();
        self.pop_out_windows
            .insert(id, PopOutWindow::Compose(Box::new(state)));
        self.inline_compose = Some(id);
        Task::batch([
            self.resolve_compose_signature(id),
            self.load_missing_original(id),
        ])
    }

    // An older draft may only have In-Reply-To. Match that message in this
    // mailbox, never another message with the same subject or display name.
    fn load_missing_original(&mut self, id: iced::window::Id) -> Task<Message> {
        use crate::pop_out::compose::{ComposeMessage, HtmlBlock};
        let Some(PopOutWindow::Compose(state)) = self.pop_out_windows.get_mut(&id) else {
            return Task::none();
        };
        if state.quote.is_some() && !state.context_only {
            return Task::none();
        }
        let (Some(account), Some(reply), Some(bodies)) = (
            state.reply_account_id.clone().or_else(|| {
                state
                    .from_account
                    .as_ref()
                    .map(|account| account.id.clone())
            }),
            state
                .reply_message_id
                .clone()
                .filter(|value| !value.trim().is_empty()),
            self.body_store.clone(),
        ) else {
            return Task::none();
        };
        let known = state
            .reply_thread_id
            .clone()
            .zip(state.reply_source_message_id.clone());
        state.loading_original = true;
        let draft_id = state.draft_id.clone();
        let pending_id = draft_id.clone();
        let db = std::sync::Arc::clone(&self.db);
        let images = self.inline_image_store.clone();
        Task::perform(
            async move {
                let (thread, source_id) = match known {
                    Some(pair) => pair,
                    None => {
                        let owner = account.clone();
                        db.with_read(move |conn| {
                            rtsk::db::queries_extra::original_for_reply(conn, &owner, &reply)
                        })
                        .await
                        .inspect_err(|_| log::warn!("Reply original lookup failed"))
                        .ok()??
                    }
                };
                let detail = crate::db::threads::load_thread_detail(
                    &db,
                    &bodies,
                    images.as_ref(),
                    account,
                    thread,
                )
                .await
                .inspect_err(|_| log::warn!("Reply conversation unavailable"))
                .ok()?;
                let message = detail.messages.iter().find(|msg| msg.id == source_id)?;
                let inline = crate::ui::mail_body::inline_image_bytes(&detail.inline_images);
                let mut source = ReplySource::from_thread_message(message, Some(&detail.thread_id))
                    .with_inline_images(&inline);
                let empty = rust_i18n::t!("compose.no_content");
                if source.snippet.is_none_or(|text| text.trim().is_empty()) {
                    source.snippet = Some(&empty);
                }
                let quote = HtmlBlock::quote(&source)?;
                Some(ComposeMessage::OriginalLoaded {
                    complete: source.has_body(),
                    draft_id,
                    message_id: message.id.clone(),
                    quote: Box::new(quote),
                })
            },
            move |loaded| {
                let msg = loaded
                    .unwrap_or_else(|| ComposeMessage::OriginalUnavailable(pending_id.clone()));
                Message::PopOut(id, crate::pop_out::PopOutMessage::Compose(msg))
            },
        )
    }

    /// Make room for a new inline compose: the current one is saved as a
    /// draft when it has content. False when that save fails, so the
    /// current one stays open.
    pub(crate) fn release_inline_compose(&mut self) -> bool {
        let Some(previous) = self.inline_compose else {
            return true;
        };
        // A dirty editor may contain only an attachment, or the user may
        // just have cleared the last field of an existing draft.
        if !self.save_compose_draft_sync(previous) {
            log::warn!("Inline compose draft save failed, keeping it open");
            return false;
        }
        // An inactive tab still owns its attachments, editor history and async callbacks.
        if !crate::ui::theme::azur::workspace(&self.theme()) {
            self.pop_out_windows.remove(&previous);
        }
        self.inline_compose = None;
        true
    }

    /// The tab keeps its editor, undo history, pending drops and autosave.
    /// Leaving it to read mail never waits for a disk write.
    pub(crate) fn suspend_draft_tab(&mut self) {
        if let Some(id) = self.inline_compose.take()
            && self.last_compose_window == Some(id)
        {
            self.last_compose_window = None;
        }
    }

    pub(crate) fn select_draft_tab(&mut self, id: iced::window::Id) -> Task<Message> {
        if !matches!(self.pop_out_windows.get(&id), Some(PopOutWindow::Compose(s)) if s.inline) {
            return Task::none();
        }
        self.inline_compose = Some(id);
        self.last_compose_window = Some(id);
        self.show_mail_view()
    }

    pub(crate) fn close_draft_tab(&mut self, id: iced::window::Id) -> Task<Message> {
        let Some(PopOutWindow::Compose(draft)) = self.pop_out_windows.get_mut(&id) else {
            return Task::none();
        };
        if !draft.inline || draft.sending {
            return Task::none();
        }
        draft.prepare_tab_close();
        if self.save_compose_draft_sync(id) {
            return self.close_compose(id);
        }
        // A failed save or a pending file must stay visible, even for an inactive tab.
        self.select_draft_tab(id)
    }

    /// File the inline compose as a draft and take it off the reading pane,
    /// even when nothing was typed: a reply the reader walked away from is
    /// found again in Drafts. It stays open when the save fails.
    pub(crate) fn file_inline_compose_as_draft(&mut self) {
        let Some(id) = self.inline_compose else {
            return;
        };
        if let Some(PopOutWindow::Compose(compose)) = self.pop_out_windows.get_mut(&id) {
            compose.draft_dirty |= !compose.saved_draft;
        }
        if !self.save_compose_draft_sync(id) {
            log::warn!("Inline compose draft save failed, keeping it open");
            return;
        }
        self.pop_out_windows.remove(&id);
        self.inline_compose = None;
    }

    /// Leave the message being written when the conversation `selected` is
    /// opened: it is saved as a draft when it has content, and the reading
    /// pane goes back to showing mail, the way Outlook does.
    ///
    /// A new message has no conversation to come back to. A reply has one,
    /// but coming back to that conversation is coming back to read it: the
    /// reply waits in Drafts and is not put back over the message it
    /// answers. Only opening the draft itself, or clicking the conversation
    /// already on screen, keeps the message being written.
    pub(crate) fn leave_inline_compose(&mut self, selected: Option<&str>) {
        if crate::ui::theme::azur::workspace(&self.theme()) {
            self.suspend_draft_tab();
            return;
        }
        let stays = match self
            .inline_compose
            .and_then(|id| self.pop_out_windows.get(&id))
        {
            Some(PopOutWindow::Compose(compose)) => selected.is_some_and(|selected| {
                selected == compose.draft_id
                    || compose.reply_thread_id.as_deref() == Some(selected)
                        && self.selected_thread_id() == Some(selected)
            }),
            _ => true,
        };
        if !stays {
            self.release_inline_compose();
        }
    }

    /// The id of the conversation selected in the list.
    fn selected_thread_id(&self) -> Option<&str> {
        self.thread_list
            .selected_thread
            .and_then(|index| self.thread_list.threads.get(index))
            .map(|thread| thread.id.as_str())
    }

    /// Bring a detached compose back into the main window and close its
    /// window. A programmatic close sends no close request, so the state
    /// kept under the same id is not discarded.
    fn dock_compose_window(&mut self, id: iced::window::Id) -> Task<Message> {
        if matches!(self.pop_out_windows.get(&id), Some(PopOutWindow::Compose(s)) if s.inline) {
            return self.select_draft_tab(id);
        }
        if !self.release_inline_compose() {
            return Task::none();
        }
        let Some(PopOutWindow::Compose(state)) = self.pop_out_windows.get_mut(&id) else {
            return Task::none();
        };
        state.inline = true;
        self.inline_compose = Some(id);
        iced::window::close(id)
    }

    /// Move the inline compose into its own window.
    pub(crate) fn pop_out_inline_compose(&mut self, id: iced::window::Id) -> Task<Message> {
        if self.inline_compose != Some(id)
            || matches!(self.pop_out_windows.get(&id), Some(PopOutWindow::Compose(s)) if s.pending_drops > 0)
        {
            return Task::none();
        }
        self.inline_compose = None;
        let Some(PopOutWindow::Compose(mut state)) = self.pop_out_windows.remove(&id) else {
            return Task::none();
        };
        state.inline = false;
        let (window, open) = self.open_compose_window_for(*state);
        Task::batch([open, self.load_missing_original(window)])
    }

    /// Remove a compose and close its window; an inline compose just leaves
    /// the reading pane.
    pub(crate) fn close_compose(&mut self, id: iced::window::Id) -> Task<Message> {
        if self.side_panel.reading_tabs.contains(&id) {
            return self.close_reading_tab(id);
        }
        let inline =
            matches!(self.pop_out_windows.remove(&id), Some(PopOutWindow::Compose(s)) if s.inline);
        if self.inline_compose == Some(id) {
            self.inline_compose = None;
        }
        if self.last_compose_window == Some(id) {
            self.last_compose_window = self.inline_compose;
        }
        if inline {
            return Task::none();
        }
        iced::window::close(id)
    }

    /// The compose already open for the same conversation, if any.
    fn compose_for_thread(&self, state: &ComposeState) -> Option<iced::window::Id> {
        let tid = state.reply_thread_id.as_deref()?;
        self.pop_out_windows
            .iter()
            .find(|(_, w)| {
                matches!(w, PopOutWindow::Compose(s) if s.reply_thread_id.as_deref() == Some(tid))
            })
            .map(|(&id, _)| id)
    }

    fn prepare_compose_state(&self, state: &mut ComposeState, mode: ComposeMode) {
        // Auto-select shared mailbox identity only for reply/forward flows
        // originating from shared-mailbox scope, and only when mailbox rights
        // do not explicitly deny submit.
        if state.reply_thread_id.is_some()
            && self.current_mailbox_may_submit().unwrap_or(true)
            && let rtsk::scope::ViewScope::SharedMailbox {
                ref account_id,
                ref mailbox_id,
            } = self.sidebar.selected_scope
            && let Ok(Some(shared_email)) = self.db.get_shared_mailbox_email(account_id, mailbox_id)
        {
            state.set_shared_mailbox_from(account_id, &shared_email);
        }

        state.mode = mode;
        let marked = state.mode.prefixed_subject();
        state.set_marked_subject(&marked);
    }

    /// Only the explicit Pop Out command may create a separate compose window.
    fn open_compose_window_for(
        &mut self,
        mut state: ComposeState,
    ) -> (iced::window::Id, Task<Message>) {
        state.show_cc |= self.settings.compose_always_show_cc;
        state.request_read_receipt = self.settings.compose_request_read_receipt;
        state.ai_enabled = self.settings.ai_enabled;
        state.cloud_storage_accounts = self.settings.cloud_storage_accounts.clone();
        state.cloud_default_host = self.settings.cloud_default_host.clone();
        let settings = iced::window::Settings {
            size: Size::new(COMPOSE_DEFAULT_WIDTH, COMPOSE_DEFAULT_HEIGHT),
            min_size: Some(Size::new(COMPOSE_MIN_WIDTH, COMPOSE_MIN_HEIGHT)),
            exit_on_close_request: false,
            ..Default::default()
        };
        let (window_id, open_task) = iced::window::open(settings);
        self.pop_out_windows
            .insert(window_id, PopOutWindow::Compose(Box::new(state)));
        (window_id, open_task.discard())
    }

    fn current_mailbox_may_submit(&self) -> Option<bool> {
        self.sidebar
            .selection
            .navigation_folder_id()
            .and_then(|nav_id| {
                self.sidebar
                    .nav_state
                    .as_ref()?
                    .folders
                    .iter()
                    .find(|folder| folder.id == nav_id)
                    .and_then(|folder| folder.rights.as_ref())
                    .and_then(|rights| rights.may_submit)
            })
    }

    /// Open a compose window from a message view's Reply/ReplyAll/Forward.
    pub(crate) fn open_compose_from_message_view(
        &mut self,
        window_id: iced::window::Id,
        action: &MessageViewMessage,
    ) -> Task<Message> {
        let Some(PopOutWindow::MessageView(mv)) = self.pop_out_windows.get(&window_id) else {
            return Task::none();
        };

        let subject = mv.subject.clone().unwrap_or_default();
        let mode = match *action {
            MessageViewMessage::Reply => ComposeMode::Reply {
                original_subject: subject,
            },
            MessageViewMessage::ReplyAll => ComposeMode::ReplyAll {
                original_subject: subject,
            },
            MessageViewMessage::Forward => ComposeMode::Forward {
                original_subject: subject,
            },
            _ => return Task::none(),
        };

        let inline_images = crate::ui::mail_body::inline_image_bytes(&mv.inline_images);
        let source = ReplySource {
            inline_images: Some(&inline_images),
            from_name: mv.from_name.as_deref(),
            from_address: mv.from_address.as_deref(),
            to_addresses: mv.to_addresses.as_deref(),
            cc_addresses: mv.cc_addresses.as_deref(),
            subject: mv.subject.as_deref(),
            date: mv.date,
            quoted_date: None,
            body_html: mv.body_html.as_deref(),
            body_text: mv.body_text.as_deref(),
            snippet: mv.snippet.as_deref(),
            thread_id: Some(&mv.thread_id),
            message_id: Some(&mv.message_id),
            message_id_header: mv.message_id_header.as_deref(),
            account_id: Some(&mv.account_id),
        };
        let state = ComposeState::new_reply(&self.sidebar.accounts, &mode, &source);
        let thread_id = mv.thread_id.clone();

        let account_id = mv.account_id.clone();
        let show = self.show_thread_in_main_window(&account_id, &thread_id);
        let compose = self.open_inline_compose(state, mode);
        Task::batch([show, compose, iced::window::gain_focus(self.main_window_id)])
    }

    /// Put the main window on a conversation so its inline compose shows.
    /// A conversation missing from the list leaves nothing selected, and the
    /// reading pane then shows the compose on its own.
    fn show_thread_in_main_window(&mut self, account_id: &str, thread_id: &str) -> Task<Message> {
        let mode = self.show_mail_view();
        let select = match self
            .thread_list
            .threads
            .iter()
            .position(|thread| thread.account_id == account_id && thread.id == thread_id)
        {
            Some(idx) => self.handle_thread_list(ThreadListMessage::SelectThread(idx)),
            None => {
                self.clear_thread_selection();
                Task::none()
            }
        };
        Task::batch([mode, select])
    }

    /// Leave settings and the calendar so the reading pane is on screen.
    pub(crate) fn show_mail_view(&mut self) -> Task<Message> {
        self.side_panel.active_reader = None;
        self.side_panel.studio.open = false;
        self.side_panel.library_open = false;
        if self.active_chat.take().is_some() {
            self.chat_timeline = None;
            let _ = self.chat_generation.next();
        }
        if self.show_settings {
            self.close_settings();
        }
        if self.app_mode == AppMode::Mail {
            Task::none()
        } else {
            self.update(Message::SetAppMode(AppMode::Mail))
        }
    }

    /// Handle compose actions from command dispatch (Reply/ReplyAll/Forward
    /// from the main window's reading pane context).
    pub(crate) fn handle_compose_action(
        &mut self,
        action: &crate::command_dispatch::ComposeAction,
    ) -> Task<Message> {
        if matches!(
            action,
            crate::command_dispatch::ComposeAction::ForwardAsAttachment
        ) {
            return self.forward_as_attachment();
        }
        let selected_thread = self
            .thread_list
            .selected_thread
            .and_then(|idx| self.thread_list.threads.get(idx));
        let last_message = self.reading_pane.thread_messages.first();

        let subject = selected_thread
            .and_then(|t| t.subject.clone())
            .unwrap_or_default();

        let mode = match *action {
            crate::command_dispatch::ComposeAction::Reply => ComposeMode::Reply {
                original_subject: subject,
            },
            crate::command_dispatch::ComposeAction::ReplyAll => ComposeMode::ReplyAll {
                original_subject: subject,
            },
            crate::command_dispatch::ComposeAction::Forward => ComposeMode::Forward {
                original_subject: subject,
            },
            // Handled before the match, which only builds quoting modes.
            crate::command_dispatch::ComposeAction::ForwardAsAttachment => return Task::none(),
        };

        let thread_id = selected_thread.map(|t| t.id.as_str());
        let source = last_message
            .map(|m| ReplySource::from_thread_message(m, thread_id))
            .unwrap_or_default()
            .with_inline_images(self.reading_pane.inline_images());
        let state = ComposeState::new_reply(&self.sidebar.accounts, &mode, &source);

        self.open_inline_compose(state, mode)
    }

    /// Increment and return the next pop-out generation token.
    pub(crate) fn next_pop_out_generation(
        &mut self,
    ) -> rtsk::generation::GenerationToken<rtsk::generation::PopOut> {
        self.pop_out_generation.next()
    }
}

#[test]
fn reader_commands_cannot_fall_back_to_the_hidden_inbox() {
    let id = iced::window::Id::unique();
    for command in [
        cmdk::CommandId::EmailTrash,
        cmdk::CommandId::EmailArchive,
        cmdk::CommandId::ComposeReply,
    ] {
        assert!(
            matches!(ReadyApp::reader_command(id, command), Some(Message::PopOut(target, _)) if target == id)
        );
    }
    assert!(ReadyApp::reader_command(id, cmdk::CommandId::EmailPermanentDelete).is_none());
}
