use iced::widget::column;
use iced::{Element, Length};
use rust_i18n::t;

use crate::ui::layout::*;
use crate::ui::settings::row_widgets::*;
use crate::ui::settings::types::*;

pub(super) fn theme_tab(state: &Settings) -> Element<'_, SettingsMessage> {
    column![
        super::general::appearance_section(state),
        sidebar_section(state)
    ]
    .spacing(SPACE_LG)
    .width(Length::Fill.max(SETTINGS_CONTENT_MAX_WIDTH))
    .into()
}

/// What the folder column shows besides the folders themselves.
fn sidebar_section(state: &Settings) -> Element<'_, SettingsMessage> {
    use crate::sidebar_sections::SidebarSection;
    let row = |section: SidebarSection, label: &'static str, description: &'static str| {
        toggle_row(
            tr(t!(label)),
            t!(description),
            state.sidebar_hidden.shows(section),
            move |shown| SettingsMessage::ToggleSidebarSection(section, shown),
        )
    };
    section(
        tr(t!("settings.sidebar.title")),
        vec![
            row(
                SidebarSection::FavoriteContacts,
                "settings.sidebar.favorite_contacts",
                "settings.sidebar.favorite_contacts_description",
            ),
            row(
                SidebarSection::StarredMail,
                "settings.sidebar.starred_mail",
                "settings.sidebar.starred_mail_description",
            ),
            row(
                SidebarSection::SmartFolders,
                "settings.sidebar.smart_folders",
                "settings.sidebar.smart_folders_description",
            ),
            row(
                SidebarSection::Labels,
                "settings.sidebar.labels",
                "settings.sidebar.labels_description",
            ),
        ]
        .into_iter()
        // Then each smart folder and label on its own, as its right-click
        // menu hides it and its section's menu shows it again.
        .chain(state.sidebar_items.iter().map(|(item, name)| {
            use crate::sidebar_sections::HiddenItem;
            let kind = match item {
                HiddenItem::SmartFolder(_) => t!("settings.sidebar.item_smart_folder"),
                HiddenItem::Label(_) => t!("settings.sidebar.item_label"),
            };
            let item = item.clone();
            toggle_row(
                name.as_str(),
                kind,
                state.sidebar_hidden.shows_item(&item),
                move |shown| SettingsMessage::ToggleSidebarItem(item.clone(), shown),
            )
        }))
        .collect(),
    )
}
