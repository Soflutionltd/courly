use iced::widget::{Space, button, column, container, mouse_area, row, text, text_input};
use iced::{Alignment, Element, Length};
use rte::{InlineStyle, rich_text_editor};
use rust_i18n::t;

use crate::Message;
use crate::icon;
use crate::ui::layout::*;
use crate::ui::theme;
use crate::ui::token_input::{self, TokenId, TokenInputMessage, TokenInputValue};
use crate::ui::widgets;
use crate::ui::widgets::Tool;

use crate::pop_out::PopOutMessage;

use super::messages::ComposeMessage;
use super::modals::{
    BODY_MENU_WIDTH, attachment_list, autocomplete_dropdown, bcc_nudge_banner, body_menu,
    bulk_paste_banner_view, discard_confirmation, link_dialog, save_as_group_dialog,
    send_check_confirmation, token_context_menu,
};
use super::quote::{ComposePreview, HtmlBlock};
use super::state::ComposeState;
use super::types::RecipientField;

/// A compose window. `answered_attachments` are the files of the message
/// being answered, when the conversation holding it is at hand: they show
/// on its card under the reply, as they do in the conversation.
pub fn view_compose_window<'a>(
    window_id: iced::window::Id,
    state: &'a ComposeState,
    answered_attachments: Option<Element<'a, Message>>,
    signatures: &'a [crate::ui::settings::SignatureEntry],
    can_edit_signature: bool,
    tabbed: bool,
) -> Element<'a, Message> {
    let header = compose_header(window_id, state, signatures, can_edit_signature);
    let toolbar = formatting_toolbar(window_id, state);
    let body = compose_body(window_id, state, answered_attachments);
    let mut content = column![].spacing(SPACE_0);
    if state.inline && !tabbed {
        let mut heading = row![
            text(t!("azur.draft"))
                .size(TEXT_TITLE)
                .font(crate::font::text_bold()),
            Space::new().width(Length::Fill)
        ]
        .align_y(Alignment::Center)
        .spacing(SPACE_XS);
        if !state.draft_dirty && state.send_draft_id.is_some() {
            heading = heading.push(text(t!("azur.local")).size(TEXT_SM).style(text::secondary));
        }
        heading = heading.push(widgets::nav_icon_button(
            icon::x(),
            false,
            Message::SidePanel(crate::ui::side_panel::SidePanelMessage::CloseEditor),
        ));
        content = content
            .push(
                container(heading)
                    .padding([0., SPACE_SM])
                    .height(Length::Shrink.min(COMPOSE_ROW_HEIGHT))
                    .align_y(Alignment::Center),
            )
            .push(widgets::divider());
    }
    // Keep a stable slot so adding or removing files preserves editor focus.
    let mut files = column![];
    if !state.attachments.is_empty() || state.pending_drops > 0 {
        files = files.push(widgets::divider()).push(
            iced::widget::scrollable(attachment_list(window_id, state))
                .height(Length::Shrink.max(COMPOSE_ATTACHMENTS_MAX_HEIGHT)),
        );
    }
    content = content.push(header).push(files);

    for nudge in &state.bcc_nudges {
        content = content.push(bcc_nudge_banner(window_id, nudge));
    }

    if let Some(ref banner) = state.bulk_paste_banner {
        content = content.push(bulk_paste_banner_view(window_id, banner));
    }

    if !tabbed {
        content = content
            .push(widgets::divider())
            .push(compose_actions(window_id, state, false));
    }
    if state.ai_enabled && state.ai_menu_open {
        content = content.push(crate::ui::widgets::divider());
        content = content.push(ai_rewrite_bar(window_id, state));
    }

    if state.schedule_menu_open {
        content = content.push(crate::ui::widgets::divider());
        content = content.push(schedule_picker_bar(window_id, state));
    }

    content = content
        .push(widgets::divider())
        .push(toolbar)
        .push(crate::ui::widgets::divider())
        .push(body);

    let base = container(content)
        .width(Length::Fill)
        .height(Length::Fill)
        .style(|theme| {
            if theme::azur::active(theme) {
                theme::ContainerClass::Base.style()(theme)
            } else {
                theme::ContainerClass::Content.style()(theme)
            }
        });

    let with_context_menu: Element<'a, Message> = if let Some(ref ctx) = state.context_menu {
        crate::ui::anchored_overlay::anchored_overlay(base)
            .popup(token_context_menu(window_id, ctx))
            .popup_width(180.0)
            .anchor_point(ctx.position)
            .on_dismiss(Message::PopOut(
                window_id,
                PopOutMessage::Compose(ComposeMessage::DismissContextMenu),
            ))
            .into()
    } else {
        base.into()
    };

    // Files dragged over the message cover it with the drop target, as in
    // Outlook: dropped anywhere on it, they are attached.
    // Keep the editor at the same widget-tree path throughout the drag.
    let layers = iced::widget::stack![with_context_menu];
    let with_context_menu: Element<'a, Message> = if state.file_hover.is_some() {
        layers.push(file_drop_target()).into()
    } else {
        layers.into()
    };

    if let Some(reason) = state.rejected_file.as_deref() {
        let noop = Message::PopOut(window_id, PopOutMessage::Compose(ComposeMessage::Noop));
        let ok = Message::PopOut(
            window_id,
            PopOutMessage::Compose(ComposeMessage::DismissRejectedFile),
        );
        crate::ui::modal_overlay::modal_overlay(
            with_context_menu,
            crate::ui::dialog::alert_dialog(
                t!("compose.drop_rejected_title"),
                reason,
                vec![crate::ui::dialog::DialogAction::default_action(
                    t!("compose.drop_ok"),
                    ok,
                )],
                None,
            ),
            crate::ui::modal_overlay::ModalSurface::Modal,
            noop,
        )
    } else if let Some(dialog) = super::extras::dialog(window_id, state) {
        crate::ui::modal_overlay::modal_overlay(
            with_context_menu,
            dialog,
            crate::ui::modal_overlay::ModalSurface::Modal,
            Message::PopOut(window_id, PopOutMessage::Compose(ComposeMessage::Noop)),
        )
    } else if state.missing_files_dialog_open {
        use crate::ui::dialog::{DialogAction, alert_dialog};
        let message = |action| Message::PopOut(window_id, PopOutMessage::Compose(action));
        crate::ui::modal_overlay::modal_overlay(
            with_context_menu,
            alert_dialog(
                t!("azur.draft"),
                t!("compose.draft_files_missing"),
                vec![
                    DialogAction::default_action(
                        t!("compose.cancel"),
                        message(ComposeMessage::DismissMissingDraftFiles),
                    ),
                    DialogAction::default_action(
                        t!("compose.continue_without_files"),
                        message(ComposeMessage::AcceptMissingDraftFiles),
                    ),
                ],
                Some(DIALOG_FORM_WIDTH),
            ),
            crate::ui::modal_overlay::ModalSurface::Modal,
            message(ComposeMessage::Noop),
        )
    } else if !state.send_check_warnings.is_empty() {
        let noop = Message::PopOut(window_id, PopOutMessage::Compose(ComposeMessage::Noop));
        crate::ui::modal_overlay::modal_overlay(
            with_context_menu,
            send_check_confirmation(window_id, &state.send_check_warnings),
            crate::ui::modal_overlay::ModalSurface::Modal,
            noop,
        )
    } else if state.discard_confirm_open {
        let noop = Message::PopOut(window_id, PopOutMessage::Compose(ComposeMessage::Noop));
        crate::ui::modal_overlay::modal_overlay(
            with_context_menu,
            discard_confirmation(window_id),
            crate::ui::modal_overlay::ModalSurface::Modal,
            noop,
        )
    } else if state.link_dialog_open {
        let noop = Message::PopOut(window_id, PopOutMessage::Compose(ComposeMessage::Noop));
        crate::ui::modal_overlay::modal_overlay(
            with_context_menu,
            link_dialog(window_id, state),
            crate::ui::modal_overlay::ModalSurface::Modal,
            noop,
        )
    } else if state.save_group_dialog_open {
        let noop = Message::PopOut(window_id, PopOutMessage::Compose(ComposeMessage::Noop));
        crate::ui::modal_overlay::modal_overlay(
            with_context_menu,
            save_as_group_dialog(window_id, state),
            crate::ui::modal_overlay::ModalSurface::Modal,
            noop,
        )
    } else {
        with_context_menu
    }
}

