use iced::widget::{button, column, container, mouse_area, row, text};
use iced::{Alignment, Element, Length};
use rust_i18n::t;

use crate::icon;
use crate::ui::layout::*;
use crate::ui::theme;
use crate::ui::widgets;
use rtsk::db::queries_extra::navigation::{FolderKind, NavigationFolder};
use rtsk::provider::folder_roles::SYSTEM_FOLDER_ROLES;
use rtsk::scope::ViewScope;
use types::SidebarSelection;

use super::folders::{AccountForest, account_forest, folder_row_content, is_folder_active};
use super::order::{SidebarEntry, default_order, resolve, scope_key};
use super::search_here::{build_search_here_folder_prefix, build_search_here_user_folder_prefix};
use super::{
    FolderCommand, RowMenuAnchor, Sidebar, SidebarMessage, folder_display_name,
    universal_folder_selection,
};

// ── Nav items ───────────────────────────────────────────

fn universal_folders<'a>(sidebar: &'a Sidebar, scope: &ViewScope) -> Vec<&'a NavigationFolder> {
    let all_accounts = matches!(scope, ViewScope::AllAccounts);
    let mut folders: Vec<_> = sidebar
        .section_nav(scope)
        .map(|ns| &ns.folders[..])
        .unwrap_or(&[])
        .iter()
        .filter(|f| matches!(f.folder_kind, FolderKind::Universal))
        // All Mail is the per-account "literally everything" view - it
        // doesn't aggregate meaningfully, so single-account only.
        .filter(|f| !(all_accounts && f.id == "all-mail"))
        // The row of starred mail is a part the reader can take out.
        .filter(|f| {
            f.id != "STARRED"
                || sidebar
                    .hidden_sections
                    .shows(crate::sidebar_sections::SidebarSection::StarredMail)
        })
        .collect();
    if all_accounts {
        // Keep the same order when filtering by name. Optional views follow
        // the standard folders and only appear when available.
        const UNIFIED_ORDER: &[&str] = &[
            "INBOX",
            "DRAFT",
            "OUTBOX",
            "archive",
            "SENT",
            "SNOOZED",
            "TRASH",
            "SPAM",
            "SCHEDULED",
            "STARRED",
        ];
        folders.sort_by_key(|folder| {
            UNIFIED_ORDER
                .iter()
                .position(|id| *id == folder.id)
                .unwrap_or(UNIFIED_ORDER.len())
        });
    }
    folders
}

/// The pill of a universal folder row. Sent shows none: what left is not
/// waiting for anything. The outbox counts every message that has not left,
/// the ones the app still holds included.
fn universal_badge(
    sidebar: &Sidebar,
    scope: &ViewScope,
    folder: &NavigationFolder,
) -> Option<widgets::NavBadge> {
    match folder.id.as_str() {
        "SENT" => None,
        types::outbox::OUTBOX_VIEW_ID => Some(widgets::NavBadge::General(
            folder.unread_count() + sidebar.held_send_count(scope),
        )),
        _ => folder
            .universal_unread_count()
            .map(widgets::NavBadge::Universal),
    }
}

fn order_for(
    sidebar: &Sidebar,
    scope: &ViewScope,
    universal: &[&NavigationFolder],
    forest: &AccountForest<'_>,
) -> Vec<SidebarEntry> {
    // Ignore any legacy unified layout, including its separators.
    if matches!(scope, ViewScope::AllAccounts) {
        return universal
            .iter()
            .map(|folder| SidebarEntry::Folder(folder.id.clone()))
            .collect();
    }
    let universal_ids: Vec<&str> = universal.iter().map(|f| f.id.as_str()).collect();
    let roots: Vec<(&str, &str)> = forest
        .roots
        .iter()
        .map(|root| (root.folder.id.as_str(), root.folder.name.as_str()))
        .collect();
    resolve(
        default_order(&universal_ids, &roots),
        sidebar.layouts.get(&scope_key(scope)),
    )
}

/// The folders of the section for `scope`, as currently arranged.
pub(super) fn current_order(sidebar: &Sidebar, scope: &ViewScope) -> Vec<SidebarEntry> {
    order_for(
        sidebar,
        scope,
        &universal_folders(sidebar, scope),
        &account_forest(sidebar, scope),
    )
}

/// The section as drawn: a row being dragged already sits where release
/// would leave it.
pub(super) fn displayed_order(sidebar: &Sidebar, scope: &ViewScope) -> Vec<SidebarEntry> {
    with_drag_preview(sidebar, scope, current_order(sidebar, scope))
}

