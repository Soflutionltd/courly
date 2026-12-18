use std::collections::{HashMap, HashSet};

use iced::widget::{Space, button, container, mouse_area, row, text};
use iced::{Alignment, Element, Length, Task};

use crate::icon;
use crate::ui::layout::*;
use crate::ui::move_menu::MoveDestination;
use crate::ui::theme;
use crate::ui::widgets;
use rtsk::db::queries_extra::navigation::{FolderKind, NavigationFolder, NavigationState};
use rtsk::scope::ViewScope;
use types::{FolderId, SidebarSelection};

use super::nav::{FolderMenu, MenuFolder};
use super::order::{self, SidebarEntry};
use super::search_here::build_search_here_user_folder_prefix;
use super::{
    FolderCommand, FolderZone, MoveTarget, RowMenuAnchor, Sidebar, SidebarEvent, SidebarMessage,
    SidebarTextSize,
};

/// A node in the depth-first tree traversal.
struct TreeNode<'a> {
    folder: &'a NavigationFolder,
    depth: u16,
}

/// Maximum nesting depth to prevent cycles from crashing the renderer.
const MAX_TREE_DEPTH: u16 = 10;

/// Indent step per tree depth level.
const TREE_INDENT: f32 = SPACE_MD;

/// One top-level user folder with its visible-or-not subtree.
pub(super) struct AccountRoot<'a> {
    pub folder: &'a NavigationFolder,
    descendants: Vec<TreeNode<'a>>,
}

/// A section's user-created folders as top-level roots, each carrying its
/// subtree. Empty for the All-Accounts section (user folders don't
/// aggregate across accounts).
pub(super) struct AccountForest<'a> {
    folders: Vec<&'a NavigationFolder>,
    pub roots: Vec<AccountRoot<'a>>,
}

pub(super) fn account_forest<'a>(sidebar: &'a Sidebar, scope: &ViewScope) -> AccountForest<'a> {
    if matches!(scope, ViewScope::AllAccounts) {
        return AccountForest {
            folders: Vec::new(),
            roots: Vec::new(),
        };
    }

    let folders: Vec<&NavigationFolder> = sidebar
        .section_nav(scope)
        .map(|ns| &ns.folders[..])
        .unwrap_or(&[])
        .iter()
        .filter(|f| matches!(f.folder_kind, FolderKind::AccountFolder))
        .map(|folder| sidebar.projected_folder(scope, folder))
        .collect();

    let mut roots: Vec<AccountRoot<'_>> = Vec::new();
    for node in tree_sort(&folders) {
        match roots.last_mut() {
            Some(root) if node.depth > 0 => root.descendants.push(node),
            _ => roots.push(AccountRoot {
                folder: node.folder,
                descendants: Vec::new(),
            }),
        }
    }
    AccountForest { folders, roots }
}

impl AccountForest<'_> {
    fn has_children(&self, folder: &NavigationFolder) -> bool {
        self.folders
            .iter()
            .any(|f| f.parent_id.as_deref() == Some(&folder.id))
    }

    /// Chevron state for a root row, `None` when it has no subfolders.
    pub(super) fn root_tree_state(
        &self,
        sidebar: &Sidebar,
        scope: &ViewScope,
        root: &AccountRoot<'_>,
    ) -> Option<(bool, bool)> {
        self.has_children(root.folder)
            .then(|| (true, sidebar.folder_collapsed(scope, &root.folder.id)))
    }

    /// Rows for the subfolders of `root`, skipping collapsed branches.
    pub(super) fn descendant_rows<'a>(
        &self,
        sidebar: &'a Sidebar,
        scope: &ViewScope,
        root: &AccountRoot<'a>,
        root_index: usize,
    ) -> Vec<Element<'a, SidebarMessage>> {
        let id_to_folder: HashMap<&str, &NavigationFolder> =
            self.folders.iter().map(|f| (f.id.as_str(), *f)).collect();

        let active = sidebar.motion.current().and_then(|(key, slide)| match key {
            super::Branch::Folder(id) => Some((id.as_str(), slide)),
            _ => None,
        });
        let mut rows = Vec::new();
        let mut branch = Vec::new();
        let mut insert_at = 0;
        let gap = sidebar.density.nav_row_gap();
        for node in &root.descendants {
            let mut moving = false;
            if is_hidden_by_collapsed_ancestor(node.folder, &id_to_folder, |id| {
                if active.is_some_and(|(target, _)| id == target) {
                    moving = true;
                    return false;
                }
                sidebar.folder_collapsed(scope, id)
            }) {
                continue;
            }
            let tree_state = Some((
                self.has_children(node.folder),
                sidebar.folder_collapsed(scope, &node.folder.id),
            ));
            let row = folder_row(
                sidebar,
                (scope, root_index),
                node.folder,
                TREE_INDENT * f32::from(node.depth),
                tree_state,
            );
            if moving {
                insert_at = rows.len();
                branch.push(row);
            } else {
                rows.push(row);
            }
        }
        // Depth-first order makes all visible descendants a single contiguous block.
        if let Some((_, slide)) = active
            && !branch.is_empty()
        {
            let group = iced::widget::Column::with_children(branch).spacing(gap);
            rows.insert(insert_at, slide.vertical(group.into(), 0.0));
        }
        rows
    }
}

