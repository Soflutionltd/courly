use iced::widget::{button, column, container, row, scrollable, text, text_input};
use iced::{Alignment, Element, Length};
use rust_i18n::t;

use crate::Message;
use crate::font;
use crate::icon;
use crate::ui::dialog::{DialogAction, alert_dialog, form_dialog};
use crate::ui::layout::*;
use crate::ui::{theme, widgets};

use crate::pop_out::PopOutMessage;

use super::messages::ComposeMessage;
use super::state::ComposeState;
use super::types::{
    BccNudgeBanner, BulkPasteBanner, ContextMenuKind, RecipientField, TokenContextMenuState,
};

pub(super) fn bcc_nudge_banner<'a>(
    window_id: iced::window::Id,
    nudge: &BccNudgeBanner,
) -> Element<'a, Message> {
    let tid = nudge.token_id;
    let label = format!(
        "\u{2139} {}",
        t!("compose.bcc_nudge", name = nudge.group_name)
    );

    let move_btn = button(
        text(t!("compose.move"))
            .size(TEXT_SM)
            .font(font::text_semibold()),
    )
    .on_press(Message::PopOut(
        window_id,
        PopOutMessage::Compose(ComposeMessage::BccNudgeAccept(tid)),
    ))
    .padding(PAD_ICON_BTN)
    .style(theme::ButtonClass::Primary.style());

    let dismiss_btn = button(text(t!("compose.dismiss")).size(TEXT_SM))
        .on_press(Message::PopOut(
            window_id,
            PopOutMessage::Compose(ComposeMessage::BccNudgeDismiss(tid)),
        ))
        .padding(PAD_ICON_BTN)
        .style(theme::ButtonClass::Ghost.style());

    container(
        row![
            text(label).size(TEXT_SM).width(Length::Fill),
            move_btn,
            dismiss_btn,
        ]
        .spacing(SPACE_XS)
        .align_y(Alignment::Center),
    )
    .padding(PAD_CONTENT)
    .width(Length::Fill)
    .style(theme::ContainerClass::Elevated.style())
    .into()
}

pub(super) fn bulk_paste_banner_view<'a>(
    window_id: iced::window::Id,
    banner: &BulkPasteBanner,
) -> Element<'a, Message> {
    let label = format!(
        "\u{2139} {}",
        t!("compose.bulk_paste", count = banner.count)
    );

    let save_btn = button(text(t!("compose.save_as_group")).size(TEXT_SM))
        .on_press(Message::PopOut(
            window_id,
            PopOutMessage::Compose(ComposeMessage::BulkPasteSaveAsGroup),
        ))
        .padding(PAD_ICON_BTN)
        .style(theme::ButtonClass::Primary.style());

    let dismiss_btn = button(text(t!("compose.dismiss")).size(TEXT_SM))
        .on_press(Message::PopOut(
            window_id,
            PopOutMessage::Compose(ComposeMessage::BulkPasteDismiss),
        ))
        .padding(PAD_ICON_BTN)
        .style(theme::ButtonClass::Ghost.style());

    container(
        row![
            text(label).size(TEXT_SM).width(Length::Fill),
            save_btn,
            dismiss_btn,
        ]
        .spacing(SPACE_XS)
        .align_y(Alignment::Center),
    )
    .padding(PAD_CONTENT)
    .width(Length::Fill)
    .style(theme::ContainerClass::Elevated.style())
    .into()
}

