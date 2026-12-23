use std::sync::Arc;

use iced::Task;
use rust_i18n::t;

use crate::pop_out::message_view::{MessageViewMessage, MessageViewState, RenderingMode};
use crate::pop_out::{PopOutMessage, PopOutWindow};
use crate::{Message, ReadyApp};

pub(crate) fn handle_message_view_update(
    window_id: iced::window::Id,
    state: &mut MessageViewState,
    msg: MessageViewMessage,
) -> Task<Message> {
    match msg {
        MessageViewMessage::BodyLoaded(generation, _)
            if !state.is_current_generation(generation) =>
        {
            Task::none() // Stale load - ignore
        }
        MessageViewMessage::BodyLoaded(_, Ok((body_text, body_html))) => {
            state.verification_code = body_text.as_deref().and_then(|body| {
                crate::ui::reading_pane::fresh_verification_code(
                    state.date,
                    state.subject.as_deref(),
                    body,
                )
            });
            state.code_copied = Default::default();
            state.open_quotes.clear();
            state.expanded_recipients.clear();
            state.quote_files.clear();
            state.attachment_menu = None;
            state.body_text = body_text;
            state.body_html = body_html;
            state.html_body =
                crate::ui::mail_body::HtmlBodyState::for_message(state.is_own_message);
            state
                .html_body
                .set_original(state.rendering_mode == RenderingMode::OriginalHtml);
            Task::none()
        }
        MessageViewMessage::BodyLoaded(_, Err(e)) => {
            eprintln!("Pop-out body load failed: {e}");
            state.error_banner = Some(t!("compose.message_unavailable").into_owned());
            Task::none()
        }
        MessageViewMessage::AttachmentsLoaded(generation, _)
            if !state.is_current_generation(generation) =>
        {
            Task::none() // Stale load - ignore
        }
        MessageViewMessage::AttachmentsLoaded(_, Ok(attachments)) => {
            state.attachments = attachments;
            Task::none()
        }
        MessageViewMessage::AttachmentsLoaded(_, Err(e)) => {
            eprintln!("Pop-out attachments load failed: {e}");
            Task::none()
        }
        MessageViewMessage::SetRenderingMode(mode) => {
            state.rendering_mode = mode;
            // Mode picker lives inside the overflow menu; close it on select.
            state.context_menu_open = false;
            let start = state
                .html_body
                .set_original(mode == RenderingMode::OriginalHtml);
            start_html_render(window_id, state, start)
        }
        MessageViewMessage::OpenContextMenu => {
            state.context_menu_open = true;
            Task::none()
        }
        MessageViewMessage::CloseContextMenu => {
            state.context_menu_open = false;
            Task::none()
        }
        MessageViewMessage::LoadRemoteContent => {
            let start = state.html_body.allow_remote();
            start_html_render(window_id, state, start)
        }
        MessageViewMessage::ToggleRecipients(position) => {
            if !state.expanded_recipients.remove(&position) {
                state.expanded_recipients.insert(position);
            }
            Task::none()
        }
        MessageViewMessage::ToggleQuote(position) => {
            if !state.open_quotes.remove(&position) {
                state.open_quotes.insert(position);
            }
            Task::none()
        }
        MessageViewMessage::HtmlBodyResized(width) => {
            let start = state.html_body.set_width(width);
            start_html_render(window_id, state, start)
        }
        MessageViewMessage::HtmlBodyRendered { inputs, body } => {
            let again = state.html_body.finish(inputs, body);
            if state.verification_code.is_none() {
                // The plain-text part can be missing or leave the code out.
                state.verification_code = state.html_body.rendered_text().and_then(|text| {
                    crate::ui::reading_pane::fresh_verification_code(
                        state.date,
                        state.subject.as_deref(),
                        &text,
                    )
                });
            }
            start_html_render(window_id, state, again)
        }
        MessageViewMessage::LinkClicked(url) => {
            crate::ui::reading_pane::open_url_in_browser(&url);
            Task::none()
        }
        MessageViewMessage::BodyLink(action) => {
            use crate::ui::mail_body::LinkAction;

            state.html_body.close_link_menu();
            match action {
                LinkAction::Open(url) => {
                    crate::ui::reading_pane::open_url_in_browser(&url);
                    Task::none()
                }
                LinkAction::ShowMenu { href, at } => {
                    state.html_body.show_link_menu(href, at);
                    Task::none()
                }
                LinkAction::CloseMenu => Task::none(),
                LinkAction::Copy(value) => iced::clipboard::write(value).discard(),
                LinkAction::Compose(_) => {
                    log::warn!(
                        "MessageViewMessage::BodyLink(Compose) reached message_view.rs \
                         - dispatcher routing regression",
                    );
                    Task::none()
                }
            }
        }
        MessageViewMessage::CopyCode => {
            let Some(code) = state.verification_code.clone() else {
                return Task::none();
            };
            state.code_copied.copy_code((), code).map(move |change| {
                Message::PopOut(
                    window_id,
                    PopOutMessage::MessageView(MessageViewMessage::CopyFeedback(change)),
                )
            })
        }
        MessageViewMessage::CopyFeedback(change) => {
            state.code_copied.update(change);
            Task::none()
        }
        MessageViewMessage::BodySelect(action) => state
            .html_body
            .select(action)
            .map_or_else(Task::none, |text| iced::clipboard::write(text).discard()),
        MessageViewMessage::QuoteFiles(generation, position, files) => {
            if state.is_current_generation(generation)
                && let Some(slot) = state.quote_files.get_mut(&position)
            {
                *slot = files;
            }
            Task::none()
        }
        MessageViewMessage::ToggleAttachmentMenu(id) => {
            state.attachment_menu = (state.attachment_menu.as_ref() != Some(&id)).then_some(id);
            Task::none()
        }
        MessageViewMessage::CloseAttachmentMenu => {
            state.attachment_menu = None;
            Task::none()
        }
        MessageViewMessage::PreviewAttachment(_)
        | MessageViewMessage::OpenAttachment(_)
        | MessageViewMessage::SaveAttachment(_)
        | MessageViewMessage::DragAttachment(_)
        | MessageViewMessage::SaveAllAttachments(_)
        | MessageViewMessage::ReleaseAttachmentDrag => {
            log::warn!("Reader attachment action missed the window dispatcher");
            Task::none()
        }
        MessageViewMessage::SaveAsFinished(result) => {
            state.error_banner = result
                .err()
                .map(|error| t!("compose.save_message_failed", error = error).into_owned());
            Task::none()
        }
        MessageViewMessage::Reply
        | MessageViewMessage::ReplyAll
        | MessageViewMessage::Forward
        | MessageViewMessage::Archive
        | MessageViewMessage::Delete
        | MessageViewMessage::Print
        | MessageViewMessage::SaveAs
        | MessageViewMessage::Noop => Task::none(),
    }
}