fn with_drag_preview(
    sidebar: &Sidebar,
    scope: &ViewScope,
    mut order: Vec<SidebarEntry>,
) -> Vec<SidebarEntry> {
    if let Some(drag) = sidebar
        .drag
        .as_ref()
        .filter(|drag| drag.scope == *scope && !drag.personal)
        && let Some(to) = drag.to
        && let Some(from) = order.iter().position(|entry| *entry == drag.from)
    {
        super::order::move_entry(&mut order, from, to);
    }
    order
}

/// Only individual mailboxes allow arranging folders and separators.
pub(super) fn nav_items<'a>(
    sidebar: &'a Sidebar,
    scope: &ViewScope,
) -> Element<'a, SidebarMessage> {
    if !sidebar.folder_query.trim().is_empty() {
        let query = sidebar.folder_query.trim().to_lowercase();
        let mut rows = column![].spacing(sidebar.density.nav_row_gap());
        for folder in universal_folders(sidebar, scope)
            .into_iter()
            .chain(
                sidebar
                    .section_nav(scope)
                    .into_iter()
                    .flat_map(|nav| &nav.folders)
                    .filter(|folder| {
                        !matches!(scope, ViewScope::AllAccounts)
                            && matches!(folder.folder_kind, FolderKind::AccountFolder)
                    }),
            )
            .filter(|folder| folder_display_name(folder).to_lowercase().contains(&query))
        {
            let selected = universal_folder_selection(&folder.id);
            let active = sidebar.selected_scope == *scope
                && sidebar_nav_selection_is_active(sidebar, &selected);
            let glyph = if matches!(folder.folder_kind, FolderKind::Universal) {
                universal_folder_icon(&folder.id)
            } else {
                crate::icon::folder()
            };
            rows = rows.push(
                iced::widget::button(widgets::nav_button_content(
                    Some(glyph),
                    folder_display_name(folder),
                    active,
                    sidebar.text_size.nav(sidebar.density),
                    None,
                ))
                .padding(0)
                .width(iced::Length::Fill)
                .style(crate::ui::theme::ButtonClass::Nav { active }.style())
                .on_press(SidebarMessage::SelectIn(scope.clone(), selected)),
            );
        }
        return rows.into();
    }
    let universal = universal_folders(sidebar, scope);
    let forest = account_forest(sidebar, scope);
    let order = with_drag_preview(
        sidebar,
        scope,
        order_for(sidebar, scope, &universal, &forest),
    );
    let in_scope = sidebar.selected_scope == *scope;
    let shift = |index: usize| (index > 0, index + 1 < order.len());

    let mut col = column![].spacing(sidebar.density.nav_row_gap());
    for (index, entry) in order.iter().enumerate() {
        match entry {
            SidebarEntry::Separator(id) => {
                let line = container(
                    iced::widget::rule::horizontal(SEPARATOR_STROKE)
                        .style(theme::RuleClass::Subtle.style()),
                )
                .padding(PAD_SIDEBAR_SEPARATOR)
                .width(Length::Fill);
                col = col.push(navigation_row(
                    sidebar,
                    (scope, index),
                    entry,
                    line.into(),
                    false,
                    SidebarMessage::CloseRowMenu,
                    RowMenu::Separator(*id),
                ));
            }
            SidebarEntry::Folder(id) => {
                if let Some(folder) = universal.iter().find(|f| f.id == *id) {
                    let selection = universal_folder_selection(&folder.id);
                    let active = in_scope && sidebar_nav_selection_is_active(sidebar, &selection);
                    let content = widgets::nav_button_content(
                        Some(universal_folder_icon(&folder.id)),
                        folder_display_name(folder),
                        active,
                        sidebar.text_size.nav(sidebar.density),
                        universal_badge(sidebar, scope, folder),
                    );
                    col = col.push(navigation_row(
                        sidebar,
                        (scope, index),
                        entry,
                        content,
                        active,
                        SidebarMessage::SelectIn(scope.clone(), selection),
                        RowMenu::Folder(FolderMenu {
                            query_prefix: build_search_here_folder_prefix(
                                &folder.name,
                                sidebar,
                                scope,
                            ),
                            root_index: index,
                            shift: (!matches!(scope, ViewScope::AllAccounts)).then(|| shift(index)),
                            folder: MenuFolder::System {
                                account_ids: scope_accounts(sidebar, scope),
                                folder_id: holds_messages(&folder.id).then(|| folder.id.clone()),
                            },
                            favorite: favorite_folder(scope, &folder.id),
                        }),
                    ));
                } else if let Some(root) = forest.roots.iter().find(|r| r.folder.id == *id) {
                    let active = is_folder_active(sidebar, scope, root.folder);
                    let content = if super::order::is_outbox_name(&root.folder.name) {
                        widgets::nav_button_content(
                            Some(icon::outbox()),
                            folder_display_name(root.folder),
                            active,
                            sidebar.text_size.nav(sidebar.density),
                            Some(widgets::NavBadge::General(
                                root.folder.unread_count() + sidebar.held_send_count(scope),
                            )),
                        )
                    } else {
                        folder_row_content(
                            root.folder,
                            0.0,
                            forest.root_tree_state(sidebar, scope, root),
                            active,
                            sidebar.text_size,
                            sidebar.density,
                        )
                    };
                    col = col.push(navigation_row(
                        sidebar,
                        (scope, index),
                        entry,
                        content,
                        active,
                        SidebarMessage::SelectIn(
                            scope.clone(),
                            universal_folder_selection(&root.folder.id),
                        ),
                        RowMenu::Folder(FolderMenu {
                            query_prefix: build_search_here_user_folder_prefix(
                                &root.folder.name,
                                sidebar,
                                scope,
                            ),
                            root_index: index,
                            shift: Some(shift(index)),
                            folder: MenuFolder::own(scope, root.folder),
                            favorite: favorite_folder(scope, &root.folder.id),
                        }),
                    ));
                    for child in forest.descendant_rows(sidebar, scope, root, index) {
                        col = col.push(child);
                    }
                }
            }
        }
    }

    let list = mouse_area(col)
        .on_release(SidebarMessage::DragEnd)
        .on_exit(SidebarMessage::DragCancel);
    let Some(drag) = sidebar
        .drag
        .as_ref()
        .filter(|drag| drag.scope == *scope && drag.personal && drag.moved)
    else {
        return list.into();
    };
    let SidebarEntry::Folder(source) = &drag.from else {
        return list.into();
    };
    let Some(folder) = sidebar.personal_folder(scope, source) else {
        return list.into();
    };

    // The preview follows the pointer without changing row bounds. Leave
    // the destination visible and keep all hit testing on the list.
    let badge = container(
        row![
            icon::folder().size(13),
            text(&folder.name)
                .size(sidebar.text_size.scale(TEXT_MD))
                .wrapping(text::Wrapping::None)
                .ellipsis(text::Ellipsis::End)
        ]
        .spacing(SPACE_XS)
        .align_y(Alignment::Center),
    )
    .width(Length::Shrink.max(190))
    .padding([5, 9])
    .style(|theme: &iced::Theme| {
        let pair = theme.palette().background.base;
        iced::widget::container::Style {
            background: Some(pair.color.into()),
            text_color: Some(pair.text),
            border: iced::Border {
                color: theme.palette().primary.base.color.scale_alpha(0.55),
                width: 1.0,
                radius: RADIUS_SM.into(),
            },
            ..Default::default()
        }
    });
    iced::widget::tooltip(
        list,
        container(badge).padding(iced::Padding::ZERO.left(12).bottom(8)),
        iced::widget::tooltip::Position::FollowCursor,
    )
    .into()
}

