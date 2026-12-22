use crate::app::{AppMode, ReadyApp};
use crate::component::Component;
use crate::db;
use crate::handlers;
use crate::message::Message;
use crate::pop_out::{self, PopOutWindow, compose::ComposeMode};
use crate::ui;
use crate::ui::add_account::AddAccountMessage;
use crate::ui::reading_pane::{ReadingPaneEvent, ReadingPaneMessage};
use crate::ui::settings::{SettingsEvent, SettingsMessage};
use crate::ui::sidebar::{SidebarEvent, SidebarMessage};
use crate::ui::status_bar::{
    AccountWarning, StatusBarEvent, StatusBarMessage, SyncEvent, WarningKind,
};
use crate::ui::thread_list::{ThreadListEvent, ThreadListMessage};
use cmdk::CommandId;
use iced::Task;
use rtsk::scope::ViewScope;
use rust_i18n::t;
use service_api::SettingValue;
use std::sync::Arc;

/// How long after a move or resize the window geometry is written.
const WINDOW_SAVE_DELAY: std::time::Duration = std::time::Duration::from_secs(1);
/// How long the main window waits for its scroll positions before closing
/// without them.
const MAIN_CLOSE_MEASURE_DELAY: std::time::Duration = std::time::Duration::from_millis(300);

impl ReadyApp {
    #[cfg_attr(feature = "hotpath", hotpath::measure)]
    pub(crate) fn handle_sidebar(&mut self, msg: SidebarMessage) -> Task<Message> {
        let (task, event) = self.sidebar.update(msg);
        let mut tasks = vec![task.map(Message::Sidebar)];
        if let Some(evt) = event {
            tasks.push(self.handle_sidebar_event(evt));
        }
        Task::batch(tasks)
    }

    /// Another folder or account is opened while a message is written in
    /// the reading pane: the message goes to Drafts when it has content and
    /// the reading pane shows the place opened, its newest mail on top, the
    /// way Outlook does. It stays when the draft cannot be saved.
    fn leave_compose_for_another_place(&mut self) {
        self.release_inline_compose();
    }

    pub(crate) fn handle_sidebar_event(&mut self, event: SidebarEvent) -> Task<Message> {
        match event {
            SidebarEvent::Focus(change) => {
                if !self.release_inline_compose() {
                    return Task::none();
                }
                self.sidebar.focus.apply(change);
                self.side_panel.my_day.reset_scope();
                self.window.focus = self.sidebar.focus.clone();
                self.sidebar.tree = None;
                self.sidebar.nav_state = None;
                self.thread_list.set_threads(Vec::new());
                Task::batch([
                    self.handle_sidebar(SidebarMessage::SelectAllAccounts),
                    self.reload_my_day(),
                    self.schedule_window_save(),
                ])
            }
            SidebarEvent::AccountSelected(_idx) => {
                self.leave_compose_for_another_place();
                self.reset_view_state();
                Task::batch([
                    self.load_navigation_and_threads(),
                    self.focus_selected_folder(),
                ])
            }
            SidebarEvent::AllAccountsSelected => {
                self.leave_compose_for_another_place();
                self.reset_view_state();
                Task::batch([
                    self.load_navigation_and_threads(),
                    self.focus_selected_folder(),
                ])
            }
            SidebarEvent::SelectionChanged(_sel) => {
                self.leave_compose_for_another_place();
                self.reset_view_state();
                let token = self.nav_generation.next();
                Task::batch([
                    self.load_threads_for_current_view(token),
                    self.focus_selected_folder(),
                ])
            }
            SidebarEvent::AccountsReordered(orders) => self.handle_reorder_accounts(orders),
            SidebarEvent::Compose => self.update(Message::Compose),
            SidebarEvent::AddAccount => self.handle_open_add_account_wizard(),
            SidebarEvent::ToggleSettings => self.update(Message::ToggleSettings),
            SidebarEvent::PinnedSearchSelected(id) => self.update(Message::SelectPinnedSearch(id)),
            SidebarEvent::PinnedSearchDismissed(id) => {
                self.update(Message::DismissPinnedSearch(id))
            }
            SidebarEvent::ModeToggled => self.update(Message::ToggleAppMode),
            SidebarEvent::SearchHere { query_prefix } => {
                self.update(Message::SearchHere(query_prefix))
            }
            SidebarEvent::SmartFolderSelected { id, query } => {
                self.handle_smart_folder_selected(id, query)
            }
            SidebarEvent::FavoriteSelected(address) => self.show_mail_sent_by(address),
            SidebarEvent::FavoritePlaceToggled(place) => {
                self.favorites.toggle_place(place);
                self.sync_sidebar_favorites();
                self.persist_favorites()
            }
            SidebarEvent::PinnedSearchRefreshed(id) => {
                self.update(Message::RefreshPinnedSearch(id))
            }
            SidebarEvent::SharedMailboxSelected { .. } => {
                self.reset_view_state();
                Task::batch([
                    self.load_navigation_and_threads(),
                    self.focus_selected_folder(),
                ])
            }
            SidebarEvent::PublicFolderSelected { .. } => {
                self.reset_view_state();
                self.load_navigation_and_threads()
            }
            SidebarEvent::LayoutChanged(json) => self.persist_sidebar_layout(json),
            SidebarEvent::Folder(command) => self.handle_folder_command(command),
            SidebarEvent::HiddenChanged(hidden) => self.apply_sidebar_hidden(hidden),
        }
    }

    /// Where the list shows conversations changed, from the settings or a
    /// folder's menu: keep it, store it, and list the current folder again.
    pub(crate) fn apply_message_grouping(
        &mut self,
        grouping: crate::message_grouping::MessageGrouping,
    ) -> Task<Message> {
        let stored = grouping.to_setting();
        self.sidebar.message_grouping = grouping.clone();
        self.settings.message_grouping = grouping;
        let reload = self.load_navigation_and_threads();
        let Some(client) = self.service_client.as_ref().cloned() else {
            log::warn!("settings.set: no ServiceClient yet; message grouping not persisted");
            return reload;
        };
        let persist = Task::perform(
            async move {
                client
                    .set_settings(vec![service_api::SettingValue::MessageGrouping(stored)])
                    .await
            },
            |result| {
                if let Err(e) = result {
                    log::warn!("settings.set message_grouping failed: {e}");
                }
                Message::Noop
            },
        );
        Task::batch([reload, persist])
    }

    /// What the folder column hides changed, in the settings or from a
    /// right-click menu: both keep it, and it is stored.
    pub(crate) fn apply_sidebar_hidden(
        &mut self,
        hidden: crate::sidebar_sections::HiddenSections,
    ) -> Task<Message> {
        let stored = hidden.to_setting();
        self.sidebar.hidden_sections = hidden.clone();
        self.settings.sidebar_hidden = hidden;
        let Some(client) = self.service_client.as_ref().cloned() else {
            log::warn!("settings.set: no ServiceClient yet; sidebar parts not persisted");
            return Task::none();
        };
        Task::perform(
            async move {
                client
                    .set_settings(vec![service_api::SettingValue::SidebarHidden(stored)])
                    .await
            },
            |result| {
                if let Err(e) = result {
                    log::warn!("settings.set sidebar_hidden failed: {e}");
                }
                Message::Noop
            },
        )
    }

    fn persist_sidebar_layout(&self, json: String) -> Task<Message> {
        let Some(client) = self.service_client.as_ref().cloned() else {
            log::warn!("settings.set: no ServiceClient yet; sidebar layout not persisted");
            return Task::none();
        };
        Task::perform(
            async move {
                client
                    .set_settings(vec![SettingValue::SidebarLayout(json)])
                    .await
            },
            |result| {
                if let Err(e) = result {
                    log::warn!("settings.set sidebar_layout failed: {e}");
                }
                Message::Noop
            },
        )
    }

    /// Full view-transition reset: clear search, pinned search, thread
    /// Reset view state: clear search, thread selection, chat, bump
    /// generations, and update thread list context.
    /// Call before loading threads/navigation for the new view.
    pub(crate) fn reset_view_state(&mut self) {
        self.clear_search_state();
        self.clear_pinned_search_context();
        self.active_chat = None;
        self.clear_thread_selection();
        self.chat_timeline = None;
        let _ = self.nav_generation.next();
        let _ = self.thread_generation.next();
        self.update_thread_list_context_from_sidebar();
    }

    /// Clear thread selection and reading pane together. Every code path that
    /// deselects threads must use this to prevent stale reading pane content.
    pub(crate) fn clear_thread_selection(&mut self) {
        self.thread_list.selected_thread = None;
        self.thread_list.clear_multi_select();
        self.reading_pane.set_thread(None);
    }

    #[cfg_attr(feature = "hotpath", hotpath::measure)]
    pub(crate) fn handle_thread_list(&mut self, msg: ThreadListMessage) -> Task<Message> {
        let (task, event) = self.thread_list.update(msg);
        let mut tasks = vec![task.map(Message::ThreadList)];
        if let Some(evt) = event {
            tasks.push(self.handle_thread_list_event(evt));
        }
        Task::batch(tasks)
    }

    pub(crate) fn handle_thread_list_event(&mut self, event: ThreadListEvent) -> Task<Message> {
        match event {
            ThreadListEvent::ThreadSelected(idx) => {
                // Check modifier keys for multi-select behavior.
                if self.current_modifiers.control() {
                    return self.handle_thread_list(ThreadListMessage::ToggleThread(idx));
                }
                if self.current_modifiers.shift() {
                    return self.handle_thread_list(ThreadListMessage::RangeSelectThread(idx));
                }
                // Plain click: clear multi-select, single-select. The place
                // is recorded shortly after, for the next launch.
                self.thread_list.clear_multi_select();
                Task::batch([self.handle_select_thread(idx), self.schedule_window_save()])
            }
            ThreadListEvent::SelectedRowClicked(idx) if self.is_draft_row(idx) => {
                self.edit_draft_row(idx)
            }
            ThreadListEvent::SelectedRowClicked(_)
                if crate::ui::theme::azur::workspace(&self.theme()) =>
            {
                self.suspend_draft_tab();
                Task::none()
            }
            ThreadListEvent::SelectedRowClicked(idx) => {
                // Clicking the conversation being answered goes back to
                // reading it; the reply waits in Drafts.
                let replying_to_it = self
                    .inline_compose_for_selected_thread()
                    .and_then(|(_, compose)| compose.reply_thread_id.as_deref())
                    .zip(self.thread_list.threads.get(idx))
                    .is_some_and(|(reply_thread_id, thread)| reply_thread_id == thread.id);
                if replying_to_it {
                    self.file_inline_compose_as_draft();
                } else {
                    // A new message written over the conversation that was
                    // open: clicking that conversation, still selected in
                    // the list, goes back to it like clicking any other.
                    // The message is kept as a draft only if something was
                    // typed in it.
                    let clicked = self.thread_list.threads.get(idx).map(|t| t.id.clone());
                    self.leave_inline_compose(clicked.as_deref());
                }
                Task::none()
            }
            ThreadListEvent::RowPressed(idx) => {
                self.start_thread_drag(idx);
                Task::none()
            }
            ThreadListEvent::LoadConversation {
                account_id,
                thread_id,
            } => self.load_conversation_rows(account_id, thread_id),
            ThreadListEvent::ConversationMessageOpened { index, message_id } => {
                // The conversation opens scrolled to that message, as a
                // search result found through it does.
                if let Some(thread) = self.thread_list.threads.get_mut(index) {
                    thread.match_message_id = Some(message_id);
                }
                Task::batch([
                    self.handle_select_thread(index),
                    self.schedule_window_save(),
                ])
            }
            ThreadListEvent::PressedRowLeft => {
                self.begin_thread_drag();
                Task::none()
            }
            ThreadListEvent::QuickFilter(None) => self.handle_search_clear(),
            ThreadListEvent::QuickFilter(Some(query)) => {
                if !self.thread_list.inbox_filters {
                    return Task::none();
                }
                self.search_scope.filter_inbox(iced::time::Instant::now());
                let focus = self.handle_search_here(query.to_owned());
                Task::batch([focus, self.handle_search_execute()])
            }
            ThreadListEvent::SearchQueryChanged(query) => {
                self.update(Message::SearchQueryChanged(query))
            }
            ThreadListEvent::SearchExecute => self.update(Message::SearchSuggest(
                crate::ui::search_suggest::SearchSuggestMessage::Activate,
            )),
            ThreadListEvent::SearchFieldPressed => self.update(Message::SearchSuggest(
                crate::ui::search_suggest::SearchSuggestMessage::FieldPressed,
            )),
            ThreadListEvent::SearchUndo => {
                if self.search_query.undo().is_some() {
                    return self.search_text_edited(false);
                }
                Task::none()
            }
            ThreadListEvent::SearchRedo => {
                if self.search_query.redo().is_some() {
                    return self.search_text_edited(false);
                }
                Task::none()
            }
            ThreadListEvent::ThreadDeselected => {
                self.clear_thread_selection();
                Task::none()
            }
            ThreadListEvent::WidenSearchScope => {
                self.set_search_scope(crate::ui::search_scope::SearchScopeChoice::AllMailboxes)
            }
            ThreadListEvent::OldestFirstChanged(oldest_first) => {
                self.set_list_oldest_first(oldest_first)
            }
            ThreadListEvent::TypeaheadQuery { .. } => Task::none(),
            ThreadListEvent::TypeaheadSelected(idx) => self.handle_typeahead_select(idx),
            ThreadListEvent::MultiSelectionChanged(_count) => {
                // Selection count changed - no action needed yet.
                Task::none()
            }
            ThreadListEvent::AutoAdvance { new_index } => {
                if let Some(idx) = new_index {
                    self.handle_select_thread(idx)
                } else {
                    self.clear_thread_selection();
                    Task::none()
                }
            }
            ThreadListEvent::BatchAction(_indices) => {
                // Batch email actions not yet wired to providers.
                Task::none()
            }
            ThreadListEvent::RowAction { index, action } => {
                use crate::action_resolve::MailActionIntent;
                use crate::ui::widgets::ThreadRowAction;

                // A draft not yet synced is not a server conversation: its
                // only row action deletes it, without opening it first.
                if let Some(draft) = self
                    .thread_list
                    .threads
                    .get(index)
                    .filter(|thread| thread.is_local_draft)
                {
                    return match action {
                        ThreadRowAction::Trash => {
                            let (account_id, draft_id) =
                                (draft.account_id.clone(), draft.id.clone());
                            self.delete_local_draft(account_id, draft_id)
                        }
                        ThreadRowAction::Pin
                        | ThreadRowAction::Flag
                        | ThreadRowAction::CopyCode => Task::none(),
                    };
                }

                let select = self.handle_select_thread(index);
                let in_trash =
                    crate::command_dispatch::build_context(self).thread_in_trash == Some(true);
                let (intent, command) = match action {
                    ThreadRowAction::CopyCode => return Task::none(),
                    ThreadRowAction::Pin => (MailActionIntent::TogglePin, CommandId::EmailPin),
                    ThreadRowAction::Flag => (MailActionIntent::ToggleStar, CommandId::EmailStar),
                    ThreadRowAction::Trash => {
                        let intent = super::keyboard::delete_key_intent(in_trash);
                        let command = match intent {
                            MailActionIntent::PermanentDelete => CommandId::EmailPermanentDelete,
                            _ => CommandId::EmailTrash,
                        };
                        (intent, command)
                    }
                };
                if !self.is_command_available(command) {
                    return select;
                }
                Task::batch([select, self.handle_email_action(intent)])
            }
            ThreadListEvent::RowMenuOpened {
                index,
                selection_changed,
            } => self.handle_row_menu_opened(index, selection_changed),
            ThreadListEvent::RowMenuPicked(item) => self.handle_row_menu_picked(item),
        }
    }