/// A resize may render the same headers again. Search the local mailbox
/// only once per quote, even when its original carries no files.
pub(crate) fn quote_file_lookups(
    state: &mut MessageViewState,
) -> Vec<crate::ui::reading_pane::QuoteLookUp> {
    use crate::ui::reading_pane::{QuoteLookUp, QuotedOriginal};
    let mut lookups = Vec::new();
    for position in 0..state.html_body.quote_count() {
        let Some(header) = state.html_body.quote_header(position) else {
            continue;
        };
        if state.quote_files.contains_key(&position) || header.date.is_none() {
            continue;
        }
        state.quote_files.insert(position, Vec::new());
        lookups.push(QuoteLookUp {
            quoting_id: state.message_id.clone(),
            position,
            quote: QuotedOriginal {
                name: header.name.clone(),
                address: header.address.clone(),
                date: header.date.clone(),
                account_id: state.account_id.clone(),
                quoted_at: state.date,
                ..Default::default()
            },
        });
    }
    lookups
}

/// Re-render the HTML body on a new page appearance.
pub(super) fn set_message_view_appearance(
    window_id: iced::window::Id,
    state: &mut MessageViewState,
    appearance: mail_html::Appearance,
) -> Task<Message> {
    let start = state.html_body.set_appearance(appearance);
    start_html_render(window_id, state, start)
}

