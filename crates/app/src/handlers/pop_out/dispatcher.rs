use std::sync::Arc;

use iced::Task;
use rust_i18n::t;

use crate::handlers::attachments::{
    AttachmentRef, OpenAttachmentParams, SaveAllAttachmentsParams, SaveAttachmentParams,
};
use crate::pop_out::compose::{ComposeAttachment, ComposeMessage};
use crate::pop_out::message_view::{MessageViewMessage, MessageViewState, RenderingMode};
use crate::pop_out::{PopOutMessage, PopOutWindow};
use crate::{Message, ReadyApp};

use super::compose_clipboard::{
    dispatch_paste_group_match, field_token_count, handle_compose_copy_or_cut,
    paste_field_for_message,
};
use super::message_view::handle_message_view_update;

// An explicit toolbar choice also applies to future messages, even when
// text was selected. Heading sizes remain specific to the heading.
fn remember_toolbar_choice(editor: &rte::EditorState, change: rte::FormatChange) -> bool {
    match change {
        rte::FormatChange::Font(Some(_)) => true,
        rte::FormatChange::Size(Some(_)) => {
            let document = editor.active_document();
            !editor
                .selection
                .block_range()
                .any(|index| matches!(document.block(index), Some(rte::Block::Heading { .. })))
        }
        _ => false,
    }
}

impl ReadyApp {
    /// Route a `PopOutMessage` to the correct pop-out window handler.
    pub(crate) fn handle_pop_out_message(
        &mut self,
        window_id: iced::window::Id,
        pop_out_msg: PopOutMessage,
    ) -> Task<Message> {
        if let PopOutMessage::Compose(event) = &pop_out_msg
            && let Some(PopOutWindow::Compose(state)) = self.pop_out_windows.get_mut(&window_id)
        {
            use crate::pop_out::compose::extras::{self, Event};
            if state.extras.dialog_open()
                && matches!(
                    event,
                    ComposeMessage::Send
                        | ComposeMessage::SendAndArchive
                        | ComposeMessage::ConfirmSendAnyway
                        | ComposeMessage::ScheduleCustomSubmit
                        | ComposeMessage::SchedulePresetSelected(_)
                        | ComposeMessage::ToTokenInput(_)
                        | ComposeMessage::CcTokenInput(_)
                        | ComposeMessage::BccTokenInput(_)
                        | ComposeMessage::BodyChanged(_)
                        | ComposeMessage::BodyPasteHtml(_)
                        | ComposeMessage::SubjectChanged(_)
                )
            {
                return Task::none();
            }
            if matches!(
                event,
                ComposeMessage::FormatBold
                    | ComposeMessage::FormatItalic
                    | ComposeMessage::FormatUnderline
                    | ComposeMessage::FormatStrikethrough
                    | ComposeMessage::FormatList
                    | ComposeMessage::FormatOrderedList
                    | ComposeMessage::FormatLink
                    | ComposeMessage::BodyPaste
                    | ComposeMessage::InsertImage
                    | ComposeMessage::ToggleEmojiPicker
                    | ComposeMessage::Translate
                    | ComposeMessage::ToggleTranslateMenu
                    | ComposeMessage::BodyChanged(rte::Action::Undo | rte::Action::Redo)
            ) {
                state.format_bar.close();
            }
            if let ComposeMessage::Extras(Event::OpenBook(field)) = event {
                let request = extras::open_book(state, *field);
                let db = Arc::clone(&self.db);
                let load = Task::perform(
                    extras::load_contacts(
                        db,
                        self.hidden_addresses.clone(),
                        state
                            .from_accounts
                            .iter()
                            .map(|account| account.id.clone())
                            .collect(),
                    ),
                    move |entries| {
                        Message::PopOut(
                            window_id,
                            PopOutMessage::Compose(ComposeMessage::Extras(Event::Loaded(
                                request, entries,
                            ))),
                        )
                    },
                );
                return Task::batch([iced::widget::operation::focus(request.to_string()), load]);
            }
            match event {
                ComposeMessage::ToggleFromDropdown => {
                    state.from_dropdown_open = !state.from_dropdown_open;
                    return if state.from_dropdown_open {
                        crate::handlers::signatures::load_signatures_async(&self.db)
                            .map(Message::SignatureOp)
                    } else {
                        Task::none()
                    };
                }
                ComposeMessage::AutoSignature => {
                    state.manual_signature = false;
                    state.from_dropdown_open = false;
                    return self.resolve_compose_signature(window_id);
                }
                ComposeMessage::PickSignature(id) => {
                    let Some((account, email)) = state
                        .from_account
                        .as_ref()
                        .map(|a| (a.id.clone(), a.email.clone()))
                    else {
                        return Task::none();
                    };
                    let body = if let Some(id) = id {
                        let Some(sig) = self
                            .settings
                            .signatures
                            .iter()
                            .find(|s| s.account_id == account && s.id == *id)
                        else {
                            return Task::none();
                        };
                        Some(sig.body_html.clone())
                    } else {
                        None
                    };
                    return self.set_draft_signature(window_id, &account, &email, id.clone(), body);
                }
                ComposeMessage::EditSignature => {
                    state.from_dropdown_open = false;
                    let Some((account, email)) = state
                        .from_account
                        .as_ref()
                        .map(|a| (a.id.clone(), a.email.clone()))
                    else {
                        return Task::none();
                    };
                    let active = state.active_signature_id.clone();
                    return self.edit_draft_signature(window_id, account, email, active);
                }
                _ => {}
            }
        }
        let pop_out_msg = match pop_out_msg {
            PopOutMessage::Compose(msg) if super::compose_proofread::is_proofreading(&msg) => {
                return self.handle_compose_proofread(window_id, msg);
            }
            other => other,
        };
        // How the message changes the text being written, for the spelling
        // and grammar check that follows it.
        let text_change = match (&pop_out_msg, self.pop_out_windows.get(&window_id)) {
            (PopOutMessage::Compose(msg), Some(PopOutWindow::Compose(state))) => {
                super::compose_proofread::text_change(state, msg)
            }
            _ => super::compose_proofread::TextChange::Unchanged,
        };
        // A click on Translate goes into the language last picked in its
        // menu; picking one in the menu makes it that language.
        let (pop_out_msg, remember) = match pop_out_msg {
            PopOutMessage::Compose(ComposeMessage::Translate) => {
                let Some(PopOutWindow::Compose(state)) = self.pop_out_windows.get(&window_id)
                else {
                    return Task::none();
                };
                let target = self
                    .compose_translate_language
                    .clone()
                    .or_else(|| state.reply_language.clone())
                    .unwrap_or_else(|| crate::translation_models::PIVOT.to_owned());
                (
                    PopOutMessage::Compose(ComposeMessage::TranslateTo(target)),
                    Task::none(),
                )
            }
            PopOutMessage::Compose(ComposeMessage::TranslateTo(target)) => {
                let remember = self.remember_compose_translate_language(&target);
                (
                    PopOutMessage::Compose(ComposeMessage::TranslateTo(target)),
                    remember,
                )
            }
            PopOutMessage::Compose(ComposeMessage::FormatEdit(rte::EditAction::SetFormat(
                change @ (rte::FormatChange::Font(Some(_)) | rte::FormatChange::Size(Some(_))),
            ))) => {
                let is_default = matches!(
                    self.pop_out_windows.get(&window_id),
                    Some(PopOutWindow::Compose(state)) if remember_toolbar_choice(&state.body, change)
                );
                let remember = if is_default {
                    if let Some(PopOutWindow::Compose(state)) =
                        self.pop_out_windows.get_mut(&window_id)
                        && state.body.selection.is_collapsed()
                    {
                        match change {
                            rte::FormatChange::Font(Some(family)) => {
                                state.writing_font.family = family;
                            }
                            rte::FormatChange::Size(Some(size)) => state.writing_font.size = size,
                            _ => {}
                        }
                    }
                    self.remember_mail_font(change)
                } else {
                    Task::none()
                };
                (
                    PopOutMessage::Compose(ComposeMessage::FormatEdit(rte::EditAction::SetFormat(
                        change,
                    ))),
                    remember,
                )
            }
            other => (other, Task::none()),
        };
        let recipient = |app: &Self| match app.pop_out_windows.get(&window_id) {
            Some(PopOutWindow::Compose(state)) => {
                super::compose_signature::single_recipient(state).map(str::to_owned)
            }
            _ => None,
        };
        let before = recipient(self);
        let handled = self.route_pop_out_message(window_id, pop_out_msg);
        let signature = if before != recipient(self) {
            self.resolve_compose_signature(window_id)
        } else {
            Task::none()
        };
        let proofread = self.after_text_change(window_id, text_change);
        Task::batch([remember, handled, proofread, signature])
    }