pub(super) fn save_as_group_dialog<'a>(
    window_id: iced::window::Id,
    state: &'a ComposeState,
) -> Element<'a, Message> {
    let count = state.bulk_paste_banner.as_ref().map_or(0, |b| b.count);

    let name_input = text_input(t!("compose.group_name"), &state.save_group_name)
        .on_input(move |s| {
            Message::PopOut(
                window_id,
                PopOutMessage::Compose(ComposeMessage::GroupSaveNameChanged(s)),
            )
        })
        .on_submit(Message::PopOut(
            window_id,
            PopOutMessage::Compose(ComposeMessage::GroupSaveConfirm),
        ))
        .size(TEXT_MD)
        .padding(PAD_INPUT);

    let mut body = column![
        text(t!("compose.group_save_summary", count = count))
            .size(TEXT_MD)
            .style(text::secondary),
        column![
            text(t!("compose.group_name"))
                .size(TEXT_SM)
                .style(text::secondary),
            name_input,
        ]
        .spacing(SPACE_XXS),
    ]
    .spacing(SPACE_SM);

    if let Some(ref err) = state.save_group_error {
        body = body.push(text(err.as_str()).size(TEXT_SM).style(text::danger));
    }

    let save_disabled = state.save_group_name.trim().is_empty() || state.save_group_in_flight;
    let save_label = if state.save_group_in_flight {
        t!("compose.saving")
    } else {
        t!("compose.save")
    };

    form_dialog(
        t!("compose.save_as_contact_group"),
        body,
        vec![
            DialogAction::default_action(
                t!("compose.cancel"),
                Message::PopOut(
                    window_id,
                    PopOutMessage::Compose(ComposeMessage::GroupSaveCancel),
                ),
            ),
            DialogAction::suggested(
                save_label,
                Message::PopOut(
                    window_id,
                    PopOutMessage::Compose(ComposeMessage::GroupSaveConfirm),
                ),
            )
            .disabled_when(save_disabled),
        ],
        None,
    )
}

pub(super) fn token_context_menu<'a>(
    window_id: iced::window::Id,
    ctx: &TokenContextMenuState,
) -> Element<'a, Message> {
    let mk = |label: String, msg: ComposeMessage| {
        button(
            container(text(label).size(TEXT_MD).style(text::base))
                .width(Length::Fill)
                .align_y(Alignment::Center),
        )
        .on_press(Message::PopOut(window_id, PopOutMessage::Compose(msg)))
        .padding(PAD_NAV_ITEM)
        .height(DROPDOWN_ITEM_HEIGHT)
        .style(theme::ButtonClass::Dropdown { selected: false }.style())
        .width(Length::Fill)
    };

    let field = ctx.field;
    let mut items = column![].spacing(SPACE_XXS);

    match ctx.kind {
        ContextMenuKind::Token { token_id, is_group } => {
            items = items.push(mk(
                t!("compose.cut").into_owned(),
                ComposeMessage::ContextMenuCut { field, token_id },
            ));
            items = items.push(mk(
                t!("compose.copy").into_owned(),
                ComposeMessage::ContextMenuCopy { field, token_id },
            ));
            items = items.push(mk(
                t!("compose.paste").into_owned(),
                ComposeMessage::ContextMenuPaste { field },
            ));
            items = items.push(mk(
                t!("compose.delete").into_owned(),
                ComposeMessage::ContextMenuDelete { field, token_id },
            ));
            if is_group {
                items = items.push(mk(
                    t!("compose.expand_group").into_owned(),
                    ComposeMessage::ContextMenuExpandGroup { field, token_id },
                ));
            }
            if field != RecipientField::To {
                items = items.push(mk(
                    t!("compose.move_to_to").into_owned(),
                    ComposeMessage::ContextMenuMoveTo {
                        token_id,
                        from: field,
                        to_field: RecipientField::To,
                    },
                ));
            }
            if field != RecipientField::Cc {
                items = items.push(mk(
                    t!("compose.move_to_cc").into_owned(),
                    ComposeMessage::ContextMenuMoveTo {
                        token_id,
                        from: field,
                        to_field: RecipientField::Cc,
                    },
                ));
            }
            if field != RecipientField::Bcc {
                items = items.push(mk(
                    t!("compose.move_to_bcc").into_owned(),
                    ComposeMessage::ContextMenuMoveTo {
                        token_id,
                        from: field,
                        to_field: RecipientField::Bcc,
                    },
                ));
            }
        }
        ContextMenuKind::Field => {
            items = items.push(mk(
                t!("compose.paste").into_owned(),
                ComposeMessage::ContextMenuPaste { field },
            ));
        }
    }

    container(items.width(Length::Fill))
        .padding(PAD_DROPDOWN)
        .style(theme::ContainerClass::SelectMenu.style())
        .width(180.0)
        .into()
}

