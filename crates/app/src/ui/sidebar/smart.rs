use iced::Element;
use iced::widget::{column, mouse_area};
use rust_i18n::t;

use crate::icon;
use crate::sidebar_sections::{HiddenItem, SidebarSection};
use crate::ui::layout::SPACE_XXS;
use crate::ui::widgets;
use rtsk::db::queries_extra::navigation::FolderKind;
use types::SidebarSelection;

use super::nav::{hidden_items_menu, menu_item, with_item_menu};
use super::{RowMenuAnchor, Sidebar, SidebarMessage};

pub(super) fn smart_folders(sidebar: &Sidebar) -> Element<'_, SidebarMessage> {
    let folders = sidebar
        .nav_state
        .as_ref()
        .map(|ns| &ns.folders[..])
        .unwrap_or(&[]);
    let smart = || {
        folders
            .iter()
            .filter(|f| matches!(f.folder_kind, FolderKind::SmartFolder))
    };

    // A smart folder the reader hid stays out of the section; its right-click
    // menu offers to hide it, the section's to show it again.
    let children: Vec<Element<'_, SidebarMessage>> = smart()
        .map(|f| (f, HiddenItem::SmartFolder(f.id.clone())))
        .filter(|(_, item)| sidebar.hidden_sections.shows_item(item))
        .map(|(f, item)| {
            let on_press = if let Some(ref query) = f.query {
                SidebarMessage::SelectSmartFolder {
                    id: f.id.clone(),
                    query: query.clone(),
                }
            } else {
                SidebarMessage::Select(SidebarSelection::SmartFolder { id: f.id.clone() })
            };
            let is_active = sidebar.active_pinned_search.is_none()
                && matches!(
                    &sidebar.selection,
                    SidebarSelection::SmartFolder { id } if id == &f.id
                );
            let row: Element<'_, SidebarMessage> = mouse_area(widgets::nav_button(
                None,
                &f.name,
                is_active,
                sidebar.text_size.nav(sidebar.density),
                Some(widgets::NavBadge::General(f.unread_count())),
                on_press,
            ))
            .on_right_press(SidebarMessage::OpenItemMenu(item.clone()))
            .into();
            if sidebar.row_menu == Some(RowMenuAnchor::Item(item.clone())) {
                with_item_menu(
                    row,
                    column![menu_item(
                        icon::eye_off(),
                        t!("main.sidebar.hide_item"),
                        SidebarMessage::SetItemShown(item, false),
                    )]
                    .spacing(SPACE_XXS),
                )
            } else {
                row
            }
        })
        .collect();

    // The section's own menu, listing what it hides, opens from its title
    // alone and right under it: a right-click on a row is that row's.
    let menu_open = sidebar.row_menu == Some(RowMenuAnchor::Section(SidebarSection::SmartFolders));
    let hidden: Vec<(HiddenItem, String)> = smart()
        .map(|f| (HiddenItem::SmartFolder(f.id.clone()), f.name.clone()))
        .filter(|(item, _)| !sidebar.hidden_sections.shows_item(item))
        .collect();
    widgets::collapsible_section_with_header(
        t!("main.sidebar.smart_folders"),
        sidebar.smart_folders_expanded,
        SidebarMessage::ToggleSmartFoldersSection,
        move |header| {
            let header: Element<'_, SidebarMessage> = mouse_area(header)
                .on_right_press(SidebarMessage::OpenSectionMenu(
                    SidebarSection::SmartFolders,
                ))
                .into();
            if menu_open {
                with_item_menu(
                    header,
                    hidden_items_menu(SidebarSection::SmartFolders, hidden),
                )
            } else {
                header
            }
        },
        children,
    )
}