    #[cfg_attr(feature = "hotpath", hotpath::measure)]
    pub(crate) fn handle_reading_pane(&mut self, msg: ReadingPaneMessage) -> Task<Message> {
        let (task, event) = self.reading_pane.update(msg);
        let mut tasks = vec![task.map(Message::ReadingPane)];
        if let Some(evt) = event {
            tasks.push(self.handle_reading_pane_event(evt));
        }
        Task::batch(tasks)
    }

    pub(crate) fn handle_reading_pane_event(&mut self, event: ReadingPaneEvent) -> Task<Message> {
        match event {
            ReadingPaneEvent::HoverSend(id, over) => self.hover_send(Some(&id), over),
            ReadingPaneEvent::CancelSend(send_id) => self.cancel_held_send(&send_id),
            ReadingPaneEvent::OpenTranslator => {
                self.open_settings(crate::ui::settings::Tab::Translator)
            }
            ReadingPaneEvent::OpenMessagePopOut { message_index } => {
                self.open_message_view_window(message_index)
            }
            ReadingPaneEvent::PreviewAttachment(params) => self.handle_preview_attachment(params),
            ReadingPaneEvent::OpenAttachment(params) => self.handle_open_attachment(params),
            ReadingPaneEvent::SaveAttachment(params) => self.handle_save_attachment(params),
            ReadingPaneEvent::SaveAllAttachments(params) => {
                self.handle_save_all_attachments(params)
            }
            ReadingPaneEvent::DragAttachment(params) => {
                self.handle_drag_attachment(self.main_window_id, params)
            }
            ReadingPaneEvent::ReleaseAttachmentDrag => {
                self.release_attachment_drag();
                Task::none()
            }
            ReadingPaneEvent::ReplyToMessage { message_index } => self.handle_reading_pane_compose(
                message_index,
                ComposeMode::Reply {
                    original_subject: self.current_subject(),
                },
            ),
            ReadingPaneEvent::SummarizeThread => self.handle_summarize_current_thread(),
            ReadingPaneEvent::ReplyWithSuggestedText(reply_text) => {
                self.handle_reply_with_suggested_text(&reply_text)
            }
            ReadingPaneEvent::ReplyAllToMessage { message_index } => self
                .handle_reading_pane_compose(
                    message_index,
                    ComposeMode::ReplyAll {
                        original_subject: self.current_subject(),
                    },
                ),
            ReadingPaneEvent::ForwardMessage { message_index } => self.handle_reading_pane_compose(
                message_index,
                ComposeMode::Forward {
                    original_subject: self.current_subject(),
                },
            ),
            ReadingPaneEvent::ActOnQuote {
                message_index,
                position,
                action,
            } => self.handle_quote_action(message_index, position, action),
            ReadingPaneEvent::LookUpQuotes(quotes) => self.look_up_quote_attachments(quotes, None),
            ReadingPaneEvent::EditContact { email } => {
                // Open the contact editor in settings for this email.
                // Find or create the contact, then open settings with editor.
                self.open_contact_editor_for_email(email)
            }
            ReadingPaneEvent::ComposeTo { address } => self.open_new_message_to(address),
            ReadingPaneEvent::ShowRecipients { to, cc } => {
                self.recipients_dialog = Some(crate::ui::recipients::RecipientsDialog::new(
                    to.as_deref(),
                    cc.as_deref(),
                ));
                iced::widget::operation::focus(crate::ui::recipients::SEARCH_INPUT_ID)
            }
            ReadingPaneEvent::CreateEventFromEmail { message_index } => {
                self.create_event_from_email(message_index)
            }
            ReadingPaneEvent::NoteCommitment {
                message_index,
                text,
                direction,
            } => self.note_commitment(message_index, &text, direction),
            ReadingPaneEvent::RespondToMeetingInvite {
                message_id,
                account_id,
                event_id,
                response,
                reply,
            } => self.respond_to_meeting_invite(message_id, account_id, event_id, response, reply),
            ReadingPaneEvent::SaveCard(params) => {
                let Some(client) = self.service_client.as_ref().cloned() else {
                    log::warn!("card preference not saved: service unavailable");
                    return Task::none();
                };
                Task::perform(
                    async move {
                        client
                            .request::<service_api::ThreadUiStateSetAck>(
                                service_api::RequestParams::ThreadUiStateSet { params },
                            )
                            .await
                    },
                    |outcome| {
                        if let Err(error) = outcome {
                            log::warn!("card preference failed: {error}");
                        }
                        Message::Noop
                    },
                )
            }
            ReadingPaneEvent::ToggleStar => {
                self.update(Message::ExecuteCommand(CommandId::EmailStar))
            }
            ReadingPaneEvent::RestoreJunk {
                account,
                thread,
                message,
                sender,
            } => {
                use crate::action_resolve as ar;
                use service_api::actions::MailOperation;
                let operation = sender.map_or(MailOperation::SetSpam { to: false }, |address| {
                    MailOperation::RestoreSender { address }
                });
                let mut behavior = ar::completion_behavior(&operation);
                let key = (account.clone(), thread.clone());
                let messages = ar::MessageTargets::from([(key.clone(), vec![message.clone()])]);
                let keys = std::slice::from_ref(&key);
                let mut hidden = ar::HiddenThreads::default();
                if self.sidebar.selection.is_spam() {
                    hidden = self.thread_list.hide_rows(keys, &messages);
                    // In conversation mode the row remains until the last junk card leaves.
                    if hidden.threads.is_empty()
                        && !self.reading_pane.thread_messages.iter().any(|other| {
                            other.in_junk
                                && other.id != message
                                && other.thread_id == thread
                                && other.account_id == account
                        })
                    {
                        hidden = self.thread_list.hide_threads(keys);
                    }
                }
                behavior.view_effect = ar::ViewEffect::Stays;
                behavior.post_success = ar::PostSuccessEffect::RefreshJunk;
                self.dispatch_plan_advancing(ar::ActionExecutionPlan {
                    messages,
                    operations: vec![(account, thread, operation)],
                    behavior,
                    compensation: ar::CompensationContext::None,
                    optimistic: vec![],
                    hidden,
                    replay: ar::Replay::None,
                })
            }
            ReadingPaneEvent::Unsubscribe {
                message_id,
                account_id,
                method,
            } => self.unsubscribe(message_id, &account_id, method),
        }
    }

    /// Resolve each open meeting request against the synced calendar so
    /// its card can show the slot, the day's conflicts and RSVP controls.
    pub(crate) fn load_meeting_invites(&mut self) -> Task<Message> {
        let accounts = &self.sidebar.accounts;
        let lookups = self.reading_pane.pending_invite_lookups(|account_id| {
            accounts
                .iter()
                .any(|account| account.id == account_id && account.provider == "graph")
        });
        Task::batch(lookups.into_iter().map(|(message_id, account_id, uid)| {
            let db = Arc::clone(&self.db);
            Task::perform(
                async move { db.load_meeting_invite(account_id, uid).await },
                move |result| {
                    Message::ReadingPane(ReadingPaneMessage::InviteLoaded(
                        message_id.clone(),
                        result.map(|details| details.map(Box::new)),
                    ))
                },
            )
        }))
    }

    /// Send an invite response through the calendar-action pipeline.
    fn respond_to_meeting_invite(
        &mut self,
        message_id: String,
        account_id: String,
        event_id: String,
        response: service_api::RsvpResponse,
        reply: service_api::WireRsvpReply,
    ) -> Task<Message> {
        let Some(client) = self.service_client.as_ref().cloned() else {
            self.reading_pane.finish_invite_response(
                &message_id,
                Err(t!("main.errors.cannot_respond_not_connected").into_owned()),
            );
            return Task::none();
        };
        let notified = reply.send_response;
        let plan = service_api::CalendarActionPlan {
            plan_id: service_api::PlanId::new_v7(),
            operations: vec![service_api::CalendarActionWireOperation {
                operation_id: service_api::OperationId(0),
                account_id,
                operation: service_api::WireCalendarOperation::RsvpEvent {
                    event_id,
                    response,
                    reply,
                },
            }],
        };
        let plan_id = plan.plan_id;
        Task::perform(
            async move {
                client
                    .execute_calendar_plan(plan)
                    .await
                    .map_err(|e| e.to_string())?;
                let completed = client
                    .subscribe_or_consume_calendar_action(plan_id)
                    .await
                    .map_err(|e| e.to_string())?;
                crate::handlers::calendar::completion_to_result(&completed)
            },
            move |result| Message::MeetingInviteResponded {
                message_id: message_id.clone(),
                notified,
                result,
            },
        )
    }

    /// Open a new signature made of the given message's HTML body, with the
    /// message's inline images embedded. A signature received by mail is
    /// taken whole, without going through the clipboard.
    pub(crate) fn use_message_as_signature(&mut self, message_index: usize) -> Task<Message> {
        use crate::ui::settings::SettingsMessage;

        let Some(msg) = self.reading_pane.thread_messages.get(message_index) else {
            return Task::none();
        };
        let Some(html) = msg.body_html.clone() else {
            self.status_bar
                .show_confirmation(t!("main.row_menu.signature_needs_html").into_owned());
            return Task::none();
        };
        let account_id = msg.account_id.clone();
        let source = (account_id.clone(), msg.id.clone());

        let open = self.open_settings(crate::ui::settings::Tab::Signatures);
        if self.settings.signature_dirty()
            || self.settings.signature_page.waiting
            || self.settings.signature_page.saving
        {
            self.settings.signature_page.notice = Some(t!("settings.prefs.draft").into_owned());
            return open;
        }
        if !self
            .settings
            .managed_accounts
            .iter()
            .any(|a| a.id == account_id)
        {
            self.settings.signature_page.notice =
                Some(t!("settings.signatures.account_required").into_owned());
            return open;
        }
        self.settings.signature_page.account = account_id.clone();
        let create = self.update(Message::Settings(SettingsMessage::SignatureCreate));
        let account = self.update(Message::Settings(
            SettingsMessage::SignatureEditorAccountChanged(account_id),
        ));
        self.settings.signature_page.waiting = true;
        let import = Task::perform(
            crate::signature_html::import_pasted_signature(
                Arc::clone(&self.db),
                self.inline_image_store.clone(),
                html,
                Some(source),
            ),
            |result| Message::Settings(SettingsMessage::SignatureEditorHtmlPasted(result)),
        );
        Task::batch([open, create, account, import])
    }

    /// Create a calendar event pre-filled from the given email message.
    pub(crate) fn create_event_from_email(&mut self, message_index: usize) -> Task<Message> {
        let Some(msg) = self
            .reading_pane
            .thread_messages
            .get(message_index)
            .cloned()
        else {
            return Task::none();
        };
        self.create_event_from_message(&msg)
    }

    /// Open the calendar editor on a new event drawn from `msg`: its
    /// subject, its summary and its account.
    pub(crate) fn create_event_from_message(&mut self, msg: &db::ThreadMessage) -> Task<Message> {
        use crate::ui::calendar::{CalendarEventData, CalendarWorkflow, EditorSession};

        let title = msg.subject.clone().unwrap_or_default();
        let description = msg.snippet.clone().unwrap_or_default();

        // Pre-fill attendees from To/Cc addresses.
        let now = jiff::Zoned::now();
        let today = now.date();
        let hour = u32::from(now.hour().unsigned_abs());
        let mut event = CalendarEventData::new_at(today, hour.min(22));
        event.title = title;
        event.description = description;

        // Set the account_id from the message's actual account.
        let account_id = Some(msg.account_id.clone());
        event.account_id = account_id.clone();

        // Pre-assign calendar when unambiguous for this account.
        if event.calendar_id.is_none()
            && let Some(ref acct) = account_id
        {
            let account_cals: Vec<_> = self
                .calendar
                .calendars
                .iter()
                .filter(|c| &c.account_id == acct)
                .collect();
            if account_cals.len() == 1 {
                event.calendar_id = Some(account_cals[0].id.clone());
            }
        }

        let session = EditorSession::new(event);
        // Workflow first, then surface.
        self.calendar.workflow = CalendarWorkflow::CreatingEvent {
            account_id,
            session,
        };
        self.calendar.sync_surfaces();

        // If calendar is popped out, focus that window instead of switching main to calendar.
        if let Some((&win_id, _)) = self
            .pop_out_windows
            .iter()
            .find(|(_, w)| matches!(w, crate::pop_out::PopOutWindow::Calendar(_)))
        {
            return iced::window::gain_focus(win_id);
        }

        // Otherwise switch to calendar mode to show the editor.
        self.app_mode = AppMode::Calendar;
        self.reload_calendar_events()
    }