pub(super) fn is_folder_active(
    sidebar: &Sidebar,
    scope: &ViewScope,
    folder: &NavigationFolder,
) -> bool {
    sidebar.selected_scope == *scope
        && sidebar.active_pinned_search.is_none()
        && matches!(
            &sidebar.selection,
            SidebarSelection::ProviderFolder(fid) if fid.as_str() == folder.id
        )
}

/// Treat the first visible folder of a hidden branch as a root, so
/// its descendants retain their hierarchy and cannot become move targets
/// for their own ancestor.
fn tree_sort<'a>(folders: &[&'a NavigationFolder]) -> Vec<TreeNode<'a>> {
    let visible: HashSet<_> = folders.iter().map(|f| f.id.as_str()).collect();
    let mut children_of: HashMap<Option<&str>, Vec<&NavigationFolder>> = HashMap::new();
    for f in folders {
        children_of
            .entry(f.parent_id.as_deref().filter(|id| visible.contains(id)))
            .or_default()
            .push(f);
    }

    let mut result = Vec::with_capacity(folders.len());

    fn walk<'a>(
        parent: Option<&str>,
        depth: u16,
        children_of: &HashMap<Option<&str>, Vec<&'a NavigationFolder>>,
        result: &mut Vec<TreeNode<'a>>,
    ) {
        if depth > MAX_TREE_DEPTH {
            return;
        }
        let Some(children) = children_of.get(&parent) else {
            return;
        };
        for child in children {
            result.push(TreeNode {
                folder: child,
                depth,
            });
            walk(Some(&child.id), depth + 1, children_of, result);
        }
    }

    walk(None, 0, &children_of, &mut result);

    let in_tree: HashSet<&str> = result.iter().map(|n| n.folder.id.as_str()).collect();
    for f in folders {
        if !in_tree.contains(f.id.as_str()) {
            result.push(TreeNode {
                folder: f,
                depth: 0,
            });
        }
    }

    result
}

fn is_hidden_by_collapsed_ancestor(
    folder: &NavigationFolder,
    id_to_folder: &HashMap<&str, &NavigationFolder>,
    mut collapsed: impl FnMut(&str) -> bool,
) -> bool {
    let mut current_parent = folder.parent_id.as_deref();
    let mut depth = 0u16;
    while let Some(pid) = current_parent {
        if collapsed(pid) {
            return true;
        }
        if depth >= MAX_TREE_DEPTH {
            break;
        }
        depth += 1;
        current_parent = id_to_folder.get(pid).and_then(|f| f.parent_id.as_deref());
    }
    false
}