/// Start a background render of the HTML body when `start` is set.
pub(crate) fn start_html_render(
    window_id: iced::window::Id,
    state: &mut MessageViewState,
    start: bool,
) -> Task<Message> {
    if !start {
        return Task::none();
    }
    let Some(html) = state.body_html.clone() else {
        return Task::none();
    };
    let Some(mut inputs) = state.html_body.start() else {
        return Task::none();
    };
    inputs.set_subject(state.subject.as_deref());
    let inline_images = crate::ui::mail_body::inline_image_bytes(&state.inline_images);
    Task::perform(
        state
            .html_body
            .render_for_width(html, inputs, inline_images),
        move |body| {
            Message::PopOut(
                window_id,
                PopOutMessage::MessageView(MessageViewMessage::HtmlBodyRendered { inputs, body }),
            )
        },
    )
}

/// Build a best-effort pseudo `.eml` for the Source view from the headers and
/// body already on `MessageViewState`. Not a faithful RFC 822 reconstruction -
/// the original MIME boundaries, transfer encodings, and Received headers are
/// long gone - but it gives users a useful "underlying content" view in place
/// of the previous "(raw source not available)" stub.
fn synthesize_pseudo_source(state: &MessageViewState) -> String {
    let mut out = String::new();

    let from = match (&state.from_name, &state.from_address) {
        (Some(name), Some(addr)) if !name.is_empty() => format!("{name} <{addr}>"),
        (_, Some(addr)) => addr.clone(),
        (Some(name), None) => name.clone(),
        (None, None) => String::new(),
    };
    if !from.is_empty() {
        out.push_str(&format!("From: {from}\n"));
    }
    if let Some(to) = &state.to_addresses
        && !to.is_empty()
    {
        out.push_str(&format!("To: {to}\n"));
    }
    if let Some(cc) = &state.cc_addresses
        && !cc.is_empty()
    {
        out.push_str(&format!("Cc: {cc}\n"));
    }
    if let Some(subject) = &state.subject
        && !subject.is_empty()
    {
        out.push_str(&format!("Subject: {subject}\n"));
    }
    if let Some(ts) = state.date
        && let Ok(instant) = jiff::Timestamp::from_millisecond(ts)
    {
        // RFC 2822 Date header. Written out rather than relying on a helper:
        // jiff has no `to_rfc2822`, and the `%a`/`%b` names it emits are always
        // English, which is what the header format requires.
        let dt = instant.to_zoned(jiff::tz::TimeZone::UTC);
        out.push_str(&format!(
            "Date: {}\n",
            dt.strftime("%a, %d %b %Y %H:%M:%S +0000")
        ));
    }

    let empty_body = t!("compose.empty_body");
    let (body, content_type) = match (state.body_html.as_deref(), state.body_text.as_deref()) {
        (Some(html), _) if !html.trim().is_empty() => (html, "text/html; charset=utf-8"),
        (_, Some(text)) if !text.trim().is_empty() => (text, "text/plain; charset=utf-8"),
        _ => (&*empty_body, "text/plain; charset=utf-8"),
    };
    out.push_str(&format!("Content-Type: {content_type}\n"));
    out.push('\n');
    out.push_str(body);

    out
}

