use iced::Element;
use iced::widget::{column, mouse_area};
use rust_i18n::t;

use crate::icon;
use crate::sidebar_sections::{HiddenItem, SidebarSection};
use crate::ui::label_paint::LabelPaint;
use crate::ui::layout::SPACE_XXS;
use crate::ui::widgets;
use rtsk::db::queries_extra::navigation::{FolderKind, NavigationFolder};
use types::{LabelGroupId, SidebarSelection};

use super::nav::{favorite_menu_item, hidden_items_menu, menu_item, with_item_menu};
use super::search_here::build_search_here_prefix;
use super::{RowMenuAnchor, Sidebar, SidebarMessage};
use crate::favorites::{Favorite, FavoriteLabel};

/// LABELS section: explicit user-created label groups.
pub(super) fn labels_section(sidebar: &Sidebar) -> Element<'_, SidebarMessage> {
    let folders = sidebar
        .nav_state
        .as_ref()
        .map(|ns| &ns.folders[..])
        .unwrap_or(&[]);

    let label_groups: Vec<&NavigationFolder> = folders
        .iter()
        .filter(|f| matches!(f.folder_kind, FolderKind::LabelGroup))
        .collect();

    // A label the reader hid stays out of the section; its right-click menu
    // searches it or hides it, the section's shows it again.
    let children: Vec<Element<'_, SidebarMessage>> = label_groups
        .iter()
        .filter_map(|folder| {
            let group_id = folder.id.parse::<i64>().ok()?;
            Some((*folder, LabelGroupId::from(group_id)))
        })
        .map(|(folder, group_id)| (folder, group_id, HiddenItem::Label(folder.id.clone())))
        .filter(|(_, _, item)| sidebar.hidden_sections.shows_item(item))
        .map(|(folder, group_id, item)| {
            let is_active = sidebar.active_pinned_search.is_none()
                && matches!(
                    &sidebar.selection,
                    SidebarSelection::LabelGroup(active) if *active == group_id
                );
            let paint = label_colors::LabelStyleHex::from_optional_pair(
                folder.color_bg.as_deref(),
                folder.color_fg.as_deref(),
            )
            .ok()
            .flatten()
            .map(LabelPaint::from_hex)
            .unwrap_or_else(|| LabelPaint::hashed_from_name(&folder.name));
            let row: Element<'_, SidebarMessage> = mouse_area(widgets::label_nav_item(
                &folder.name,
                &folder.id,
                paint,
                is_active,
                folder.unread_count(),
                SidebarMessage::Select(SidebarSelection::LabelGroup(group_id)),
            ))
            .on_right_press(SidebarMessage::OpenItemMenu(item.clone()))
            .into();
            if sidebar.row_menu == Some(RowMenuAnchor::Item(item.clone())) {
                let query_prefix =
                    build_search_here_prefix(&folder.name, sidebar, &sidebar.selected_scope);
                with_item_menu(
                    row,
                    column![
                        menu_item(
                            icon::search(),
                            t!("main.sidebar.search_here"),
                            SidebarMessage::SearchHere(query_prefix),
                        ),
                        favorite_menu_item(
                            sidebar,
                            Favorite::Label(FavoriteLabel {
                                label_id: folder.id.clone(),
                            }),
                        ),
                        menu_item(
                            icon::eye_off(),
                            t!("main.sidebar.hide_item"),
                            SidebarMessage::SetItemShown(item, false),
                        ),
                    ]
                    .spacing(SPACE_XXS),
                )
            } else {
                row
            }
        })
        .collect();

    // The section's own menu, listing what it hides, opens from its title
    // alone and right under it: a right-click on a row is that row's.
    let menu_open = sidebar.row_menu == Some(RowMenuAnchor::Section(SidebarSection::Labels));
    let hidden: Vec<(HiddenItem, String)> = label_groups
        .iter()
        .map(|folder| (HiddenItem::Label(folder.id.clone()), folder.name.clone()))
        .filter(|(item, _)| !sidebar.hidden_sections.shows_item(item))
        .collect();
    widgets::collapsible_section_with_header(
        t!("main.sidebar.labels"),
        sidebar.labels_expanded,
        SidebarMessage::ToggleLabelsSection,
        move |header| {
            let header: Element<'_, SidebarMessage> = mouse_area(header)
                .on_right_press(SidebarMessage::OpenSectionMenu(SidebarSection::Labels))
                .into();
            if menu_open {
                with_item_menu(header, hidden_items_menu(SidebarSection::Labels, hidden))
            } else {
                header
            }
        },
        children,
    )
}