/// Padded content of one folder row: optional indent / chevron, the folder
/// icon and name, and the unread badge. Matches the visual weight of
/// `widgets::nav_button` in the surrounding section.
pub(super) fn folder_row_content<'a>(
    folder: &'a NavigationFolder,
    indent: f32,
    tree_state: Option<(bool, bool)>,
    active: bool,
    text_size: SidebarTextSize,
    density: Density,
) -> Element<'a, SidebarMessage> {
    // The disclosure lives in the existing gutter. Only depth moves the icon.
    let mut item_row = row![].spacing(MAILBOX_GAP).align_y(Alignment::Center);
    let icon_size = text_size.scale(MAILBOX_ICON);
    let line = text::LineHeight::Absolute(icon_size.into());
    let mut padding = density.nav_item_padding();
    padding.left += indent;
    let lbl_style: fn(&iced::Theme) -> text::Style = if active {
        theme::TextClass::Accent.style()
    } else {
        theme::TextClass::Muted.style()
    };
    item_row = item_row
        .push(
            icon::folder()
                .size(icon_size)
                .line_height(line)
                .style(lbl_style),
        )
        .push(
            text(&folder.name)
                .size(text_size.scale(TEXT_LG))
                .line_height(line)
                .font(widgets::mailbox_font(active))
                .wrapping(text::Wrapping::None)
                .ellipsis(text::Ellipsis::End)
                .width(Length::Fill)
                .style(lbl_style),
        );

    if folder.unread_count() > 0 {
        item_row = item_row.push(widgets::mailbox_count(folder.unread_count(), active));
    }

    let base = container(item_row).padding(padding).width(Length::Fill);
    let Some((true, collapsed)) = tree_state else {
        return base.into();
    };
    let glyph = if collapsed {
        icon::chevron_right()
    } else {
        icon::chevron_down()
    };
    let disclosure = button(glyph.size(8).style(theme::TextClass::Tertiary.style()))
        .padding(0)
        .on_press(SidebarMessage::ToggleFolderExpand(folder.id.clone()))
        .style(theme::ButtonClass::Ghost.style());
    iced::widget::stack![
        base,
        container(disclosure)
            .padding(iced::Padding::new(0.).left(indent))
            .center_y(Length::Fill)
    ]
    .into()
}

/// A subfolder row: selectable, right-click opens the folder menu, whose
/// separator goes below its top-level ancestor at `root_index`.
fn folder_row<'a>(
    sidebar: &'a Sidebar,
    (scope, root_index): (&ViewScope, usize),
    folder: &'a NavigationFolder,
    indent: f32,
    tree_state: Option<(bool, bool)>,
) -> Element<'a, SidebarMessage> {
    let active = is_folder_active(sidebar, scope, folder);
    let entry = SidebarEntry::Folder(folder.id.clone());
    let hit = mouse_area(folder_row_content(
        folder,
        indent,
        tree_state,
        active,
        sidebar.text_size,
        sidebar.density,
    ))
    .on_press(SidebarMessage::RowPress(scope.clone(), entry.clone()))
    .on_release(SidebarMessage::RowRelease(scope.clone(), entry));
    let label_btn: Element<'_, SidebarMessage> = button(hit)
        .on_press(SidebarMessage::SelectIn(
            scope.clone(),
            SidebarSelection::ProviderFolder(FolderId::from(folder.id.clone())),
        ))
        .padding(0)
        .style(theme::ButtonClass::Nav { active }.style())
        .width(Length::Fill)
        .into();

    let query_prefix = build_search_here_user_folder_prefix(&folder.name, sidebar, scope);
    let mut row_el: Element<'a, SidebarMessage> = mouse_area(label_btn)
        .on_right_press(SidebarMessage::OpenChildMenu {
            scope: scope.clone(),
            folder_id: folder.id.clone(),
            root_index,
        })
        .on_enter(SidebarMessage::FolderEnter(
            scope.clone(),
            folder.id.clone(),
        ))
        .on_exit(SidebarMessage::FolderExit(scope.clone(), folder.id.clone()))
        .into();
    if sidebar.is_drop_target(scope, &folder.id) {
        row_el = container(row_el)
            .style(theme::ContainerClass::DropTarget.style())
            .width(Length::Fill)
            .into();
    }
    row_el = drop_zones(sidebar, scope, &folder.id, false, row_el);
    let menu_open = matches!(
        &sidebar.row_menu,
        Some(RowMenuAnchor::Child { scope: menu_scope, folder_id, .. })
            if *folder_id == folder.id && menu_scope == scope
    );
    if !menu_open {
        return row_el;
    }
    let menu = FolderMenu {
        query_prefix,
        root_index,
        shift: None,
        folder: MenuFolder::own(scope, folder),
        favorite: super::nav::favorite_folder(scope, &folder.id),
    };
    super::nav::with_row_menu(
        scope,
        row_el,
        super::nav::folder_menu_items(sidebar, scope, menu, root_index),
    )
}

