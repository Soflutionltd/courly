use iced::widget::{Space, button, column, container, row, text, text_input};
use iced::{Alignment, Element, Length};
use rust_i18n::t;

use crate::ui::layout::*;
use crate::ui::settings::row_widgets::*;
use crate::ui::settings::types::*;
use crate::ui::theme;
use crate::ui::undoable_text_input::undoable_text_input;

#[cfg(target_os = "macos")]
fn default_mail_section(status: crate::default_mail::Status) -> Element<'static, SettingsMessage> {
    use crate::default_mail::Status;
    let item = match status {
        Status::Selected | Status::Waiting => {
            let label = if status == Status::Selected {
                t!("settings.behavior.default_mail_selected")
            } else {
                t!("settings.behavior.default_mail_waiting")
            };
            static_row(
                container(text(label).size(TEXT_LG))
                    .padding(PAD_SETTINGS_ROW)
                    .width(Length::Fill),
            )
        }
        Status::Available | Status::Unchanged => action_row(
            tr(t!("settings.behavior.default_mail_action")),
            Some(tr(if status == Status::Unchanged {
                t!("settings.behavior.default_mail_unchanged")
            } else {
                t!("settings.behavior.default_mail_description")
            })),
            None,
            ActionKind::InApp,
            SettingsMessage::SetDefaultMail,
        ),
    };
    section(tr(t!("settings.behavior.default_mail")), vec![item])
}

pub(super) fn composing_tab(state: &Settings) -> Element<'_, SettingsMessage> {
    let mut col = column![]
        .spacing(SPACE_LG)
        .width(Length::Fill.max(SETTINGS_CONTENT_MAX_WIDTH));

    #[cfg(target_os = "macos")]
    {
        col = col.push(default_mail_section(state.default_mail));
    }
    col = col.push(section(
        tr(t!("settings.behavior.writing")),
        vec![
            setting_row_with_description(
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
            ),
            toggle_row(
                tr(t!("settings.behavior.auto_capitalize")),
                t!("settings.behavior.auto_capitalize_description"),
                state.auto_capitalize,
                SettingsMessage::ToggleAutoCapitalize,
            ),
        ],
    ));
    col = col.push(proofreading_section(state));
    col = col.push(super::general::sending_section(state));
    col = col.push(cloud_links_section(state));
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

/// Spelling and grammar: checking while writing, the fixes made as one
/// types, and the language checked.
fn proofreading_section(state: &Settings) -> Element<'_, SettingsMessage> {
    let mut rows = vec![toggle_row(
        tr(t!("settings.behavior.proofread")),
        t!("settings.behavior.proofread_description"),
        state.proofread_enabled,
        SettingsMessage::ToggleProofread,
    )];
    if state.proofread_enabled {
        rows.push(toggle_row(
            tr(t!("settings.behavior.proofread_autocorrect")),
            t!("settings.behavior.proofread_autocorrect_description"),
            state.proofread_autocorrect,
            SettingsMessage::ToggleProofreadAutocorrect,
        ));
        rows.push(setting_row_with_description(
            tr(t!("settings.behavior.proofread_language")),
            Some(tr(t!("settings.behavior.proofread_language_description"))),
            translated_select(
                PROOFREAD_LANGUAGES,
                &state.proofread_language,
                proofread_language_label,
                state.open_select == Some(SelectField::ProofreadLanguage),
                SettingsMessage::ToggleSelect(SelectField::ProofreadLanguage),
                SettingsMessage::ProofreadLanguageChanged,
            ),
            SettingsMessage::ToggleSelect(SelectField::ProofreadLanguage),
        ));
    }
    section(tr(t!("settings.behavior.proofreading")), rows)
}

/// Display name of a proofreading language setting.
fn proofread_language_label(value: &str) -> Option<&'static str> {
    match value {
        PROOFREAD_AUTO => Some(tr(t!("settings.behavior.proofread_language_auto"))),
        "fr" => Some(tr(t!("settings.behavior.proofread_language_fr"))),
        "en" => Some(tr(t!("settings.behavior.proofread_language_en"))),
        _ => None,
    }
}