/// What covers the message while files are dragged over it: the theme's
/// blue, a paperclip and "Attach a file" in its middle.
fn file_drop_target<'a>() -> Element<'a, Message> {
    container(
        column![
            icon::paperclip().size(ICON_HERO),
            text(t!("compose.drop_to_attach")).size(TEXT_HEADING),
        ]
        .spacing(SPACE_SM)
        .align_x(Alignment::Center),
    )
    .width(Length::Fill)
    .height(Length::Fill)
    .align_x(Alignment::Center)
    .align_y(Alignment::Center)
    .style(theme::ContainerClass::FileDropTarget.style())
    .into()
}

fn compose_header<'a>(
    window_id: iced::window::Id,
    state: &'a ComposeState,
    signatures: &'a [crate::ui::settings::SignatureEntry],
    can_edit_signature: bool,
) -> Element<'a, Message> {
    // No boxes: each field sits on the header itself and a hairline closes
    // its row, as in Apple Mail and Outlook.
    let field_row = |row: Element<'a, Message>| {
        container(row)
            .height(Length::Shrink.min(COMPOSE_ROW_HEIGHT))
            .align_y(Alignment::Center)
    };
    // A recipient row reports the pointer entering and leaving it, so a
    // dragged bubble knows where it lands, and lights up as the landing row.
    let dragged_from = state.drag.as_ref().map(|drag| drag.source_field);
    let recipient_row = |field: RecipientField, row: Element<'a, Message>| {
        let compose = move |message| Message::PopOut(window_id, PopOutMessage::Compose(message));
        let lands_here =
            dragged_from.is_some_and(|from| from != field) && state.drop_target == Some(field);
        let book = iced::widget::tooltip(
            widgets::nav_icon_button(
                icon::book_user(),
                false,
                compose(ComposeMessage::Extras(super::extras::Event::OpenBook(
                    field,
                ))),
            ),
            text(t!("compose.book.title")).size(TEXT_SM),
            iced::widget::tooltip::Position::Left,
        );
        let mut slot = field_row(
            row![container(row).width(Length::Fill), book]
                .align_y(Alignment::Center)
                .into(),
        )
        .padding(PAD_COMPOSE_FIELD_ROW)
        .width(Length::Fill);
        if lands_here {
            slot = slot.style(theme::ContainerClass::DropTarget.style());
        }
        mouse_area(slot)
            .on_enter(compose(ComposeMessage::RecipientRowEntered(field)))
            .on_exit(compose(ComposeMessage::RecipientRowExited(field)))
    };
    let mut fields = column![].spacing(SPACE_0);

    fields = fields
        .push(field_row(build_from_row(
            window_id,
            state,
            signatures,
            can_edit_signature,
        )))
        .push(widgets::divider())
        .push(recipient_row(
            RecipientField::To,
            build_to_row(window_id, state),
        ));

    if let Some(err) = state.recipients_error.as_deref() {
        // Inline validation error directly under the recipient rows.
        // Indented to line up with the field column (skipping the label
        // gutter) so it visually belongs to the To/Cc/Bcc cluster
        // rather than floating loose at the bottom of the form.
        fields = fields.push(
            row![
                Space::new().width(COMPOSE_LABEL_WIDTH),
                text(err).size(TEXT_SM).style(text::danger),
            ]
            .spacing(SPACE_XS),
        );
    }
    fields = fields.push(widgets::divider());

    // While a bubble is dragged both rows show, so it can be dropped on a
    // row that was hidden.
    if state.show_cc || dragged_from.is_some() {
        fields = fields
            .push(recipient_row(
                RecipientField::Cc,
                build_cc_row(window_id, state),
            ))
            .push(widgets::divider());
    }

    if state.show_bcc || dragged_from.is_some() {
        fields = fields
            .push(recipient_row(
                RecipientField::Bcc,
                build_bcc_row(window_id, state),
            ))
            .push(widgets::divider());
    }

    let subject_input = super::subject::field(window_id, state);
    let subject_row = row![
        container(
            text(t!("compose.subject"))
                .size(TEXT_LG)
                .font(crate::font::text_semibold())
                .style(theme::TextClass::Muted.style())
        )
        .width(COMPOSE_LABEL_WIDTH)
        .align_y(Alignment::Center),
        // The arrow stands for the reply or forward mark, which is sent
        // but not shown.
        widgets::subject_mark(state.subject_kind, ICON_SM),
        subject_input,
        super::extras::importance(window_id, state),
    ]
    .spacing(SPACE_XS)
    .align_y(Alignment::Center);
    // The rule under the header closes the subject row.
    fields = fields.push(field_row(subject_row.into()));

    if let Some(ref status) = state.status {
        fields = fields.push(widgets::divider()).push(
            container(
                text(status.as_str())
                    .size(TEXT_SM)
                    .style(theme::TextClass::Tertiary.style()),
            )
            .padding(PAD_INPUT),
        );
    }

    container(fields)
        .padding(PAD_COMPOSE_HEADER)
        .width(Length::Fill)
        .into()
}

