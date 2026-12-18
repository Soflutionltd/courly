use iced::Element;
use rtsk::db::queries_extra::navigation::{FolderKind, NavigationFolder};
use rtsk::scope::ViewScope;
use rust_i18n::t;
use types::{LabelGroupId, SidebarSelection};

use crate::favorites::{Favorite, FavoriteFolder, FavoriteLabel};
use crate::icon;
use crate::ui::widgets;

use super::nav::{sidebar_nav_selection_is_active, universal_folder_icon};
use super::{Sidebar, SidebarMessage, folder_display_name, universal_folder_selection};

/// The people, folders and labels put in favourites, in the order they
/// were added: a person shows the mail they sent, a folder or a label
/// opens. One that no longer exists is left out.
pub(super) fn favorites(sidebar: &Sidebar) -> Element<'_, SidebarMessage> {
    let children: Vec<Element<'_, SidebarMessage>> = sidebar
        .favorites
        .iter()
        .filter_map(|favorite| match favorite {
            Favorite::Contact(contact) => Some(widgets::nav_button(
                None,
                &contact.name,
                false,
                sidebar.text_size.nav(sidebar.density),
                None,
                SidebarMessage::SelectFavorite(contact.address.clone()),
            )),
            Favorite::Folder(folder) => folder_row(sidebar, folder),
            Favorite::Label(label) => label_row(sidebar, label),
        })
        .collect();

    widgets::collapsible_section(
        t!("main.sidebar.favorites"),
        sidebar.favorites_expanded,
        SidebarMessage::ToggleFavoritesSection,
        children,
    )
}

/// Whether the section has a row to show.
pub(super) fn any_shown(sidebar: &Sidebar) -> bool {
    sidebar.favorites.iter().any(|favorite| match favorite {
        Favorite::Contact(_) => true,
        Favorite::Folder(folder) => resolve(sidebar, folder).is_some(),
        Favorite::Label(label) => resolve_label(sidebar, label).is_some(),
    })
}

/// The scope a favourite folder belongs to.
pub(super) fn folder_scope(folder: &FavoriteFolder) -> ViewScope {
    folder
        .account_id
        .clone()
        .map_or(ViewScope::AllAccounts, ViewScope::Account)
}

/// The folder as the column knows it now, renamed or not; `None` once it
/// is gone.
fn resolve<'a>(sidebar: &'a Sidebar, folder: &FavoriteFolder) -> Option<&'a NavigationFolder> {
    if folder
        .account_id
        .as_ref()
        .is_some_and(|id| !sidebar.focus.allows(id))
    {
        return None;
    }
    sidebar
        .section_nav(&folder_scope(folder))?
        .folders
        .iter()
        .find(|known| known.id == folder.folder_id)
}

fn folder_row<'a>(
    sidebar: &'a Sidebar,
    favorite: &FavoriteFolder,
) -> Option<Element<'a, SidebarMessage>> {
    let folder = resolve(sidebar, favorite)?;
    let scope = folder_scope(favorite);
    let selection = universal_folder_selection(&folder.id);
    let active =
        sidebar.selected_scope == scope && sidebar_nav_selection_is_active(sidebar, &selection);
    let universal = matches!(folder.folder_kind, FolderKind::Universal);
    let ico = if universal {
        universal_folder_icon(&folder.id)
    } else {
        icon::folder()
    };
    let badge = if universal {
        folder
            .universal_unread_count()
            .map(widgets::NavBadge::Universal)
    } else {
        Some(widgets::NavBadge::General(folder.unread_count()))
    };
    // With several accounts the same folder name can be in each: the
    // account goes under the name.
    let accounts = sidebar.accounts.iter().filter(|a| !a.is_deleting).count();
    let note = (accounts >= 2).then(|| match &favorite.account_id {
        Some(id) => sidebar
            .accounts
            .iter()
            .find(|account| account.id == *id)
            .map_or_else(|| id.clone(), |account| account.email.clone()),
        None => t!("main.sidebar.all_accounts").into_owned(),
    });
    Some(widgets::nav_button_noted(
        Some(ico),
        folder_display_name(folder),
        note,
        active,
        sidebar.text_size.nav(sidebar.density),
        badge,
        SidebarMessage::SelectIn(scope, selection),
    ))
}

/// The label as the column knows it now; `None` once it is gone.
fn resolve_label<'a>(sidebar: &'a Sidebar, label: &FavoriteLabel) -> Option<&'a NavigationFolder> {
    sidebar.nav_state.as_ref()?.folders.iter().find(|known| {
        matches!(known.folder_kind, FolderKind::LabelGroup) && known.id == label.label_id
    })
}

/// A label opens in the account or accounts shown, as from its section.
fn label_row<'a>(
    sidebar: &'a Sidebar,
    label: &FavoriteLabel,
) -> Option<Element<'a, SidebarMessage>> {
    let folder = resolve_label(sidebar, label)?;
    let group_id = LabelGroupId::from(folder.id.parse::<i64>().ok()?);
    let selection = SidebarSelection::LabelGroup(group_id);
    let active = sidebar_nav_selection_is_active(sidebar, &selection);
    Some(widgets::nav_button(
        Some(icon::tag()),
        folder.name.as_str(),
        active,
        sidebar.text_size.nav(sidebar.density),
        Some(widgets::NavBadge::General(folder.unread_count())),
        SidebarMessage::Select(selection),
    ))
}