pub(super) fn send_check_confirmation<'a>(
    window_id: iced::window::Id,
    warnings: &[crate::send_check::SendWarning],
) -> Element<'a, Message> {
    let body = warnings
        .iter()
        .map(|warning| match warning {
            crate::send_check::SendWarning::RecentlySent => {
                t!("compose.recently_sent").into_owned()
            }
            crate::send_check::SendWarning::DeliveryUncertain => {
                t!("compose.uncertain").into_owned()
            }
            crate::send_check::SendWarning::MissingAttachment => {
                t!("compose.send_check_missing_attachment").into_owned()
            }
            crate::send_check::SendWarning::EmptySubject => {
                t!("compose.send_check_empty_subject").into_owned()
            }
        })
        .collect::<Vec<_>>()
        .join("\n\n");

    let send_anyway_msg = Message::PopOut(
        window_id,
        PopOutMessage::Compose(ComposeMessage::ConfirmSendAnyway),
    );
    let back_msg = Message::PopOut(
        window_id,
        PopOutMessage::Compose(ComposeMessage::DismissSendCheck),
    );
    alert_dialog(
        t!("compose.send_check_title"),
        body,
        vec![
            DialogAction::default_action(t!("compose.send_check_send_anyway"), send_anyway_msg),
            DialogAction::suggested(t!("compose.send_check_back"), back_msg),
        ],
        None,
    )
}

/// Width of the menu of the text being written.
pub(super) const BODY_MENU_WIDTH: f32 = 240.0;

/// The menu of the text being written: on a marked word, the explanation of
/// a grammar mistake, the fixes, Ignore and Add to dictionary; then Cut,
/// Copy and Paste, the first two only with text selected.
pub(super) fn body_menu<'a>(
    window_id: iced::window::Id,
    menu: &super::proofread::BodyMenu,
    has_selection: bool,
) -> Element<'a, Message> {
    let mk = |label: String, msg: Option<ComposeMessage>, strong: bool| {
        let label = text(label).size(TEXT_MD).style(text::base);
        let label = if strong {
            label.font(font::text_semibold())
        } else {
            label
        };
        button(
            container(label)
                .width(Length::Fill)
                .align_y(Alignment::Center),
        )
        .on_press_maybe(msg.map(|msg| Message::PopOut(window_id, PopOutMessage::Compose(msg))))
        .padding(PAD_NAV_ITEM)
        .height(DROPDOWN_ITEM_HEIGHT)
        .style(theme::ButtonClass::Dropdown { selected: false }.style())
        .width(Length::Fill)
    };

    let mut items = column![].spacing(SPACE_XXS);
    if let Some(marked) = menu.issue.as_ref() {
        let issue = &marked.issue;
        if issue.kind == proofread::IssueKind::Grammar && !issue.message.is_empty() {
            items = items.push(
                container(
                    text(issue.message.clone())
                        .size(TEXT_SM)
                        .style(theme::TextClass::Tertiary.style()),
                )
                .padding(PAD_NAV_ITEM)
                .width(Length::Fill),
            );
        }
        if issue.replacements.is_empty() {
            items = items.push(mk(
                t!("compose.proofread.no_suggestion").into_owned(),
                None,
                false,
            ));
        }
        for replacement in &issue.replacements {
            items = items.push(mk(
                replacement.clone(),
                Some(ComposeMessage::ProofreadReplace(replacement.clone())),
                true,
            ));
        }
        items = items.push(mk(
            t!("compose.proofread.ignore").into_owned(),
            Some(ComposeMessage::ProofreadIgnore),
            false,
        ));
        if issue.kind == proofread::IssueKind::Spelling {
            items = items.push(mk(
                t!("compose.proofread.learn").into_owned(),
                Some(ComposeMessage::ProofreadLearn),
                false,
            ));
        }
        items = items.push(widgets::divider());
    }
    items = items.push(mk(
        t!("compose.cut").into_owned(),
        has_selection.then_some(ComposeMessage::BodyCut),
        false,
    ));
    items = items.push(mk(
        t!("compose.copy").into_owned(),
        has_selection.then_some(ComposeMessage::BodyCopy),
        false,
    ));
    items = items.push(mk(
        t!("compose.paste").into_owned(),
        Some(ComposeMessage::BodyPaste),
        false,
    ));

    container(items.width(Length::Fill))
        .padding(PAD_DROPDOWN)
        .style(theme::ContainerClass::SelectMenu.style())
        .width(BODY_MENU_WIDTH)
        .into()
}