    /// Make the font or size of `change` the default of what is written,
    /// kept across launches.
    pub(crate) fn remember_mail_font(&mut self, change: rte::FormatChange) -> Task<Message> {
        let current = crate::ui::widgets::mail_font_defaults();
        let (defaults, value) = match change {
            rte::FormatChange::Font(Some(family)) => (
                crate::ui::widgets::MailFont { family, ..current },
                service_api::SettingValue::ComposeFontFamily(family.name().to_owned()),
            ),
            rte::FormatChange::Size(Some(size)) => (
                crate::ui::widgets::MailFont { size, ..current },
                service_api::SettingValue::ComposeFontSize(size.to_string()),
            ),
            _ => return Task::none(),
        };
        if defaults == current {
            return Task::none();
        }
        crate::ui::widgets::set_mail_font_defaults(defaults);
        let previews = Task::batch(self.pop_out_windows.iter_mut().filter_map(|(&id, window)| {
            let PopOutWindow::Compose(state) = window else {
                return None;
            };
            state.signature.as_mut()?.preview.swap_content().then(|| {
                start_compose_preview(
                    id,
                    state,
                    crate::pop_out::compose::ComposePreview::Signature,
                )
            })
        }));
        let Some(client) = self.service_client.as_ref().cloned() else {
            log::warn!("settings.set: no ServiceClient yet; mail font not persisted");
            return previews;
        };
        let save = Task::perform(
            async move { client.set_settings(vec![value]).await },
            |result| {
                if let Err(e) = result {
                    log::warn!("settings.set compose font failed: {e}");
                }
                Message::Noop
            },
        );
        Task::batch([previews, save])
    }

    /// Make `code` the language a click on Translate writes into, kept
    /// across launches.
    fn remember_compose_translate_language(&mut self, code: &str) -> Task<Message> {
        if self.compose_translate_language.as_deref() == Some(code) {
            return Task::none();
        }
        self.compose_translate_language = Some(code.to_owned());
        let Some(client) = self.service_client.as_ref().cloned() else {
            log::warn!("settings.set: no ServiceClient yet; translate language not persisted");
            return Task::none();
        };
        let value = service_api::SettingValue::ComposeTranslateLanguage(code.to_owned());
        Task::perform(
            async move { client.set_settings(vec![value]).await },
            |result| {
                if let Err(e) = result {
                    log::warn!("settings.set compose_translate_language failed: {e}");
                }
                Message::Noop
            },
        )
    }