enum RowMenu {
    Folder(FolderMenu),
    Separator(u32),
}

/// What a folder row's right-click menu offers.
pub(super) struct FolderMenu {
    pub query_prefix: String,
    /// The top-level row a new separator goes below.
    pub root_index: usize,
    /// Top-level rows only: whether the row can move up, and down.
    pub shift: Option<(bool, bool)>,
    pub folder: MenuFolder,
    /// The row as a favourite, when it can be one.
    pub favorite: Option<crate::favorites::FavoriteFolder>,
}

/// "Add to Favorites", or "Remove from Favorites" when it already is one.
pub(super) fn favorite_menu_item<'a>(
    sidebar: &Sidebar,
    place: crate::favorites::Favorite,
) -> Element<'a, SidebarMessage> {
    let label = if sidebar.favorites.contains(&place) {
        t!("main.sidebar.remove_favorite")
    } else {
        t!("main.sidebar.add_favorite")
    };
    menu_item(
        icon::star(),
        label,
        SidebarMessage::ToggleFavoritePlace(place),
    )
}

/// A folder of `scope` as a favourite: a folder of one account, or a row
/// of All Accounts. Shared mailboxes and public folders are not offered.
pub(super) fn favorite_folder(
    scope: &ViewScope,
    folder_id: &str,
) -> Option<crate::favorites::FavoriteFolder> {
    let account_id = match scope {
        ViewScope::Account(id) => Some(id.clone()),
        ViewScope::AllAccounts => None,
        _ => return None,
    };
    Some(crate::favorites::FavoriteFolder {
        account_id,
        folder_id: folder_id.to_owned(),
    })
}