/// Where messages can move from the folder `current`: Inbox, Archive,
/// Trash and Junk, then the account's own folders in tree order.
pub(crate) fn message_destinations(
    nav: &NavigationState,
    current: Option<&str>,
) -> Vec<MoveDestination> {
    const SYSTEM: [&str; 4] = ["INBOX", "archive", "TRASH", "SPAM"];
    let system = SYSTEM.iter().filter_map(|id| {
        nav.folders
            .iter()
            .find(|f| matches!(f.folder_kind, FolderKind::Universal) && f.id == *id)
    });
    let own: Vec<&NavigationFolder> = nav
        .folders
        .iter()
        .filter(|f| matches!(f.folder_kind, FolderKind::AccountFolder))
        .collect();
    system
        .map(|folder| (folder, 0))
        .chain(
            tree_sort(&own)
                .into_iter()
                .map(|node| (node.folder, node.depth)),
        )
        .filter(|(folder, _)| current != Some(folder.id.as_str()))
        .map(|(folder, depth)| MoveDestination {
            id: folder.id.clone(),
            name: super::folder_display_name(folder).into_owned(),
            depth,
            system: matches!(folder.folder_kind, FolderKind::Universal),
        })
        .collect()
}

impl Sidebar {
    pub(super) fn folder_collapsed(&self, scope: &ViewScope, id: &str) -> bool {
        self.collapsed_folders.contains(id)
            && !self.pending_folder_moves.iter().any(|pending| {
                &pending.scope == scope && pending.folder.parent_id.as_deref() == Some(id)
            })
    }