    fn route_pop_out_message(
        &mut self,
        window_id: iced::window::Id,
        pop_out_msg: PopOutMessage,
    ) -> Task<Message> {
        let db = Arc::clone(&self.db);
        // Phase 6a: clone the service_client up front so the
        // GroupSaveConfirm arm (which fires the contacts.group_save
        // IPC) does not need to borrow `self` mid-match - the
        // pop_out_windows.get_mut below already holds a mutable
        // borrow of self.
        let service_client = self.service_client.clone();
        let Some(window) = self.pop_out_windows.get_mut(&window_id) else {
            return Task::none();
        };
        match (window, &pop_out_msg) {
            // Reply / ReplyAll / Forward from message view -> open compose
            (
                PopOutWindow::MessageView(_),
                PopOutMessage::MessageView(
                    MessageViewMessage::Reply
                    | MessageViewMessage::ReplyAll
                    | MessageViewMessage::Forward,
                ),
            ) => {
                let mv_msg = match pop_out_msg {
                    PopOutMessage::MessageView(m) => m,
                    _ => return Task::none(),
                };
                self.open_compose_from_message_view(window_id, &mv_msg)
            }
            // Save As - needs db access from App
            (
                PopOutWindow::MessageView(_),
                PopOutMessage::MessageView(MessageViewMessage::SaveAs),
            ) => self.handle_save_as(window_id),
            // SetRenderingMode to Source - may need lazy load
            (
                PopOutWindow::MessageView(_),
                PopOutMessage::MessageView(MessageViewMessage::SetRenderingMode(
                    RenderingMode::Source,
                )),
            ) => self.handle_set_source_mode(window_id),
            // Archive - route through action service for DB + provider dispatch
            (
                PopOutWindow::MessageView(_),
                PopOutMessage::MessageView(MessageViewMessage::Archive),
            ) => self.dispatch_pop_out_action(
                window_id,
                crate::action_resolve::MailActionIntent::Archive,
            ),
            // Delete - route through action service for DB + provider dispatch
            (
                PopOutWindow::MessageView(_),
                PopOutMessage::MessageView(MessageViewMessage::Delete),
            ) => self
                .dispatch_pop_out_action(window_id, crate::action_resolve::MailActionIntent::Trash),
            (
                PopOutWindow::MessageView(state),
                PopOutMessage::MessageView(
                    action @ (MessageViewMessage::PreviewAttachment(att_id)
                    | MessageViewMessage::OpenAttachment(att_id)
                    | MessageViewMessage::DragAttachment(att_id)),
                ),
            ) => {
                state.attachment_menu = None;
                let Some(item) = reader_file(state, att_id) else {
                    return Task::none();
                };
                let params = OpenAttachmentParams { item };
                match action {
                    MessageViewMessage::DragAttachment(_) => {
                        // A tab's routing id has no native window handle.
                        let host = reader_drag_window(
                            window_id,
                            self.main_window_id,
                            self.side_panel.reading_tabs.contains(&window_id),
                        );
                        self.handle_drag_attachment(host, params)
                    }
                    MessageViewMessage::PreviewAttachment(_) => {
                        self.handle_preview_attachment(params)
                    }
                    _ => self.handle_open_attachment(params),
                }
            }
            (
                PopOutWindow::MessageView(state),
                PopOutMessage::MessageView(MessageViewMessage::SaveAttachment(att_id)),
            ) => {
                state.attachment_menu = None;
                let Some(item) = reader_file(state, att_id) else {
                    return Task::none();
                };
                let params = SaveAttachmentParams {
                    thread_id: state.thread_id.clone(),
                    item,
                };
                self.handle_save_attachment(params)
            }
            (
                PopOutWindow::MessageView(state),
                PopOutMessage::MessageView(MessageViewMessage::SaveAllAttachments(message_id)),
            ) => {
                let params = build_save_all_params(state, message_id);
                if params.items.is_empty() {
                    return Task::none();
                }
                self.handle_save_all_attachments(params)
            }
            (
                PopOutWindow::MessageView(_),
                PopOutMessage::MessageView(MessageViewMessage::ReleaseAttachmentDrag),
            ) => {
                self.release_attachment_drag();
                Task::none()
            }
            (
                PopOutWindow::MessageView(state),
                PopOutMessage::MessageView(MessageViewMessage::BodyLink(
                    crate::ui::mail_body::LinkAction::Compose(address),
                )),
            ) => {
                state.html_body.close_link_menu();
                self.open_new_message_to(address.clone())
            }
            // All other message view messages
            (PopOutWindow::MessageView(state), PopOutMessage::MessageView(_)) => {
                let PopOutMessage::MessageView(msg) = pop_out_msg else {
                    return Task::none();
                };
                let rendered = matches!(msg, MessageViewMessage::HtmlBodyRendered { .. });
                let task = handle_message_view_update(window_id, state, msg);
                if !rendered {
                    return task;
                }
                let quotes = super::message_view::quote_file_lookups(state);
                let reader = (window_id, state.generation);
                Task::batch([task, self.look_up_quote_attachments(quotes, Some(reader))])
            }
            // Compose discard: close the window and delete what auto-save
            // kept of it. Nothing was saved without a sending account.
            (PopOutWindow::Compose(state), PopOutMessage::Compose(ComposeMessage::Discard)) => {
                let saved = state
                    .from_account
                    .as_ref()
                    .map(|account| (account.id.clone(), state.draft_id.clone()));
                let close = self.close_compose(window_id);
                match saved {
                    Some((account_id, draft_id)) => {
                        Task::batch([close, self.delete_draft(account_id, draft_id)])
                    }
                    None => close,
                }
            }
            (PopOutWindow::Compose(_), PopOutMessage::Compose(ComposeMessage::PopOut)) => {
                self.pop_out_inline_compose(window_id)
            }
            (
                PopOutWindow::Compose(state),
                PopOutMessage::Compose(ComposeMessage::SendAndArchive),
            ) => {
                if state.sending {
                    return Task::none();
                }
                let Some((account_id, thread_id)) = state.archive_target() else {
                    return Task::none();
                };
                state.archive_after_send = Some(service_api::ArchiveAfterSend {
                    plan_id: service_api::PlanId::new_v7(),
                    account_id,
                    thread_id,
                });
                self.handle_compose_send_inner(window_id, false)
            }
            // Compose send - build MIME, queue for outbox, close window
            (PopOutWindow::Compose(_), PopOutMessage::Compose(ComposeMessage::Send)) => {
                self.handle_compose_send(window_id)
            }
            (
                PopOutWindow::Compose(_),
                PopOutMessage::Compose(ComposeMessage::SchedulePresetSelected(preset)),
            ) => {
                let when = preset.resolve_now();
                self.handle_compose_send_scheduled(window_id, when)
            }
            (
                PopOutWindow::Compose(state),
                PopOutMessage::Compose(ComposeMessage::ScheduleCustomSubmit),
            ) => match crate::pop_out::compose::schedule::parse_custom_schedule(
                &state.schedule_custom_input,
            ) {
                Ok(when) => self.handle_compose_send_scheduled(window_id, when),
                Err(msg) => {
                    state.schedule_error = Some(msg);
                    Task::none()
                }
            },
            (
                PopOutWindow::Compose(_),
                PopOutMessage::Compose(ComposeMessage::RunAiTransform(kind)),
            ) => self.handle_compose_ai_transform(window_id, *kind),
            (
                PopOutWindow::Compose(_),
                PopOutMessage::Compose(ComposeMessage::ConfirmSendAnyway),
            ) => self.handle_compose_send_confirmed(window_id),
            // Compose manual save - flush draft immediately
            (PopOutWindow::Compose(_), PopOutMessage::Compose(ComposeMessage::SaveDraftNow)) => {
                self.save_compose_draft(window_id)
            }
            // Compose from-account changed - swap signature for new account
            (
                PopOutWindow::Compose(_),
                PopOutMessage::Compose(ComposeMessage::FromAccountChanged(_)),
            ) => {
                let PopOutMessage::Compose(msg) = pop_out_msg else {
                    return Task::none();
                };
                self.handle_compose_from_account_changed(window_id, msg)
            }
            // Forget a suggested address: it leaves the suggestions here at
            // once, and the app's hidden addresses, shared with search.
            (
                PopOutWindow::Compose(state),
                PopOutMessage::Compose(ComposeMessage::AutocompleteForget(idx)),
            ) => {
                let idx = *idx;
                let autocomplete = &mut state.autocomplete;
                autocomplete.forget_offer = None;
                let Some(email) = autocomplete
                    .results
                    .get(idx)
                    .filter(|entry| !entry.is_group)
                    .map(|entry| entry.email.clone())
                else {
                    return Task::none();
                };
                autocomplete.results.remove(idx);
                autocomplete.highlighted = (!autocomplete.results.is_empty())
                    .then(|| idx.min(autocomplete.results.len() - 1));
                self.hide_address(&email)
            }
            // Compose attach files - launch async file picker
            (
                PopOutWindow::Compose(state),
                PopOutMessage::Compose(ComposeMessage::PreviewAttachment(index)),
            ) => {
                let Some(file) = state.attachments.get(*index).cloned() else {
                    return Task::none();
                };
                Task::perform(
                    crate::handlers::attachments::preview_compose_file(file),
                    move |outcome| match outcome {
                        Ok(()) => Message::Noop,
                        Err(error) => {
                            log::warn!("Attachment preview failed: {}", error.kind());
                            Message::PopOut(
                                window_id,
                                PopOutMessage::Compose(ComposeMessage::AttachmentPreviewFailed),
                            )
                        }
                    },
                )
            }
            (PopOutWindow::Compose(_), PopOutMessage::Compose(ComposeMessage::AttachFiles)) => {
                handle_compose_attach_files(window_id)
            }
            // Compose insert image - launch async file picker
            (PopOutWindow::Compose(_), PopOutMessage::Compose(ComposeMessage::InsertImage)) => {
                Task::perform(crate::ui::widgets::pick_image(), move |picked| {
                    Message::PopOut(
                        window_id,
                        PopOutMessage::Compose(ComposeMessage::ImagePicked(picked)),
                    )
                })
            }
            // Compose expand group - needs DB access
            (
                PopOutWindow::Compose(state),
                PopOutMessage::Compose(ComposeMessage::ContextMenuExpandGroup { .. }),
            ) => {
                let PopOutMessage::Compose(ComposeMessage::ContextMenuExpandGroup {
                    field,
                    token_id,
                }) = pop_out_msg
                else {
                    return Task::none();
                };
                // Find the group_id from the token
                let group_id = {
                    let tokens = match field {
                        crate::pop_out::compose::RecipientField::To => &state.to.tokens,
                        crate::pop_out::compose::RecipientField::Cc => &state.cc.tokens,
                        crate::pop_out::compose::RecipientField::Bcc => &state.bcc.tokens,
                    };
                    tokens
                        .iter()
                        .find(|t| t.id == token_id)
                        .and_then(|t| t.group_id.clone())
                };
                let Some(gid) = group_id else {
                    return Task::none();
                };
                let db_clone = Arc::clone(&db);
                Task::perform(
                    async move { db_clone.expand_contact_group(gid).await },
                    move |result| {
                        Message::PopOut(
                            window_id,
                            PopOutMessage::Compose(ComposeMessage::GroupExpanded {
                                field,
                                token_id,
                                members: result,
                            }),
                        )
                    },
                )
            }
            // Compose save-as-group confirm - DB write + state update
            (
                PopOutWindow::Compose(state),
                PopOutMessage::Compose(ComposeMessage::GroupSaveConfirm),
            ) => {
                crate::pop_out::compose::update_compose(state, ComposeMessage::GroupSaveConfirm);
                if !state.save_group_in_flight {
                    return Task::none();
                }
                let Some(banner) = state.bulk_paste_banner.as_ref() else {
                    return Task::none();
                };
                let field_tokens = match banner.field {
                    crate::pop_out::compose::RecipientField::To => &state.to.tokens,
                    crate::pop_out::compose::RecipientField::Cc => &state.cc.tokens,
                    crate::pop_out::compose::RecipientField::Bcc => &state.bcc.tokens,
                };
                let pasted: std::collections::HashSet<_> =
                    banner.token_ids.iter().copied().collect();
                let emails: Vec<String> = field_tokens
                    .iter()
                    .filter(|t| pasted.contains(&t.id))
                    .map(|t| t.email.clone())
                    .filter(|e| !e.is_empty())
                    .collect();
                if emails.is_empty() {
                    return Task::done(Message::PopOut(
                        window_id,
                        PopOutMessage::Compose(ComposeMessage::GroupSaveResult(Err(t!(
                            "compose.no_valid_addresses"
                        )
                        .into_owned()))),
                    ));
                }
                let name = state.save_group_name.trim().to_string();
                let group_id = uuid::Uuid::new_v4().to_string();
                let now = jiff::Timestamp::now().as_second();
                #[allow(clippy::cast_possible_wrap)]
                let member_count = emails.len() as i64;
                let entry = crate::db::GroupEntry {
                    id: group_id.clone(),
                    name: name.clone(),
                    member_count,
                    created_at: now,
                    updated_at: now,
                };
                let success = crate::pop_out::compose::GroupSaveSuccess {
                    group_id,
                    name,
                    member_count,
                };
                // Phase 6a: contacts.group_save IPC.
                let Some(client) = service_client else {
                    log::warn!("contacts.group_save: no ServiceClient yet; surfacing error");
                    return Task::done(Message::PopOut(
                        window_id,
                        PopOutMessage::Compose(ComposeMessage::GroupSaveResult(Err(t!(
                            "compose.service_not_ready"
                        )
                        .into_owned()))),
                    ));
                };
                let emails_for_save = emails.clone();
                let params = service_api::ContactGroupSaveParams {
                    id: entry.id,
                    name: entry.name,
                    member_emails: emails_for_save,
                    created_at: entry.created_at,
                    updated_at: entry.updated_at,
                    member_count: entry.member_count,
                };
                Task::perform(
                    async move {
                        client
                            .save_contact_group(params)
                            .await
                            .map_err(|e| e.to_string())
                    },
                    move |result| {
                        let payload = result.map(|()| success.clone());
                        Message::PopOut(
                            window_id,
                            PopOutMessage::Compose(ComposeMessage::GroupSaveResult(payload)),
                        )
                    },
                )
            }
            // Compose context-menu Copy / Cut / Paste - clipboard side
            // effects, plus the standard reducer for state changes.
            (
                PopOutWindow::Compose(state),
                PopOutMessage::Compose(ComposeMessage::ContextMenuCopy { .. }),
            )
            | (
                PopOutWindow::Compose(state),
                PopOutMessage::Compose(ComposeMessage::ContextMenuCut { .. }),
            ) => {
                let PopOutMessage::Compose(msg) = pop_out_msg else {
                    return Task::none();
                };
                let (field, token_id, is_cut) = match &msg {
                    ComposeMessage::ContextMenuCopy { field, token_id } => {
                        (*field, *token_id, false)
                    }
                    ComposeMessage::ContextMenuCut { field, token_id } => (*field, *token_id, true),
                    _ => return Task::none(),
                };
                handle_compose_copy_or_cut(state, &db, field, token_id, is_cut)
            }
            // Ctrl+X / Ctrl+C from the token input - same path as the
            // context-menu Copy/Cut entries; figure out which field the
            // message came from and forward to the shared helper.
            (
                PopOutWindow::Compose(state),
                PopOutMessage::Compose(ComposeMessage::ToTokenInput(
                    crate::ui::token_input::TokenInputMessage::CopyToken(_)
                    | crate::ui::token_input::TokenInputMessage::CutToken(_),
                )),
            )
            | (
                PopOutWindow::Compose(state),
                PopOutMessage::Compose(ComposeMessage::CcTokenInput(
                    crate::ui::token_input::TokenInputMessage::CopyToken(_)
                    | crate::ui::token_input::TokenInputMessage::CutToken(_),
                )),
            )
            | (
                PopOutWindow::Compose(state),
                PopOutMessage::Compose(ComposeMessage::BccTokenInput(
                    crate::ui::token_input::TokenInputMessage::CopyToken(_)
                    | crate::ui::token_input::TokenInputMessage::CutToken(_),
                )),
            ) => {
                use crate::pop_out::compose::RecipientField;
                use crate::ui::token_input::TokenInputMessage;
                let PopOutMessage::Compose(msg) = pop_out_msg else {
                    return Task::none();
                };
                let (field, inner) = match msg {
                    ComposeMessage::ToTokenInput(inner) => (RecipientField::To, inner),
                    ComposeMessage::CcTokenInput(inner) => (RecipientField::Cc, inner),
                    ComposeMessage::BccTokenInput(inner) => (RecipientField::Bcc, inner),
                    _ => return Task::none(),
                };
                let (token_id, is_cut) = match inner {
                    TokenInputMessage::CopyToken(id) => (id, false),
                    TokenInputMessage::CutToken(id) => (id, true),
                    _ => return Task::none(),
                };
                handle_compose_copy_or_cut(state, &db, field, token_id, is_cut)
            }
            (
                PopOutWindow::Compose(state),
                PopOutMessage::Compose(ComposeMessage::ContextMenuPaste { .. }),
            ) => {
                let PopOutMessage::Compose(ComposeMessage::ContextMenuPaste { field }) =
                    pop_out_msg
                else {
                    return Task::none();
                };
                crate::pop_out::compose::update_compose(
                    state,
                    ComposeMessage::ContextMenuPaste { field },
                );
                iced::clipboard::read_text().map(move |result| {
                    let Ok(content) = result else {
                        return Message::PopOut(
                            window_id,
                            PopOutMessage::Compose(ComposeMessage::Noop),
                        );
                    };
                    let inner =
                        crate::ui::token_input::TokenInputMessage::Paste(content.as_ref().clone());
                    let outer = match field {
                        crate::pop_out::compose::RecipientField::To => {
                            ComposeMessage::ToTokenInput(inner)
                        }
                        crate::pop_out::compose::RecipientField::Cc => {
                            ComposeMessage::CcTokenInput(inner)
                        }
                        crate::pop_out::compose::RecipientField::Bcc => {
                            ComposeMessage::BccTokenInput(inner)
                        }
                    };
                    Message::PopOut(window_id, PopOutMessage::Compose(outer))
                })
            }
            (
                PopOutWindow::Compose(state),
                PopOutMessage::Compose(
                    ComposeMessage::PreviewResized(..)
                    | ComposeMessage::PreviewRendered { .. }
                    | ComposeMessage::PreviewLinkClicked(_)
                    | ComposeMessage::PreviewLink(_)
                    | ComposeMessage::PreviewSelect(_)
                    | ComposeMessage::PreviewShowRemote(_),
                ),
            ) => {
                let PopOutMessage::Compose(msg) = pop_out_msg else {
                    return Task::none();
                };
                handle_compose_preview(window_id, state, msg)
            }
            (
                PopOutWindow::Compose(state),
                PopOutMessage::Compose(ComposeMessage::SignatureResolved { request, .. }),
            ) => {
                if state.pending_signature != Some(*request) {
                    return Task::none();
                }
                let PopOutMessage::Compose(msg) = pop_out_msg else {
                    return Task::none();
                };
                crate::pop_out::compose::update_compose(state, msg);
                start_compose_preview(
                    window_id,
                    state,
                    crate::pop_out::compose::ComposePreview::Signature,
                )
            }
            // The translate menu opens: the language of the message being
            // answered is looked for once, to be offered first.
            (
                PopOutWindow::Compose(state),
                PopOutMessage::Compose(ComposeMessage::ToggleTranslateMenu),
            ) => {
                crate::pop_out::compose::update_compose(state, ComposeMessage::ToggleTranslateMenu);
                if !state.translate_menu_open || state.reply_language_checked {
                    return Task::none();
                }
                let Some(quoted) = state.quote.as_ref().map(|quote| quote.text.clone()) else {
                    state.reply_language_checked = true;
                    return Task::none();
                };
                Task::perform(crate::translate::detect(quoted), move |detection| {
                    use crate::translate::Detection;
                    let code = match detection {
                        Detection::Ready(language) | Detection::NeedsDownload(language) => {
                            Some(language.code)
                        }
                        Detection::Nothing => None,
                    };
                    Message::PopOut(
                        window_id,
                        PopOutMessage::Compose(ComposeMessage::ReplyLanguageDetected(code)),
                    )
                })
            }
            // More languages are downloaded in the main window's settings.
            (
                PopOutWindow::Compose(state),
                PopOutMessage::Compose(ComposeMessage::OpenTranslationLanguages),
            ) => {
                crate::pop_out::compose::update_compose(
                    state,
                    ComposeMessage::OpenTranslationLanguages,
                );
                Task::done(Message::ShowTranslator)
            }
            // The font or size menu opens with the caret in its search
            // field.
            (
                PopOutWindow::Compose(state),
                PopOutMessage::Compose(ComposeMessage::ToggleFormatMenu(menu)),
            ) => {
                crate::pop_out::compose::update_compose(
                    state,
                    ComposeMessage::ToggleFormatMenu(*menu),
                );
                state.format_bar.focus_field()
            }
            // Fonts are installed for the whole app, from the main window.
            (
                PopOutWindow::Compose(state),
                PopOutMessage::Compose(
                    message @ (ComposeMessage::InstallFonts | ComposeMessage::OpenFontManager),
                ),
            ) => {
                let app_message = if matches!(message, ComposeMessage::InstallFonts) {
                    Message::InstallFonts(Some(window_id))
                } else {
                    Message::OpenFontManager(Some(window_id))
                };
                crate::pop_out::compose::update_compose(state, message.clone());
                Task::done(app_message)
            }
            // Translate the text being written, or its selection.
            (
                PopOutWindow::Compose(state),
                PopOutMessage::Compose(ComposeMessage::TranslateTo(_)),
            ) => {
                let PopOutMessage::Compose(ComposeMessage::TranslateTo(target)) = pop_out_msg
                else {
                    return Task::none();
                };
                state.translate_menu_open = false;
                let (source_html, selection_only) = state.body.translation_source();
                // Nothing written since the last translation: say so, then
                // put the original back.
                if !selection_only
                    && crate::pop_out::compose::click_on_translated_text(state, &target)
                {
                    return Task::none();
                }
                // What the translator already wrote stays as it is: only
                // what was written since is translated.
                let already = state
                    .translated
                    .as_ref()
                    .filter(|record| record.target == target)
                    .map(|record| record.originals.keys().cloned().collect())
                    .unwrap_or_default();
                state.translation_requests += 1;
                let request = state.translation_requests;
                state.translation = Some(crate::pop_out::compose::PendingTranslation {
                    request,
                    target: target.clone(),
                    text_html: state.body.to_html(),
                    selection_only,
                    selection: state.body.selection,
                });
                let language = crate::translate::writing_language_name(&target);
                let status = if crate::translate::writing_needs_download(&source_html, &target) {
                    t!("compose.translate.downloading", language = language)
                } else {
                    t!("compose.translate.running", language = language)
                };
                state.status = Some(status.into_owned());
                Task::perform(
                    crate::translate::translate_writing(source_html, target, already),
                    move |result| {
                        Message::PopOut(
                            window_id,
                            PopOutMessage::Compose(ComposeMessage::TranslationDone {
                                request,
                                result,
                            }),
                        )
                    },
                )
            }
            // All other compose messages
            (PopOutWindow::Compose(state), PopOutMessage::Compose(_)) => {
                let PopOutMessage::Compose(msg) = pop_out_msg else {
                    return Task::none();
                };
                let trigger_autocomplete =
                    crate::handlers::contacts::should_trigger_autocomplete(&msg);
                let paste_field = paste_field_for_message(&msg);
                let tokens_before = paste_field.map(|f| field_token_count(state, f));
                crate::pop_out::compose::update_compose(state, msg);
                let group_match_task =
                    if let (Some(field), Some(before)) = (paste_field, tokens_before) {
                        dispatch_paste_group_match(state, &db, window_id, field, before)
                    } else {
                        Task::none()
                    };
                let autocomplete_task = if trigger_autocomplete {
                    crate::handlers::contacts::dispatch_autocomplete_search(
                        &db,
                        window_id,
                        state,
                        &self.hidden_addresses,
                    )
                } else {
                    Task::none()
                };
                Task::batch([group_match_task, autocomplete_task])
            }
            _ => Task::none(),
        }
    }
}

