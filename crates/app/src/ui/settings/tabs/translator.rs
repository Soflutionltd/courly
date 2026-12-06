//! The translator: the languages whose models are on this machine, each
//! with the room it takes and a way to remove it, then the others, each
//! with a way to download it.

use iced::widget::{Space, button, column, container, row, text};
use iced::{Alignment, Element, Length};
use rust_i18n::t;

use crate::translation_models::{self, LANGUAGES};
use crate::ui::layout::*;
use crate::ui::settings::row_widgets::*;
use crate::ui::settings::types::*;
use crate::ui::theme;

/// A line of explanation inside a section, where no control fits.
fn note<'a>(message: String) -> Element<'a, SettingsMessage> {
    container(
        text(message)
            .size(TEXT_SM)
            .style(theme::TextClass::Tertiary.style()),
    )
    .padding(PAD_SETTINGS_ROW)
    .width(Length::Fill)
    .into()
}

/// Megabytes, rounded, as the reader reads them.
fn megabytes(bytes: u64) -> String {
    t!(
        "settings.translator.size",
        size = bytes.div_ceil(1_000_000).max(1)
    )
    .into_owned()
}

/// One language: its name, a detail line, and what can be done.
fn language_row<'a>(
    name: &'static str,
    detail: Option<String>,
    action: Element<'a, SettingsMessage>,
) -> Element<'a, SettingsMessage> {
    let mut label = column![text(name).size(TEXT_LG).style(text::base)].spacing(SPACE_XXXS);
    if let Some(detail) = detail {
        label = label.push(
            text(detail)
                .size(TEXT_SM)
                .style(theme::TextClass::Tertiary.style()),
        );
    }
    container(
        row![
            container(label)
                .align_y(Alignment::Center)
                .width(Length::Fill),
            action,
        ]
        .align_y(Alignment::Center),
    )
    .padding(PAD_SETTINGS_ROW)
    .width(Length::Fill)
    .into()
}

fn action_button<'a>(
    label: std::borrow::Cow<'static, str>,
    on_press: SettingsMessage,
    danger: bool,
) -> Element<'a, SettingsMessage> {
    let label = text(label).size(TEXT_SM);
    let label = if danger {
        label.style(text::danger)
    } else {
        label.style(text::base)
    };
    button(label)
        .on_press(on_press)
        .padding(PAD_ICON_BTN)
        .style(theme::ButtonClass::Action.style())
        .into()
}

fn working<'a>(label: std::borrow::Cow<'static, str>) -> Element<'a, SettingsMessage> {
    text(label)
        .size(TEXT_SM)
        .style(theme::TextClass::Tertiary.style())
        .into()
}

pub(super) fn translator_tab(state: &Settings) -> Element<'_, SettingsMessage> {
    let installed: Vec<(&str, &'static str)> = LANGUAGES
        .iter()
        .copied()
        .filter(|(code, _)| translation_models::is_installed(code))
        .collect();

    let mut downloaded = column![].spacing(SPACE_XXXS).width(Length::Fill);
    downloaded = downloaded.push(note(
        t!("settings.translator.downloaded_description").into_owned(),
    ));
    if let Some(error) = &state.language_error {
        downloaded = downloaded.push(
            container(text(error.clone()).size(TEXT_SM).style(text::danger))
                .padding(PAD_SETTINGS_ROW)
                .width(Length::Fill),
        );
    }
    // English is the language every model translates through: it ships
    // with the translator, so it heads the list with nothing to download
    // or remove.
    downloaded = downloaded.push(language_row(
        "English",
        Some(t!("settings.translator.built_in").into_owned()),
        Space::new().into(),
    ));
    for (code, name) in &installed {
        let action = match state.language_work.get(*code) {
            Some(LanguageWork::Removing) => working(t!("settings.translator.removing")),
            Some(LanguageWork::Downloading) => working(t!("settings.translator.downloading")),
            None => action_button(
                t!("settings.translator.remove"),
                SettingsMessage::RemoveLanguage((*code).to_owned()),
                true,
            ),
        };
        let size = megabytes(translation_models::size_on_disk(code));
        downloaded = downloaded.push(language_row(name, Some(size), action));
    }

    let mut others = column![].spacing(SPACE_XXXS).width(Length::Fill);
    others = others.push(note(
        t!("settings.translator.others_description").into_owned(),
    ));
    for (code, name) in LANGUAGES
        .iter()
        .filter(|(code, _)| !installed.iter().any(|(known, _)| known == code))
    {
        let action = match state.language_work.get(*code) {
            Some(LanguageWork::Downloading) => working(t!("settings.translator.downloading")),
            Some(LanguageWork::Removing) => working(t!("settings.translator.removing")),
            None => action_button(
                t!("settings.translator.download"),
                SettingsMessage::DownloadLanguage((*code).to_owned()),
                false,
            ),
        };
        others = others.push(language_row(name, None, action));
    }

    column![
        section(
            tr(t!("settings.translator.downloaded")),
            vec![static_row(downloaded)]
        ),
        section(
            tr(t!("settings.translator.others")),
            vec![static_row(others)]
        ),
    ]
    .spacing(SPACE_LG)
    .width(Length::Fill.max(SETTINGS_CONTENT_MAX_WIDTH))
    .into()
}