    /// Returns the window ID of the calendar pop-out, if one exists.
    pub(crate) fn calendar_pop_out_id(&self) -> Option<iced::window::Id> {
        self.pop_out_windows
            .iter()
            .find(|(_, w)| matches!(w, PopOutWindow::Calendar(_)))
            .map(|(&id, _)| id)
    }

    /// Dismiss all mutually exclusive overlays (palette, settings, calendar
    /// overlays, add-account wizard). Call before opening a new overlay.
    pub(crate) fn dismiss_overlays(&mut self) {
        self.side_panel.library_open = false;
        if self.palette.is_open() {
            self.palette.close();
        }
        if self.show_settings {
            self.close_settings();
        }
        self.calendar.workflow = crate::ui::calendar::CalendarWorkflow::Idle;
        self.calendar.sync_surfaces();
        // With no account, the wizard is the only way forward: it stays.
        if !self.no_accounts {
            self.add_account_wizard = None;
        }
    }

    /// The wizard of an app without account, back on its welcome step.
    pub(crate) fn first_launch_wizard(&self) -> crate::ui::add_account::AddAccountWizard {
        crate::ui::add_account::AddAccountWizard::new_first_launch(
            Arc::clone(&self.db),
            self.service_client.clone(),
        )
    }

    /// Open settings to a specific tab. Handles the full protocol:
    /// dismiss conflicting overlays, show_settings, sheet reset, animation
    /// reset, tab, begin_editing. The returned task refreshes the account
    /// list, whose sync times are otherwise only read at launch, and the
    /// agent server's state, which changes without the app (a port taken by
    /// another program, a Service respawn).
    pub(crate) fn open_settings(&mut self, tab: crate::ui::settings::Tab) -> Task<Message> {
        // The first-launch wizard covers the whole window: settings opened
        // behind it would take the keys without being seen.
        if self.no_accounts {
            return Task::none();
        }
        self.dismiss_overlays();
        self.show_settings = true;
        self.settings.active_sheet = None;
        self.settings
            .sheet_anim
            .go_mut(false, iced::time::Instant::now());
        self.settings.settings_filter.clear();
        self.settings.preferred_scope = self.search_scope_in_effect();
        self.settings.active_tab = tab;
        if !self.settings.signature_dirty()
            && !self.settings.signature_page.waiting
            && !self.settings.signature_page.saving
        {
            self.settings.signature_page.account = self
                .sidebar
                .selected_account_index()
                .and_then(|i| self.sidebar.accounts.get(i))
                .map(|a| a.id.clone())
                .unwrap_or_default();
            self.settings.refresh_signature_selection();
        }
        let extensions = if tab == crate::ui::settings::Tab::Extensions {
            self.market(crate::extension_store::Action::Browse)
        } else {
            Task::none()
        };
        #[cfg(target_os = "macos")]
        self.settings.default_mail.refresh();
        self.settings.begin_editing();
        Task::batch([
            extensions,
            self.signature_details(),
            self.refresh_managed_accounts(),
            self.load_agent_server_status(),
            self.load_subscriptions(),
            self.load_rules(),
            self.load_agents(),
        ])
    }

    pub(crate) fn handle_managed_accounts_refreshed(&mut self, accounts: &[db::Account]) {
        self.settings.managed_accounts = accounts.iter().map(managed_account).collect();
        if self.settings.signature_editor.is_none() {
            self.settings.refresh_signature_selection();
        }
    }

    pub(crate) fn refresh_managed_accounts(&self) -> Task<Message> {
        let db = Arc::clone(&self.db);
        Task::perform(
            crate::helpers::load_accounts(db),
            Message::ManagedAccountsRefreshed,
        )
    }

    /// Write the committed preferences when they differ from what was last
    /// persisted. Runs after every message, so every way of closing settings
    /// (Escape, the toggle, switching mode, opening another overlay) saves.
    /// Nothing is written before the boot snapshot has been applied.
    ///
    /// Atomicity is preserved Service-side: the handler writes all values
    /// in one `WriteConn::transaction`. Failure policy is log-only; the next
    /// boot shows the old values.
    pub(crate) fn persist_preferences_if_changed(&mut self) -> Task<Message> {
        let prefs = self.settings.committed_preferences.clone();
        if self.settings.persisted_preferences.as_ref() == Some(&prefs)
            || self.settings.persisted_preferences.is_none()
        {
            return Task::none();
        }
        let Some(client) = self.service_client.as_ref().cloned() else {
            log::warn!("settings.set: no ServiceClient yet; preferences not persisted");
            return Task::none();
        };
        let notifications_turned_on = prefs.notifications_enabled
            && self
                .settings
                .persisted_preferences
                .as_ref()
                .is_some_and(|persisted| !persisted.notifications_enabled);
        if notifications_turned_on {
            crate::desktop_notifications::request_authorization();
        }
        self.settings.persisted_preferences = Some(prefs.clone());
        let mut values = vec![
            SettingValue::ShowSyncStatus(prefs.sync_status_bar),
            SettingValue::AutoUpdate(prefs.auto_update),
            SettingValue::KeepRunning(prefs.keep_running),
            SettingValue::BlockRemoteImages(prefs.block_remote_images),
            SettingValue::PhishingDetectionEnabled(prefs.phishing_detection),
            SettingValue::PhishingSensitivity(prefs.phishing_sensitivity.clone()),
            SettingValue::Theme(prefs.theme.clone()),
            SettingValue::FontSize(prefs.font_size.clone()),
            SettingValue::EmailDensity(prefs.density.clone()),
            SettingValue::ReadingPanePosition(prefs.reading_pane_position.clone()),
            SettingValue::EmailZoom(prefs.email_zoom.clone()),
            SettingValue::ThreadDateGroups(prefs.thread_date_groups),
            SettingValue::ShowMessagePreview(prefs.show_message_preview),
            SettingValue::SenderLogos(prefs.sender_logos),
            SettingValue::DomainExpiryAlerts(prefs.domain_expiry_alerts),
            SettingValue::AutoTranslate(prefs.auto_translate),
            SettingValue::SearchHistoryEnabled(prefs.search_history),
            SettingValue::ComposeAlwaysShowCc(prefs.compose_always_show_cc),
            SettingValue::ComposeRequestReadReceipt(prefs.compose_request_read_receipt),
            SettingValue::ComposeSendCheck(prefs.compose_send_check),
            SettingValue::ProofreadEnabled(prefs.proofread_enabled),
            SettingValue::ProofreadAutocorrect(prefs.proofread_autocorrect),
            SettingValue::AutoCapitalize(prefs.auto_capitalize),
            SettingValue::ProofreadLanguage(prefs.proofread_language.clone()),
            SettingValue::MailCheckInterval(prefs.mail_check_interval.clone()),
            SettingValue::SyncVaultAccountId(prefs.sync_vault_account_id.clone()),
            SettingValue::EmailBodyBackground(prefs.email_body_background.label().into()),
            SettingValue::DateDisplay(
                crate::ui::settings::types::date_display_setting(prefs.date_display).into(),
            ),
            SettingValue::MarkAsReadBehavior(prefs.mark_as_read.clone()),
            SettingValue::UndoSendDelaySeconds(prefs.undo_delay.clone()),
            SettingValue::NotificationsEnabled(prefs.notifications_enabled),
            SettingValue::SmartNotifications(prefs.smart_notifications),
            SettingValue::AutoCopyCodes(prefs.auto_copy_codes),
            SettingValue::NotifyCategories(prefs.notify_categories.join(",")),
            SettingValue::NotificationVipSenders(prefs.vip_senders.join("\n")),
        ];
        if let Some(entry) = prefs
            .selected_theme
            .and_then(|index| crate::ui::theme::THEMES.get(index))
        {
            values.push(SettingValue::ColorTheme(entry.name.to_owned()));
        }
        Task::perform(async move { client.set_settings(values).await }, |result| {
            if let Err(e) = result {
                log::warn!("settings.set failed: {e}");
            }
            Message::Noop
        })
    }

    /// Re-render HTML bodies when the theme or the body background
    /// preference changes what they are painted on.
    pub(crate) fn sync_email_appearance(&mut self) -> Task<Message> {
        let appearance = crate::ui::theme::email_body_appearance(&self.theme());
        if crate::ui::mail_body::reading_appearance() == appearance {
            return Task::none();
        }
        crate::ui::mail_body::set_reading_appearance(appearance);
        Task::batch([
            self.reading_pane
                .set_reading_appearance(appearance)
                .map(Message::ReadingPane),
            self.settings
                .set_signature_preview_appearance(appearance)
                .map(Message::Settings),
            self.set_pop_out_appearance(appearance),
        ])
    }

    /// Apply a keyboard zoom step to the reading zoom preference.
    pub(crate) fn step_email_zoom(
        &mut self,
        step: crate::ui::settings::types::EmailZoomStep,
    ) -> Task<Message> {
        use crate::ui::settings::types::{
            ACTUAL_SIZE_EMAIL_ZOOM, EmailZoomStep, email_zoom_factor, step_email_zoom,
        };
        let label = match step {
            EmailZoomStep::In => step_email_zoom(&self.settings.email_zoom, 1),
            EmailZoomStep::Out => step_email_zoom(&self.settings.email_zoom, -1),
            EmailZoomStep::ActualSize => ACTUAL_SIZE_EMAIL_ZOOM,
        };
        let Some(zoom) = email_zoom_factor(label) else {
            return Task::none();
        };
        self.settings.email_zoom = label.into();
        self.settings.committed_preferences.email_zoom = label.into();
        if let Some(prefs) = self.settings.editing_preferences.as_mut() {
            prefs.email_zoom = label.into();
        }
        crate::ui::mail_body::set_reading_zoom(zoom);
        self.reading_pane
            .set_reading_zoom(zoom)
            .map(Message::ReadingPane)
    }

    /// Close settings, committing preference changes.
    pub(crate) fn close_settings(&mut self) {
        self.settings.commit_preferences();
        self.show_settings = false;
    }

    /// Open the contact editor in settings for a specific email address.
    /// Navigates to Settings > People and opens the editor, creating a
    /// new local contact if none exists for that email.
    pub(crate) fn open_contact_editor_for_email(&mut self, email: String) -> Task<Message> {
        let refresh = self.open_settings(crate::ui::settings::types::Tab::People);

        // Look up existing contact or create new editor state
        let found = self
            .settings
            .contacts
            .iter()
            .find(|c| c.email.eq_ignore_ascii_case(&email));

        if let Some(contact) = found {
            let id = contact.id.clone();
            self.settings.open_contact_editor(&id);
        } else {
            // A new contact starts with what the open conversation knows
            // of that address: the name its sender wrote under.
            let name = self
                .reading_pane
                .thread_messages
                .iter()
                .find(|message| {
                    message
                        .from_address
                        .as_deref()
                        .is_some_and(|from| from.eq_ignore_ascii_case(&email))
                })
                .and_then(|message| message.from_name.clone())
                .filter(|name| !name.trim().is_empty() && !name.eq_ignore_ascii_case(&email));
            self.settings.open_new_contact_editor();
            if let Some(ref mut editor) = self.settings.contact_editor {
                editor.email.set_text(email);
                if let Some(name) = name {
                    editor.display_name.set_text(name);
                }
            }
        }

        // Load contacts for the settings view
        Task::batch([
            refresh,
            self.handle_load_contacts(self.settings.contact_filter.clone()),
        ])
    }

    /// Get the subject of the currently selected thread.
    pub(crate) fn current_subject(&self) -> String {
        self.thread_list
            .selected_thread
            .and_then(|idx| self.thread_list.threads.get(idx))
            .and_then(|t| t.subject.clone())
            .unwrap_or_default()
    }

    /// Open a compose window from a reading pane Reply/ReplyAll/Forward action.
    pub(crate) fn handle_reading_pane_compose(
        &mut self,
        message_index: usize,
        mode: ComposeMode,
    ) -> Task<Message> {
        let thread_id = self
            .thread_list
            .selected_thread
            .and_then(|idx| self.thread_list.threads.get(idx))
            .map(|t| t.id.as_str());
        let msg = self.reading_pane.thread_messages.get(message_index);
        let source = msg
            .map(|m| pop_out::compose::ReplySource::from_thread_message(m, thread_id))
            .unwrap_or_default()
            .with_inline_images(self.reading_pane.inline_images());
        let state =
            pop_out::compose::ComposeState::new_reply(&self.sidebar.accounts, &mode, &source);

        self.open_inline_compose(state, mode)
    }

    /// Look for the stored message each quote stands for, in the local
    /// database only, and hand its attachments to the reading pane: the
    /// quote's card shows them, as the message's own card would.
    pub(crate) fn look_up_quote_attachments(
        &self,
        quotes: Vec<ui::reading_pane::QuoteLookUp>,
        reader: Option<(
            iced::window::Id,
            rtsk::generation::GenerationToken<rtsk::generation::PopOut>,
        )>,
    ) -> Task<Message> {
        Task::batch(quotes.into_iter().map(|look_up| {
            let db = Arc::clone(&self.db);
            Task::perform(
                async move {
                    let found = find_quote_attachments(&db, &look_up).await;
                    (look_up, found)
                },
                move |(look_up, found)| match found {
                    Ok(Some((message_id, attachments))) => {
                        if let Some((id, generation)) = reader {
                            return Message::PopOut(
                                id,
                                pop_out::PopOutMessage::MessageView(
                                    pop_out::message_view::MessageViewMessage::QuoteFiles(
                                        generation,
                                        look_up.position,
                                        attachments,
                                    ),
                                ),
                            );
                        }
                        Message::ReadingPane(ReadingPaneMessage::QuoteOriginalFound {
                            quoting_id: look_up.quoting_id,
                            position: look_up.position,
                            message_id,
                            attachments,
                        })
                    }
                    Ok(None) => Message::Noop,
                    Err(error) => {
                        log::warn!("Looking for a quoted message's attachments failed: {error}");
                        Message::Noop
                    }
                },
            )
        }))
    }