/// Keep the read-only signature and quote previews rendered at the width
/// they are laid out at.
fn handle_compose_preview(
    window_id: iced::window::Id,
    state: &mut crate::pop_out::compose::ComposeState,
    msg: ComposeMessage,
) -> Task<Message> {
    use crate::pop_out::compose::ComposePreview;

    let which = match msg {
        ComposeMessage::PreviewResized(which, _)
        | ComposeMessage::PreviewShowRemote(which)
        | ComposeMessage::PreviewRendered { which, .. } => which,
        ComposeMessage::PreviewLinkClicked(url) => {
            crate::ui::reading_pane::open_url_in_browser(&url);
            return Task::none();
        }
        ComposeMessage::PreviewLink(action) => return quote_link(state, action),
        // The quoted messages cannot be changed, but their text is read,
        // selected and copied like that of any message.
        ComposeMessage::PreviewSelect(action) => {
            let copied = state
                .quote
                .as_mut()
                .and_then(|quote| quote.preview.select(action));
            return copied.map_or_else(Task::none, |text| iced::clipboard::write(text).discard());
        }
        _ => return Task::none(),
    };
    let block = match which {
        ComposePreview::Signature => state.signature.as_mut(),
        ComposePreview::Quote => state.quote.as_mut(),
    };
    let Some(block) = block else {
        return Task::none();
    };
    let start = match msg {
        ComposeMessage::PreviewResized(_, width) => block.preview.set_width(width),
        ComposeMessage::PreviewShowRemote(_) => block.preview.allow_remote(),
        ComposeMessage::PreviewRendered { inputs, body, .. } => block.preview.finish(inputs, body),
        _ => false,
    };
    if !start {
        return Task::none();
    }
    start_compose_preview(window_id, state, which)
}