    pub(super) fn projected_folder<'a>(
        &'a self,
        scope: &ViewScope,
        folder: &'a NavigationFolder,
    ) -> &'a NavigationFolder {
        self.pending_folder_moves
            .iter()
            .find(|pending| &pending.scope == scope && pending.folder.id == folder.id)
            .map_or(folder, |pending| &pending.folder)
    }

    pub(crate) fn begin_folder_move(&mut self, account: &str, source: &str, parent: &str) -> bool {
        let scope = ViewScope::Account(account.to_owned());
        if !self.can_nest(&scope, source, parent) {
            return false;
        }
        let Some(mut folder) = self.personal_folder(&scope, source).cloned() else {
            return false;
        };
        folder.parent_id = Some(parent.to_owned());
        let root_index = super::nav::current_order(self, &scope)
            .iter()
            .position(|entry| matches!(entry, SidebarEntry::Folder(id) if id == source));
        self.pending_folder_moves.push(super::PendingFolderMove {
            scope,
            folder,
            root_index,
        });
        true
    }

    pub(crate) fn finish_folder_move(&mut self, account: &str, source: &str, succeeded: bool) {
        let scope = ViewScope::Account(account.to_owned());
        let Some(index) = self
            .pending_folder_moves
            .iter()
            .position(|pending| pending.scope == scope && pending.folder.id == source)
        else {
            return;
        };
        let pending = self.pending_folder_moves.remove(index).folder;
        if !succeeded {
            return;
        }
        if let Some(parent) = &pending.parent_id {
            self.collapsed_folders.remove(parent);
        }
        // Keep both views consistent until the refreshed navigation arrives.
        let commit = |nav: &mut NavigationState| {
            if let Some(folder) = nav.folders.iter_mut().find(|f| f.id == source) {
                folder.parent_id.clone_from(&pending.parent_id);
            }
        };
        if let Some(nav) = self.nav_state.as_mut()
            && matches!(&nav.scope, rtsk::db::types::AccountScope::Single(id) if id == account)
        {
            commit(nav);
        }
        if let Some((_, nav)) = self
            .tree
            .as_mut()
            .and_then(|tree| tree.accounts.iter_mut().find(|(id, _)| id == account))
        {
            commit(nav);
        }
    }

    pub(super) fn personal_folder(&self, scope: &ViewScope, id: &str) -> Option<&NavigationFolder> {
        let ViewScope::Account(account) = scope else {
            return None;
        };
        self.section_nav(scope)?.folders.iter().find(|f| {
            f.id == id
                && matches!(f.folder_kind, FolderKind::AccountFolder)
                && f.account_id.as_ref().is_none_or(|owner| owner == account)
                && !order::is_outbox_name(&f.name)
        })
    }

    pub(super) fn can_nest(&self, scope: &ViewScope, source: &str, target: &str) -> bool {
        let (Some(folder), Some(parent)) = (
            self.personal_folder(scope, source),
            self.personal_folder(scope, target),
        ) else {
            return false;
        };
        // Do not build a second move on a branch that may still roll back.
        let pending = |id: &str| {
            self.pending_folder_moves
                .iter()
                .any(|moving| &moving.scope == scope && moving.folder.id == id)
        };
        if pending(source)
            || folder.parent_id.as_deref() == Some(target)
            || folder.rights.as_ref().and_then(|r| r.may_rename) == Some(false)
            || parent.rights.as_ref().and_then(|r| r.may_create_child) == Some(false)
        {
            return false;
        }
        let Some(nav) = self.section_nav(scope) else {
            return false;
        };
        let parents: HashMap<_, _> = nav
            .folders
            .iter()
            .map(|f| (f.id.as_str(), f.parent_id.as_deref()))
            .collect();
        let mut next = Some(target);
        for _ in 0..=parents.len() {
            let Some(id) = next else { return true };
            if id == source || pending(id) {
                return false;
            }
            next = parents.get(id).copied().flatten();
        }
        false
    }

    pub(super) fn finish_personal_drag(
        &mut self,
        scope: &ViewScope,
        from: &SidebarEntry,
        target: &str,
        zone: FolderZone,
    ) -> (Task<SidebarMessage>, Option<SidebarEvent>) {
        let (ViewScope::Account(account), SidebarEntry::Folder(source)) = (scope, from) else {
            return (Task::none(), None);
        };
        if zone == FolderZone::Inside {
            let event = self.can_nest(scope, source, target).then(|| {
                SidebarEvent::Folder(FolderCommand::MoveInto {
                    account_id: account.clone(),
                    folder_id: source.clone(),
                    parent_id: target.to_owned(),
                })
            });
            return (Task::none(), event);
        }
        let mut order = super::nav::current_order(self, scope);
        let Some(index) = order.iter().position(|e| e == from) else {
            return (Task::none(), None);
        };
        let Some(dest) = order
            .iter()
            .position(|e| matches!(e, SidebarEntry::Folder(id) if id == target))
        else {
            return (Task::none(), None);
        };
        let to = dest + usize::from(zone == FolderZone::After) - usize::from(index < dest);
        if index == to || source == target {
            return (Task::none(), None);
        }
        order::move_entry(&mut order, index, to);
        self.save_order(scope, order)
    }

    /// Where `folder_id` can move: the top level, then every folder of the
    /// account outside its own subtree, in tree order.
    pub fn move_targets(&self, account_id: &str, folder_id: &str) -> Vec<MoveTarget> {
        let scope = ViewScope::Account(account_id.to_string());
        let folders: Vec<&NavigationFolder> = self
            .section_nav(&scope)
            .map(|ns| &ns.folders[..])
            .unwrap_or(&[])
            .iter()
            .filter(|f| matches!(f.folder_kind, FolderKind::AccountFolder))
            .map(|folder| self.projected_folder(&scope, folder))
            .collect();
        let mut targets = vec![MoveTarget {
            parent_id: None,
            name: String::new(),
            depth: 0,
        }];
        let mut moved_subtree: Option<u16> = None;
        for node in tree_sort(&folders) {
            if let Some(depth) = moved_subtree {
                if node.depth > depth {
                    continue;
                }
                moved_subtree = None;
            }
            if node.folder.id == folder_id {
                moved_subtree = Some(node.depth);
                continue;
            }
            targets.push(MoveTarget {
                parent_id: Some(node.folder.id.clone()),
                name: node.folder.name.clone(),
                depth: node.depth,
            });
        }
        targets
    }
}