    /// Read the messages of a conversation unfolded in the list, as rows
    /// each standing for one message. A row names the folder its message is
    /// filed in when it is not the folder open, as Outlook does for a reply
    /// in Sent. A conversation that cannot be read folds back.
    pub(crate) fn load_conversation_rows(
        &self,
        account_id: String,
        thread_id: String,
    ) -> Task<Message> {
        let Some(parent) = self
            .thread_list
            .threads
            .iter()
            .find(|thread| thread.account_id == account_id && thread.id == thread_id)
            .cloned()
        else {
            return Task::none();
        };
        let open_folder = self.sidebar.selection.folder_id_for_thread_query();
        let db = Arc::clone(&self.db);
        let (read_account, read_thread) = (account_id.clone(), thread_id.clone());
        Task::perform(
            async move {
                db.load_conversation_messages(read_account, read_thread)
                    .await
            },
            move |result| {
                let messages = match result {
                    Ok(messages) => messages
                        .into_iter()
                        .map(|message| conversation_row(&parent, message, open_folder.as_deref()))
                        .collect(),
                    Err(error) => {
                        log::warn!("Reading an unfolded conversation failed: {error}");
                        Vec::new()
                    }
                };
                Message::ThreadList(ThreadListMessage::ConversationLoaded {
                    account_id,
                    thread_id,
                    messages,
                })
            },
        )
    }

    /// Read again every conversation unfolded in the list, after the list
    /// itself was read: a new message shows under its conversation.
    pub(crate) fn reload_unfolded_conversations(&self) -> Task<Message> {
        Task::batch(
            self.thread_list
                .unfolded_conversations()
                .into_iter()
                .map(|(account_id, thread_id)| self.load_conversation_rows(account_id, thread_id)),
        )
    }

    /// Act on a message quoted at the end of another as on a message of the
    /// conversation, the way Outlook does: the stored message is looked
    /// for in every folder of every account, by its sender and the date the
    /// quote gives, and acted on when found. A message the mailbox no
    /// longer holds is rebuilt from the quote itself.
    pub(crate) fn handle_quote_action(
        &mut self,
        message_index: usize,
        position: usize,
        action: crate::ui::widgets::QuoteAction,
    ) -> Task<Message> {
        use crate::ui::widgets::QuoteAction;
        let Some(quote) = self.reading_pane.quoted_original(message_index, position) else {
            return Task::none();
        };
        if let Some(place) = quote.message {
            return match quote_answer_mode(action, self.current_subject()) {
                Some(mode) => self.handle_reading_pane_compose(place, mode),
                None => match action {
                    QuoteAction::CreateEvent => self.create_event_from_email(place),
                    QuoteAction::PopOut => self.open_message_view_window(place),
                    _ => {
                        let subject = self
                            .reading_pane
                            .thread_messages
                            .get(place)
                            .and_then(|message| message.subject.clone())
                            .unwrap_or_else(|| self.current_subject());
                        self.note_commitment(
                            place,
                            &subject,
                            ui::commitment_dialog::Direction::Owed,
                        )
                    }
                },
            };
        }
        let Some(body_store) = self.body_store.clone() else {
            return self.act_on_quoted_original(crate::ui::reading_pane::QuoteLookup {
                quote,
                action,
                found: None,
            });
        };
        let db = Arc::clone(&self.db);
        let inline_images = self.inline_image_store.clone();
        Task::perform(
            async move {
                let found =
                    match find_quoted_original(&db, &body_store, inline_images.as_ref(), &quote)
                        .await
                    {
                        Ok(found) => found,
                        Err(error) => {
                            log::warn!("Looking for a quoted message failed: {error}");
                            None
                        }
                    };
                crate::ui::reading_pane::QuoteLookup {
                    quote,
                    action,
                    found,
                }
            },
            |lookup| Message::QuotedOriginalLooked(Box::new(lookup)),
        )
    }

    /// Carry out a button of a quoted message's card: on the stored message
    /// when the mailbox held it, otherwise on the quote. An answer to the
    /// quote goes to the recipients its header names, with its text quoted
    /// under it; the other actions take the quote as a message of its own.
    pub(crate) fn act_on_quoted_original(
        &mut self,
        lookup: crate::ui::reading_pane::QuoteLookup,
    ) -> Task<Message> {
        use crate::ui::widgets::QuoteAction;
        let subject = lookup
            .found
            .as_ref()
            .and_then(|(message, _)| message.subject.clone())
            .unwrap_or_else(|| self.current_subject());
        let Some(mode) = quote_answer_mode(lookup.action, subject.clone()) else {
            let stored = lookup.found.is_some();
            let message = match lookup.found {
                Some((message, _)) => message,
                None => quoted_thread_message(&lookup.quote, &subject),
            };
            return match lookup.action {
                QuoteAction::CreateEvent => self.create_event_from_message(&message),
                QuoteAction::PopOut => self.open_message_view_for(&message, stored),
                _ => self.note_commitment_on(
                    &message,
                    &subject,
                    ui::commitment_dialog::Direction::Owed,
                ),
            };
        };
        if let Some((message, images)) = lookup.found {
            // The answer carries the subject of the message it answers,
            // which may have changed along the conversation.
            let images = crate::ui::mail_body::inline_image_bytes(&images);
            let source = pop_out::compose::ReplySource::from_thread_message(
                &message,
                Some(&message.thread_id),
            )
            .with_inline_images(&images);
            let state =
                pop_out::compose::ComposeState::new_reply(&self.sidebar.accounts, &mode, &source);
            return self.open_inline_compose(state, mode);
        }
        let quote = &lookup.quote;
        let source = pop_out::compose::ReplySource {
            from_name: quote.name.as_deref(),
            from_address: quote.address.as_deref(),
            to_addresses: quote.to.as_deref(),
            cc_addresses: quote.cc.as_deref(),
            subject: Some(subject.as_str()),
            quoted_date: quote.date.as_deref(),
            body_text: quote.text.as_deref(),
            account_id: Some(quote.account_id.as_str()),
            ..pop_out::compose::ReplySource::default()
        };
        let state =
            pop_out::compose::ComposeState::new_reply(&self.sidebar.accounts, &mode, &source);
        self.open_inline_compose(state, mode)
    }

    pub(crate) fn handle_status_bar(&mut self, msg: StatusBarMessage) -> Task<Message> {
        let (task, event) = self.status_bar.update(msg);
        let mut tasks = vec![task.map(Message::StatusBar)];
        if let Some(evt) = event {
            tasks.push(self.handle_status_bar_event(evt));
        }
        Task::batch(tasks)
    }

    pub(crate) fn handle_status_bar_event(&mut self, event: StatusBarEvent) -> Task<Message> {
        match event {
            StatusBarEvent::RequestReauth { account_id } => {
                self.handle_open_reauth_wizard(account_id, false)
            }
            StatusBarEvent::HoverSend(over) => self.hover_send(None, over),
            StatusBarEvent::UndoSend => self.undo_delayed_send(),
        }
    }

    pub(crate) fn handle_sync_event(&mut self, event: SyncEvent) {
        match event {
            SyncEvent::Progress {
                account_id,
                phase,
                current,
                total,
            } => {
                log::info!("Sync progress: account={account_id} phase={phase} {current}/{total}");
                let email = self.email_for_account(&account_id);
                self.status_bar
                    .report_sync_progress(account_id, email, current, total, phase);
            }
            SyncEvent::Complete { account_id } => {
                log::info!("Sync complete: account={account_id}");
                self.status_bar.report_sync_complete(&account_id);
                // Clear connection failure warnings on successful sync.
                self.status_bar.finish_run(&account_id);
            }
            SyncEvent::Error { account_id, error } => {
                log::warn!("Sync error: account={account_id} error={error}");
                let email = self.email_for_account(&account_id);
                self.status_bar.set_warning(AccountWarning {
                    account_id,
                    email,
                    kind: WarningKind::ConnectionFailure {
                        message: rust_i18n::t!("main.sidebar.sync_interrupted").into_owned(),
                    },
                });
            }
        }
        self.refresh_account_marks();
    }

    /// Bring the warning marks of the folder column in line with the
    /// status bar, which holds the state of each account. Called after
    /// anything sets or clears a warning there.
    pub(crate) fn refresh_account_marks(&mut self) {
        let mut issues = self.status_bar.account_issues();
        // A domain about to expire marks its accounts too, unless they
        // already carry a more pressing mark.
        for account in &self.sidebar.accounts {
            let days_left = crate::domain_expiry::owned_domain(&account.email)
                .and_then(|domain| self.expiring_domains.get(&domain).copied());
            if let Some(days_left) = days_left {
                issues
                    .entry(account.id.clone())
                    .or_insert(ui::status_bar::AccountIssue::DomainExpiring { days_left });
            }
        }
        self.sidebar.account_issues = issues;
    }

    /// Look up the email address for an account ID from the sidebar's
    /// account list. Returns the account ID itself if not found.
    pub(crate) fn email_for_account(&self, account_id: &str) -> String {
        self.sidebar
            .accounts
            .iter()
            .find(|a| a.id == account_id)
            .map(|a| a.email.clone())
            .unwrap_or_else(|| account_id.to_string())
    }

    /// Spawn an async task that checks whether any account has an active
    /// auto-reply and delivers the result as `Message::AutoReplyChecked`.
    pub(crate) fn check_auto_reply_status(&self) -> Task<Message> {
        let db = std::sync::Arc::clone(&self.db);
        Task::perform(
            async move { db.any_auto_response_active().await },
            |result| Message::AutoReplyChecked(result.unwrap_or(false)),
        )
    }

    pub(crate) fn handle_settings(&mut self, msg: SettingsMessage) -> Task<Message> {
        match msg {
            SettingsMessage::ThemeChanged(_) | SettingsMessage::ThemeSelected(_) => {
                self.sidebar.folder_query.clear();
            }
            SettingsMessage::SearchIn(scope) => {
                self.settings.preferred_scope = scope.clone();
                return self.set_search_scope(scope);
            }
            SettingsMessage::CalendarShortcut(action) => {
                let switch = self.update(Message::SetAppMode(AppMode::Calendar));
                if self.calendar_pop_out_id().is_some() {
                    return switch;
                }
                let calendar = self.update(Message::Calendar(action));
                return Task::batch([switch, calendar]);
            }
            SettingsMessage::VacationPortal(provider) => {
                let url = match provider.as_str() {
                    "graph" => "https://outlook.office.com/mail/options/mail/automaticReplies",
                    "gmail_api" => "https://mail.google.com/mail/#settings/general",
                    _ => return Task::none(),
                };
                crate::ui::reading_pane::open_url_in_browser(url);
                return Task::none();
            }
            SettingsMessage::SignatureStudio(id)
                if !self.settings.signature_page.waiting
                    && !self.settings.signature_page.saving
                    && !self.settings.signature_dirty() =>
            {
                return self.open_settings_signature(id);
            }
            SettingsMessage::Market(action) => return self.market(action),
            SettingsMessage::MarketReady(result) => return self.market_ready(result),
            SettingsMessage::Extension(_) if self.settings.marketplace.busy => return Task::none(),
            _ => {}
        }
        let browse = matches!(
            msg,
            SettingsMessage::SelectTab(crate::ui::settings::Tab::Extensions)
        );
        let details = matches!(
            &msg,
            SettingsMessage::SelectTab(ui::settings::Tab::Signatures)
                | SettingsMessage::SignaturePage(ui::settings::SignatureCommand::Account(_))
        );
        let extension_change = matches!(msg, SettingsMessage::Extension(_));
        #[cfg(target_os = "macos")]
        let previous_icon = self.settings.show_menu_bar_icon;
        let (task, event) = self.settings.update(msg);
        // Cmd+Q can bypass panel close. Persist both toggles and cancellation here.
        #[cfg(target_os = "macos")]
        if self.settings.show_menu_bar_icon != previous_icon {
            crate::menu_bar::save_show_icon(self.settings.show_menu_bar_icon);
        }
        if extension_change {
            return self.commit_extensions(self.settings.extensions.clone());
        }
        if browse {
            return Task::batch([
                task.map(Message::Settings),
                self.market(crate::extension_store::Action::Browse),
            ]);
        }
        self.reading_pane.phishing_detection = self.settings.phishing_detection;
        self.reading_pane.auto_translate = self.settings.auto_translate;
        let mut tasks = vec![
            task.map(Message::Settings),
            self.forget_search_history_if_off(),
        ];
        if details {
            tasks.push(self.signature_details());
        }
        if let Some(evt) = event {
            tasks.push(self.handle_settings_event(evt));
        }
        Task::batch(tasks)
    }