pub(super) fn discard_confirmation<'a>(window_id: iced::window::Id) -> Element<'a, Message> {
    let cancel_msg = Message::PopOut(
        window_id,
        PopOutMessage::Compose(ComposeMessage::ToggleDiscardConfirm),
    );
    let discard_msg = Message::PopOut(window_id, PopOutMessage::Compose(ComposeMessage::Discard));
    alert_dialog(
        t!("compose.discard_title"),
        t!("compose.discard_body"),
        vec![
            DialogAction::default_action(t!("compose.keep_editing"), cancel_msg),
            DialogAction::destructive(t!("compose.discard"), discard_msg),
        ],
        None,
    )
}

pub(super) fn attachment_list<'a>(
    window_id: iced::window::Id,
    state: &'a ComposeState,
) -> Element<'a, Message> {
    let mut items = column![].spacing(SPACE_XXS);

    if state.pending_drops > 0 {
        let preparing = row![
            icon::paperclip().size(ICON_SM).style(text::secondary),
            text(t!("compose.preparing_attachments"))
                .size(TEXT_SM)
                .style(text::secondary),
        ]
        .spacing(SPACE_XS)
        .align_y(Alignment::Center);
        items = items.push(preparing);
    }

    let (photo_count, orig_bytes, shrunk_bytes) = state.shrinkable_photo_summary();
    if photo_count > 0 {
        let orig_label = super::photo_shrink::format_size_short(orig_bytes);
        let summary_text = if state.shrink_photos && shrunk_bytes < orig_bytes {
            let new_label = super::photo_shrink::format_size_short(shrunk_bytes);
            t!(
                "compose.shrink_photos_on",
                count = photo_count,
                before = orig_label,
                after = new_label
            )
            .into_owned()
        } else {
            t!(
                "compose.shrink_photos_off",
                count = photo_count,
                size = orig_label
            )
            .into_owned()
        };
        let toggle_icon = if state.shrink_photos {
            icon::check().size(ICON_SM).style(text::primary)
        } else {
            icon::image().size(ICON_SM).style(text::secondary)
        };
        let shrink_btn = button(
            row![toggle_icon, text(summary_text).size(TEXT_SM),]
                .spacing(SPACE_XS)
                .align_y(Alignment::Center),
        )
        .on_press(Message::PopOut(
            window_id,
            PopOutMessage::Compose(ComposeMessage::ToggleShrinkPhotos),
        ))
        .padding(PAD_BADGE)
        .style(
            theme::ButtonClass::ToggleIcon {
                active: state.shrink_photos,
            }
            .style(),
        );
        items = items.push(shrink_btn);
    }

    for (idx, att) in state.attachments.iter().enumerate() {
        let effective_size = state.attachment_effective_size(att);
        let size_label = if effective_size == att.size_bytes() {
            att.display_size()
        } else {
            super::types::format_size_bytes(effective_size)
        };
        let remove_btn = button(icon::x().size(ICON_XS).style(text::secondary))
            .on_press(Message::PopOut(
                window_id,
                PopOutMessage::Compose(ComposeMessage::RemoveAttachment(idx)),
            ))
            .padding(PAD_ICON_BTN)
            .style(theme::ButtonClass::BareIcon.style());

        let as_link = att.delivery == service_api::AttachmentDelivery::CloudLink;
        let host_badge = if as_link {
            Some(describe_effective_cloud_host(state, &att.cloud_host))
        } else {
            None
        };
        let (leading_icon, toggle_label) = if as_link {
            (icon::cloud(), t!("compose.attach_instead"))
        } else {
            (icon::paperclip(), t!("compose.send_as_link"))
        };
        let delivery_btn = if att.is_disk_backed() {
            None
        } else {
            Some(
                button(
                    row![
                        icon::cloud().size(ICON_XS).style(text::secondary),
                        text(toggle_label).size(TEXT_XS).style(text::secondary),
                    ]
                    .spacing(SPACE_XXS)
                    .align_y(Alignment::Center),
                )
                .on_press(Message::PopOut(
                    window_id,
                    PopOutMessage::Compose(ComposeMessage::ToggleAttachmentDelivery(idx)),
                ))
                .padding(PAD_ICON_BTN)
                .style(theme::ButtonClass::Ghost.style()),
            )
        };

        let file = row![
            leading_icon.size(ICON_SM).style(text::secondary),
            text(crate::ui::widgets::display_filename(&att.name)).size(TEXT_SM),
            text(size_label)
                .size(TEXT_XS)
                .style(theme::TextClass::Tertiary.style()),
        ]
        .spacing(SPACE_XS)
        .align_y(Alignment::Center);

        let preview = button(file)
            .padding(0)
            .style(theme::ButtonClass::Ghost.style())
            .on_press(Message::PopOut(
                window_id,
                PopOutMessage::Compose(ComposeMessage::PreviewAttachment(idx)),
            ));
        let mut att_row = row![preview].spacing(SPACE_XS).align_y(Alignment::Center);
        if let Some(badge) = host_badge {
            let host_btn = button(
                row![
                    text(badge).size(TEXT_XS).style(text::primary),
                    icon::chevron_down().size(ICON_XS).style(text::secondary),
                ]
                .spacing(SPACE_XXS)
                .align_y(Alignment::Center),
            )
            .on_press(Message::PopOut(
                window_id,
                PopOutMessage::Compose(ComposeMessage::ToggleAttachmentHostMenu(idx)),
            ))
            .padding(PAD_BADGE)
            .style(
                theme::ButtonClass::ToggleIcon {
                    active: state.open_attachment_host_menu == Some(idx),
                }
                .style(),
            );
            att_row = att_row.push(host_btn);
        }

        if let Some(delivery_btn) = delivery_btn {
            att_row = att_row.push(delivery_btn);
        }
        let att_row = att_row.push(remove_btn);

        items = items.push(att_row);

        if as_link && state.open_attachment_host_menu == Some(idx) {
            let mut host_choices = row![].spacing(SPACE_XXS).align_y(Alignment::Center);
            for (choice, label) in available_cloud_hosts(state) {
                let selected = att.cloud_host == choice;
                let btn_class = if selected {
                    theme::ButtonClass::Primary
                } else {
                    theme::ButtonClass::Secondary
                };
                host_choices = host_choices.push(
                    button(text(label).size(TEXT_XS))
                        .on_press(Message::PopOut(
                            window_id,
                            PopOutMessage::Compose(ComposeMessage::SetAttachmentCloudHost(
                                idx, choice,
                            )),
                        ))
                        .padding(PAD_BADGE)
                        .style(btn_class.style()),
                );
            }
            items = items.push(
                container(host_choices)
                    .padding(iced::Padding::from([SPACE_XXS, SPACE_MD]))
                    .width(Length::Fill),
            );
        }
    }

    container(items)
        .padding(PAD_CONTENT)
        .width(Length::Fill)
        .into()
}