fn build_from_row<'a>(
    window_id: iced::window::Id,
    state: &'a ComposeState,
    signatures: &'a [crate::ui::settings::SignatureEntry],
    can_edit_signature: bool,
) -> Element<'a, Message> {
    let from_picker = from_account_picker(window_id, state, signatures, can_edit_signature);

    let from_label = container(
        text(t!("compose.from"))
            .size(TEXT_LG)
            .font(crate::font::text_semibold())
            .style(theme::TextClass::Muted.style()),
    )
    .width(COMPOSE_LABEL_WIDTH)
    .align_y(Alignment::Center);

    let mut from_row = row![from_label, from_picker]
        .spacing(SPACE_XS)
        .align_y(Alignment::Center)
        .width(Length::Fill);

    if !state.show_cc {
        from_row = from_row.push(
            button(text(t!("compose.cc")).size(TEXT_SM))
                .style(theme::ButtonClass::BareIcon.style())
                .on_press(Message::PopOut(
                    window_id,
                    PopOutMessage::Compose(ComposeMessage::ShowCc),
                ))
                .padding(PAD_INPUT),
        );
    }
    if !state.show_bcc {
        from_row = from_row.push(
            button(text(t!("compose.bcc")).size(TEXT_SM))
                .style(theme::ButtonClass::BareIcon.style())
                .on_press(Message::PopOut(
                    window_id,
                    PopOutMessage::Compose(ComposeMessage::ShowBcc),
                ))
                .padding(PAD_INPUT),
        );
    }

    from_row.into()
}

/// Build the From-account dropdown trigger plus its popover menu.
///
/// Trigger layout: `[ name <email> .... ]  [ account_name ]  [ chevron ]`
/// - name+email is `Length::Fill`, ellipsizes when narrow
/// - account_name is `Length::Shrink`, rendered in a tertiary (muted) color
/// - chevron is fixed
fn from_account_picker<'a>(
    window_id: iced::window::Id,
    state: &'a ComposeState,
    signatures: &'a [crate::ui::settings::SignatureEntry],
    can_edit_signature: bool,
) -> Element<'a, Message> {
    let main_text = match state.from_account.as_ref() {
        Some(a) => match a.display_name.as_deref() {
            Some(n) if !n.is_empty() => format!("{n} <{}>", a.email),
            _ => a.email.clone(),
        },
        None => t!("compose.select_account").into_owned(),
    };
    let account_name = state
        .from_account
        .as_ref()
        .and_then(|a| a.account_name.clone())
        .unwrap_or_default();

    let trigger_row = row![
        container(
            text(main_text)
                .size(TEXT_LG)
                .style(text::base)
                .wrapping(iced::widget::text::Wrapping::None)
                .ellipsis(iced::widget::text::Ellipsis::End)
        )
        .width(Length::Fill)
        .align_y(Alignment::Center),
        container(
            text(account_name)
                .size(TEXT_LG)
                .style(theme::TextClass::Tertiary.style())
        )
        .align_y(Alignment::Center),
        container(
            icon::chevron_down()
                .size(ICON_SM)
                .style(theme::TextClass::Tertiary.style()),
        )
        .align_y(Alignment::Center),
    ]
    .spacing(SPACE_XS)
    .align_y(Alignment::Center);

    let trigger = button(trigger_row)
        .on_press(Message::PopOut(
            window_id,
            PopOutMessage::Compose(ComposeMessage::ToggleFromDropdown),
        ))
        .padding(PAD_INPUT)
        .width(Length::Fill)
        .style(theme::ButtonClass::BareIcon.style());

    if !state.from_dropdown_open {
        return trigger.into();
    }

    let mut items = column![].spacing(SPACE_XXS).width(Length::Fill);
    for account in &state.from_accounts {
        let item_main = match account.display_name.as_deref() {
            Some(n) if !n.is_empty() => format!("{n} <{}>", account.email),
            _ => account.email.clone(),
        };
        let item_meta = account.account_name.clone().unwrap_or_default();
        let is_selected = state.from_account.as_ref().is_some_and(|sender| {
            sender.id == account.id && sender.email.eq_ignore_ascii_case(&account.email)
        });
        let acc = account.clone();
        let item = button(
            row![
                container(
                    text(item_main)
                        .size(TEXT_LG)
                        .style(text::base)
                        .wrapping(iced::widget::text::Wrapping::None)
                        .ellipsis(iced::widget::text::Ellipsis::End)
                )
                .width(Length::Fill)
                .align_y(Alignment::Center),
                container(
                    text(item_meta)
                        .size(TEXT_LG)
                        .style(theme::TextClass::Tertiary.style())
                )
                .align_y(Alignment::Center),
            ]
            .spacing(SPACE_XS)
            .align_y(Alignment::Center),
        )
        .on_press(Message::PopOut(
            window_id,
            PopOutMessage::Compose(ComposeMessage::FromAccountChanged(acc)),
        ))
        .padding(PAD_INPUT)
        .width(Length::Fill)
        .style(
            theme::ButtonClass::Dropdown {
                selected: is_selected,
            }
            .style(),
        );
        items = items.push(item);
    }

    if state.from_account.is_some() {
        items = items
            .push(widgets::divider())
            .push(
                text(t!("settings.tabs.signatures"))
                    .size(TEXT_SM)
                    .style(text::secondary),
            )
            .push(signature_bar(
                window_id,
                state,
                signatures,
                can_edit_signature,
            ));
    }
    let menu = container(iced::widget::scrollable(items).height(Length::Shrink.max(330.)))
        .padding(PAD_DROPDOWN)
        .style(theme::ContainerClass::SelectMenu.style())
        .width(Length::Fill);

    crate::ui::anchored_overlay::anchored_overlay(trigger)
        .popup(menu)
        .on_dismiss(Message::PopOut(
            window_id,
            PopOutMessage::Compose(ComposeMessage::ToggleFromDropdown),
        ))
        .into()
}

fn build_to_row<'a>(window_id: iced::window::Id, state: &'a ComposeState) -> Element<'a, Message> {
    let ac_open = state.autocomplete.active_field == RecipientField::To
        && !state.autocomplete.results.is_empty();
    let autocomplete_dropdown = ac_open.then(|| autocomplete_dropdown(window_id, state));
    build_recipient_row_inner(
        t!("compose.to").into_owned(),
        &state.to,
        state.selected_to_token,
        ac_open,
        autocomplete_dropdown,
        window_id,
        t!("compose.add_recipients").into_owned(),
        ComposeMessage::ToTokenInput,
    )
}

fn build_cc_row<'a>(window_id: iced::window::Id, state: &'a ComposeState) -> Element<'a, Message> {
    let ac_open = state.autocomplete.active_field == RecipientField::Cc
        && !state.autocomplete.results.is_empty();
    let autocomplete_dropdown = ac_open.then(|| autocomplete_dropdown(window_id, state));
    build_recipient_row_inner(
        t!("compose.cc").into_owned(),
        &state.cc,
        state.selected_cc_token,
        ac_open,
        autocomplete_dropdown,
        window_id,
        t!("compose.add_cc").into_owned(),
        ComposeMessage::CcTokenInput,
    )
}