    pub(crate) fn handle_settings_event(&mut self, event: SettingsEvent) -> Task<Message> {
        match event {
            SettingsEvent::Closed => {
                self.close_settings();
                Task::none()
            }
            // Persisted by `persist_preferences_if_changed` after the message.
            SettingsEvent::PreferencesCommitted | SettingsEvent::PreferencesDiscarded => {
                // Live fields are already restored to committed state by Settings.
                Task::none()
            }
            SettingsEvent::DateDisplayChanged(display) => {
                self.reading_pane.date_display = display;
                Task::none()
            }
            SettingsEvent::EmailZoomChanged(zoom) => self
                .reading_pane
                .set_reading_zoom(zoom)
                .map(Message::ReadingPane),
            SettingsEvent::LinkCourly => {
                let Some(client) = self.service_client.as_ref().cloned() else {
                    return Task::done(Message::Settings(SettingsMessage::PairingReady(None)));
                };
                Task::perform(async move {
                    client.request::<String>(service_api::RequestParams::CourlyDevice).await.ok()
                }, |value| Message::Settings(SettingsMessage::PairingReady(value)))
            }
            SettingsEvent::OpenAddAccountWizard => self.handle_open_add_account_wizard(),
            SettingsEvent::RestoreHiddenAddress(address) => self.restore_address(&address),
            SettingsEvent::CheckForUpdates => {
                self.handle_updater(crate::updater::UpdaterMessage::CheckRequestedByUser)
            }
            SettingsEvent::OpenGithub => {
                crate::ui::reading_pane::open_url_in_browser(&format!(
                    "https://github.com/{}",
                    crate::updater::REPOSITORY
                ));
                Task::none()
            }
            SettingsEvent::MailFontChanged(change) => self.remember_mail_font(change),
            SettingsEvent::InstallFonts => Task::done(Message::InstallFonts(None)),
            SettingsEvent::OpenFontManager => Task::done(Message::OpenFontManager(None)),
            SettingsEvent::DeleteAccount(account_id) => self.handle_delete_account(account_id),
            SettingsEvent::SaveAccountChanges { account_id, params } => {
                self.handle_save_account_changes(account_id, params)
            }
            SettingsEvent::SignatureDefault { id, reply, enabled } => {
                let Some(client) = self.service_client.clone() else {
                    return Task::done(Message::SignatureOp(
                        handlers::SignatureResult::UpdatedAck(Err("Service unavailable".into())),
                    ));
                };
                let params = service_api::SignatureUpdateParams {
                    id,
                    name: None,
                    body_html: None,
                    body_text: None,
                    is_default: (!reply).then_some(enabled),
                    is_reply_default: reply.then_some(enabled),
                };
                Task::perform(
                    async move {
                        client
                            .update_signature(params)
                            .await
                            .map_err(|e| e.to_string())
                    },
                    |ack| Message::SignatureOp(handlers::SignatureResult::UpdatedAck(ack)),
                )
            }
            SettingsEvent::TrySignature { account, body } => {
                let Some(sender) = self.sidebar.accounts.iter().find(|a| a.id == account) else {
                    return Task::none();
                };
                let email = sender.email.clone();
                let state = pop_out::compose::ComposeState::new(&self.sidebar.accounts)
                    .with_from(Some(&(account.clone(), email.clone())));
                let previous = self.inline_compose;
                let open = self.open_inline_compose(state, ComposeMode::New);
                let Some(id) = self.inline_compose.filter(|id| Some(*id) != previous) else {
                    self.settings.signature_page.notice =
                        Some(t!("settings.prefs.busy").into_owned());
                    return open;
                };
                self.close_settings();
                let apply = self.set_draft_signature(id, &account, &email, None, Some(body));
                Task::batch([open, apply, self.show_mail_view()])
            }
            SettingsEvent::SaveSignature(req) => {
                handlers::signatures::handle_save_signature(self.service_client.clone(), req)
                    .map(Message::SignatureOp)
            }
            SettingsEvent::ImportPastedSignature(html) => Task::perform(
                crate::signature_html::import_pasted_signature(
                    Arc::clone(&self.db),
                    self.inline_image_store.clone(),
                    html,
                    self.settings
                        .signature_editor
                        .as_ref()
                        .map(|editor| (editor.account_id.clone(), String::new())),
                ),
                |result| {
                    Message::Settings(
                        crate::ui::settings::SettingsMessage::SignatureEditorHtmlPasted(result),
                    )
                },
            ),
            SettingsEvent::DeleteSignature(id) => {
                handlers::signatures::handle_delete_signature(self.service_client.clone(), id)
                    .map(Message::SignatureOp)
            }
            SettingsEvent::UnblockSender {
                account_id,
                address,
            } => self.unblock_sender(account_id, address),
            SettingsEvent::SetAgentServerEnabled(enabled) => self.set_agent_server_enabled(enabled),
            SettingsEvent::SaveAiConfig(params) => self.save_ai_config(params),
            SettingsEvent::SetCloudStorageDefault(host) => self.set_cloud_storage_default(host),
            SettingsEvent::ConnectCloudStorage {
                provider,
                google_client_id,
                google_client_secret,
            } => self.connect_cloud_storage(provider, &google_client_id, &google_client_secret),
            SettingsEvent::DisconnectCloudStorage(storage_id) => {
                self.disconnect_cloud_storage(storage_id)
            }
            SettingsEvent::CreateAgentAccess => self.create_agent_access(),
            SettingsEvent::DeleteAgentAccess(id) => self.delete_agent_access(id),
            SettingsEvent::ConnectAgent(agent) => self.connect_agent(agent),
            SettingsEvent::RestartAgent(agent) => self.restart_agent(agent),
            SettingsEvent::RulesCall(params) => self.rules_call(params),
            SettingsEvent::AgentCall(params) => self.agent_call(params),
            SettingsEvent::LeaveList {
                message_id,
                account_id,
                method,
            } => self.unsubscribe(message_id, &account_id, method),
            SettingsEvent::ReorderSignatures(ordered_ids) => {
                handlers::signatures::handle_reorder_signatures(
                    self.service_client.clone(),
                    ordered_ids,
                )
                .map(Message::SignatureOp)
            }
            SettingsEvent::LoadContacts(filter) => self.handle_load_contacts(filter),
            SettingsEvent::LoadGroups(filter) => self.handle_load_groups(filter),
            SettingsEvent::SaveContact(entry) => self.handle_save_contact(entry),
            SettingsEvent::DeleteContact(id) => self.handle_delete_contact(id),
            SettingsEvent::SaveGroup(group, members) => self.handle_save_group(group, members),
            SettingsEvent::DeleteGroup(id) => self.handle_delete_group(id),
            SettingsEvent::LoadGroupMembers(group_id) => self.handle_load_group_members(group_id),
            SettingsEvent::LoadLabelGroupMembers(group_id) => {
                handlers::labels::load_label_group_members_async(&self.db, group_id)
            }
            SettingsEvent::ReorderLabelGroups(orders) => self.handle_reorder_label_groups(orders),
            SettingsEvent::MessageGroupingChanged(grouping) => {
                self.apply_message_grouping(grouping)
            }
            SettingsEvent::SidebarSectionsChanged(hidden) => self.apply_sidebar_hidden(hidden),
            SettingsEvent::SaveLabel {
                account_ids,
                label_id,
                name,
                color,
            } => self.handle_save_label(account_ids, label_id, name, color),
            SettingsEvent::DeleteLabel {
                account_id,
                label_id,
            } => self.handle_delete_label(account_id, label_id),
            SettingsEvent::SaveLabelGroup {
                group_id,
                name,
                color: (color_bg, color_fg),
                members,
                account_ids,
            } => self.handle_label_group_write(move |client| async move {
                client
                    .save_label_group(service_api::LabelGroupSaveParams {
                        group_id,
                        name,
                        color_bg,
                        color_fg,
                        members,
                        accounts: account_ids,
                    })
                    .await
                    .map(|_| ())
            }),
            SettingsEvent::DeleteLabelGroup(group_id) => {
                self.handle_label_group_write(move |client| async move {
                    client.delete_label_group(group_id).await
                })
            }
            SettingsEvent::ExecuteContactImport {
                prepared,
                account_id,
                update_existing,
            } => self.handle_import_contacts(prepared, account_id, update_existing),
            SettingsEvent::ReorderAccounts(orders) => self.handle_reorder_accounts(orders),
            SettingsEvent::ReauthenticateAccount(account_id) => {
                self.handle_open_reauth_wizard(account_id, false)
            }
            SettingsEvent::AuthorizeGraph(account_id, feature) => {
                self.open_feature_wizard(account_id, false, Some(feature))
            }
            SettingsEvent::AuthorizeMailboxMoves(account_id) => {
                self.handle_open_reauth_wizard(account_id, true)
            }
            SettingsEvent::ResyncAccount(account_id) => self.handle_resync_account(account_id),
            SettingsEvent::LoadMigrations => {
                Task::batch([self.load_migrations(), self.load_backup()])
            }
            SettingsEvent::MigrationCall(call) => self.migration_call(call),
            SettingsEvent::BackupCall(call) => self.backup_call(call),
        }
    }

    fn handle_resync_account(&mut self, account_id: String) -> Task<Message> {
        let Some(service_client) = self.service_client.clone() else {
            self.status_bar
                .show_confirmation(t!("settings.labels.service_not_connected").into_owned());
            return Task::none();
        };
        self.status_bar
            .show_confirmation(t!("settings.accounts.resync_started").into_owned());
        Task::perform(
            async move {
                service_client
                    .resync_sync_account(account_id)
                    .await
                    .map(|_| ())
                    .map_err(|error| error.to_string())
            },
            Message::AccountResyncComplete,
        )
    }

    pub(crate) fn handle_add_account(&mut self, msg: AddAccountMessage) -> Task<Message> {
        let wizard = match self.add_account_wizard.as_mut() {
            Some(w) => w,
            None => return Task::none(),
        };

        let (task, event) = wizard.update(msg);
        let mut tasks = vec![task.map(Message::AddAccount)];

        if let Some(evt) = event {
            tasks.push(self.handle_add_account_event(evt));
        }
        Task::batch(tasks)
    }

    pub(crate) fn handle_signature_op(
        &mut self,
        result: handlers::SignatureResult,
    ) -> Task<Message> {
        // Phase 6a: each IPC method has its own ack variant. The
        // post-ack behavior is the same on the happy path
        // (re-list so the settings UI reflects the canonical
        // Service-committed state), but per-variant arms keep the
        // door open for per-method handling later (e.g. surfacing a
        // toast on create with the new id, or rolling back a
        // failed reorder).
        match result {
            handlers::SignatureResult::Loaded(Ok(sigs)) => {
                self.settings.signatures = sigs;
                self.settings.refresh_signature_selection();
                self.signature_details()
            }
            handlers::SignatureResult::Loaded(Err(_))
            | handlers::SignatureResult::CreatedAck(Err(_))
            | handlers::SignatureResult::UpdatedAck(Err(_))
            | handlers::SignatureResult::DeletedAck(Err(_))
            | handlers::SignatureResult::ReorderedAck(Err(_)) => {
                self.settings.signature_page.saving = false;
                self.settings.signature_page.after_save = None;
                self.settings.signature_page.notice =
                    Some(t!("settings.prefs.failed").into_owned());
                Task::none()
            }
            ack => {
                if let handlers::SignatureResult::CreatedAck(Ok(id)) = ack {
                    self.settings.signature_page.selected = Some(id);
                }
                let page = &mut self.settings.signature_page;
                if page.saving {
                    page.saving = false;
                    page.notice = Some(t!("settings.prefs.saved").into_owned());
                    self.settings.signature_editor = None;
                    page.source = None;
                    if let Some(next) = page.after_save.take() {
                        return handlers::signatures::load_signatures_async(&self.db)
                            .map(Message::SignatureOp)
                            .chain(Task::done(Message::Settings(*next)));
                    }
                }
                handlers::signatures::load_signatures_async(&self.db).map(Message::SignatureOp)
            }
        }
    }

    pub(crate) fn handle_label_op(&mut self, op: handlers::LabelOp) -> Task<Message> {
        match op {
            handlers::LabelOp::Loaded(Ok(groups)) => {
                self.settings.labels_by_account = groups;
                Task::none()
            }
            handlers::LabelOp::Loaded(Err(e)) => {
                log::error!("Failed to load per-account labels: {e}");
                Task::none()
            }
            handlers::LabelOp::GroupsLoaded(Ok(groups)) => {
                self.settings.label_groups = groups;
                Task::none()
            }
            handlers::LabelOp::GroupsLoaded(Err(e)) => {
                log::error!("Failed to load label groups: {e}");
                Task::none()
            }
            handlers::LabelOp::ReorderAck(Ok(())) => {
                // Refresh both the settings list and the sidebar so the
                // new order shows up everywhere it's rendered.
                Task::batch([
                    handlers::labels::load_label_groups_async(&self.db).map(Message::LabelOp),
                    self.load_navigation_and_threads(),
                ])
            }
            handlers::LabelOp::ReorderAck(Err(e)) => {
                log::error!("Failed to persist label group order: {e}");
                Task::none()
            }
            handlers::LabelOp::WriteAck(result) => {
                if let Err(ref e) = result {
                    log::error!("Label write failed: {e}");
                }
                self.settings.finish_label_write(result);
                // Reload even on failure: a create fanned out to several
                // accounts may have succeeded on some of them.
                Task::batch([
                    handlers::labels::load_visible_labels_async(&self.db).map(Message::LabelOp),
                    handlers::labels::load_label_groups_async(&self.db).map(Message::LabelOp),
                    self.load_navigation_and_threads(),
                ])
            }
        }
    }

    pub(crate) fn handle_save_label(
        &mut self,
        account_ids: Vec<String>,
        label_id: Option<String>,
        name: String,
        color: Option<(String, String)>,
    ) -> Task<Message> {
        let Some(client) = self.service_client.as_ref().cloned() else {
            return Task::done(Message::LabelOp(handlers::LabelOp::WriteAck(Err(t!(
                "settings.labels.service_not_connected"
            )
            .into_owned()))));
        };
        let account_names: Vec<String> = account_ids
            .iter()
            .map(|id| {
                self.settings
                    .managed_accounts
                    .iter()
                    .find(|a| &a.id == id)
                    .map_or_else(|| id.clone(), |a| a.email.clone())
            })
            .collect();
        Task::perform(
            async move {
                let mut failures = Vec::new();
                for (account_id, account_name) in account_ids.into_iter().zip(account_names) {
                    let params = service_api::LabelSaveParams {
                        account_id,
                        label_id: label_id.clone(),
                        name: name.clone(),
                        color: color.clone(),
                    };
                    if let Err(e) = client.save_label(params).await {
                        failures.push(format!("{account_name}: {e}"));
                    }
                }
                if failures.is_empty() {
                    Ok(())
                } else {
                    Err(failures.join("\n"))
                }
            },
            |result| Message::LabelOp(handlers::LabelOp::WriteAck(result)),
        )
    }