/// A link of the quoted messages under a reply: a click opens it, a
/// right-click shows its menu.
fn quote_link(
    state: &mut crate::pop_out::compose::ComposeState,
    action: crate::ui::mail_body::LinkAction,
) -> Task<Message> {
    use crate::ui::mail_body::LinkAction;

    let Some(quote) = state.quote.as_mut() else {
        return Task::none();
    };
    quote.preview.close_link_menu();
    match action {
        LinkAction::Open(url) => {
            crate::ui::reading_pane::open_url_in_browser(&url);
            Task::none()
        }
        LinkAction::ShowMenu { href, at } => {
            quote.preview.show_link_menu(href, at);
            Task::none()
        }
        LinkAction::CloseMenu => Task::none(),
        LinkAction::Copy(value) => iced::clipboard::write(value).discard(),
        // A new message is started from the main window, as from a link of
        // the message being read.
        LinkAction::Compose(address) => Task::done(Message::ReadingPane(
            crate::ui::reading_pane::ReadingPaneMessage::BodyLink(0, LinkAction::Compose(address)),
        )),
    }
}

/// Re-render the signature and quote previews on a new page appearance.
pub(super) fn set_compose_preview_appearance(
    window_id: iced::window::Id,
    state: &mut crate::pop_out::compose::ComposeState,
    appearance: mail_html::Appearance,
) -> Task<Message> {
    use crate::pop_out::compose::ComposePreview;

    let mut tasks = Vec::new();
    for which in [ComposePreview::Signature, ComposePreview::Quote] {
        let block = match which {
            ComposePreview::Signature => state.signature.as_mut(),
            ComposePreview::Quote => state.quote.as_mut(),
        };
        if block.is_some_and(|block| block.preview.set_appearance(appearance)) {
            tasks.push(start_compose_preview(window_id, state, which));
        }
    }
    Task::batch(tasks)
}

