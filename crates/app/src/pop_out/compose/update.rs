use iced::Point;
use rte::{Action as RteAction, EditAction, InlineStyle};
use rust_i18n::t;

use crate::ui::token_input::{self, TokenId};

use super::messages::ComposeMessage;
use super::state::ComposeState;
use super::token_handlers::handle_recipient_token_input;
use super::types::{ComposeTokenDrag, ContextMenuKind, RecipientField, TokenContextMenuState};

fn pasted_addresses(
    tokens: &[token_input::Token],
    pasted: &std::collections::HashSet<TokenId>,
) -> Vec<String> {
    tokens
        .iter()
        .filter(|token| pasted.contains(&token.id))
        .flat_map(token_input::Token::addresses)
        .cloned()
        .collect()
}

/// Update compose state for a given message.
///
/// NOTE: The caller (`handlers/pop_out.rs`) must check
/// `handlers::contacts::should_trigger_autocomplete(&msg)` BEFORE calling
/// this function. If it returns `true`, the caller should call
/// `handlers::contacts::dispatch_autocomplete_search(db, window_id, state)`
/// AFTER this function returns, to fire the async DB search.
/// Put the translation asked for with `request` in place of the text it
/// was made from, or say why not. An answer to an older request is
/// dropped; one that finds the text or the selection changed since is not
/// put in, so nothing typed meanwhile is lost.
fn finish_translation(
    state: &mut ComposeState,
    request: u64,
    result: Result<crate::translate::WritingTranslation, crate::translate::WritingTranslationError>,
) {
    use crate::translate::{WritingTranslationError, writing_language_name};

    let Some(pending) = state
        .translation
        .take_if(|pending| pending.request == request)
    else {
        return;
    };
    let language = writing_language_name(&pending.target);
    state.status = match result {
        Ok(_) if state.body.to_html() != pending.text_html => {
            Some(t!("compose.translate.changed").into_owned())
        }
        Ok(_) if pending.selection_only && state.body.selection != pending.selection => {
            Some(t!("compose.translate.changed").into_owned())
        }
        Ok(done) => {
            state
                .body
                .replace_with_translation(&done.html, pending.selection_only);
            state.draft_dirty = true;
            // Pieces are read back trimmed: the record is kept that way.
            let mut record = earlier_translation(state, &pending.target).unwrap_or_default();
            record.target.clone_from(&pending.target);
            record.originals.extend(
                done.pairs
                    .into_iter()
                    .map(|(translation, original)| (translation.trim().to_owned(), original)),
            );
            record.html = state.body.to_html();
            record.noted = false;
            state.translated = Some(record);
            None
        }
        Err(WritingTranslationError::Empty) => Some(t!("compose.translate.empty").into_owned()),
        // After a translation, what was written since is in that language
        // already: as if nothing new was written.
        Err(WritingTranslationError::AlreadyInTarget) => {
            match earlier_translation(state, &pending.target) {
                Some(mut record) => {
                    record.html = state.body.to_html();
                    record.noted = true;
                    state.translated = Some(record);
                    Some(t!("compose.translate.already_done", language = language).into_owned())
                }
                None => Some(t!("compose.translate.same", language = language).into_owned()),
            }
        }
        Err(WritingTranslationError::UnknownLanguage) => {
            Some(t!("compose.translate.unknown").into_owned())
        }
        Err(WritingTranslationError::NeedsDownload) => {
            Some(t!("compose.translate.needs_download", language = language).into_owned())
        }
        Err(WritingTranslationError::Failed(error)) => {
            log::warn!("translation of the text being written failed: {error}");
            Some(t!("compose.translate.failed").into_owned())
        }
    };
}

/// The record of the last translation into `target`, taken out of `state`.
fn earlier_translation(
    state: &mut ComposeState,
    target: &str,
) -> Option<super::state::TranslatedText> {
    state
        .translated
        .take()
        .filter(|record| record.target == target)
}

/// A click on Translate into `target` with nothing written since the last
/// translation into it: the first such click says the text is already
/// translated, the next puts the original back. False when something was
/// written since, or the text was never translated into `target`: then
/// the click translates.
pub fn click_on_translated_text(state: &mut ComposeState, target: &str) -> bool {
    let current = state.body.to_html();
    let Some(mut record) = state
        .translated
        .take_if(|record| record.target == target && record.html == current)
    else {
        return false;
    };
    let language = crate::translate::writing_language_name(target);
    if !record.noted {
        record.noted = true;
        state.translated = Some(record);
        state.status = Some(t!("compose.translate.already_done", language = language).into_owned());
        return true;
    }
    match crate::translate::restore_originals(&current, &record.originals) {
        Some(original) => {
            state.body.replace_with_translation(&original, false);
            state.draft_dirty = true;
            state.status = None;
        }
        None => {
            state.translated = Some(record);
            state.status = Some(t!("compose.translate.failed").into_owned());
        }
    }
    true
}