    /// Send one label-group write to the Service. Its answer closes the
    /// editor, or shows the error under it, and reloads the labels.
    fn handle_label_group_write<F, Fut>(&mut self, write: F) -> Task<Message>
    where
        F: FnOnce(Arc<crate::service_client::ServiceClient>) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = Result<(), crate::service_client::ClientError>>
            + Send
            + 'static,
    {
        let Some(client) = self.service_client.as_ref().cloned() else {
            return Task::done(Message::LabelOp(handlers::LabelOp::WriteAck(Err(t!(
                "settings.labels.service_not_connected"
            )
            .into_owned()))));
        };
        Task::perform(
            async move { write(client).await.map_err(|e| e.to_string()) },
            |result| Message::LabelOp(handlers::LabelOp::WriteAck(result)),
        )
    }

    pub(crate) fn handle_delete_label(
        &mut self,
        account_id: String,
        label_id: String,
    ) -> Task<Message> {
        let Some(client) = self.service_client.as_ref().cloned() else {
            return Task::done(Message::LabelOp(handlers::LabelOp::WriteAck(Err(t!(
                "settings.labels.service_not_connected"
            )
            .into_owned()))));
        };
        Task::perform(
            async move {
                client
                    .delete_label(account_id, label_id)
                    .await
                    .map_err(|e| e.to_string())
            },
            |result| Message::LabelOp(handlers::LabelOp::WriteAck(result)),
        )
    }

    pub(crate) fn handle_delete_account(&mut self, account_id: String) -> Task<Message> {
        // Phase 6a-part-2: account.delete is now a single Service-side
        // IPC that folds cancel-and-await for sync/push/calendar
        // runners + delete_account_orchestrate + external-store
        // cleanup (body / inline / search / attachment cache). The
        // UI no longer holds the cleanup orchestration - the
        // runner-quiescence invariant closes Service-side, so a
        // future caller cannot delete while runners hold writer
        // references. The 60 s wire timeout absorbs cleanup on a
        // heavily-cached account.

        // Close compose and message-view pop-outs belonging to the deleted account.
        let windows_to_close: Vec<iced::window::Id> = self
            .pop_out_windows
            .iter()
            .filter(|(_, w)| match w {
                PopOutWindow::Compose(state) => state
                    .from_account
                    .as_ref()
                    .is_some_and(|a| a.id == account_id),
                PopOutWindow::MessageView(state) => state.account_id == account_id,
                PopOutWindow::Calendar(_) => false,
            })
            .map(|(&id, _)| id)
            .collect();
        let mut close_tasks: Vec<Task<Message>> = Vec::new();
        for win_id in windows_to_close {
            close_tasks.push(self.close_compose(win_id));
        }

        // If the deleted account is referenced by the current scope, revert to All Accounts
        let scope_references_account = match &self.sidebar.selected_scope {
            ViewScope::Account(id) => *id == account_id,
            ViewScope::SharedMailbox {
                account_id: aid, ..
            }
            | ViewScope::PublicFolder {
                account_id: aid, ..
            } => *aid == account_id,
            ViewScope::AllAccounts => false,
        };
        if scope_references_account {
            self.sidebar.selected_scope = ViewScope::AllAccounts;
        }

        let Some(client) = self.service_client.as_ref().cloned() else {
            log::warn!("account.delete: no ServiceClient yet; ignoring delete request");
            return Task::batch(close_tasks);
        };

        let delete_task = Task::perform(
            async move {
                client
                    .delete_account(account_id)
                    .await
                    .map(|ack| {
                        log::info!(
                            "account.delete ack: {} bodies, {} inline images, {} cache files; \
                             search_cleaned={}",
                            ack.bodies_deleted,
                            ack.inline_images_deleted,
                            ack.cache_files_deleted,
                            ack.search_cleaned,
                        );
                        if !ack.cache_file_errors.is_empty() {
                            log::warn!(
                                "account.delete: {} cache file errors",
                                ack.cache_file_errors.len(),
                            );
                        }
                    })
                    .map_err(|e| e.to_string())
            },
            Message::AccountDeleted,
        );

        close_tasks.push(delete_task);
        Task::batch(close_tasks)
    }

    pub(crate) fn handle_save_account_changes(
        &mut self,
        account_id: String,
        params: rtsk::db::queries_extra::UpdateAccountParams,
    ) -> Task<Message> {
        // Phase 6a: account.update IPC. Convert the existing internal
        // UpdateAccountParams (carries no id; takes the id from the
        // function arg) into the wire shape (id-bearing).
        let Some(client) = self.service_client.as_ref().cloned() else {
            log::warn!("account.update: no ServiceClient yet; ignoring update");
            return Task::none();
        };
        let wire = service_api::AccountUpdateParams {
            id: account_id,
            account_name: params.account_name,
            display_name: params.display_name,
            account_color: params.account_color,
            caldav_url: params.caldav_url,
            caldav_username: params.caldav_username,
            caldav_password: params.caldav_password.map(service_api::RedactedString::new),
            cache_attachments_enabled: params.cache_attachments_enabled,
        };
        Task::perform(
            async move { client.update_account(wire).await.map_err(|e| e.to_string()) },
            Message::AccountUpdated,
        )
    }

    pub(crate) fn handle_reorder_label_groups(&mut self, orders: Vec<(i64, i64)>) -> Task<Message> {
        let Some(client) = self.service_client.as_ref().cloned() else {
            log::warn!("label_group.reorder: no ServiceClient yet; ignoring reorder");
            return Task::none();
        };
        Task::perform(
            async move {
                client
                    .reorder_label_groups(orders)
                    .await
                    .map_err(|e| e.to_string())
            },
            |result| Message::LabelOp(handlers::LabelOp::ReorderAck(result)),
        )
    }

    /// Every mail list now shows its oldest mail first, or its newest:
    /// kept across launches, and the list on screen loads again that way.
    fn set_list_oldest_first(&mut self, oldest_first: bool) -> Task<Message> {
        self.settings.list_oldest_first = oldest_first;
        let token = self.nav_generation.next();
        let reload = self.load_threads_for_current_view(token);
        let Some(client) = self.service_client.as_ref().cloned() else {
            log::warn!("settings.set: no ServiceClient yet; list order not persisted");
            return reload;
        };
        let save = Task::perform(
            async move {
                client
                    .set_settings(vec![service_api::SettingValue::ListOldestFirst(
                        oldest_first,
                    )])
                    .await
            },
            |result| {
                if let Err(e) = result {
                    log::warn!("settings.set list_oldest_first failed: {e}");
                }
                Message::Noop
            },
        );
        Task::batch([reload, save])
    }

    pub(crate) fn handle_reorder_accounts(&mut self, orders: Vec<(String, i64)>) -> Task<Message> {
        // Phase 6a: account.reorder IPC. Same staleness tolerance as
        // signature.reorder - rapid drag-reorder clicks may land out
        // of order; next reload reconciles. Per-entity ordering token
        // is the documented escape hatch if a real bug shows up.
        let Some(client) = self.service_client.as_ref().cloned() else {
            log::warn!("account.reorder: no ServiceClient yet; ignoring reorder");
            return Task::none();
        };
        Task::perform(
            async move {
                client
                    .reorder_accounts(orders)
                    .await
                    .map_err(|e| e.to_string())
            },
            Message::AccountUpdated,
        )
    }

    pub(crate) fn handle_clear_all_pinned_searches(&mut self) -> Task<Message> {
        // Eager local clear before the IPC: the toggle feels instant
        // and the staleness window is bounded by the next sidebar
        // reload. No-rollback policy on Err - we log and accept that
        // a Service-side failure leaves rows on disk that the next
        // refresh path will surface again. Matches the documented
        // signature-reorder precedent for staleness-tolerant ops.
        self.pinned_searches.clear();
        self.sidebar.active_pinned_search = None;
        self.sidebar.pinned_searches.clear();
        let Some(client) = self.service_client.as_ref().cloned() else {
            log::warn!(
                "pinned_search.delete_all: no ServiceClient yet; \
                 clear not persisted (next reload reconciles)"
            );
            return Task::none();
        };
        Task::perform(
            async move {
                client
                    .delete_all_pinned_searches()
                    .await
                    .map_err(|e| e.to_string())
            },
            Message::PinnedSearchDeleteAllAck,
        )
    }

    /// Write the window geometry and layout to disk.
    pub(crate) fn persist_window_state(&mut self) {
        let data_dir = crate::APP_DATA_DIR.get().expect("APP_DATA_DIR not set");
        self.window.side_panel_open = self.side_panel.open;
        self.window.side_panel_module = self.side_panel.module;
        self.window.save(data_dir);
        self.save_session_state();
    }

    /// Save the main window's place shortly after it moved or resized.
    /// Quitting the app (Cmd+Q on macOS) ends the process without a window
    /// close request, so saving on close alone loses where the window was.
    /// One pending save covers every event of a drag.
    pub(crate) fn schedule_window_save(&mut self) -> Task<Message> {
        if self.window_save_pending {
            return Task::none();
        }
        self.window_save_pending = true;
        Task::perform(tokio::time::sleep(WINDOW_SAVE_DELAY), |()| {
            Message::WindowStateSettled
        })
    }

    /// Close the main window and end the app, whatever the keep-running
    /// setting says: what an installed update needs to restart.
    pub(crate) fn quit_from_main_window(&mut self) -> Task<Message> {
        // Where the lists are scrolled is only known to the view: it is
        // read first, so the next launch comes back to the same place.
        // The delay covers a view that never answers.
        if self.main_close != crate::app::MainClose::NotAsked {
            return Task::none();
        }
        self.main_close = crate::app::MainClose::Measuring;
        Task::batch([
            self.measure_view_offsets().map(Message::MainCloseMeasured),
            Task::perform(tokio::time::sleep(MAIN_CLOSE_MEASURE_DELAY), |()| {
                Message::MainCloseMeasured(ui::scroll_probe::ViewPlace::default())
            }),
        ])
    }

    pub(crate) fn handle_window_close(&mut self, id: iced::window::Id) -> Task<Message> {
        if id == self.main_window_id {
            if self.side_panel.studio.tab().is_some() {
                return self.handle_studio(crate::studio::Event::CloseTab);
            }
            // Mail keeps arriving with the window closed: the app is hidden
            // instead, and quitting stays the Quit menu item. A message
            // being written is saved first, since quitting from there ends
            // the process without another close request.
            if self.settings.keep_running && self.main_close == crate::app::MainClose::NotAsked {
                if !self.save_changed_composes() {
                    return Task::none();
                }
                match crate::keep_running::hide_app() {
                    Ok(()) => {
                        self.persist_window_state();
                        return self.schedule_background_trim();
                    }
                    Err(error) => log::info!("Closing the main window quits: {error}"),
                }
            }
            return self.quit_from_main_window();
        }

        if let Some(PopOutWindow::Compose(state)) = self.pop_out_windows.get_mut(&id) {
            if state.has_user_content() && !state.discard_confirm_open {
                // Show discard confirmation instead of closing silently
                state.discard_confirm_open = true;
                return Task::none();
            }
            // Either no content or user already confirmed - save and close
            if !self.save_compose_draft_sync(id) {
                log::warn!("Compose draft save failed, aborting window close");
                return Task::none();
            }
        }
        // Calendar pop-out closing - calendar becomes available in main window again.
        // (No state change needed - mode toggle just works.)
        self.pop_out_windows.remove(&id);
        iced::window::close(id)
    }

    /// Ask the view how far the list and the open conversation are scrolled.
    pub(crate) fn measure_view_offsets(&self) -> Task<ui::scroll_probe::ViewPlace> {
        let cards = (0..self.reading_pane.thread_messages.len())
            .map(ui::reading_pane::message_card_id)
            .collect();
        iced::advanced::widget::operate(ui::scroll_probe::view_place(
            iced::advanced::widget::Id::from(ui::thread_list::THREAD_LIST_SCROLL_ID),
            iced::advanced::widget::Id::from(ui::reading_pane::MESSAGE_LIST_ID),
            cards,
        ))
    }

    /// Keep the scroll positions the view reported. One that is not on
    /// screen (settings or calendar over the mail) keeps its last value.
    pub(crate) fn note_view_offsets(&mut self, place: &ui::scroll_probe::ViewPlace) {
        if let Some(list) = place.list_offset {
            self.view_offsets.0 = list;
        }
        if let Some(reading) = place.reading_offset {
            self.view_offsets.1 = reading;
            self.reading_anchor = place.reading_anchor();
        }
    }