fn build_bcc_row<'a>(window_id: iced::window::Id, state: &'a ComposeState) -> Element<'a, Message> {
    let ac_open = state.autocomplete.active_field == RecipientField::Bcc
        && !state.autocomplete.results.is_empty();
    let autocomplete_dropdown = ac_open.then(|| autocomplete_dropdown(window_id, state));
    build_recipient_row_inner(
        t!("compose.bcc").into_owned(),
        &state.bcc,
        state.selected_bcc_token,
        ac_open,
        autocomplete_dropdown,
        window_id,
        t!("compose.add_bcc").into_owned(),
        ComposeMessage::BccTokenInput,
    )
}

// TODO(refactor): bundle row params (autocomplete + selection state) into a struct.
#[allow(clippy::too_many_arguments)]
fn build_recipient_row_inner<'a>(
    label: String,
    value: &'a TokenInputValue,
    selected: Option<TokenId>,
    autocomplete_open: bool,
    autocomplete_dropdown: Option<Element<'a, Message>>,
    window_id: iced::window::Id,
    placeholder: String,
    wrap: fn(TokenInputMessage) -> ComposeMessage,
) -> Element<'a, Message> {
    let field = token_input::token_input_field(
        &value.tokens,
        &value.text,
        placeholder,
        selected,
        autocomplete_open,
        move |msg| Message::PopOut(window_id, PopOutMessage::Compose(wrap(msg))),
    );

    let mut overlay = crate::ui::anchored_overlay::anchored_overlay(field)
        .outside_clicks_pass()
        .on_dismiss(Message::PopOut(
            window_id,
            PopOutMessage::Compose(ComposeMessage::AutocompleteDismiss),
        ));
    if let Some(dropdown) = autocomplete_dropdown {
        overlay = overlay.popup(dropdown);
    }
    let field: Element<'a, Message> = overlay.into();

    row![
        container(
            text(label)
                .size(TEXT_LG)
                .font(crate::font::text_semibold())
                .style(theme::TextClass::Muted.style())
        )
        .width(COMPOSE_LABEL_WIDTH)
        .align_y(Alignment::Center),
        field,
    ]
    .spacing(SPACE_XS)
    .align_y(Alignment::Center)
    .into()
}

fn formatting_toolbar<'a>(
    window_id: iced::window::Id,
    state: &'a ComposeState,
) -> Element<'a, Message> {
    let compose = move |message| Message::PopOut(window_id, PopOutMessage::Compose(message));
    let mut caret = crate::ui::widgets::CaretContext::of(&state.body);
    caret.format.font.get_or_insert(state.writing_font.family);
    if !matches!(caret.block, Some(rte::BlockKind::Heading(_))) {
        caret
            .format
            .size
            .get_or_insert(rte::TextSize::points(state.writing_font.size));
    }
    let bar = crate::ui::widgets::format_bar(
        &state.format_bar,
        caret,
        |menu| compose(ComposeMessage::ToggleFormatMenu(menu)),
        move |query| compose(ComposeMessage::FormatQuery(query)),
        |action| compose(ComposeMessage::FormatEdit(action)),
        Some(crate::ui::widgets::FontInstall {
            from_file: compose(ComposeMessage::InstallFonts),
            open_manager: compose(ComposeMessage::OpenFontManager),
        }),
    );
    let tool = |glyph: fn() -> iced::widget::Text<'a>, label, message| {
        Tool::icon(glyph, label, compose(message))
    };
    // Bold, italic, underline and strikethrough show whether the text at
    // the caret, or the selection, carries them.
    let style_tool = |glyph: fn() -> iced::widget::Text<'a>, label, message, style: InlineStyle| {
        Tool::toggle(glyph, label, compose(message), caret.style.contains(style))
    };

    use super::extras::{Event, Item};
    use rte::{Action, EditAction};
    let tools = vec![
        (
            Item::Undo,
            tool(
                icon::undo,
                t!("compose.format.undo"),
                ComposeMessage::BodyChanged(Action::Undo),
            ),
        ),
        (
            Item::Redo,
            tool(
                icon::redo,
                t!("compose.format.redo"),
                ComposeMessage::BodyChanged(Action::Redo),
            ),
        ),
        (
            Item::Paste,
            tool(
                icon::clipboard,
                t!("compose.paste"),
                ComposeMessage::BodyPaste,
            ),
        ),
        (Item::Font, bar.font),
        (Item::Size, bar.size),
        (
            Item::Bold,
            style_tool(
                icon::bold,
                t!("compose.format.bold"),
                ComposeMessage::FormatBold,
                InlineStyle::BOLD,
            ),
        ),
        (
            Item::Italic,
            style_tool(
                icon::italic,
                t!("compose.format.italic"),
                ComposeMessage::FormatItalic,
                InlineStyle::ITALIC,
            ),
        ),
        (
            Item::Underline,
            style_tool(
                icon::underline,
                t!("compose.format.underline"),
                ComposeMessage::FormatUnderline,
                InlineStyle::UNDERLINE,
            ),
        ),
        (Item::Color, bar.color),
        (Item::Highlight, bar.highlight),
        (
            Item::List,
            tool(
                icon::list,
                t!("compose.format.bulleted_list"),
                ComposeMessage::FormatList,
            ),
        ),
        (
            Item::Ordered,
            tool(
                icon::list_ordered,
                t!("compose.format.numbered_list"),
                ComposeMessage::FormatOrderedList,
            ),
        ),
        (Item::Alignment, bar.alignment),
        (
            Item::Link,
            tool(
                icon::link,
                t!("compose.format.link"),
                ComposeMessage::FormatLink,
            ),
        ),
        (
            Item::Image,
            tool(
                icon::image,
                t!("compose.format.image"),
                ComposeMessage::InsertImage,
            ),
        ),
        (Item::Emoji, emoji_tool(window_id, state)),
        (
            Item::Painter,
            Tool::toggle(
                icon::paint_roller,
                t!("compose.format.paint"),
                compose(ComposeMessage::Extras(Event::Painter)),
                state.extras.painter.is_some(),
            ),
        ),
        (
            Item::Sup,
            style_tool(
                icon::superscript,
                t!("compose.format.superscript"),
                ComposeMessage::FormatEdit(EditAction::ToggleInlineStyle(InlineStyle::SUPERSCRIPT)),
                InlineStyle::SUPERSCRIPT,
            ),
        ),
        (
            Item::Sub,
            style_tool(
                icon::subscript,
                t!("compose.format.subscript"),
                ComposeMessage::FormatEdit(EditAction::ToggleInlineStyle(InlineStyle::SUBSCRIPT)),
                InlineStyle::SUBSCRIPT,
            ),
        ),
        (
            Item::Quote,
            Tool::toggle(
                icon::text_quote,
                t!("compose.format.quote"),
                compose(ComposeMessage::FormatEdit(EditAction::ToggleQuote)),
                state.body.current_block_attrs().quoted,
            ),
        ),
        (Item::Block, bar.block),
        (
            Item::Strike,
            style_tool(
                icon::strikethrough,
                t!("compose.format.strikethrough"),
                ComposeMessage::FormatStrikethrough,
                InlineStyle::STRIKETHROUGH,
            ),
        ),
        (Item::Line, bar.line_height),
        (Item::Outdent, bar.outdent),
        (Item::Indent, bar.indent),
        (Item::Smaller, bar.smaller),
        (Item::Larger, bar.larger),
        (Item::Table, bar.table),
        (Item::Clear, bar.clear),
        (Item::Translate, translate_tool(window_id, state)),
    ];
    container(super::extras::toolbar(window_id, state, tools))
        .padding(PAD_TOOLBAR)
        .width(Length::Fill)
        .into()
}