fn describe_effective_cloud_host(
    state: &ComposeState,
    explicit: &service_api::CloudAttachmentHost,
) -> String {
    let effective = match explicit {
        service_api::CloudAttachmentHost::Auto => &state.cloud_default_host,
        other => other,
    };
    match effective {
        service_api::CloudAttachmentHost::Auto => {
            let provider = state
                .from_account
                .as_ref()
                .map(|a| a.provider.as_str())
                .unwrap_or("");
            match provider {
                "graph" | "microsoft" | "outlook" | "exchange" => {
                    t!("compose.cloud_host_onedrive").into_owned()
                }
                "gmail_api" | "gmail" | "google" => t!("compose.cloud_host_gdrive").into_owned(),
                _ => t!("compose.cloud_host_gofile").into_owned(),
            }
        }
        service_api::CloudAttachmentHost::MailAccount { account_id } => {
            if let Some(acc) = state.from_accounts.iter().find(|a| a.id == *account_id) {
                let drive = match acc.provider.as_str() {
                    "graph" | "microsoft" | "outlook" | "exchange" => "OneDrive",
                    "gmail_api" | "gmail" | "google" => "Google Drive",
                    _ => "Cloud",
                };
                format!("{drive} ({})", acc.email)
            } else {
                t!("compose.cloud_host_auto").into_owned()
            }
        }
        service_api::CloudAttachmentHost::StorageAccount { storage_id } => {
            if let Some(s) = state
                .cloud_storage_accounts
                .iter()
                .find(|s| s.id == *storage_id)
            {
                format!("{} ({})", s.provider.display_name(), s.email)
            } else {
                t!("compose.cloud_host_auto").into_owned()
            }
        }
        service_api::CloudAttachmentHost::Gofile => t!("compose.cloud_host_gofile").into_owned(),
    }
}