    /// The scroll positions came back, or the view did not answer: close
    /// the main window, and the app with it.
    pub(crate) fn finish_main_close(
        &mut self,
        place: &ui::scroll_probe::ViewPlace,
    ) -> Task<Message> {
        if self.main_close != crate::app::MainClose::Measuring {
            return Task::none();
        }
        self.main_close = crate::app::MainClose::Closing;
        self.note_view_offsets(place);
        let id = self.main_window_id;
        {
            log::info!("Main window closing, saving state");
            // Include suspended, prefilled tabs even when no keystroke marked them dirty.
            for window in self.pop_out_windows.values_mut() {
                if let PopOutWindow::Compose(compose) = window
                    && !compose.saved_draft
                {
                    compose.prepare_tab_close();
                    compose.draft_dirty |=
                        compose.has_user_content() || compose.reply_thread_id.is_some();
                }
            }
            if !self.save_changed_composes() {
                self.main_close = crate::app::MainClose::NotAsked;
                return Task::none();
            }
            self.persist_window_state();
            self.install_ready_update_on_quit();
            let inline = self.inline_compose.take();
            let mut tasks: Vec<Task<Message>> = self
                .pop_out_windows
                .keys()
                .filter(|&&win_id| Some(win_id) != inline)
                .map(|&win_id| iced::window::close(win_id))
                .collect();
            self.pop_out_windows.clear();
            tasks.push(iced::window::close(id));
            let held_sends = self.take_delayed_sends_for_shutdown();
            if let Some(service_client) = self.service_client.clone() {
                tasks.push(Task::perform(
                    async move {
                        crate::handlers::pop_out::submit_held_sends(&service_client, held_sends)
                            .await;
                        service_client
                            .shutdown()
                            .await
                            .map_err(|error| error.to_string())
                    },
                    Message::ServiceShutdownComplete,
                ));
            } else {
                tasks.push(iced::exit());
            }
            Task::batch(tasks)
        }
    }

    #[cfg_attr(feature = "hotpath", hotpath::measure)]
    pub(crate) fn handle_select_thread(&mut self, idx: usize) -> Task<Message> {
        self.pending_row_action = None;
        let resume = self.resume_send_clocks();
        Task::batch([resume, self.open_selected_thread(idx)])
    }

    fn open_selected_thread(&mut self, idx: usize) -> Task<Message> {
        // Another conversation starts at its top.
        self.view_offsets.1 = 0.0;
        self.reading_anchor = None;
        if self.is_draft_row(idx) {
            return self.edit_draft_row(idx);
        }
        let selected_id = self.thread_list.threads.get(idx).map(|t| t.id.clone());
        self.leave_inline_compose(selected_id.as_deref());
        let thread = self.thread_list.threads.get(idx);
        if let Some(t) = thread {
            log::debug!("Thread selected: {}", t.id);
        }

        // A sent message still held opens to be read; the send goes on.
        if let Some(row_id) = selected_id.as_deref()
            && let Some(task) = self.show_held_send(row_id)
        {
            return task;
        }
        let thread = self.thread_list.threads.get(idx);

        self.reading_pane.set_thread(thread);

        // Public folder items aren't real threads - skip detail loading.
        if matches!(self.sidebar.selected_scope, ViewScope::PublicFolder { .. }) {
            return Task::none();
        }

        // Set search highlight terms when in search mode
        if self.thread_list.mode == ui::thread_list::ThreadListMode::Search {
            self.reading_pane.search_highlight_terms =
                ui::widgets::query_terms(self.search_query.text());
        } else {
            self.reading_pane.search_highlight_terms.clear();
        }

        let thread_gen = self.thread_generation.next();
        if let Some(thread) = thread {
            let account_id = thread.account_id.clone();
            let thread_id = thread.id.clone();
            let load_gen = thread_gen;
            let read_on_open = if thread.is_read {
                Task::none()
            } else {
                self.schedule_read_on_open(account_id.clone(), thread_id.clone())
            };

            // Without the body store, still opening at startup, nothing is
            // loaded yet: `reload_open_thread` loads it once the store is in.
            return self
                .thread_detail_task(account_id, thread_id, load_gen)
                .chain(read_on_open);
        }
        Task::none()
    }

    /// Load a conversation from the stores that are open.
    fn thread_detail_task(
        &self,
        account_id: String,
        thread_id: String,
        load_gen: rtsk::generation::GenerationToken<rtsk::generation::ThreadDetail>,
    ) -> Task<Message> {
        let Some(body_store) = self.body_store.clone() else {
            return Task::none();
        };
        let db = Arc::clone(&self.db);
        let inline_images = self.inline_image_store.clone();
        Task::perform(
            async move {
                let detail = db::threads::load_thread_detail(
                    &db,
                    &body_store,
                    inline_images.as_ref(),
                    account_id,
                    thread_id,
                )
                .await;
                (load_gen, detail)
            },
            |(g, result)| Message::ThreadDetailLoaded(g, result),
        )
    }

    /// Load again the conversation the reading pane shows, when a store
    /// finishes opening after it was selected.
    ///
    /// The body store and the inline image store open in the background at
    /// startup. A conversation selected before the first is in shows no
    /// message, and one selected before the second shows its messages with
    /// a blank where each inline image goes, a logo in a signature mostly.
    pub(crate) fn reload_open_thread(&mut self) -> Task<Message> {
        if matches!(self.sidebar.selected_scope, ViewScope::PublicFolder { .. }) {
            return Task::none();
        }
        let Some((account_id, thread_id)) = self
            .thread_list
            .selected_thread
            .and_then(|index| self.thread_list.threads.get(index))
            .filter(|thread| !thread.is_local_draft)
            .map(|thread| (thread.account_id.clone(), thread.id.clone()))
        else {
            return Task::none();
        };
        let load_gen = self.thread_generation.next();
        self.thread_detail_task(account_id, thread_id, load_gen)
    }

    /// Start the read-on-open timer for a freshly opened unread thread,
    /// following the "Mark as read" preference.
    fn schedule_read_on_open(&self, account_id: String, thread_id: String) -> Task<Message> {
        use crate::ui::settings::types::MarkAsRead;
        match MarkAsRead::from_setting(&self.settings.mark_as_read) {
            MarkAsRead::Manually => Task::none(),
            MarkAsRead::Instantly => self.mark_opened_thread_read(account_id, thread_id),
            MarkAsRead::AfterDelay => Task::perform(
                async move {
                    tokio::time::sleep(MarkAsRead::DELAY).await;
                    (account_id, thread_id)
                },
                |(account_id, thread_id)| Message::MarkOpenedThreadRead {
                    account_id,
                    thread_id,
                },
            ),
        }
    }

    /// The delay ran out: mark the thread read if it is still the one open.
    pub(crate) fn finish_read_on_open(
        &mut self,
        account_id: String,
        thread_id: String,
    ) -> Task<Message> {
        let still_open = self
            .thread_list
            .selected_thread
            .and_then(|idx| self.thread_list.threads.get(idx))
            .is_some_and(|t| t.account_id == account_id && t.id == thread_id && !t.is_read)
            && self.thread_list.selected_threads.len() <= 1;
        if !still_open {
            return Task::none();
        }
        self.mark_opened_thread_read(account_id, thread_id)
    }

    fn mark_opened_thread_read(&self, account_id: String, thread_id: String) -> Task<Message> {
        let Some(client) = self.service_client.as_ref().cloned() else {
            return Task::none();
        };
        Task::future(async move {
            match client
                .mark_thread_read(account_id.clone(), thread_id.clone())
                .await
            {
                Ok(ack) if ack.journaled => Message::OpenedThreadReadMarked {
                    account_id,
                    thread_id,
                },
                Ok(_) => Message::Noop,
                Err(error) => {
                    log::warn!("mark_thread_read failed for {account_id}/{thread_id}: {error}");
                    Message::Noop
                }
            }
        })
    }

    /// Phase 6a-part-2 (encryption-key handle): apply the cold-boot
    /// bootstrap snapshots returned by `internal.read_bootstrap_snapshots`.
    /// On Err the UI keeps the default preferences and logs the failure;
    /// the next boot retries. Per-field decrypt warnings are surfaced
    /// from the IPC's `warnings` slot today only as log lines.
    pub(crate) fn handle_bootstrap_snapshots_loaded(
        &mut self,
        result: Result<service_api::ReadBootstrapSnapshotsAck, String>,
    ) {
        let ack = match result {
            Ok(ack) => ack,
            Err(e) => {
                log::warn!(
                    "bootstrap snapshots IPC failed; using default preferences this boot: {e}",
                );
                return;
            }
        };
        for warning in &ack.warnings {
            log::warn!("bootstrap snapshot decrypt warning: {warning}");
        }
        let ui_snap: rtsk::db::queries::UiBootstrapSnapshot = match serde_json::from_value(ack.ui) {
            Ok(s) => s,
            Err(e) => {
                log::warn!("could not parse ui bootstrap snapshot: {e}");
                return;
            }
        };
        let settings_snap: rtsk::db::queries::SettingsBootstrapSnapshot =
            match serde_json::from_value(ack.settings) {
                Ok(s) => s,
                Err(e) => {
                    log::warn!("could not parse settings bootstrap snapshot: {e}");
                    return;
                }
            };
        self.settings.apply_bootstrap(&ui_snap, &settings_snap);
        self.reading_pane.date_display = self.settings.date_display;
        self.reading_pane.phishing_detection = self.settings.phishing_detection;
        self.reading_pane.auto_translate = self.settings.auto_translate;
        self.sidebar.layouts =
            crate::ui::sidebar::order::SidebarLayouts::parse(ui_snap.sidebar_layout.as_deref());
        self.toolbar.layout =
            crate::ui::toolbar::ToolbarLayout::parse(ui_snap.toolbar_layout.as_deref());
        // Search scope always starts on every mailbox after a restart so a
        // narrowed pick from an earlier session never hides results silently.
        self.search_scope.reset();
        self.compose_translate_language = ui_snap
            .compose_translate_language
            .clone()
            .filter(|code| crate::translation_models::is_known(code));
        crate::ui::widgets::set_mail_font_defaults(crate::ui::widgets::MailFont::from_settings(
            ui_snap.compose_font_family.as_deref(),
            ui_snap.compose_font_size.as_deref(),
        ));
        self.favorites = crate::favorites::Favorites::parse(ui_snap.favorite_contacts.as_deref());
        self.recent_searches = if ui_snap.search_history_enabled {
            crate::search_history::SearchHistory::parse(ui_snap.search_history.as_deref())
        } else {
            crate::search_history::SearchHistory::default()
        };
        self.hidden_addresses =
            crate::hidden_addresses::HiddenAddresses::parse(ui_snap.hidden_addresses.as_deref());
        self.settings.hidden_addresses = self.hidden_addresses.addresses().to_vec();
        self.sidebar.hidden_sections =
            crate::sidebar_sections::HiddenSections::parse(ui_snap.sidebar_hidden.as_deref());
        self.sidebar.message_grouping = self.settings.message_grouping.clone();
        self.sync_sidebar_favorites();
        self.settings.persisted_preferences = Some(self.settings.committed_preferences.clone());
        self.settings.migrate_legacy_theme(self.mode);
    }

    pub(crate) fn handle_accounts_loaded(&mut self, accounts: Vec<db::Account>) -> Task<Message> {
        let first_load = self.sidebar.accounts.is_empty();
        crate::ui::mail_body::set_reader_addresses(
            accounts.iter().map(|account| account.email.clone()),
        );
        self.status_bar.retain_mailboxes(&accounts);
        self.sidebar.accounts = accounts;
        self.refresh_account_marks();
        self.reading_pane.own_domains = rtsk::phishing::own_domains(
            self.sidebar
                .accounts
                .iter()
                .map(|account| account.email.as_str()),
        );
        if self.sidebar.accounts.is_empty() {
            self.status = "No account yet".to_string();
            self.no_accounts = true;
            if self.add_account_wizard.is_none() {
                self.add_account_wizard = Some(self.first_launch_wizard());
            }
            return Task::none();
        }
        self.no_accounts = false;
        self.settings.managed_accounts =
            self.sidebar.accounts.iter().map(managed_account).collect();
        let scope_still_exists = match &self.sidebar.selected_scope {
            ViewScope::Account(id)
            | ViewScope::SharedMailbox { account_id: id, .. }
            | ViewScope::PublicFolder { account_id: id, .. } => {
                self.sidebar.accounts.iter().any(|a| a.id == *id)
            }
            ViewScope::AllAccounts => true,
        };
        if (first_load || !scope_still_exists)
            && let Some(first) = self.sidebar.accounts.first()
        {
            self.sidebar.selected_scope = ViewScope::Account(first.id.clone());
            self.sidebar.selection = types::SidebarSelection::Inbox;
        }
        if first_load {
            self.resume_main_view();
            if self.sidebar.focus.active() {
                let _ = self.sidebar.update(SidebarMessage::SelectAllAccounts);
            }
        }
        self.status = format!("Loaded {} accounts", self.sidebar.accounts.len());
        let sig_task =
            handlers::signatures::load_signatures_async(&self.db).map(Message::SignatureOp);
        let labels_task =
            handlers::labels::load_visible_labels_async(&self.db).map(Message::LabelOp);
        let label_groups_task =
            handlers::labels::load_label_groups_async(&self.db).map(Message::LabelOp);
        let sync_task = self.sync_all_accounts();
        let auto_reply_task = self.check_auto_reply_status();
        // Per-account thread_participants backfill used to run from here.
        // As of Phase 1.5 it runs Service-side during the boot sequence
        // (BootPhase::BackfillingThreadParticipants); the helper is
        // idempotent so future-account-creation backfill becomes a Phase 2
        // action-pipeline concern.
        //
        // JMAP push setup also used to run here; as of Phase 4 it runs
        // Service-side from a post-`boot.ready` task in
        // `dispatch/post_ready.rs::spawn_post_ready_push_startup`, which
        // starts the resident sync engine's ingress and attaches
        // accounts (the engine owns the per-account push bridges). The
        // `sync.start_account` IPC piggybacks push setup for newly
        // added accounts (Phase 4 task 6).
        // The accounts may have changed: their domains are asked about
        // again rather than at the next daily check.
        self.domains_checked_at = None;
        let domains_task = self.check_domains_when_due();
        #[cfg(target_os = "macos")]
        let mailto = Task::batch(
            std::mem::take(&mut self.pending_mailto)
                .into_iter()
                .map(|draft| self.open_mailto(draft)),
        );
        Task::batch([
            #[cfg(target_os = "macos")]
            mailto,
            self.load_navigation_and_threads(),
            sig_task,
            labels_task,
            label_groups_task,
            sync_task,
            auto_reply_task,
            domains_task,
            self.load_blocked_senders(),
            self.load_agent_server_status(),
        ])
    }