/// Render a signature or quote preview if its width is known.
fn start_compose_preview(
    window_id: iced::window::Id,
    state: &mut crate::pop_out::compose::ComposeState,
    which: crate::pop_out::compose::ComposePreview,
) -> Task<Message> {
    use crate::pop_out::compose::ComposePreview;

    let block = match which {
        ComposePreview::Signature => state.signature.as_mut(),
        ComposePreview::Quote => state.quote.as_mut(),
    };
    let Some(block) = block else {
        return Task::none();
    };
    let Some(inputs) = block.preview.start() else {
        return Task::none();
    };
    let html = match which {
        ComposePreview::Signature => {
            crate::signature_html::with_mail_font(&block.html, state.writing_font)
        }
        ComposePreview::Quote => block.html.clone(),
    };
    Task::perform(
        crate::ui::mail_body::render(html, inputs, Default::default()),
        move |body| {
            Message::PopOut(
                window_id,
                PopOutMessage::Compose(ComposeMessage::PreviewRendered {
                    which,
                    inputs,
                    body,
                }),
            )
        },
    )
}

/// Launch an async file picker and return the selected files as attachments.
fn handle_compose_attach_files(window_id: iced::window::Id) -> Task<Message> {
    Task::perform(
        async {
            let handles = rfd::AsyncFileDialog::new()
                .set_title(t!("compose.attach_files"))
                .pick_files()
                .await;

            let Some(handles) = handles else {
                return (Vec::new(), None);
            };

            let mut attachments = Vec::new();
            let mut rejected: Option<String> = None;
            for handle in handles {
                let name = handle.file_name();
                let path = handle.path().to_path_buf();
                let mime_type = crate::pop_out::compose::mime_from_extension(&name);
                if let Ok(meta) = tokio::fs::metadata(&path).await {
                    let size = meta.len();
                    if size > crate::pop_out::compose::CLOUD_LINK_MAX_BYTES {
                        rejected = Some(
                            t!(
                                "compose.drop_too_large_cloud",
                                name = name,
                                size = crate::pop_out::compose::format_size_bytes(size),
                                limit = crate::pop_out::compose::format_size_bytes(
                                    crate::pop_out::compose::CLOUD_LINK_MAX_BYTES
                                )
                            )
                            .into_owned(),
                        );
                        continue;
                    }
                    if size > crate::pop_out::compose::ATTACHED_BYTES_LIMIT as u64 {
                        attachments.push(ComposeAttachment {
                            name,
                            mime_type,
                            data: crate::pop_out::compose::AttachmentData::File { path, size },
                            delivery: service_api::AttachmentDelivery::CloudLink,
                            cloud_host: service_api::CloudAttachmentHost::Auto,
                        });
                        continue;
                    }
                }
                let data = handle.read().await;
                attachments.push(ComposeAttachment {
                    name,
                    mime_type,
                    data: crate::pop_out::compose::AttachmentData::Memory(Arc::new(data)),
                    delivery: service_api::AttachmentDelivery::Attached,
                    cloud_host: service_api::CloudAttachmentHost::Auto,
                });
            }
            (attachments, rejected)
        },
        move |(files, rejected)| {
            Message::PopOut(
                window_id,
                PopOutMessage::Compose(ComposeMessage::FilesSelected { files, rejected }),
            )
        },
    )
}