fn available_cloud_hosts(state: &ComposeState) -> Vec<(service_api::CloudAttachmentHost, String)> {
    let mut options = vec![(
        service_api::CloudAttachmentHost::Auto,
        t!("compose.cloud_host_auto").into_owned(),
    )];
    for acc in &state.from_accounts {
        let drive = match acc.provider.as_str() {
            "graph" | "microsoft" | "outlook" | "exchange" => Some("OneDrive"),
            "gmail_api" | "gmail" | "google" => Some("Google Drive"),
            _ => None,
        };
        if let Some(drive) = drive {
            options.push((
                service_api::CloudAttachmentHost::MailAccount {
                    account_id: acc.id.clone(),
                },
                format!("{drive} ({})", acc.email),
            ));
        }
    }
    for storage in &state.cloud_storage_accounts {
        options.push((
            service_api::CloudAttachmentHost::StorageAccount {
                storage_id: storage.id.clone(),
            },
            format!("{} ({})", storage.provider.display_name(), storage.email),
        ));
    }
    options.push((
        service_api::CloudAttachmentHost::Gofile,
        t!("compose.cloud_host_gofile").into_owned(),
    ));
    options
}

pub(super) fn autocomplete_dropdown<'a>(
    window_id: iced::window::Id,
    state: &'a ComposeState,
) -> Element<'a, Message> {
    let mut items = column![].spacing(SPACE_0);

    for (idx, entry) in state.autocomplete.results.iter().enumerate() {
        let is_highlighted = state.autocomplete.highlighted == Some(idx);

        let row_style = if is_highlighted {
            theme::ButtonClass::Primary.style()
        } else {
            theme::ButtonClass::Ghost.style()
        };

        let content: Element<'_, Message> = if entry.is_group {
            let member_suffix = entry
                .member_count
                .map(|n| format!(" ({n})"))
                .unwrap_or_default();
            let name = entry.display_name.as_deref().unwrap_or(&entry.email);
            row![
                icon::users().size(ICON_SM).style(text::secondary),
                text(format!("{name}{member_suffix}"))
                    .size(TEXT_SM)
                    .style(text::base),
            ]
            .spacing(SPACE_XS)
            .align_y(Alignment::Center)
            .into()
        } else {
            let person: Element<'_, Message> = if let Some(ref name) = entry.display_name {
                column![
                    text(name).size(TEXT_SM).style(text::base),
                    text(&entry.email)
                        .size(TEXT_XS)
                        .style(theme::TextClass::Tertiary.style()),
                ]
                .spacing(SPACE_XXXS)
                .into()
            } else {
                text(&entry.email).size(TEXT_SM).style(text::base).into()
            };
            match widgets::contact_origin_marks(entry.origins, ICON_MD) {
                Some(marks) => row![container(person).width(Length::Fill), marks]
                    .spacing(SPACE_XS)
                    .align_y(Alignment::Center)
                    .into(),
                None => person,
            }
        };

        let row_btn = button(content)
            .on_press(Message::PopOut(
                window_id,
                PopOutMessage::Compose(ComposeMessage::AutocompleteSelect(idx)),
            ))
            .width(Length::Fill)
            .padding(PAD_INPUT)
            .style(row_style);

        // A right-click offers, right under the suggestion, to stop
        // suggesting its address, as the search bar does.
        items = items.push(
            iced::widget::mouse_area(container(row_btn).width(Length::Fill)).on_right_press(
                Message::PopOut(
                    window_id,
                    PopOutMessage::Compose(ComposeMessage::AutocompleteOfferForget(idx)),
                ),
            ),
        );
        if state.autocomplete.forget_offer == Some(idx) {
            items = items.push(
                button(
                    row![
                        icon::eye_off().size(ICON_SM).style(text::secondary),
                        text(t!("compose.forget_address"))
                            .size(TEXT_SM)
                            .style(text::base),
                    ]
                    .spacing(SPACE_XS)
                    .align_y(Alignment::Center),
                )
                .on_press(Message::PopOut(
                    window_id,
                    PopOutMessage::Compose(ComposeMessage::AutocompleteForget(idx)),
                ))
                .width(Length::Fill)
                .padding(PAD_INPUT)
                .style(theme::ButtonClass::Dropdown { selected: false }.style()),
            );
        }
    }

    container(scrollable(items).height(Length::Shrink))
        .height(Length::Fit.max(AUTOCOMPLETE_MAX_HEIGHT))
        .width(Length::Fill)
        .style(theme::ContainerClass::Elevated.style())
        .into()
}