    /// Ask the registries when the domain of each account expires, once a
    /// day. Called where the app is regularly woken, so a session left
    /// open for days keeps checking.
    pub(crate) fn check_domains_when_due(&mut self) -> Task<Message> {
        if !self.settings.domain_expiry_alerts {
            if !self.expiring_domains.is_empty() {
                self.expiring_domains.clear();
                self.apply_expiring_domains();
            }
            return Task::none();
        }
        let due = self
            .domains_checked_at
            .is_none_or(|at| at.elapsed() >= crate::domain_expiry::CHECK_EVERY);
        if !due {
            return Task::none();
        }
        let mut domains: Vec<String> = self
            .sidebar
            .accounts
            .iter()
            .filter_map(|account| crate::domain_expiry::owned_domain(&account.email))
            .collect();
        domains.sort_unstable();
        domains.dedup();
        if domains.is_empty() {
            return Task::none();
        }
        self.domains_checked_at = Some(std::time::Instant::now());
        Task::perform(
            crate::domain_expiry::check(domains),
            Message::DomainExpiryChecked,
        )
    }

    /// Keep the domains that expire soon, and show them.
    pub(crate) fn handle_domain_expiry_checked(
        &mut self,
        found: Vec<crate::domain_expiry::DomainExpiry>,
    ) -> Task<Message> {
        self.expiring_domains = found
            .into_iter()
            .filter(|expiry| expiry.days_left <= crate::domain_expiry::WARN_DAYS)
            .map(|expiry| (expiry.domain, expiry.days_left))
            .collect();
        self.apply_expiring_domains();
        Task::none()
    }

    fn apply_expiring_domains(&mut self) {
        self.status_bar
            .set_expiring_domains(self.expiring_domains.clone());
        self.refresh_account_marks();
    }

    pub(crate) fn update_thread_list_context_from_sidebar(&mut self) {
        let folder_name = self
            .sidebar
            .selection
            .navigation_folder_id()
            .and_then(|nav_id| {
                self.sidebar.nav_state.as_ref().and_then(|ns| {
                    ns.folders
                        .iter()
                        .find(|f| f.id == nav_id)
                        .map(|f| ui::sidebar::folder_display_name(f).into_owned())
                })
            })
            .unwrap_or_else(|| t!("main.folder.inbox").into_owned());
        let scope_name = match &self.sidebar.selected_scope {
            ViewScope::AllAccounts => t!("main.thread_list.scope_all").into_owned(),
            ViewScope::Account(id) => self
                .sidebar
                .accounts
                .iter()
                .find(|a| a.id == *id)
                .and_then(|a| a.display_name.as_deref().or(Some(a.email.as_str())))
                .map_or_else(
                    || t!("main.thread_list.scope_account").into_owned(),
                    str::to_string,
                ),
            ViewScope::SharedMailbox { mailbox_id, .. } => self
                .sidebar
                .shared_mailboxes
                .iter()
                .find(|sm| sm.mailbox_id == *mailbox_id)
                .and_then(|sm| sm.display_name.as_deref())
                .unwrap_or(mailbox_id.as_str())
                .to_string(),
            ViewScope::PublicFolder { folder_id, .. } => self
                .sidebar
                .pinned_public_folders
                .iter()
                .find(|pf| pf.folder_id == *folder_id)
                .map(|pf| pf.display_name.as_str())
                .unwrap_or(folder_id.as_str())
                .to_string(),
        };
        self.thread_list.inbox_filters =
            matches!(
                self.sidebar.selected_scope,
                ViewScope::AllAccounts | ViewScope::Account(_)
            ) && matches!(self.sidebar.selection, types::SidebarSelection::Inbox);
        let folder_id = self.sidebar.selection.navigation_folder_id();
        let shows_recipients = matches!(folder_id.as_deref(), Some("SENT" | "DRAFT" | "OUTBOX"));
        let in_drafts = folder_id.as_deref() == Some("DRAFT");
        self.thread_list
            .set_context(folder_name, scope_name, shows_recipients, in_drafts);
    }
}

fn managed_account(account: &db::Account) -> ui::settings::ManagedAccount {
    ui::settings::ManagedAccount {
        id: account.id.clone(),
        email: account.email.clone(),
        provider: account.provider.clone(),
        account_name: account.account_name.clone(),
        account_color: account.account_color.clone(),
        display_name: account.display_name.clone(),
        last_sync_at: account.last_sync_at,
        health: ui::settings::compute_health(
            account.last_sync_at,
            account.token_expires_at,
            account.is_active,
        ),
    }
}

/// The row of one message of conversation `parent`, unfolded under it: the
/// conversation's row, with that message's sender, text, date and state.
/// Its folder is named when it is not `open_folder`, the folder the list
/// shows; the canonical system folders take the app's own names, in the
/// interface's language.
fn conversation_row(
    parent: &db::Thread,
    message: rtsk::db::queries_extra::message_queries::ConversationMessage,
    open_folder: Option<&str>,
) -> db::Thread {
    let folder_name = message
        .folder
        .filter(|(folder_id, _)| Some(folder_id.as_str()) != open_folder)
        .map(|(folder_id, name)| match folder_id.as_str() {
            "INBOX" => t!("main.folder.inbox").into_owned(),
            "SENT" => t!("main.folder.sent").into_owned(),
            "DRAFT" => t!("main.folder.drafts").into_owned(),
            "archive" => t!("main.folder.archive").into_owned(),
            "TRASH" => t!("main.folder.trash").into_owned(),
            "SPAM" => t!("main.folder.spam").into_owned(),
            _ => name,
        });
    db::Thread {
        message_id: Some(message.id),
        from_name: message.from_name,
        from_address: message.from_address,
        to_addresses: message.to_addresses,
        subject: message.subject,
        snippet: message.snippet,
        last_message_at: Some(message.date),
        is_read: message.is_read,
        folder_name,
        message_count: 1,
        match_message_id: None,
        ..parent.clone()
    }
}

/// The compose mode of an answer to a quoted message, on `original_subject`:
/// `None` for an action that writes no mail.
fn quote_answer_mode(
    action: ui::widgets::QuoteAction,
    original_subject: String,
) -> Option<ComposeMode> {
    use ui::widgets::QuoteAction;
    match action {
        QuoteAction::Reply => Some(ComposeMode::Reply { original_subject }),
        QuoteAction::ReplyAll => Some(ComposeMode::ReplyAll { original_subject }),
        QuoteAction::Forward => Some(ComposeMode::Forward { original_subject }),
        QuoteAction::CreateEvent | QuoteAction::NoteCommitment | QuoteAction::PopOut => None,
    }
}

/// A quoted message the mailbox no longer holds, rebuilt from its quote as
/// a message of the conversation: who wrote it, to whom, on `subject`, with
/// its text. It has no id, being stored nowhere.
fn quoted_thread_message(
    quote: &ui::reading_pane::QuotedOriginal,
    subject: &str,
) -> db::ThreadMessage {
    db::ThreadMessage {
        id: String::new(),
        thread_id: String::new(),
        account_id: quote.account_id.clone(),
        from_name: quote.name.clone(),
        from_address: quote.address.clone(),
        to_addresses: quote.to.clone(),
        cc_addresses: quote.cc.clone(),
        date: None,
        subject: Some(subject.to_owned()),
        message_id_header: None,
        snippet: quote.text.clone(),
        body_html: None,
        body_text: quote.text.clone(),
        is_read: true,
        is_starred: false,
        is_replied: false,
        is_forwarded: false,
        has_meeting_invite: false,
        meeting_invite_method: None,
        meeting_invite_uid: None,
        list_unsubscribe: None,
        list_unsubscribe_post: None,
        auth_results: None,
        in_junk: false,
        is_own_message: false,
    }
}

/// Where the stored message a quote stands for is: written by the quoted
/// sender, before the message quoting it, at the minute and on the day the
/// quote header gives. `None` when the mailbox no longer holds it. Read
/// from the local database alone.
async fn find_quoted_candidate(
    db: &db::Db,
    quote: &ui::reading_pane::QuotedOriginal,
) -> Result<Option<rtsk::db::queries_extra::message_queries::QuotedCandidate>, String> {
    let Some(before) = quote.quoted_at else {
        return Ok(None);
    };
    let account_id = quote.account_id.clone();
    let address = quote.address.clone();
    let name = quote.name.clone();
    let candidates = db
        .with_read(move |conn| {
            rtsk::db::queries_extra::message_queries::quoted_message_candidates(
                conn,
                &account_id,
                address.as_deref(),
                name.as_deref(),
                before,
            )
        })
        .await?;
    Ok(candidates
        .into_iter()
        .find(|candidate| ui::widgets::written_then(quote.date.as_deref(), Some(candidate.date))))
}

/// File ownership needs a full date, unlike a sender label. Interpret
/// unzoned headers in local time and reject ambiguous daylight-saving times.
fn quote_minute(header: &str) -> Option<i64> {
    use std::sync::LazyLock;
    static STAMP: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(
            r"(?ix)\b(?:([0-9]{1,2})[.\s]+(\p{L}+)| (\p{L}+)\s+([0-9]{1,2}))[.,\s]+([0-9]{4})[,\s]+(?:à\s+|at\s+|um\s+)?([0-9]{1,2}):([0-9]{2})(?::[0-9]{2})?\s*(am|pm)?\s*$"
        ).expect("quote timestamp")
    });
    let fields = STAMP.captures(header)?;
    let day = fields
        .get(1)
        .or_else(|| fields.get(4))?
        .as_str()
        .parse()
        .ok()?;
    let month = match fields
        .get(2)
        .or_else(|| fields.get(3))?
        .as_str()
        .to_lowercase()
        .as_str()
    {
        "jan" | "janv" | "janvier" | "january" | "januar" => 1,
        "feb" | "févr" | "février" | "february" | "februar" => 2,
        "mar" | "mars" | "march" | "märz" => 3,
        "apr" | "avr" | "avril" | "april" => 4,
        "mai" | "may" => 5,
        "jun" | "juin" | "june" | "juni" => 6,
        "jul" | "juil" | "juillet" | "july" | "juli" => 7,
        "aug" | "août" | "august" => 8,
        "sep" | "sept" | "septembre" | "september" => 9,
        "oct" | "octobre" | "october" | "okt" | "oktober" => 10,
        "nov" | "novembre" | "november" => 11,
        "dec" | "déc" | "décembre" | "december" | "dez" | "dezember" => 12,
        _ => return None,
    };
    let year = fields[5].parse().ok()?;
    let mut hour: i8 = fields[6].parse().ok()?;
    if let Some(period) = fields.get(8) {
        if !(1..=12).contains(&hour) {
            return None;
        }
        hour = hour % 12
            + if period.as_str().eq_ignore_ascii_case("pm") {
                12
            } else {
                0
            };
    }
    let time =
        jiff::civil::DateTime::new(year, month, day, hour, fields[7].parse().ok()?, 0, 0).ok()?;
    Some(
        jiff::tz::TimeZone::system()
            .to_ambiguous_timestamp(time)
            .unambiguous()
            .ok()?
            .as_millisecond(),
    )
}

#[test]
fn quoted_files_require_the_full_local_minute() {
    let original = quote_minute("jeudi 3 décembre 2026 à 10:35").expect("French header");
    assert_eq!(quote_minute("Dec 3, 2026 at 10:35 AM"), Some(original));
    assert_eq!(
        quote_minute("3 déc. 2026 à 16:35"),
        Some(original + 6 * 3600000)
    );
    assert_ne!(quote_minute("3 novembre 2026 à 10:35"), Some(original));
    assert_eq!(quote_minute("jeudi 10:35"), None);
    assert_eq!(quote_minute("31 février 2026 à 10:35"), None);
}

async fn find_quote_attachments(
    db: &db::Db,
    look_up: &ui::reading_pane::QuoteLookUp,
) -> Result<Option<(String, Vec<db::ThreadAttachment>)>, String> {
    let Some(minute) = look_up.quote.date.as_deref().and_then(quote_minute) else {
        return Ok(None);
    };
    let account = look_up.quote.account_id.clone();
    let parent = look_up.quoting_id.clone();
    let address = look_up.quote.address.clone();
    let name = look_up.quote.name.clone();
    let owner = db
        .with_read(move |conn| {
            rtsk::db::queries_extra::message_queries::quoted_attachment_owner(
                conn,
                &account,
                &parent,
                address.as_deref(),
                name.as_deref(),
                minute,
            )
        })
        .await?;
    let Some(id) = owner else { return Ok(None) };
    let files = db
        .load_message_visible_attachments(look_up.quote.account_id.clone(), id.clone())
        .await?;
    Ok((!files.is_empty()).then_some((id, files)))
}

/// The stored message a quote stands for, with the inline images of its
/// conversation: written by the quoted sender, before the message quoting
/// it, at the minute and on the day the quote header gives. `None` when the
/// mailbox no longer holds it.
async fn find_quoted_original(
    db: &db::Db,
    body_store: &rtsk::body_store::BodyStoreReadState,
    inline_images: Option<&store::inline_image_store::InlineImageStoreReadState>,
    quote: &ui::reading_pane::QuotedOriginal,
) -> Result<
    Option<(
        db::ThreadMessage,
        std::collections::HashMap<String, iced::widget::image::Handle>,
    )>,
    String,
> {
    let Some(candidate) = find_quoted_candidate(db, quote).await? else {
        return Ok(None);
    };
    let detail = db::threads::load_thread_detail(
        db,
        body_store,
        inline_images,
        candidate.account_id,
        candidate.thread_id,
    )
    .await?;
    Ok(detail
        .messages
        .into_iter()
        .find(|message| message.id == candidate.id)
        .map(|message| (message, detail.inline_images)))
}