/// The translate tool: what was written, or the selection, translated on
/// this Mac. A click translates into the language last picked; a right
/// click opens the menu to pick another, as on a received mail. While a
/// translation runs, the button waits.
fn translate_tool<'a>(window_id: iced::window::Id, state: &'a ComposeState) -> Tool<'a, Message> {
    let compose = move |message| Message::PopOut(window_id, PopOutMessage::Compose(message));
    let toggle = compose(ComposeMessage::ToggleTranslateMenu);
    let tool = Tool::toggle(
        icon::globe,
        t!("compose.format.translate"),
        compose(ComposeMessage::Translate),
        state.translation.is_some(),
    )
    .on_right_press(toggle.clone());
    if !state.translate_menu_open {
        return tool;
    }
    let menu = crate::ui::widgets::language_menu(
        &crate::translate::menu_languages(),
        state
            .reply_language
            .as_deref()
            .map(|code| (code, t!("compose.translate.suggested").into_owned())),
        None,
        move |code| compose(ComposeMessage::TranslateTo(code)),
        compose(ComposeMessage::OpenTranslationLanguages),
    );
    tool.with_menu(menu, Some(SIDEBAR_MIN_WIDTH), toggle)
}

/// The emoji-picker tool, with the picker dropped beneath it when open.
fn emoji_tool<'a>(window_id: iced::window::Id, state: &'a ComposeState) -> Tool<'a, Message> {
    let toggle = Message::PopOut(
        window_id,
        PopOutMessage::Compose(ComposeMessage::ToggleEmojiPicker),
    );
    let tool = Tool::icon(icon::smile, t!("compose.format.emoji"), toggle.clone());
    if !state.emoji_picker_open {
        return tool;
    }

    let picker = crate::ui::widgets::emoji_picker(
        &state.emoji_picker_query,
        state.emoji_picker_category,
        move |emoji| {
            Message::PopOut(
                window_id,
                PopOutMessage::Compose(ComposeMessage::EmojiPickerSelected(emoji.to_string())),
            )
        },
        move |cat| {
            Message::PopOut(
                window_id,
                PopOutMessage::Compose(ComposeMessage::EmojiPickerCategoryChanged(cat)),
            )
        },
        move |q| {
            Message::PopOut(
                window_id,
                PopOutMessage::Compose(ComposeMessage::EmojiPickerSearchChanged(q)),
            )
        },
    );

    tool.with_menu(picker, Some(EMOJI_PICKER_WIDTH), toggle)
}

fn compose_body<'a>(
    window_id: iced::window::Id,
    state: &'a ComposeState,
    answered_attachments: Option<Element<'a, Message>>,
) -> Element<'a, Message> {
    let has_extras = state.signature.is_some() || state.quote.is_some();
    // With a signature or a quote under it, the editor is as tall as its
    // text so the page around both scrolls as one, the way Outlook does.
    let editor_height = if has_extras {
        Length::Shrink.min(COMPOSE_EDITOR_MIN_HEIGHT)
    } else {
        Length::Fill
    };
    let compose = move |msg| Message::PopOut(window_id, PopOutMessage::Compose(msg));
    let editor = rich_text_editor(&state.body)
        .writing_space()
        .on_action(move |action| compose(ComposeMessage::BodyChanged(action)))
        .on_paste_html(move |html| compose(ComposeMessage::BodyPasteHtml(html)))
        .marks(&state.proofread.marks)
        .height(editor_height)
        // Drawn in the font the mail is sent in.
        .mail_font(state.writing_font);
    let editor = mouse_area(editor).on_release(compose(ComposeMessage::Extras(
        super::extras::Event::ApplyPaint,
    )));
    // A right click puts the caret under the pointer, then opens the menu
    // of the text there: the fixes of a marked word, cut, copy and paste.
    // Measured from the editor, it follows the text when the page scrolls.
    let mut editor = crate::ui::anchored_overlay::anchored_overlay(editor)
        .on_right_press_offset(move |offset| compose(ComposeMessage::BodyRightPress(offset)));
    if let Some(menu) = state.proofread.menu.as_ref() {
        editor = editor
            .popup(body_menu(
                window_id,
                menu,
                !state.body.selection.is_collapsed(),
            ))
            .popup_width(BODY_MENU_WIDTH)
            .anchor_offset(menu.offset)
            .on_dismiss(compose(ComposeMessage::DismissBodyMenu));
    }

    // The page card stays put and the text scrolls inside it: a scrolled
    // card would get its rounded corners cut square by the viewport. The
    // inset keeps the scrolled content inside the rounding.
    let page_card = |page: Element<'a, Message>| -> Element<'a, Message> {
        container(
            container(page)
                .width(Length::Fill)
                .height(Length::Fill)
                .padding(SPACE_XXS)
                .style(theme::ContainerClass::EmailBody.style()),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .padding(iced::Padding {
            top: SPACE_XS,
            right: SPACE_SM,
            bottom: SPACE_XS,
            left: SPACE_SM,
        })
        .into()
    };

    if !has_extras {
        return page_card(container(editor).padding(PAD_CONTENT).into());
    }

    let page = theme::ContainerClass::EmailBody;

    // The reply is written in a card of its own, with its signature. Keyed
    // so a signature arriving under the editor gets its own sensor.
    let mut reply = iced::widget::keyed_column(Vec::new()).spacing(SPACE_SM);
    reply = reply.push(None, Element::from(editor));
    if let Some(signature) = state.signature.as_ref() {
        let which = ComposePreview::Signature;
        reply = reply.push(
            Some(which),
            crate::ui::mail_body::view(
                Some(&signature.preview),
                Some(signature.text.as_str()),
                move |width| compose(ComposeMessage::PreviewResized(which, width)),
                move |url| compose(ComposeMessage::PreviewLinkClicked(url)),
                compose(ComposeMessage::PreviewShowRemote(which)),
            ),
        );
    }
    let mut cards = column![widgets::message_card_frame(
        container(container(reply).padding(PAD_HTML_BODY))
            .width(Length::Fill)
            .style(page.style())
            .into(),
    )]
    .spacing(CONVERSATION_GAP);

    // The message answered, and each one it quotes, in cards of their own
    // under the reply, as the conversation shows them. They are sent with
    // the reply as they were received: what was said cannot be rewritten.
    if let Some(quote) = state.quote.as_ref() {
        cards = quote_cards(cards, quote, page, compose, answered_attachments);
    }

    iced::widget::scrollable(cards.padding(iced::Padding {
        top: SPACE_XS,
        right: SPACE_SM,
        bottom: SPACE_XS,
        left: SPACE_SM,
    }))
    .direction(iced::widget::scrollable::Direction::Vertical(
        iced::widget::scrollable::Scrollbar::hidden(),
    ))
    .width(Length::Fill)
    .height(Length::Fill)
    .into()
}