pub(super) enum MenuFolder {
    /// One of the account's own folders: every operation.
    Own {
        account_id: String,
        folder_id: String,
        name: String,
    },
    /// A system row over `account_ids`; `folder_id` is set when the row is
    /// a real mail folder whose messages can be marked read.
    System {
        account_ids: Vec<String>,
        folder_id: Option<String>,
    },
    /// A folder of a view that is no single account (shared mailbox, ...).
    Unmanaged,
}

impl MenuFolder {
    pub(super) fn own(scope: &ViewScope, folder: &NavigationFolder) -> Self {
        match scope {
            ViewScope::Account(account_id) => Self::Own {
                account_id: account_id.clone(),
                folder_id: folder.id.clone(),
                name: folder.name.clone(),
            },
            _ => Self::Unmanaged,
        }
    }
}

/// Whether a system row is a real mail folder, whose messages can be
/// marked read (not a view such as Starred or Snoozed).
pub(super) fn holds_messages(folder_id: &str) -> bool {
    SYSTEM_FOLDER_ROLES
        .iter()
        .any(|role| role.label_id == folder_id)
}

/// The accounts a system row of `scope` covers.
pub(super) fn scope_accounts(sidebar: &Sidebar, scope: &ViewScope) -> Vec<String> {
    match scope {
        ViewScope::Account(id) if sidebar.focus.allows(id) => vec![id.clone()],
        ViewScope::AllAccounts => sidebar
            .accounts
            .iter()
            .filter(|a| !a.is_deleting && sidebar.focus.allows(&a.id))
            .map(|a| a.id.clone())
            .collect(),
        _ => Vec::new(),
    }
}

/// A fixed row uses the button's normal click handling. All rows keep
/// hover events so they can still receive messages from the list.
fn navigation_row<'a>(
    sidebar: &'a Sidebar,
    (scope, index): (&ViewScope, usize),
    entry: &SidebarEntry,
    content: Element<'a, SidebarMessage>,
    active: bool,
    on_press: SidebarMessage,
    menu: RowMenu,
) -> Element<'a, SidebarMessage> {
    let hit = mouse_area(content)
        .on_enter(SidebarMessage::RowHover(scope.clone(), index))
        .on_exit(SidebarMessage::RowExit(scope.clone(), index))
        .on_right_press(SidebarMessage::OpenRowMenu(scope.clone(), index));
    let hit = if matches!(scope, ViewScope::AllAccounts) {
        hit
    } else {
        hit.on_press(SidebarMessage::RowPress(scope.clone(), entry.clone()))
            .on_release(SidebarMessage::RowRelease(scope.clone(), entry.clone()))
    };
    let mut row_el: Element<'a, SidebarMessage> = button(hit)
        .on_press(on_press)
        .padding(0)
        .style(theme::ButtonClass::Nav { active }.style())
        .width(Length::Fill)
        .into();

    if let SidebarEntry::Folder(id) = entry
        && (sidebar.is_drop_target(scope, id)
            || sidebar.drag.as_ref().is_some_and(|drag| {
                drag.personal && drag.scope == *scope && drag.to == Some(index)
            }))
    {
        row_el = container(row_el)
            .style(theme::ContainerClass::DropTarget.style())
            .width(Length::Fill)
            .into();
    } else if sidebar
        .drag
        .as_ref()
        .is_some_and(|drag| drag.moved && drag.scope == *scope && drag.from == *entry)
    {
        row_el = container(row_el)
            .style(theme::ContainerClass::DraggingRow.style())
            .width(Length::Fill)
            .into();
    }

    if let RowMenu::Folder(FolderMenu {
        folder: MenuFolder::Own {
            folder_id, name, ..
        },
        ..
    }) = &menu
        && !super::order::is_outbox_name(name)
    {
        row_el = super::folders::drop_zones(sidebar, scope, folder_id, true, row_el);
    }
    if sidebar.row_menu != Some(RowMenuAnchor::Entry(scope.clone(), index)) {
        return row_el;
    }

    let items = match menu {
        RowMenu::Folder(menu) => folder_menu_items(sidebar, scope, menu, index),
        RowMenu::Separator(id) => column![menu_item(
            icon::x(),
            t!("main.sidebar.remove_separator"),
            SidebarMessage::RemoveSeparator(scope.clone(), id),
        )]
        .spacing(SPACE_XXS),
    };
    with_row_menu(scope, row_el, items)
}

