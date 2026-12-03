use iced::widget::{Space, button, column, container, row, text};
use iced::{Alignment, Element, Length};
use rust_i18n::t;

use crate::ui::layout::*;
use crate::ui::settings::row_widgets::*;
use crate::ui::settings::types::*;
use crate::ui::theme;
use crate::ui::undoable_text_input::undoable_text_input;

pub(super) fn composing_tab(state: &Settings) -> Element<'_, SettingsMessage> {
    let mut col = column![]
        .spacing(SPACE_LG)
        .width(Length::Fill.max(SETTINGS_CONTENT_MAX_WIDTH));

    col = col.push(section(
        tr(t!("settings.behavior.writing")),
        vec![setting_row_with_description(
            tr(t!("settings.behavior.mail_font")),
            Some(tr(t!("settings.behavior.mail_font_description"))),
            crate::ui::widgets::mail_font_picker(
                &state.mail_font_bar,
                SettingsMessage::MailFontToggleMenu,
                SettingsMessage::MailFontQuery,
                SettingsMessage::MailFontChanged,
                Some(crate::ui::widgets::FontInstall {
                    from_file: SettingsMessage::InstallFonts,
                    open_manager: SettingsMessage::OpenFontManager,
                }),
            ),
            SettingsMessage::MailFontToggleMenu(crate::ui::widgets::FormatMenu::Font),
        )],
    ));
    col = col.push(super::general::sending_section(state));
    col = col.push(section(
        tr(t!("settings.behavior.recipients")),
        vec![toggle_row(
            tr(t!("settings.behavior.always_show_cc")),
            t!("settings.behavior.always_show_cc_description"),
            state.compose_always_show_cc,
            SettingsMessage::ToggleComposeAlwaysShowCc,
        )],
    ));
    col = col.push(section(
        tr(t!("settings.behavior.read_receipts")),
        vec![toggle_row(
            tr(t!("settings.behavior.request_read_receipt")),
            t!("settings.behavior.request_read_receipt_description"),
            state.compose_request_read_receipt,
            SettingsMessage::ToggleComposeRequestReadReceipt,
        )],
    ));

    col.into()
}

pub(super) fn notifications_tab(state: &Settings) -> Element<'_, SettingsMessage> {
    let mut col = column![]
        .spacing(SPACE_LG)
        .width(Length::Fill.max(SETTINGS_CONTENT_MAX_WIDTH));

    col = col.push(section(
        tr(t!("settings.behavior.notifications")),
        vec![
            toggle_row(
                tr(t!("settings.behavior.enable_notifications")),
                t!("settings.behavior.enable_notifications_description"),
                state.notifications_enabled,
                SettingsMessage::ToggleNotifications,
            ),
            toggle_row(
                tr(t!("settings.behavior.smart_notifications")),
                t!("settings.behavior.smart_notifications_description"),
                state.smart_notifications,
                SettingsMessage::ToggleSmartNotifications,
            ),
        ],
    ));

    if state.smart_notifications {
        let chips: Vec<Element<'_, SettingsMessage>> = NOTIFY_CATEGORIES
            .iter()
            .map(|cat| {
                let active = state.notify_categories.contains(&(*cat).to_string());
                button(text(category_label(cat)).size(TEXT_SM))
                    .on_press(SettingsMessage::ToggleNotifyCategory((*cat).to_string()))
                    .padding(PAD_ICON_BTN)
                    .style(theme::ButtonClass::Chip { active }.style())
                    .into()
            })
            .collect();
        let chips_row = iced::widget::row(chips)
            .spacing(SPACE_XS)
            .align_y(Alignment::Center);
        col = col.push(section(
            tr(t!("settings.behavior.notify_for_categories")),
            vec![settings_row_container(SETTINGS_ROW_HEIGHT, chips_row)],
        ));

        let mut vip_col = column![].spacing(SPACE_XXXS).width(Length::Fill);

        vip_col = vip_col.push(
            container(
                text(t!("settings.behavior.vip_description"))
                    .size(TEXT_SM)
                    .style(theme::TextClass::Tertiary.style()),
            )
            .padding(PAD_SETTINGS_ROW)
            .width(Length::Fill),
        );

        for email in &state.vip_senders {
            vip_col = vip_col.push(
                container(
                    row![
                        container(text(email.clone()).size(TEXT_LG).style(text::base))
                            .align_y(Alignment::Center)
                            .width(Length::Fill),
                        button(
                            text(t!("settings.behavior.remove"))
                                .size(TEXT_SM)
                                .style(text::danger)
                        )
                        .on_press(SettingsMessage::RemoveVipSender(email.clone()))
                        .padding(PAD_ICON_BTN)
                        .style(theme::ButtonClass::Action.style()),
                    ]
                    .align_y(Alignment::Center),
                )
                .padding(PAD_SETTINGS_ROW)
                .width(Length::Fill),
            );
        }

        vip_col = vip_col.push(
            container(
                row![
                    undoable_text_input("email@example.com", state.vip_email_input.text())
                        .on_input(SettingsMessage::VipEmailChanged)
                        .on_submit(SettingsMessage::AddVipSender)
                        .on_undo(SettingsMessage::UndoInput(InputField::VipEmail))
                        .on_redo(SettingsMessage::RedoInput(InputField::VipEmail))
                        .size(TEXT_LG)
                        .padding(PAD_INPUT)
                        .style(theme::TextInputClass::Settings.style())
                        .width(Length::Fill),
                    Space::new().width(SPACE_XS),
                    button(text(t!("settings.behavior.add")).size(TEXT_LG))
                        .on_press(SettingsMessage::AddVipSender)
                        .padding(PAD_ICON_BTN)
                        .style(theme::ButtonClass::Secondary.style()),
                ]
                .align_y(Alignment::Center),
            )
            .padding(PAD_SETTINGS_ROW)
            .width(Length::Fill),
        );

        col = col.push(section(
            tr(t!("settings.behavior.vip_senders")),
            vec![static_row(vip_col)],
        ));
    }

    col.into()
}