/// The quoted original of a reply as cards pushed under `cards`: the
/// message answered, then the earlier ones it quotes.
fn quote_cards<'a>(
    mut cards: iced::widget::Column<'a, Message>,
    quote: &'a HtmlBlock,
    page: theme::ContainerClass,
    compose: impl Fn(ComposeMessage) -> Message + Copy + 'a,
    answered_attachments: Option<Element<'a, Message>>,
) -> iced::widget::Column<'a, Message> {
    use widgets::QuotedSender;

    let which = ComposePreview::Quote;
    // Read-only, but read like any message: its text can be selected and
    // copied, and its links have their menu.
    let quoted = crate::ui::mail_body::view_with_link_menu(
        Some(&quote.preview),
        Some(quote.text.as_str()),
        &[],
        move |width| compose(ComposeMessage::PreviewResized(which, width)),
        move |action| compose(ComposeMessage::PreviewLink(action)),
        move |action| compose(ComposeMessage::PreviewSelect(action)),
        compose(ComposeMessage::PreviewShowRemote(which)),
    );
    let write = move |address| {
        compose(ComposeMessage::PreviewLink(
            crate::ui::mail_body::LinkAction::Compose(address),
        ))
    };
    cards = cards.push(widgets::quoted_message_card(
        quoted.message_header.map(QuotedSender::from_header),
        answered_attachments,
        quoted.message,
        page,
        None,
        &write,
        None,
    ));
    for earlier in quoted.quoted {
        cards = cards.push(widgets::quoted_message_card(
            earlier.header.map(QuotedSender::from_header),
            None,
            earlier.body,
            page,
            None,
            &write,
            None,
        ));
    }
    cards
}

pub(crate) fn compose_actions<'a>(
    window_id: iced::window::Id,
    state: &'a ComposeState,
    centered: bool,
) -> Element<'a, Message> {
    iced::widget::responsive(move |size| action_row(window_id, state, size.width, centered))
        .height(Length::Shrink)
        .into()
}

fn signature_bar<'a>(
    id: iced::window::Id,
    state: &'a ComposeState,
    signatures: &'a [crate::ui::settings::SignatureEntry],
    can_edit: bool,
) -> Element<'a, Message> {
    use crate::studio::surface::tr;
    if state.from_account.is_none() {
        return container(text(t!("compose.select_account")).size(TEXT_LG))
            .padding(PAD_TOOLBAR)
            .width(Length::Fill)
            .into();
    }
    let action = |label: &'a str, event, selected| {
        button(text(label).size(TEXT_LG))
            .padding(PAD_BUTTON)
            .style(theme::ButtonClass::Chip { active: selected }.style())
            .on_press(Message::PopOut(id, PopOutMessage::Compose(event)))
    };
    let mut choices = iced::widget::row![
        action(
            tr("Automatic", "Automatique"),
            ComposeMessage::AutoSignature,
            !state.manual_signature
        ),
        action(
            tr("None", "Aucune"),
            ComposeMessage::PickSignature(None),
            state.manual_signature && state.signature.is_none()
        )
    ]
    .spacing(SPACE_XXS);
    for entry in signatures.iter().filter(|s| {
        state
            .from_account
            .as_ref()
            .is_some_and(|a| a.id == s.account_id)
    }) {
        choices = choices.push(action(
            &entry.name,
            ComposeMessage::PickSignature(Some(entry.id.clone())),
            state.active_signature_id.as_ref() == Some(&entry.id),
        ));
    }
    if can_edit {
        choices = choices.push(action(
            tr("Edit", "Modifier"),
            ComposeMessage::EditSignature,
            false,
        ));
    }
    container(choices.wrap())
        .padding(PAD_TOOLBAR)
        .width(Length::Fill)
        .into()
}