pub fn update_compose(state: &mut ComposeState, msg: ComposeMessage) {
    match msg {
        ComposeMessage::SubjectChanged(s) => {
            state.subject = s;
            state.draft_dirty = true;
        }
        // A link in the body is followed with the command key held.
        ComposeMessage::BodyChanged(RteAction::LinkClicked(url)) => {
            crate::ui::reading_pane::open_url_in_browser(&url);
        }
        ComposeMessage::OriginalUnavailable(draft_id) => {
            if state.draft_id == draft_id {
                state.loading_original = false;
            }
        }
        ComposeMessage::OriginalLoaded {
            complete,
            draft_id,
            message_id,
            quote,
        } => {
            if state.draft_id != draft_id {
                return;
            }
            state.loading_original = false;
            if state.quote.is_none() || (state.context_only && complete) {
                state.reply_source_message_id = Some(message_id);
                state.context_only = !complete;
                state.quote = Some(*quote);
            }
        }
        ComposeMessage::BodyPasteHtml(html) => {
            state.body.insert_html(&html);
            state.draft_dirty = true;
        }
        ComposeMessage::BodyChanged(action) => {
            // Focusing a server draft must not schedule an upload of a new copy.
            state.draft_dirty |= matches!(
                action,
                RteAction::Edit(_)
                    | RteAction::Paste(_)
                    | RteAction::Cut
                    | RteAction::Undo
                    | RteAction::Redo
            );
            state.body.perform(action);
        }
        ComposeMessage::FromAccountChanged(account) => {
            // A saved draft and its provider id belong to the original mailbox.
            // Never update that row with a different account's message.
            if state.saved_draft
                && state
                    .from_account
                    .as_ref()
                    .is_none_or(|old| old.id != account.id)
            {
                state.draft_id = uuid::Uuid::new_v4().to_string();
                state.source_draft_thread = None;
                state.loading_original = false;
                state.saved_draft = false;
            }
            state.manual_signature = false;
            state.draft_dirty = true;
            state.from_account = Some(account);
            state.from_dropdown_open = false;
        }
        ComposeMessage::ToggleFromDropdown => {
            state.from_dropdown_open = !state.from_dropdown_open;
        }
        ComposeMessage::ShowCc => state.show_cc = true,
        ComposeMessage::DismissMissingDraftFiles => state.missing_files_dialog_open = false,
        ComposeMessage::AcceptMissingDraftFiles => {
            state.missing_files_dialog_open = false;
            if state.missing_draft_files {
                state.missing_draft_files = false;
                state.status = None;
                state.draft_dirty = true;
            }
        }
        ComposeMessage::ToggleReadReceipt => {
            state.request_read_receipt = !state.request_read_receipt;
        }
        ComposeMessage::ShowBcc => state.show_bcc = true,
        ComposeMessage::ToTokenInput(inner) => {
            handle_recipient_token_input(state, RecipientField::To, inner);
        }
        ComposeMessage::CcTokenInput(inner) => {
            handle_recipient_token_input(state, RecipientField::Cc, inner);
        }
        ComposeMessage::BccTokenInput(inner) => {
            handle_recipient_token_input(state, RecipientField::Bcc, inner);
        }
        ComposeMessage::Send | ComposeMessage::SendAndArchive => {
            let has_recipients = !state.to.tokens.is_empty()
                || !state.cc.tokens.is_empty()
                || !state.bcc.tokens.is_empty();
            if !has_recipients {
                state.recipients_error = Some(t!("compose.add_recipient_error").into_owned());
                return;
            }
            state.recipients_error = None;
            state.status = Some(t!("compose.send_not_wired").into_owned());
        }
        ComposeMessage::DismissSendCheck => {
            state.archive_after_send = None;
            state.scheduling = None;
            state.send_check_warnings.clear();
        }
        ComposeMessage::ConfirmSendAnyway => {
            // Handled by the dispatcher (bypasses send-check and sends).
            state.send_check_warnings.clear();
        }
        ComposeMessage::Discard => {
            // Handled by the caller (close window)
        }
        ComposeMessage::SaveDraftNow => {
            // Handled by the caller (dispatches async save). The reducer
            // does nothing - the dispatcher reuses the auto-save path.
        }
        ComposeMessage::ToggleDiscardConfirm => {
            state.link_dialog_open = false;
            state.context_menu = None;
            state.autocomplete.results.clear();
            state.autocomplete.highlighted = None;
            state.discard_confirm_open = !state.discard_confirm_open;
        }
        ComposeMessage::AutocompleteOfferForget(idx) => {
            // A group has no address to forget.
            let person = state
                .autocomplete
                .results
                .get(idx)
                .is_some_and(|entry| !entry.is_group);
            state.autocomplete.forget_offer = person.then_some(idx);
        }
        ComposeMessage::AutocompleteForget(_) => {
            // Handled by the pop-out handler: the hidden addresses are the
            // app's, shared with search.
        }
        ComposeMessage::AutocompleteResults(generation, Ok(results)) => {
            if state.autocomplete.search_generation.is_current(generation) {
                state.autocomplete.forget_offer = None;
                state.autocomplete.results = results;
                state.autocomplete.highlighted = if state.autocomplete.results.is_empty() {
                    None
                } else {
                    Some(0)
                };
            }
        }
        ComposeMessage::AutocompleteResults(_, Err(_)) => {
            state.autocomplete.results.clear();
            state.autocomplete.highlighted = None;
        }
        ComposeMessage::AutocompleteSelect(idx) => {
            if let Some(match_entry) = state.autocomplete.results.get(idx).cloned() {
                let label = match_entry
                    .display_name
                    .as_deref()
                    .filter(|n| !n.is_empty())
                    .unwrap_or(&match_entry.email)
                    .to_string();
                let target = match state.autocomplete.active_field {
                    RecipientField::To => &mut state.to,
                    RecipientField::Cc => &mut state.cc,
                    RecipientField::Bcc => &mut state.bcc,
                };
                let id = target.next_token_id();
                target.tokens.push(token_input::Token {
                    id,
                    email: match_entry.email,
                    label,
                    is_group: match_entry.is_group,
                    group_id: match_entry.group_id,
                    group_members: match_entry.group_members,
                    member_count: match_entry.member_count,
                });
                target.text.clear();
                state.autocomplete.results.clear();
                state.autocomplete.highlighted = None;
                state.autocomplete.forget_offer = None;
                state.autocomplete.query.clear();
                state.draft_dirty = true;
            }
        }
        ComposeMessage::AutocompleteNavigate(delta) => {
            if let Some(current) = state.autocomplete.highlighted {
                let len = state.autocomplete.results.len();
                if len > 0 {
                    let new_idx = if delta > 0 {
                        (current + 1).min(len - 1)
                    } else if current > 0 {
                        current - 1
                    } else {
                        0
                    };
                    state.autocomplete.highlighted = Some(new_idx);
                }
            }
        }
        ComposeMessage::AutocompleteDismiss => {
            state.autocomplete.results.clear();
            state.autocomplete.highlighted = None;
            state.autocomplete.forget_offer = None;
        }
        ComposeMessage::ShowTokenContextMenu {
            field,
            token_id,
            position,
        } => {
            let is_group = match field {
                RecipientField::To => &state.to,
                RecipientField::Cc => &state.cc,
                RecipientField::Bcc => &state.bcc,
            }
            .tokens
            .iter()
            .any(|t| t.id == token_id && t.is_group);
            state.context_menu = Some(TokenContextMenuState {
                field,
                position,
                kind: ContextMenuKind::Token { token_id, is_group },
            });
        }
        ComposeMessage::ShowFieldContextMenu { field, position } => {
            state.context_menu = Some(TokenContextMenuState {
                field,
                position,
                kind: ContextMenuKind::Field,
            });
        }
        ComposeMessage::DismissContextMenu => {
            state.context_menu = None;
        }
        ComposeMessage::ContextMenuDelete { field, token_id }
        | ComposeMessage::ContextMenuCut { field, token_id } => {
            handle_recipient_token_input(
                state,
                field,
                token_input::TokenInputMessage::RemoveToken(token_id),
            );
            state.context_menu = None;
        }
        ComposeMessage::ContextMenuMoveTo {
            token_id,
            from,
            to_field,
        } => {
            let source_tokens = match from {
                RecipientField::To => &mut state.to.tokens,
                RecipientField::Cc => &mut state.cc.tokens,
                RecipientField::Bcc => &mut state.bcc.tokens,
            };
            if let Some(pos) = source_tokens.iter().position(|t| t.id == token_id) {
                let mut token = source_tokens.remove(pos);
                let target = match to_field {
                    RecipientField::To => &mut state.to,
                    RecipientField::Cc => &mut state.cc,
                    RecipientField::Bcc => &mut state.bcc,
                };
                token.id = target.next_token_id();
                target.tokens.push(token);
                match to_field {
                    RecipientField::Cc => state.show_cc = true,
                    RecipientField::Bcc => state.show_bcc = true,
                    RecipientField::To => {}
                }
            }
            state.context_menu = None;
            state.draft_dirty = true;
        }
        ComposeMessage::ContextMenuExpandGroup { .. } => {
            state.context_menu = None;
        }
        ComposeMessage::ContextMenuCopy { .. } => {
            state.context_menu = None;
        }
        ComposeMessage::ContextMenuPaste { .. } => {
            state.context_menu = None;
        }
        ComposeMessage::GroupExpanded {
            field,
            token_id,
            members,
        } => {
            if let Ok(member_list) = members {
                let tokens = match field {
                    RecipientField::To => &mut state.to,
                    RecipientField::Cc => &mut state.cc,
                    RecipientField::Bcc => &mut state.bcc,
                };
                tokens.tokens.retain(|t| t.id != token_id);
                for (email, display_name) in member_list {
                    let label = display_name
                        .as_deref()
                        .filter(|n| !n.is_empty())
                        .unwrap_or(&email)
                        .to_string();
                    let id = tokens.next_token_id();
                    tokens.tokens.push(token_input::Token {
                        id,
                        email,
                        label,
                        is_group: false,
                        group_id: None,
                        group_members: Vec::new(),
                        member_count: None,
                    });
                }
                state.draft_dirty = true;
            }
        }
        ComposeMessage::DragStarted { field, token_id } => {
            let label = match field {
                RecipientField::To => &state.to,
                RecipientField::Cc => &state.cc,
                RecipientField::Bcc => &state.bcc,
            }
            .tokens
            .iter()
            .find(|t| t.id == token_id)
            .map(|t| t.label.clone())
            .unwrap_or_default();
            state.drag = Some(ComposeTokenDrag {
                token_id,
                source_field: field,
                label,
                current_position: Point::ORIGIN,
            });
        }
        ComposeMessage::DragMove(pos) => {
            if let Some(ref mut drag) = state.drag {
                drag.current_position = pos;
            }
        }
        ComposeMessage::DragEnd(_pos) => {
            state.drag = None;
        }
        ComposeMessage::DragCancel => {
            state.drag = None;
        }
        ComposeMessage::RecipientRowEntered(field) => state.drop_target = Some(field),
        // Rows report in layout order, so the row left can report after the
        // row entered: only the row still recorded clears the target.
        ComposeMessage::RecipientRowExited(field) => {
            if state.drop_target == Some(field) {
                state.drop_target = None;
            }
        }
        ComposeMessage::BccNudgeAccept(token_id) => {
            let source = if state.to.tokens.iter().any(|t| t.id == token_id) {
                Some(RecipientField::To)
            } else if state.cc.tokens.iter().any(|t| t.id == token_id) {
                Some(RecipientField::Cc)
            } else {
                None
            };
            if let Some(from) = source {
                let source_tokens = match from {
                    RecipientField::To => &mut state.to.tokens,
                    RecipientField::Cc => &mut state.cc.tokens,
                    RecipientField::Bcc => &mut state.bcc.tokens,
                };
                if let Some(pos) = source_tokens.iter().position(|t| t.id == token_id) {
                    let mut token = source_tokens.remove(pos);
                    token.id = state.bcc.next_token_id();
                    state.bcc.tokens.push(token);
                    state.show_bcc = true;
                }
            }
            state.bcc_nudges.retain(|n| n.token_id != token_id);
            state.draft_dirty = true;
        }
        ComposeMessage::BccNudgeDismiss(token_id) => {
            state.bcc_nudges.retain(|n| n.token_id != token_id);
        }
        ComposeMessage::BulkPasteDismiss => {
            state.bulk_paste_banner = None;
        }
        ComposeMessage::BulkPasteSaveAsGroup => {
            if state.bulk_paste_banner.is_some() {
                state.save_group_dialog_open = true;
                state.save_group_name = String::new();
                state.save_group_error = None;
                state.save_group_in_flight = false;
            }
        }
        ComposeMessage::GroupSaveNameChanged(s) => {
            state.save_group_name = s;
            state.save_group_error = None;
        }
        ComposeMessage::GroupSaveCancel => {
            state.save_group_dialog_open = false;
            state.save_group_name = String::new();
            state.save_group_error = None;
            state.save_group_in_flight = false;
        }
        ComposeMessage::GroupSaveConfirm => {
            if state.bulk_paste_banner.is_some() && !state.save_group_name.trim().is_empty() {
                state.save_group_in_flight = true;
                state.save_group_error = None;
            }
        }
        ComposeMessage::GroupSaveResult(Err(e)) => {
            state.save_group_in_flight = false;
            state.save_group_error = Some(e);
        }
        ComposeMessage::GroupSaveResult(Ok(success)) => {
            if let Some(banner) = state.bulk_paste_banner.take() {
                let target = match banner.field {
                    RecipientField::To => &mut state.to,
                    RecipientField::Cc => &mut state.cc,
                    RecipientField::Bcc => &mut state.bcc,
                };
                let pasted: std::collections::HashSet<TokenId> =
                    banner.token_ids.iter().copied().collect();
                let insert_at = target
                    .tokens
                    .iter()
                    .position(|t| pasted.contains(&t.id))
                    .unwrap_or(target.tokens.len());
                let group_members = pasted_addresses(&target.tokens, &pasted);
                if group_members.len() != pasted.len() || group_members.is_empty() {
                    state.save_group_dialog_open = false;
                    state.save_group_in_flight = false;
                    return;
                }
                target.tokens.retain(|t| !pasted.contains(&t.id));
                let id = target.next_token_id();
                target.tokens.insert(
                    insert_at,
                    token_input::Token {
                        id,
                        email: String::new(),
                        label: success.name.clone(),
                        is_group: true,
                        group_id: Some(success.group_id),
                        group_members,
                        member_count: Some(success.member_count),
                    },
                );
            }
            state.save_group_dialog_open = false;
            state.save_group_name = String::new();
            state.save_group_error = None;
            state.save_group_in_flight = false;
            state.draft_dirty = true;
        }
        ComposeMessage::PasteGroupMatchResult {
            field,
            added_ids,
            group,
        } => {
            let Some(matched) = group else {
                return;
            };
            let pasted: std::collections::HashSet<TokenId> = added_ids.iter().copied().collect();
            let target_now = match field {
                RecipientField::To => &state.to,
                RecipientField::Cc => &state.cc,
                RecipientField::Bcc => &state.bcc,
            };
            let still_present = target_now
                .tokens
                .iter()
                .filter(|t| pasted.contains(&t.id))
                .count();
            if still_present != pasted.len() {
                return;
            }
            let group_id_str = matched.id.as_str();
            let already_present = state
                .to
                .tokens
                .iter()
                .chain(state.cc.tokens.iter())
                .chain(state.bcc.tokens.iter())
                .any(|t| t.is_group && t.group_id.as_deref() == Some(group_id_str));
            let target = match field {
                RecipientField::To => &mut state.to,
                RecipientField::Cc => &mut state.cc,
                RecipientField::Bcc => &mut state.bcc,
            };
            let insert_at = target
                .tokens
                .iter()
                .position(|t| pasted.contains(&t.id))
                .unwrap_or(target.tokens.len());
            let group_members = pasted_addresses(&target.tokens, &pasted);
            target.tokens.retain(|t| !pasted.contains(&t.id));
            if !already_present {
                let id = target.next_token_id();
                target.tokens.insert(
                    insert_at,
                    token_input::Token {
                        id,
                        email: String::new(),
                        label: matched.name,
                        is_group: true,
                        group_id: Some(matched.id),
                        group_members,
                        member_count: Some(matched.member_count),
                    },
                );
            }
            if let Some(ref banner) = state.bulk_paste_banner
                && banner.field == field
                && banner.token_ids.iter().any(|t| pasted.contains(t))
            {
                state.bulk_paste_banner = None;
            }
            state.draft_dirty = true;
        }
        ComposeMessage::FormatBold => {
            state
                .body
                .perform(RteAction::Edit(EditAction::ToggleInlineStyle(
                    InlineStyle::BOLD,
                )));
            state.draft_dirty = true;
        }
        ComposeMessage::ToggleFormatMenu(menu) => {
            state.format_bar.toggle(menu);
        }
        ComposeMessage::FormatQuery(query) => {
            state.format_bar.set_query(query);
        }
        // The dispatcher installs or opens the font manager; the menu
        // closes here.
        ComposeMessage::InstallFonts | ComposeMessage::OpenFontManager => {
            state.format_bar.close();
        }
        ComposeMessage::FormatEdit(action) => {
            state.format_bar.close();
            state.body.perform(RteAction::Edit(action));
            state.draft_dirty = true;
        }
        ComposeMessage::FormatItalic => {
            state
                .body
                .perform(RteAction::Edit(EditAction::ToggleInlineStyle(
                    InlineStyle::ITALIC,
                )));
            state.draft_dirty = true;
        }
        ComposeMessage::FormatUnderline => {
            state
                .body
                .perform(RteAction::Edit(EditAction::ToggleInlineStyle(
                    InlineStyle::UNDERLINE,
                )));
            state.draft_dirty = true;
        }
        ComposeMessage::FormatStrikethrough => {
            state
                .body
                .perform(RteAction::Edit(EditAction::ToggleInlineStyle(
                    InlineStyle::STRIKETHROUGH,
                )));
            state.draft_dirty = true;
        }
        ComposeMessage::FormatList => {
            state.body.perform(RteAction::Edit(EditAction::SetBlockType(
                rte::BlockKind::ListItem { ordered: false },
            )));
            state.draft_dirty = true;
        }
        ComposeMessage::FormatOrderedList => {
            state.body.perform(RteAction::Edit(EditAction::SetBlockType(
                rte::BlockKind::ListItem { ordered: true },
            )));
            state.draft_dirty = true;
        }
        ComposeMessage::ToggleTranslateMenu => {
            state.translate_menu_open = !state.translate_menu_open;
            if state.translate_menu_open {
                state.format_bar.close();
                state.emoji_picker_open = false;
            }
        }
        ComposeMessage::ReplyLanguageDetected(code) => {
            state.reply_language_checked = true;
            state.reply_language = code;
        }
        ComposeMessage::TranslateTo(_) | ComposeMessage::Translate => {
            // Started by the window's dispatcher, which runs the translator.
        }
        ComposeMessage::TranslationDone { request, result } => {
            finish_translation(state, request, result);
        }
        // The dispatcher opens the settings; the menu closes here.
        ComposeMessage::OpenTranslationLanguages => {
            state.translate_menu_open = false;
        }
        ComposeMessage::ToggleEmojiPicker => {
            state.emoji_picker_open = !state.emoji_picker_open;
            if !state.emoji_picker_open {
                state.emoji_picker_query.clear();
            }
        }
        ComposeMessage::EmojiPickerSearchChanged(q) => {
            state.emoji_picker_query = q;
        }
        ComposeMessage::EmojiPickerCategoryChanged(cat) => {
            state.emoji_picker_category = cat;
            state.emoji_picker_query.clear();
        }
        ComposeMessage::EmojiPickerSelected(emoji) => {
            state
                .body
                .perform(RteAction::Edit(EditAction::InsertText(emoji)));
            state.emoji_picker_open = false;
            state.emoji_picker_query.clear();
            state.draft_dirty = true;
        }
        ComposeMessage::FormatLink | ComposeMessage::ToggleLinkDialog => {
            if !state.link_dialog_open {
                state.link_text = state.body.selection_text();
                state.link_url.clear();
            }
            state.discard_confirm_open = false;
            state.context_menu = None;
            state.autocomplete.results.clear();
            state.autocomplete.highlighted = None;
            state.link_dialog_open = !state.link_dialog_open;
        }
        ComposeMessage::LinkUrlChanged(url) => state.link_url = url,
        ComposeMessage::LinkTextChanged(t) => state.link_text = t,
        ComposeMessage::LinkInsert => {
            let url = state.link_url.trim().to_string();
            let display = state.link_text.trim().to_string();
            if !url.is_empty() {
                let link_label = if display.is_empty() {
                    url.clone()
                } else {
                    display
                };
                if !state.body.selection.is_collapsed() {
                    state
                        .body
                        .perform(RteAction::Edit(EditAction::DeleteSelection));
                }
                state.body.insert_link(&link_label, &url);
                state.draft_dirty = true;
            }
            state.link_dialog_open = false;
            state.link_url.clear();
            state.link_text.clear();
        }
        ComposeMessage::Extras(event) => super::extras::update(state, event),
        ComposeMessage::Noop => {}
        ComposeMessage::InsertImage => {
            // Handled by the pop-out handler (async file picker)
        }
        ComposeMessage::ImagePicked(Ok(Some(action))) => {
            state.body.perform(RteAction::Edit(action));
            state.status = None;
            state.draft_dirty = true;
        }
        ComposeMessage::ImagePicked(Ok(None)) => {}
        ComposeMessage::ImagePicked(Err(error)) => {
            state.status = Some(error);
        }
        ComposeMessage::AttachmentPreviewFailed => {
            state.status = Some(t!("compose.preview_failed").into_owned());
        }
        ComposeMessage::PreviewAttachment(_) | ComposeMessage::AttachFiles => {
            // Handled by the pop-out handler (async file picker)
        }
        ComposeMessage::FilesSelected { files, rejected } => {
            state.draft_dirty |= !files.is_empty();
            state.attachments.extend(files);
            if rejected.is_some() {
                state.rejected_file = rejected;
            }
            super::types::link_oversized_attachments(&mut state.attachments);
            if state.shrink_photos {
                state.populate_shrunk_photos();
            }
        }
        ComposeMessage::RemoveAttachment(idx) => {
            if idx < state.attachments.len() {
                state.draft_dirty = true;
                let removed = state.attachments.remove(idx);
                if let Some(path) = removed.data.file_path() {
                    crate::pop_out::session::remove_owned_temp_archive(path);
                }
            }
        }
        ComposeMessage::ToggleAttachmentDelivery(idx) => {
            if let Some(attachment) = state.attachments.get_mut(idx) {
                state.draft_dirty = true;
                if attachment.is_disk_backed() {
                    // Files exceeding the inline mail limit stay on disk and
                    // always travel as cloud links.
                    attachment.delivery = service_api::AttachmentDelivery::CloudLink;
                } else {
                    attachment.delivery = match attachment.delivery {
                        service_api::AttachmentDelivery::Attached => {
                            service_api::AttachmentDelivery::CloudLink
                        }
                        service_api::AttachmentDelivery::CloudLink => {
                            service_api::AttachmentDelivery::Attached
                        }
                    };
                }
                if attachment.delivery == service_api::AttachmentDelivery::Attached
                    && state.open_attachment_host_menu == Some(idx)
                {
                    state.open_attachment_host_menu = None;
                }
            }
        }
        ComposeMessage::ToggleAttachmentHostMenu(idx) => {
            state.open_attachment_host_menu = if state.open_attachment_host_menu == Some(idx) {
                None
            } else {
                Some(idx)
            };
        }
        ComposeMessage::SetAttachmentCloudHost(idx, host) => {
            if let Some(attachment) = state.attachments.get_mut(idx) {
                state.draft_dirty = true;
                attachment.cloud_host = host;
            }
            state.open_attachment_host_menu = None;
        }
        ComposeMessage::ToggleShrinkPhotos => {
            state.shrink_photos = !state.shrink_photos;
            if state.shrink_photos {
                state.populate_shrunk_photos();
            }
        }
        ComposeMessage::ToggleScheduleMenu => {
            state.schedule_menu_open = !state.schedule_menu_open;
            state.schedule_error = None;
            if state.schedule_menu_open && state.schedule_custom_input.trim().is_empty() {
                state.schedule_custom_input = super::schedule::default_custom_input();
            }
        }
        ComposeMessage::ScheduleCustomInputChanged(val) => {
            state.schedule_custom_input = val;
            state.schedule_error = None;
        }
        ComposeMessage::SchedulePresetSelected(_) | ComposeMessage::ScheduleCustomSubmit => {
            // Handled by the pop-out dispatcher (dispatches scheduled send).
        }
        ComposeMessage::ToggleAiMenu => {
            state.ai_menu_open = !state.ai_menu_open;
            state.ai_error = None;
        }
        ComposeMessage::RunAiTransform(_) => {
            // Handled by the pop-out dispatcher (dispatches ai.transform_text).
        }
        ComposeMessage::FileHover(hovering) => {
            state.file_hover = hovering;
        }
        ComposeMessage::HoverExpired(started) => {
            if state.file_hover == Some(started) {
                state.file_hover = None;
            }
        }
        ComposeMessage::FileDropped { file, limit } => {
            // An earlier read must never hide a newer drag.
            state.pending_drops = state.pending_drops.saturating_sub(1);
            if let Some(reason) = accept_dropped_file(&mut state.attachments, file, limit) {
                state.rejected_file = Some(reason);
            } else {
                state.draft_dirty = true;
            }
            super::types::link_oversized_attachments(&mut state.attachments);
            if state.shrink_photos {
                state.populate_shrunk_photos();
            }
        }
        ComposeMessage::DismissRejectedFile => {
            state.rejected_file = None;
        }
        ComposeMessage::AutoSignature
        | ComposeMessage::EditSignature
        | ComposeMessage::PickSignature(_) => state.from_dropdown_open = false,
        ComposeMessage::SignatureResolved {
            request,
            signature_id,
            signature_html,
        } => {
            // A draft saved before signatures moved out of the editor still
            // carries one inline: drop it so the account's signature is not
            // shown twice.
            if state.pending_signature != Some(request) {
                return;
            }
            state.pending_signature = None;
            if let Some(separator) = state.signature_separator_index.take()
                && matches!(
                    state.body.document.block(separator),
                    Some(&rte::Block::HorizontalRule)
                )
            {
                let end = rte::compose::find_signature_end(&state.body.document, separator);
                rte::compose::remove_signature(&mut state.body.document, separator, Some(end));
            }
            let mut signature = signature_html
                .as_deref()
                .and_then(super::quote::HtmlBlock::signature);
            if let (Some(new), Some(old)) = (signature.as_mut(), state.signature.take()) {
                new.preview = old.preview;
                new.preview.restart();
            }
            state.signature = signature;
            state.active_signature_id = signature_id;
            state.draft_dirty = true;
        }
        ComposeMessage::PopOut => {
            log::warn!(
                "compose pop-out message reached update_compose - dispatcher routing regression"
            );
        }
        // Spelling and grammar need the settings: the dispatcher handles them.
        ComposeMessage::ProofreadTick(_)
        | ComposeMessage::ProofreadDone { .. }
        | ComposeMessage::BodyRightPress(_)
        | ComposeMessage::DismissBodyMenu
        | ComposeMessage::ProofreadReplace(_)
        | ComposeMessage::ProofreadIgnore
        | ComposeMessage::ProofreadLearn
        | ComposeMessage::BodyCut
        | ComposeMessage::BodyCopy
        | ComposeMessage::BodyPaste => {
            log::warn!(
                "compose proofreading message reached update_compose - dispatcher routing regression"
            );
        }
        ComposeMessage::PreviewResized(..)
        | ComposeMessage::PreviewRendered { .. }
        | ComposeMessage::PreviewLinkClicked(_)
        | ComposeMessage::PreviewLink(_)
        | ComposeMessage::PreviewSelect(_)
        | ComposeMessage::PreviewShowRemote(_) => {
            log::warn!(
                "compose preview message reached update_compose - dispatcher routing regression"
            );
        }
    }

    // After every update, if a recipients-error is showing and any
    // recipient now exists, clear it so the inline error disappears the
    // moment the problem is fixed.
    if state.recipients_error.is_some()
        && (!state.to.tokens.is_empty()
            || !state.cc.tokens.is_empty()
            || !state.bcc.tokens.is_empty())
    {
        state.recipients_error = None;
    }
}