/// Outlook's folder menu: search, the folder operations the row allows,
/// then "Add Separator Below" (after the top-level row `menu.root_index`).
/// `index` is the row's own place, for moving it up or down.
pub(super) fn folder_menu_items<'a>(
    sidebar: &Sidebar,
    scope: &ViewScope,
    menu: FolderMenu,
    index: usize,
) -> iced::widget::Column<'a, SidebarMessage> {
    let folder = |command| SidebarMessage::Folder(command);
    let mut items = column![menu_item(
        icon::search(),
        t!("main.sidebar.search_here"),
        SidebarMessage::SearchHere(menu.query_prefix),
    )]
    .spacing(SPACE_XXS);

    if let Some(favorite) = menu.favorite.clone() {
        items = items.push(favorite_menu_item(
            sidebar,
            crate::favorites::Favorite::Folder(favorite),
        ));
    }

    // A folder of mail offers the other way of listing it: conversations,
    // or one row per message. Drafts list one message per row already.
    let listed_folder = match &menu.folder {
        MenuFolder::Own { folder_id, .. }
        | MenuFolder::System {
            folder_id: Some(folder_id),
            ..
        } if folder_id != "DRAFT" => Some(folder_id.clone()),
        _ => None,
    };
    if let Some(folder_id) = listed_folder {
        let conversations = sidebar.message_grouping.shows_conversations(&folder_id);
        let label = if conversations {
            t!("main.sidebar.show_messages")
        } else {
            t!("main.sidebar.show_conversations")
        };
        items = items.push(menu_item(
            icon::mail(),
            label,
            folder(FolderCommand::ShowConversations {
                folder_id,
                conversations: !conversations,
            }),
        ));
    }

    match &menu.folder {
        MenuFolder::Own {
            account_id,
            folder_id,
            name,
        } => {
            items = items
                .push(menu_item(
                    icon::plus(),
                    t!("main.sidebar.new_folder"),
                    folder(FolderCommand::Create {
                        account_id: account_id.clone(),
                        parent: Some((folder_id.clone(), name.clone())),
                    }),
                ))
                .push(menu_item(
                    icon::pencil(),
                    t!("main.sidebar.rename_folder"),
                    folder(FolderCommand::Rename {
                        account_id: account_id.clone(),
                        folder_id: folder_id.clone(),
                        name: name.clone(),
                    }),
                ))
                .push(menu_item(
                    icon::folder(),
                    t!("main.sidebar.move_folder"),
                    folder(FolderCommand::Move {
                        account_id: account_id.clone(),
                        folder_id: folder_id.clone(),
                        name: name.clone(),
                    }),
                ));
        }
        MenuFolder::System { account_ids, .. } => {
            items = push_new_folder(items, account_ids);
        }
        MenuFolder::Unmanaged => {}
    }

    if let Some((up, down)) = menu.shift {
        if up {
            items = items.push(menu_item(
                icon::arrow_up(),
                t!("main.sidebar.move_up"),
                SidebarMessage::ShiftRow {
                    scope: scope.clone(),
                    index,
                    up: true,
                },
            ));
        }
        if down {
            items = items.push(menu_item(
                icon::arrow_down(),
                t!("main.sidebar.move_down"),
                SidebarMessage::ShiftRow {
                    scope: scope.clone(),
                    index,
                    up: false,
                },
            ));
        }
    }

    match menu.folder {
        MenuFolder::Own {
            account_id,
            folder_id,
            name,
        } => {
            items = items
                .push(menu_item(
                    icon::x(),
                    t!("main.sidebar.delete_folder"),
                    folder(FolderCommand::Delete {
                        account_id: account_id.clone(),
                        folder_id: folder_id.clone(),
                        name: name.clone(),
                    }),
                ))
                .push(menu_item(
                    icon::check(),
                    t!("main.sidebar.mark_all_read"),
                    folder(FolderCommand::MarkAllRead {
                        account_ids: vec![account_id.clone()],
                        folder_id: folder_id.clone(),
                    }),
                ))
                .push(menu_item(
                    icon::trash(),
                    t!("main.sidebar.empty_folder"),
                    folder(FolderCommand::Empty {
                        account_id,
                        folder_id,
                        name,
                    }),
                ));
        }
        MenuFolder::System {
            account_ids,
            folder_id: Some(folder_id),
        } if !account_ids.is_empty() => {
            items = items.push(menu_item(
                icon::check(),
                t!("main.sidebar.mark_all_read"),
                folder(FolderCommand::MarkAllRead {
                    account_ids,
                    folder_id,
                }),
            ));
        }
        MenuFolder::System { .. } | MenuFolder::Unmanaged => {}
    }

    if matches!(scope, ViewScope::AllAccounts) {
        return items;
    }
    items.push(menu_item(
        icon::minus(),
        t!("main.sidebar.add_separator_below"),
        SidebarMessage::AddSeparatorBelow(scope.clone(), menu.root_index),
    ))
}