fn action_row<'a>(
    window_id: iced::window::Id,
    state: &'a ComposeState,
    width: f32,
    centered: bool,
) -> Element<'a, Message> {
    use iced::widget::tooltip;
    let full = width >= COMPOSE_FOOTER_ALL_LABELS;
    let regular = width >= COMPOSE_FOOTER_MAIN_LABELS;
    let narrow = width < COMPOSE_FOOTER_COMPACT;
    let message = |action| Message::PopOut(window_id, PopOutMessage::Compose(action));
    let tool = |glyph: iced::widget::Text<'a>,
                label: std::borrow::Cow<'static, str>,
                visible: bool,
                active: bool,
                action: ComposeMessage|
     -> Element<'a, Message> {
        let style = if active {
            theme::ButtonClass::Chip { active: true }
        } else {
            theme::ButtonClass::Action
        };
        let icon = glyph.size(ICON_LG);
        if visible {
            button(
                row![icon, text(label).size(TEXT_LG)]
                    .spacing(SPACE_XXS)
                    .align_y(Alignment::Center),
            )
            .style(style.style())
            .on_press(message(action))
            .padding(iced::Padding {
                left: PAD_ICON_BTN.left,
                right: PAD_ICON_BTN.right,
                ..PAD_BUTTON
            })
            .into()
        } else {
            let padding = if narrow {
                iced::Padding::from(SPACE_XXS)
            } else {
                PAD_ICON_BTN
            };
            tooltip(
                button(icon)
                    .style(style.style())
                    .on_press(message(action))
                    .padding(padding),
                container(
                    text(label)
                        .size(TEXT_SM)
                        .style(theme::TextClass::OnPrimary.style()),
                )
                .padding(PAD_BADGE)
                .style(theme::ContainerClass::Floating.style()),
                tooltip::Position::Top,
            )
            .into()
        }
    };
    let discard =
        if state.has_user_content() || !state.attachments.is_empty() || !state.subject.is_empty() {
            ComposeMessage::ToggleDiscardConfirm
        } else {
            ComposeMessage::Discard
        };
    let schedule = tool(
        icon::clock(),
        t!("compose.schedule.button"),
        regular,
        state.schedule_menu_open,
        ComposeMessage::ToggleScheduleMenu,
    );
    let send = button(
        row![
            icon::send().size(ICON_LG).color(theme::ON_AVATAR),
            text(t!("compose.send"))
                .size(TEXT_LG)
                .color(theme::ON_AVATAR),
        ]
        .spacing(SPACE_XXS)
        .align_y(Alignment::Center),
    )
    .style(theme::ButtonClass::Primary.style())
    .on_press_maybe(
        state
            .can_request_send()
            .then(|| message(ComposeMessage::Send)),
    )
    .padding(if narrow { PAD_ICON_BTN } else { PAD_BUTTON });
    let shortcut = if cfg!(target_os = "macos") {
        "⌘ ↩"
    } else {
        "Ctrl + ↩"
    };
    let mut actions = row![
        schedule,
        (state.archive_target().is_some() && state.can_request_send()).then(|| tool(
            icon::archive(),
            t!("compose.send_archive"),
            full && width >= COMPOSE_FOOTER_ALL_LABELS + 2.0 * SPACE_XXXL,
            false,
            ComposeMessage::SendAndArchive
        )),
        Space::new().width(SPACE_XS),
        tool(
            icon::paperclip(),
            t!("compose.attach"),
            regular,
            false,
            ComposeMessage::AttachFiles
        ),
        tool(
            icon::download(),
            t!("compose.save"),
            regular || width >= COMPOSE_TEMPLATE_LABELS,
            false,
            ComposeMessage::SaveDraftNow
        ),
        tool(
            icon::eye(),
            t!("compose.read_receipt"),
            full,
            state.request_read_receipt,
            ComposeMessage::ToggleReadReceipt
        ),
    ]
    .align_y(Alignment::Center);
    if state.ai_enabled {
        actions = actions.push(tool(
            icon::sparkles(),
            t!("compose.ai.button"),
            full,
            state.ai_menu_open,
            ComposeMessage::ToggleAiMenu,
        ));
    }
    actions = actions.push(tool(
        icon::trash(),
        t!("compose.discard"),
        regular,
        false,
        discard,
    ));
    if state.inline {
        actions = actions.push(tool(
            icon::external_link(),
            t!("compose.pop_out"),
            full,
            false,
            ComposeMessage::PopOut,
        ));
    }
    let group = container(actions.push(tooltip(
        send,
        text(shortcut).size(TEXT_SM),
        tooltip::Position::Bottom,
    )))
    .width(Length::Fill);
    if centered {
        group.align_x(Alignment::Center).into()
    } else {
        group
            .padding(iced::Padding {
                top: PAD_CONTENT.top,
                right: if narrow { SPACE_XS } else { PAD_CONTENT.right },
                bottom: PAD_CONTENT.bottom,
                left: PAD_CONTENT.left - PAD_BUTTON.left,
            })
            .into()
    }
}

fn ai_rewrite_bar<'a>(
    window_id: iced::window::Id,
    state: &'a ComposeState,
) -> Element<'a, Message> {
    let actions: [(service_api::AiTransformKind, String); 3] = [
        (
            service_api::AiTransformKind::Improve,
            t!("compose.ai.improve").into_owned(),
        ),
        (
            service_api::AiTransformKind::Shorten,
            t!("compose.ai.shorten").into_owned(),
        ),
        (
            service_api::AiTransformKind::Formalize,
            t!("compose.ai.formalize").into_owned(),
        ),
    ];

    let mut controls = row![icon::sparkles().size(ICON_MD)]
        .spacing(SPACE_XS)
        .align_y(Alignment::Center);
    for (kind, label) in actions {
        controls = controls.push(
            button(text(label).size(TEXT_SM))
                .style(theme::ButtonClass::Secondary.style())
                .padding(PAD_BADGE)
                .on_press_maybe(if state.ai_busy {
                    None
                } else {
                    Some(Message::PopOut(
                        window_id,
                        PopOutMessage::Compose(ComposeMessage::RunAiTransform(kind)),
                    ))
                }),
        );
    }
    if state.ai_busy {
        controls = controls.push(
            text(t!("compose.ai.working"))
                .size(TEXT_SM)
                .style(theme::TextClass::Tertiary.style()),
        );
    }

    let mut bar = column![controls].spacing(SPACE_XXS).width(Length::Fill);
    if let Some(err) = &state.ai_error {
        bar = bar.push(text(err.as_str()).size(TEXT_SM).style(text::danger));
    }

    container(bar)
        .padding([SPACE_XS, PAD_CONTENT.right])
        .width(Length::Fill)
        .into()
}