impl ReadyApp {
    /// Dispatch body + attachment loads for a message view window.
    pub(crate) fn dispatch_message_view_loads(
        &self,
        window_id: iced::window::Id,
        generation: rtsk::generation::GenerationToken<rtsk::generation::PopOut>,
        account_id: String,
        message_id: String,
        open_task: Task<iced::window::Id>,
    ) -> Task<Message> {
        let db = Arc::clone(&self.db);
        let db2 = Arc::clone(&self.db);
        let account_id2 = account_id.clone();
        let message_id2 = message_id.clone();
        let body_store = self.body_store.clone();

        Task::batch([
            open_task.discard(),
            Task::perform(
                async move {
                    // Try body store first (has full decompressed bodies),
                    // fall back to DB snippet if body store unavailable.
                    if let Some(bs) = body_store
                        && let Ok(Some(body)) = bs.get(message_id.clone()).await
                    {
                        return Ok((body.body_text, body.body_html));
                    }
                    db.load_message_body(account_id, message_id).await
                },
                move |result| {
                    Message::PopOut(
                        window_id,
                        PopOutMessage::MessageView(MessageViewMessage::BodyLoaded(
                            generation, result,
                        )),
                    )
                },
            ),
            Task::perform(
                async move {
                    db2.load_message_visible_attachments(account_id2, message_id2)
                        .await
                },
                move |result| {
                    Message::PopOut(
                        window_id,
                        PopOutMessage::MessageView(MessageViewMessage::AttachmentsLoaded(
                            generation, result,
                        )),
                    )
                },
            ),
        ])
    }

    /// Handle switching to Source rendering mode.
    ///
    /// True raw source (the .eml as it arrived) isn't stored anywhere right
    /// now - bodies live in the body store, headers live in `messages`, and
    /// neither preserves the original MIME framing. Until that's available
    /// we synthesize a best-effort pseudo-source from the headers and body
    /// already on `MessageViewState`, which is far more useful than the
    /// previous "(raw source not available)" placeholder.
    pub(crate) fn handle_set_source_mode(&mut self, window_id: iced::window::Id) -> Task<Message> {
        let Some(PopOutWindow::MessageView(state)) = self.pop_out_windows.get_mut(&window_id)
        else {
            return Task::none();
        };

        state.rendering_mode = RenderingMode::Source;
        if state.raw_source.is_none() {
            state.raw_source = Some(synthesize_pseudo_source(state));
        }
        Task::none()
    }

    /// Dispatch an action-service operation for the thread shown in a pop-out
    /// message view. Extracts thread context from the pop-out state, closes the
    /// overflow menu, then delegates to the action service.
    pub(crate) fn dispatch_pop_out_action(
        &mut self,
        window_id: iced::window::Id,
        intent: crate::action_resolve::MailActionIntent,
    ) -> Task<Message> {
        let grouping = self.settings.message_grouping.clone();
        let (threads, selection, messages) = {
            let Some(PopOutWindow::MessageView(state)) = self.pop_out_windows.get_mut(&window_id)
            else {
                return Task::none();
            };
            state.context_menu_open = false;
            let key = (state.account_id.clone(), state.thread_id.clone());
            let selection = state
                .source_selection
                .clone()
                .unwrap_or(types::SidebarSelection::Inbox);
            // Opened from a folder listed one row per message, the window
            // stands for its message: the action reaches that one.
            let by_message = selection
                .folder_id_for_thread_query()
                .is_some_and(|folder_id| !grouping.shows_conversations(&folder_id));
            let messages = if by_message {
                crate::action_resolve::MessageTargets::from([(
                    key.clone(),
                    vec![state.message_id.clone()],
                )])
            } else {
                crate::action_resolve::MessageTargets::new()
            };
            (vec![key], selection, messages)
        };

        use crate::action_resolve::{self as ar, UiContext};
        let ui_ctx = UiContext { selection };
        let outcome = ar::resolve_intent(intent, &ui_ctx);
        let Some(plan) =
            ar::build_execution_plan(outcome, &threads, &messages, &mut self.thread_list)
        else {
            return Task::none();
        };
        self.dispatch_plan_advancing(plan)
    }
}