/// The right-click menu card, ending with "Reset Folder Order".
fn menu_card<'a>(
    scope: &ViewScope,
    items: iced::widget::Column<'a, SidebarMessage>,
) -> Element<'a, SidebarMessage> {
    let items = if matches!(scope, ViewScope::AllAccounts) {
        items
    } else {
        items.push(widgets::divider()).push(menu_item(
            icon::undo(),
            t!("main.sidebar.reset_folder_order"),
            SidebarMessage::ResetOrder(scope.clone()),
        ))
    };
    container(items)
        .padding(PAD_DROPDOWN)
        .style(theme::ContainerClass::SelectMenu.style())
        .into()
}

/// Use the section under the pointer, even when a different account
/// is selected. Blank space in the unified section has no layout menu.
pub(super) fn background_menu<'a>(
    sidebar: &'a Sidebar,
    clicked_account: Option<&str>,
) -> Option<Element<'a, SidebarMessage>> {
    let scope = if sidebar.show_all_sections() {
        ViewScope::Account(clicked_account?.to_owned())
    } else {
        sidebar.selected_scope.clone()
    };
    if matches!(scope, ViewScope::AllAccounts) {
        return None;
    }
    let mut items = push_new_folder(
        column![].spacing(SPACE_XXS),
        &scope_accounts(sidebar, &scope),
    );
    if let Some(last) = current_order(sidebar, &scope).len().checked_sub(1) {
        items = items.push(menu_item(
            icon::minus(),
            t!("main.sidebar.add_separator"),
            SidebarMessage::AddSeparatorBelow(scope.clone(), last),
        ));
    }
    Some(menu_card(&scope, items))
}

/// "New Folder" at the top level of the account, when exactly one account
/// is meant: a folder belongs to one mailbox, so a place shared by several
/// accounts (the unified section) or by none (a shared mailbox, a public
/// folder) offers none, as in Outlook.
fn push_new_folder<'a>(
    items: iced::widget::Column<'a, SidebarMessage>,
    account_ids: &[String],
) -> iced::widget::Column<'a, SidebarMessage> {
    let [account_id] = account_ids else {
        return items;
    };
    items.push(menu_item(
        icon::plus(),
        t!("main.sidebar.new_folder"),
        SidebarMessage::Folder(FolderCommand::Create {
            account_id: account_id.clone(),
            parent: None,
        }),
    ))
}

/// Menu of an account's section header: everything in it targets that
/// account, whichever account the scope selector shows.
pub(super) fn account_menu_items<'a>(
    sidebar: &Sidebar,
    account_id: &str,
) -> iced::widget::Column<'a, SidebarMessage> {
    let scope = ViewScope::Account(account_id.to_owned());
    let mut items = column![menu_item(
        icon::plus(),
        t!("main.sidebar.new_folder"),
        SidebarMessage::Folder(FolderCommand::Create {
            account_id: account_id.to_owned(),
            parent: None,
        }),
    )]
    .spacing(SPACE_XXS);
    if let Some(last) = current_order(sidebar, &scope).len().checked_sub(1) {
        items = items.push(menu_item(
            icon::minus(),
            t!("main.sidebar.add_separator"),
            SidebarMessage::AddSeparatorBelow(scope, last),
        ));
    }
    items
}