/// The middle targets the provider folder. The narrow edges only arrange
/// top-level rows locally. Use the actual row height at every density.
pub(super) fn drop_zones<'a>(
    sidebar: &Sidebar,
    scope: &ViewScope,
    id: &str,
    root: bool,
    base: Element<'a, SidebarMessage>,
) -> Element<'a, SidebarMessage> {
    // A complete drag can arrive before Iced redraws. Keep release hit
    // testing in place even at rest, including the two reorder edges.
    let drag = sidebar
        .drag
        .as_ref()
        .filter(|drag| drag.personal && drag.scope == *scope);
    let source = drag.and_then(|drag| match &drag.from {
        SidebarEntry::Folder(source) if source != id => Some(source),
        _ => None,
    });
    let edges = root && drag.is_none_or(|drag| drag.top_level);
    let hovered = drag
        .and_then(|drag| drag.zone.as_ref())
        .filter(|(target, _)| target == id)
        .map(|(_, part)| *part);
    // Check ancestry only for the target under the pointer. Rebuilding
    // the entire parent map for every visible row made drags stutter.
    let inside = hovered == Some(FolderZone::Inside);
    let allowed = !inside || source.is_some_and(|source| sidebar.can_nest(scope, source, id));
    let zone = |part, height| {
        let mut area = container(Space::new()).width(Length::Fill).height(height);
        if hovered == Some(part) && !inside {
            area = area.style(|theme: &iced::Theme| iced::widget::container::Style {
                background: Some(theme.palette().primary.base.color.into()),
                border: iced::Border::default().rounded(1),
                ..Default::default()
            });
        }
        let hit = mouse_area(area).on_release(SidebarMessage::FolderZoneRelease(
            scope.clone(),
            id.to_owned(),
            part,
        ));
        if source.is_none() {
            return hit;
        }
        hit.interaction(if allowed {
            iced::mouse::Interaction::Grabbing
        } else {
            iced::mouse::Interaction::NotAllowed
        })
        .on_enter(SidebarMessage::FolderZoneEnter(
            scope.clone(),
            id.to_owned(),
            part,
        ))
        .on_exit(SidebarMessage::FolderZoneExit(
            scope.clone(),
            id.to_owned(),
            part,
        ))
    };
    let overlay: Element<'a, SidebarMessage> = if edges {
        iced::widget::column![
            zone(FolderZone::Before, Length::Fixed(2.0)),
            zone(FolderZone::Inside, Length::Fill),
            zone(FolderZone::After, Length::Fixed(2.0)),
        ]
        .height(Length::Fill)
        .into()
    } else {
        zone(FolderZone::Inside, Length::Fill).into()
    };
    let mut layers = iced::widget::stack![base, overlay];
    if inside {
        let indicator = if allowed {
            icon::arrow_right()
        } else {
            icon::lock()
        };
        let hint = container(indicator.size(12))
            .center(Length::Fixed(18.0))
            .style(move |theme: &iced::Theme| {
                let palette = theme.palette();
                let pair = if allowed {
                    palette.primary.base
                } else {
                    palette.background.strong
                };
                iced::widget::container::Style {
                    background: Some(pair.color.into()),
                    text_color: Some(pair.text),
                    border: iced::Border::default().rounded(9),
                    ..Default::default()
                }
            });
        layers = layers.push(
            container(hint)
                .align_right(Length::Fill)
                .center_y(Length::Fill)
                .padding([0, 4])
                .style(move |theme: &iced::Theme| {
                    let palette = theme.palette();
                    let color = if allowed {
                        palette.primary.base.color
                    } else {
                        palette.background.strong.color
                    };
                    iced::widget::container::Style {
                        background: Some(color.scale_alpha(0.12).into()),
                        border: iced::Border {
                            color,
                            width: 1.0,
                            radius: RADIUS_SM.into(),
                        },
                        ..Default::default()
                    }
                }),
        );
    }
    layers.into()
}