fn reader_drag_window(
    id: iced::window::Id,
    main: iced::window::Id,
    is_tab: bool,
) -> iced::window::Id {
    if is_tab { main } else { id }
}

fn reader_files(state: &MessageViewState) -> impl Iterator<Item = &crate::db::ThreadAttachment> {
    state
        .attachments
        .iter()
        .chain(state.quote_files.values().flatten())
}

fn file_ref(state: &MessageViewState, row: &crate::db::ThreadAttachment) -> AttachmentRef {
    AttachmentRef {
        account_id: state.account_id.clone(),
        message_id: row.message_id.clone(),
        attachment_id: row.id.clone(),
        filename: row.filename.clone(),
        mime_type: row.mime_type.clone(),
    }
}

fn reader_file(state: &MessageViewState, attachment_id: &str) -> Option<AttachmentRef> {
    reader_files(state)
        .find(|row| row.id == attachment_id)
        .map(|row| file_ref(state, row))
}

fn build_save_all_params(state: &MessageViewState, message_id: &str) -> SaveAllAttachmentsParams {
    let mut seen = std::collections::HashSet::new();
    let items = reader_files(state)
        .filter(|row| row.message_id == message_id && seen.insert(&row.id))
        .map(|row| file_ref(state, row))
        .collect();
    SaveAllAttachmentsParams {
        thread_id: state.thread_id.clone(),
        subject: state.subject.clone(),
        items,
    }
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn reader_pdf_drag_uses_the_host_window_and_the_files_own_message() {
    use crate::db::ThreadAttachment;
    use crate::pop_out::{
        message_view::message_view_attachments, session::MessageViewSessionEntry,
    };
    use iced::advanced::{Layout, layout, mouse, renderer, shell, widget};
    use iced::{Event, Point, Rectangle, Renderer, Size, window::Id};

    let id = Id::unique();
    let main = Id::unique();
    let mut counter = rtsk::generation::GenerationCounter::new();
    let mut reader = MessageViewState::from_session_entry(
        &MessageViewSessionEntry {
            account_id: "work".into(),
            message_id: "reply".into(),
            thread_id: "thread".into(),
            is_own_message: false,
            width: 900.,
            height: 600.,
            x: None,
            y: None,
        },
        counter.next(),
        RenderingMode::SimpleHtml,
    );
    let pdf = |message: &str, id: &str| ThreadAttachment {
        id: id.into(),
        message_id: message.into(),
        filename: Some("Report.pdf".into()),
        mime_type: Some("application/pdf".into()),
        size: Some(34200),
        from_name: None,
        date: None,
    };
    reader.quote_files.insert(0, Vec::new());
    let _ = handle_message_view_update(
        id,
        &mut reader,
        MessageViewMessage::QuoteFiles(counter.next(), 0, vec![pdf("stale", "wrong")]),
    );
    assert!(reader.quote_files[&0].is_empty());
    reader.attachments.push(pdf("reply", "current"));
    reader
        .quote_files
        .insert(0, vec![pdf("original", "earlier")]);
    let renderer =
        <Renderer as renderer::Headless>::new(renderer::Settings::default(), Some("wgpu"))
            .await
            .expect("headless renderer");
    for (files, message, file) in [
        (&reader.attachments, "reply", "current"),
        (&reader.quote_files[&0], "original", "earlier"),
    ] {
        let mut view = message_view_attachments(id, &reader, files).expect("PDF chip");
        let mut tree = widget::Tree::empty();
        tree.diff(view.as_widget_mut());
        let bounds = Rectangle::with_size(Size::new(700., 80.));
        view.as_widget_mut().layout(
            &mut tree,
            &renderer,
            &layout::Limits::new(Size::ZERO, bounds.size()),
        );
        let mut bus = shell::Bus::new();
        let start = Point::new(24., 12.);
        let end = Point::new(350., 38.);
        for (event, position) in [
            (mouse::Event::CursorMoved { position: start }, start),
            (
                mouse::Event::ButtonPressed {
                    button: mouse::Button::Left,
                    modifiers: Default::default(),
                },
                start,
            ),
            (mouse::Event::CursorMoved { position: end }, end),
            (mouse::Event::ButtonReleased(mouse::Button::Left), end),
        ] {
            let layout = Layout::new(tree.size);
            view.as_widget_mut().update(
                &mut tree,
                &Event::Mouse(event),
                layout,
                mouse::Cursor::Available(position),
                &renderer,
                &mut shell::Shell::new(&iced::window::Headless, shell::Waker::noop(), &mut bus),
                &bounds,
            );
        }
        let actions: Vec<_> = bus
            .drain()
            .filter_map(|(event, _)| match event {
                Message::PopOut(target, PopOutMessage::MessageView(action)) if target == id => {
                    Some(action)
                }
                _ => None,
            })
            .collect();
        assert!(
            matches!(actions.as_slice(), [MessageViewMessage::DragAttachment(key), MessageViewMessage::ReleaseAttachmentDrag] if key == file),
            "{actions:?}"
        );
        let item = reader_file(&reader, file).expect("dragged PDF");
        assert_eq!(item.account_id, "work");
        assert_eq!(item.message_id, message);
        let all = build_save_all_params(&reader, message);
        assert_eq!(all.items.len(), 1);
        assert_eq!(all.items[0].attachment_id, file);
    }
    reader.quote_files.insert(1, reader.quote_files[&0].clone());
    assert_eq!(build_save_all_params(&reader, "original").items.len(), 1);
    assert_eq!(reader_drag_window(id, main, true), main);
    assert_eq!(reader_drag_window(id, main, false), id);
    assert!(reader_file(&reader, "wrong").is_none());
}

#[cfg(test)]
mod writing_font_tests {
    use super::remember_toolbar_choice;
    use rte::{
        DocPosition, DocSelection, EditAction, EditorState, FontFamily, FormatChange, TextSize,
    };

    #[test]
    fn heading_size_does_not_change_defaults_in_either_selection_direction() {
        let mut editor = EditorState::from_html("<h1>Title</h1><p>Body</p>");
        let start = DocPosition::new(0, 0);
        let end = DocPosition::new(1, 4);
        for (anchor, focus) in [(start, end), (end, start)] {
            editor.set_selection(DocSelection::range(anchor, focus));
            assert!(!remember_toolbar_choice(
                &editor,
                FormatChange::Size(Some(24))
            ));
        }
    }

    #[test]
    fn selected_text_keeps_its_font_and_updates_the_next_message() {
        let mut editor = EditorState::from_html("<p>Text</p>");
        editor.set_selection(DocSelection::range(
            DocPosition::new(0, 0),
            DocPosition::new(0, 4),
        ));
        let family = FontFamily::new("Georgia").expect("font");
        for choice in [
            FormatChange::Font(Some(family)),
            FormatChange::Size(Some(16)),
        ] {
            assert!(!editor.selection.is_collapsed());
            assert!(remember_toolbar_choice(&editor, choice));
            editor.apply_action(EditAction::SetFormat(choice));
        }
        let reopened = EditorState::from_html(&editor.to_html());
        assert_eq!(reopened.current_format().font, Some(family));
        assert_eq!(reopened.current_format().size, Some(TextSize::points(16)));
        let heading = EditorState::from_html("<h1>Title</h1>");
        assert!(!remember_toolbar_choice(
            &heading,
            FormatChange::Size(Some(24))
        ));
    }
}