/// Float the right-click menu below `row_el`.
pub(super) fn with_row_menu<'a>(
    scope: &ViewScope,
    row_el: Element<'a, SidebarMessage>,
    items: iced::widget::Column<'a, SidebarMessage>,
) -> Element<'a, SidebarMessage> {
    crate::ui::anchored_overlay::anchored_overlay(row_el)
        .popup(menu_card(scope, items))
        .popup_width(SIDEBAR_MIN_WIDTH)
        .position(crate::ui::anchored_overlay::AnchorPosition::Below)
        .on_dismiss(SidebarMessage::CloseRowMenu)
        .into()
}

/// Float a right-click menu of `items` below `row_el`, for a row that is no
/// folder: a smart folder, a label or their section. No folder-order item
/// ends it.
pub(super) fn with_item_menu<'a>(
    row_el: Element<'a, SidebarMessage>,
    items: iced::widget::Column<'a, SidebarMessage>,
) -> Element<'a, SidebarMessage> {
    crate::ui::anchored_overlay::anchored_overlay(row_el)
        .popup(
            container(items)
                .padding(PAD_DROPDOWN)
                .style(theme::ContainerClass::SelectMenu.style()),
        )
        .popup_width(SIDEBAR_MIN_WIDTH)
        .position(crate::ui::anchored_overlay::AnchorPosition::Below)
        .on_dismiss(SidebarMessage::CloseRowMenu)
        .into()
}

/// The menu of a Smart Folders or Labels section: one item per row it
/// hides, each showing it again, or a line saying it hides none, then the
/// item hiding the whole section (the settings show it again).
pub(super) fn hidden_items_menu<'a>(
    section: crate::sidebar_sections::SidebarSection,
    hidden: Vec<(crate::sidebar_sections::HiddenItem, String)>,
) -> iced::widget::Column<'a, SidebarMessage> {
    let mut items = column![].spacing(SPACE_XXS);
    if hidden.is_empty() {
        items = items.push(
            container(
                text(t!("main.sidebar.nothing_hidden"))
                    .size(TEXT_MD)
                    .style(theme::TextClass::Tertiary.style()),
            )
            .padding(PAD_NAV_ITEM),
        );
    }
    for (item, name) in hidden {
        items = items.push(menu_item(
            icon::eye(),
            t!("main.sidebar.show_item", name = name),
            SidebarMessage::SetItemShown(item, true),
        ));
    }
    items.push(menu_item(
        icon::eye_off(),
        t!("main.sidebar.hide_section"),
        SidebarMessage::SetSectionShown(section, false),
    ))
}

pub(super) fn menu_item<'a>(
    ico: iced::widget::Text<'a>,
    label: std::borrow::Cow<'a, str>,
    on_press: SidebarMessage,
) -> Element<'a, SidebarMessage> {
    button(
        row![
            container(ico.size(ICON_MD).style(text::secondary))
                .width(SLOT_DROPDOWN)
                .height(SLOT_DROPDOWN)
                .align_x(Alignment::Center)
                .align_y(Alignment::Center),
            container(text(label).size(TEXT_MD).style(text::base)).align_y(Alignment::Center),
        ]
        .spacing(SPACE_XS)
        .align_y(Alignment::Center),
    )
    .on_press(on_press)
    .padding(PAD_NAV_ITEM)
    .height(DROPDOWN_ITEM_HEIGHT)
    .style(theme::ButtonClass::Dropdown { selected: false }.style())
    .width(Length::Fill)
    .into()
}

pub(super) fn sidebar_nav_selection_is_active(
    sidebar: &Sidebar,
    selection: &SidebarSelection,
) -> bool {
    sidebar.active_pinned_search.is_none() && sidebar.selection == *selection
}

pub(crate) fn universal_folder_icon<'a>(id: &str) -> iced::widget::Text<'a> {
    match id {
        "INBOX" => icon::inbox(),
        "OUTBOX" => icon::outbox(),
        "SCHEDULED" => icon::clock(),
        "STARRED" => icon::star(),
        "SNOOZED" => icon::clock(),
        "SENT" => icon::send(),
        "DRAFT" => icon::file_text(),
        "archive" => icon::archive(),
        "TRASH" => icon::trash(),
        "SPAM" => icon::alert_triangle(),
        "all-mail" => icon::mail(),
        _ => icon::folder(),
    }
}