fn schedule_picker_bar<'a>(
    window_id: iced::window::Id,
    state: &'a ComposeState,
) -> Element<'a, Message> {
    let mut presets = row![].spacing(SPACE_XS).align_y(Alignment::Center);
    for preset in super::schedule::SchedulePreset::ALL {
        let label = t!(preset.i18n_key()).into_owned();
        presets = presets.push(
            button(text(label).size(TEXT_SM))
                .style(theme::ButtonClass::Secondary.style())
                .padding(PAD_BADGE)
                .on_press(Message::PopOut(
                    window_id,
                    PopOutMessage::Compose(ComposeMessage::SchedulePresetSelected(preset)),
                )),
        );
    }

    let custom_input = text_input("YYYY-MM-DD HH:MM", &state.schedule_custom_input)
        .on_input(move |val| {
            Message::PopOut(
                window_id,
                PopOutMessage::Compose(ComposeMessage::ScheduleCustomInputChanged(val)),
            )
        })
        .on_submit(Message::PopOut(
            window_id,
            PopOutMessage::Compose(ComposeMessage::ScheduleCustomSubmit),
        ))
        .size(TEXT_SM)
        .padding(PAD_INPUT)
        .width(Length::Fixed(160.0));

    let confirm_btn = button(
        text(t!("compose.schedule.confirm"))
            .size(TEXT_SM)
            .color(theme::ON_AVATAR),
    )
    .style(theme::ButtonClass::Primary.style())
    .padding(PAD_BADGE)
    .on_press(Message::PopOut(
        window_id,
        PopOutMessage::Compose(ComposeMessage::ScheduleCustomSubmit),
    ));

    let custom_row = row![
        text(t!("compose.schedule.custom_label"))
            .size(TEXT_SM)
            .style(text::secondary),
        custom_input,
        confirm_btn,
    ]
    .spacing(SPACE_XS)
    .align_y(Alignment::Center);

    let mut bar = column![presets, custom_row].spacing(SPACE_XS);
    if let Some(ref err) = state.schedule_error {
        bar = bar.push(text(err).size(TEXT_SM).style(text::danger));
    }

    container(bar)
        .padding(PAD_CONTENT)
        .width(Length::Fill)
        .into()
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn reply_recipient_editing() {
    use super::{ComposeMode, ReplySource, update_compose};
    use iced::advanced::{Layout, clipboard, layout, mouse, renderer, shell, widget};
    use iced::{Event, Point, Rectangle, Renderer, Size, keyboard};

    let renderer =
        <Renderer as renderer::Headless>::new(renderer::Settings::default(), Some("wgpu"))
            .await
            .expect("headless renderer");
    let mut reply = ComposeState::new_reply(
        &[],
        &ComposeMode::Reply {
            original_subject: "Meeting".into(),
        },
        &ReplySource {
            from_address: Some("first@example.org"),
            ..Default::default()
        },
    );
    reply.inline = true;
    reply.show_cc = true;
    reply.show_bcc = true;
    let id = iced::window::Id::unique();
    let bounds = Rectangle::with_size(Size::new(900., 800.));
    let mut tree = widget::Tree::empty();
    let mut dispatch = |reply: &mut ComposeState, events: &[Event], position: Point| {
        let mut copied = None;
        let mut copied_token = None;
        let mut bus = shell::Bus::new();
        {
            let mut view = view_compose_window(id, reply, None, &[], false, true);
            tree.diff(view.as_widget_mut());
            view.as_widget_mut().layout(
                &mut tree,
                &renderer,
                &layout::Limits::new(Size::ZERO, bounds.size()),
            );
            for event in events {
                let layout = Layout::new(tree.size);
                let mut shell =
                    shell::Shell::new(&iced::window::Headless, shell::Waker::noop(), &mut bus);
                view.as_widget_mut().update(
                    &mut tree,
                    event,
                    layout,
                    mouse::Cursor::Available(position),
                    &renderer,
                    &mut shell,
                    &bounds,
                );
                if let Some((_, clipboard::Content::Text(text))) =
                    shell.clipboard_mut().write.take()
                {
                    copied = Some(text);
                }
            }
        }
        for (message, _) in bus.drain() {
            if let Message::PopOut(_, PopOutMessage::Compose(action)) = message {
                if let ComposeMessage::ToTokenInput(TokenInputMessage::CopyToken(id)) = &action {
                    copied_token = Some(*id);
                }
                update_compose(reply, action);
            }
        }
        (copied, copied_token)
    };
    let click = Event::Mouse(mouse::Event::ButtonPressed {
        button: mouse::Button::Left,
        modifiers: Default::default(),
    });
    let key = |key: keyboard::Key, modifiers| {
        Event::Keyboard(keyboard::Event::KeyPressed {
            modified_key: key.clone(),
            key,
            physical_key: keyboard::key::Physical::Code(keyboard::key::Code::KeyA),
            location: keyboard::Location::Standard,
            modifiers,
            text: None,
            repeat: false,
        })
    };
    let shortcut = |letter: &str| {
        key(
            keyboard::Key::Character(letter.into()),
            keyboard::Modifiers::COMMAND,
        )
    };
    let paste = |text: &str| {
        Event::Clipboard(clipboard::Event::Read(Ok(clipboard::Content::Text(
            text.into(),
        )
        .into())))
    };
    let cc = Point::new(220., 104.);
    let to = Point::new(115., 62.);
    let bcc = Point::new(220., 146.);
    let letter = |text: &str| {
        key(
            keyboard::Key::Character(text.into()),
            keyboard::Modifiers::NONE,
        )
    };
    dispatch(&mut reply, &[click.clone(), letter("a"), letter("b")], cc);
    let mut input = |reply: &mut ComposeState, event: Event, position: Point| {
        dispatch(reply, &[event], position)
    };
    assert_eq!(reply.cc.text, "ab");
    assert!(!reply.body.is_focused());
    input(&mut reply, shortcut("a"), cc);
    assert_eq!(
        input(&mut reply, shortcut("c"), cc).0.as_deref(),
        Some("ab")
    );
    input(&mut reply, click.clone(), to);
    let original = reply.to.tokens[0].id;
    assert_eq!(reply.selected_to_token, Some(original));
    assert_eq!(input(&mut reply, shortcut("c"), to).1, Some(original));
    input(
        &mut reply,
        key(
            keyboard::Key::Named(keyboard::key::Named::Backspace),
            keyboard::Modifiers::NONE,
        ),
        to,
    );
    assert!(reply.to.tokens.is_empty());
    input(&mut reply, shortcut("v"), to);
    input(&mut reply, paste("next@example.org"), to);
    assert_eq!(reply.to.tokens[0].email, "next@example.org");

    input(&mut reply, shortcut("a"), to);
    input(&mut reply, shortcut("v"), to);
    input(&mut reply, paste("another@example.org"), to);
    assert_eq!(reply.to.tokens.len(), 2);
    assert_eq!(reply.to.tokens[0].email, "next@example.org");
    assert_eq!(reply.to.tokens[1].email, "another@example.org");
    assert!(reply.selected_to_token.is_none());
    input(&mut reply, letter("z"), to);
    assert_eq!(reply.to.tokens.len(), 2);
    input(&mut reply, shortcut("v"), to);
    input(&mut reply, paste("@example.org"), to);
    assert_eq!(reply.to.text, "z@example.org");

    // A clipboard read completing after a change of focus must be ignored.
    input(&mut reply, shortcut("v"), to);
    input(&mut reply, click.clone(), bcc);
    input(&mut reply, paste("late@example.org"), bcc);
    input(
        &mut reply,
        Event::InputMethod(iced::advanced::input_method::Event::Commit("zoé".into())),
        bcc,
    );
    assert_eq!(reply.bcc.text, "zoé");
    assert!(reply.bcc.tokens.is_empty());
    assert_eq!(reply.to.tokens.len(), 3);
    assert_eq!(reply.cc.text, "ab");
    assert_eq!(reply.to.text, "");
    assert_eq!(reply.to.tokens[2].email, "z@example.org");
    input(&mut reply, shortcut("a"), bcc);
    assert_eq!(
        input(&mut reply, shortcut("x"), bcc).0.as_deref(),
        Some("zoé")
    );
    assert!(reply.bcc.text.is_empty());
    let token_id = reply.to.tokens[0].id;
    reply.selected_to_token = Some(token_id);
    update_compose(
        &mut reply,
        ComposeMessage::ContextMenuCut {
            field: RecipientField::To,
            token_id,
        },
    );
    assert!(reply.selected_to_token.is_none());
    assert_eq!(reply.to.tokens.len(), 2);
    assert!(!reply.to.tokens.iter().any(|token| token.id == token_id));

    dispatch(&mut reply, &[click, letter("j"), letter("o")], to);
    assert_eq!(reply.to.tokens.len(), 2);
    assert_eq!(reply.to.tokens[0].email, "another@example.org");
    assert_eq!(reply.to.text, "jo");
}