pub(super) fn link_dialog<'a>(
    window_id: iced::window::Id,
    state: &'a ComposeState,
) -> Element<'a, Message> {
    let url_input = text_input("https://...", &state.link_url)
        .on_input(move |s| {
            Message::PopOut(
                window_id,
                PopOutMessage::Compose(ComposeMessage::LinkUrlChanged(s)),
            )
        })
        .size(TEXT_MD)
        .padding(PAD_INPUT);

    let text_input_field = text_input(t!("compose.link_display_text_optional"), &state.link_text)
        .on_input(move |s| {
            Message::PopOut(
                window_id,
                PopOutMessage::Compose(ComposeMessage::LinkTextChanged(s)),
            )
        })
        .size(TEXT_MD)
        .padding(PAD_INPUT);

    let body = column![
        column![text("URL").size(TEXT_SM).style(text::secondary), url_input,].spacing(SPACE_XXS),
        column![
            text(t!("compose.link_display_text"))
                .size(TEXT_SM)
                .style(text::secondary),
            text_input_field,
        ]
        .spacing(SPACE_XXS),
    ]
    .spacing(SPACE_SM);

    let insert_disabled = state.link_url.trim().is_empty();

    form_dialog(
        t!("compose.insert_link"),
        body,
        vec![
            DialogAction::default_action(
                t!("compose.cancel"),
                Message::PopOut(
                    window_id,
                    PopOutMessage::Compose(ComposeMessage::ToggleLinkDialog),
                ),
            ),
            DialogAction::suggested(
                t!("compose.insert"),
                Message::PopOut(
                    window_id,
                    PopOutMessage::Compose(ComposeMessage::LinkInsert),
                ),
            )
            .disabled_when(insert_disabled),
        ],
        None,
    )
}