/// Attach a dropped file when the message can still carry it: `limit`
/// bytes once encoded, every attachment counted. Otherwise, or when it
/// could not be read, the reason it was left out, to show the reader.
fn accept_dropped_file(
    attachments: &mut Vec<super::ComposeAttachment>,
    file: super::DroppedFile,
    limit: usize,
) -> Option<String> {
    use super::DroppedFile;
    use super::types::{CLOUD_LINK_MAX_BYTES, encoded_size, format_size_bytes, megabytes};
    let limit_label = megabytes(limit);
    match file {
        DroppedFile::Read(attachment) => {
            if attachment.delivery == service_api::AttachmentDelivery::CloudLink {
                attachments.push(attachment);
                return None;
            }
            let att_len = usize::try_from(attachment.size_bytes()).unwrap_or(usize::MAX);
            let carried: usize = attachments
                .iter()
                .filter(|attached| attached.delivery == service_api::AttachmentDelivery::Attached)
                .map(|attached| usize::try_from(attached.size_bytes()).unwrap_or(usize::MAX))
                .sum();
            let total = encoded_size(carried.saturating_add(att_len));
            if total > limit {
                return Some(
                    t!(
                        "compose.drop_too_large",
                        name = attachment.name,
                        size = megabytes(att_len),
                        limit = limit_label
                    )
                    .into_owned(),
                );
            }
            attachments.push(attachment);
            None
        }
        DroppedFile::TooLarge { name, size } => Some(
            t!(
                "compose.drop_too_large_cloud",
                name = name,
                size = format_size_bytes(size),
                limit = format_size_bytes(CLOUD_LINK_MAX_BYTES)
            )
            .into_owned(),
        ),
        DroppedFile::Unreadable { name, error } => {
            Some(t!("compose.drop_unreadable", name = name, error = error).into_owned())
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::accept_dropped_file;
    use crate::pop_out::compose::{AttachmentData, ComposeAttachment, DroppedFile};

    const MB: usize = 1024 * 1024;

    #[test]
    fn inspecting_a_server_draft_does_not_schedule_a_copy() {
        use super::{ComposeMessage, RteAction, update_compose};
        let mut state = super::ComposeState::new(&[]);
        state.saved_draft = true;
        for action in [
            RteAction::Focus,
            RteAction::SelectAll,
            RteAction::Copy,
            RteAction::Blur,
        ] {
            update_compose(&mut state, ComposeMessage::BodyChanged(action));
            assert!(!state.draft_dirty);
        }
        update_compose(
            &mut state,
            ComposeMessage::BodyChanged(RteAction::Paste("edit".into())),
        );
        update_compose(&mut state, ComposeMessage::BodyChanged(RteAction::Blur));
        assert!(state.draft_dirty);
    }

    #[test]
    fn formatted_paste_preserves_emphasis_and_links_and_undoes_in_one_step() {
        let mut state = super::ComposeState::new(&[]);
        let before = state.body.to_html();
        let html = "<p><strong>Important</strong> <a href=\"https://example.com\">Site</a></p>";
        super::update_compose(
            &mut state,
            super::ComposeMessage::BodyPasteHtml(html.into()),
        );
        let pasted = state.body.to_html();
        assert!(state.draft_dirty);
        assert!(pasted.contains("https://example.com"));
        assert!(
            pasted.contains("<strong>Important") || pasted.contains("<b>Important"),
            "{pasted}"
        );
        state.body.perform(rte::Action::Undo);
        assert_eq!(state.body.to_html(), before);
    }

    fn file(name: &str, bytes: usize) -> DroppedFile {
        DroppedFile::Read(ComposeAttachment {
            name: name.to_owned(),
            mime_type: "application/pdf".to_owned(),
            data: AttachmentData::Memory(Arc::new(vec![0; bytes])),
            delivery: service_api::AttachmentDelivery::Attached,
            cloud_host: service_api::CloudAttachmentHost::Auto,
        })
    }

    #[test]
    fn a_drop_marks_a_saved_draft_dirty_only_after_a_successful_read() {
        let mut state = super::ComposeState::new(&[]);
        state.saved_draft = true;
        state.draft_dirty = false;
        state.begin_drop();
        assert!(!state.draft_dirty);
        super::update_compose(
            &mut state,
            super::ComposeMessage::FileDropped {
                file: file("one.pdf", 1024),
                limit: MB,
            },
        );
        assert!(state.draft_dirty);
        assert_eq!(state.pending_drops, 0);
        assert_eq!(state.attachments.len(), 1);
    }

    #[test]
    fn a_dropped_file_is_attached_while_the_message_can_carry_it() {
        let mut attachments = Vec::new();
        assert_eq!(
            accept_dropped_file(&mut attachments, file("a.pdf", 10 * MB), 35 * MB),
            None
        );
        assert_eq!(attachments.len(), 1);
        // 10 + 20 MB is 40 MB once encoded: over the 35 MB of the account.
        let refused = accept_dropped_file(&mut attachments, file("b.pdf", 20 * MB), 35 * MB);
        assert!(refused.is_some_and(|why| why.contains("b.pdf")));
        assert_eq!(attachments.len(), 1);
    }

    #[test]
    fn a_file_too_large_or_unreadable_is_left_out_with_its_reason() {
        let mut attachments = Vec::new();
        let too_large = DroppedFile::TooLarge {
            name: "film.mov".to_owned(),
            size: 900 * MB as u64,
        };
        assert!(accept_dropped_file(&mut attachments, too_large, 25 * MB).is_some());
        let unreadable = DroppedFile::Unreadable {
            name: "Folder".to_owned(),
            error: "is a directory".to_owned(),
        };
        assert!(accept_dropped_file(&mut attachments, unreadable, 25 * MB).is_some());
        assert!(attachments.is_empty());
    }
}