fn cloud_links_section(state: &Settings) -> Element<'_, SettingsMessage> {
    let mut options: Vec<(service_api::CloudAttachmentHost, String)> = vec![(
        service_api::CloudAttachmentHost::Auto,
        t!("settings.cloud_links.host_auto").into_owned(),
    )];

    for acc in &state.managed_accounts {
        let drive_name = match acc.provider.as_str() {
            "graph" | "microsoft" | "outlook" | "exchange" => Some("OneDrive"),
            "gmail_api" | "gmail" | "google" => Some("Google Drive"),
            _ => None,
        };
        if let Some(drive) = drive_name {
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
        t!("settings.cloud_links.host_gofile").into_owned(),
    ));

    let mut host_col = column![
        text(t!("settings.cloud_links.default_host_label"))
            .size(TEXT_SM)
            .style(text::secondary),
        text(t!("settings.cloud_links.default_host_description"))
            .size(TEXT_XS)
            .style(theme::TextClass::Tertiary.style()),
    ]
    .spacing(SPACE_XXS);

    for (host, label) in options {
        let active = state.cloud_default_host == host;
        let btn_class = if active {
            theme::ButtonClass::Primary
        } else {
            theme::ButtonClass::Secondary
        };
        host_col = host_col.push(
            button(text(label).size(TEXT_SM))
                .on_press(SettingsMessage::SetCloudDefaultHost(host))
                .padding(PAD_BADGE)
                .style(btn_class.style()),
        );
    }

    let mut storage_col = column![
        text(t!("settings.cloud_links.standalone_title"))
            .size(TEXT_SM)
            .style(text::secondary),
        text(t!("settings.cloud_links.standalone_description"))
            .size(TEXT_XS)
            .style(theme::TextClass::Tertiary.style()),
    ]
    .spacing(SPACE_XS);

    for storage in &state.cloud_storage_accounts {
        let storage_id = storage.id.clone();
        storage_col = storage_col.push(
            row![
                text(format!(
                    "{} - {}",
                    storage.provider.display_name(),
                    storage.email
                ))
                .size(TEXT_SM)
                .width(Length::Fill),
                button(
                    text(t!("settings.cloud_links.disconnect"))
                        .size(TEXT_SM)
                        .style(text::danger)
                )
                .on_press(SettingsMessage::DisconnectCloudStorage(storage_id))
                .padding(PAD_ICON_BTN)
                .style(theme::ButtonClass::Action.style()),
            ]
            .spacing(SPACE_XS)
            .align_y(Alignment::Center),
        );
    }

    let connect_onedrive = button(text(t!("settings.cloud_links.connect_onedrive")).size(TEXT_SM))
        .on_press_maybe((!state.cloud_storage_busy).then_some(
            SettingsMessage::ConnectCloudStorage(service_api::CloudStorageProvider::OneDrive),
        ))
        .padding(PAD_BADGE)
        .style(theme::ButtonClass::Secondary.style());

    let connect_gdrive = button(text(t!("settings.cloud_links.connect_gdrive")).size(TEXT_SM))
        .on_press_maybe((!state.cloud_storage_busy).then_some(
            SettingsMessage::ConnectCloudStorage(service_api::CloudStorageProvider::GoogleDrive),
        ))
        .padding(PAD_BADGE)
        .style(theme::ButtonClass::Secondary.style());

    storage_col = storage_col.push(
        row![connect_onedrive, connect_gdrive]
            .spacing(SPACE_XS)
            .align_y(Alignment::Center),
    );

    if state.cloud_storage_show_google_client_fields {
        storage_col = storage_col.push(
            column![
                text(t!("settings.cloud_links.google_client_help"))
                    .size(TEXT_XS)
                    .style(theme::TextClass::Tertiary.style()),
                text_input(
                    tr(t!("settings.cloud_links.google_client_id_placeholder")),
                    &state.cloud_storage_google_client_id,
                )
                .on_input(SettingsMessage::SetCloudGoogleClientId)
                .size(TEXT_SM)
                .padding(PAD_INPUT)
                .style(theme::TextInputClass::Settings.style()),
                text_input(
                    tr(t!("settings.cloud_links.google_client_secret_placeholder")),
                    &state.cloud_storage_google_client_secret,
                )
                .on_input(SettingsMessage::SetCloudGoogleClientSecret)
                .secure(true)
                .size(TEXT_SM)
                .padding(PAD_INPUT)
                .style(theme::TextInputClass::Settings.style()),
            ]
            .spacing(SPACE_XXS),
        );
    }

    if let Some(note) = &state.cloud_storage_status_note {
        storage_col = storage_col.push(
            text(note)
                .size(TEXT_XS)
                .style(theme::TextClass::Tertiary.style()),
        );
    }

    section(
        tr(t!("settings.cloud_links.title")),
        vec![
            static_row(container(host_col).padding(PAD_SETTINGS_ROW)),
            static_row(container(storage_col).padding(PAD_SETTINGS_ROW)),
        ],
    )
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
            toggle_row(
                tr(t!("settings.behavior.auto_copy_codes")),
                t!("settings.behavior.auto_copy_codes_description"),
                state.auto_copy_codes,
                SettingsMessage::ToggleAutoCopyCodes,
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
