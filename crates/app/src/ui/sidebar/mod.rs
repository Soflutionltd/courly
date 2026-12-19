use std::borrow::Cow;
use std::collections::HashSet;

use iced::widget::{Space, column, container, mouse_area, row, scrollable};
use iced::{Alignment, Element, Length, Task};
use rust_i18n::t;

use crate::component::Component;
use crate::db::{Account, PinnedPublicFolder, PinnedSearch, SharedMailbox};
use crate::ui::layout::*;
use crate::ui::widgets;
use rtsk::db::queries_extra::navigation::{FolderKind, NavigationFolder, NavigationState};
use rtsk::scope::ViewScope;
use types::{FolderId, SidebarSelection};

mod favorites;
pub mod focus;
mod folders;
mod labels;
mod nav;
pub(crate) mod order;
mod pinned_searches;
mod public_folders;
mod scope;
mod search_here;
mod smart;
mod tree;

pub(crate) use folders::message_destinations;
use labels::labels_section;
use nav::nav_items;
pub(crate) use nav::universal_folder_icon;
use order::{SidebarEntry, SidebarLayouts};
pub(crate) use pinned_searches::format_relative_time;
use public_folders::pinned_public_folders_section;
use scope::scope_dropdown;
use smart::smart_folders;

// ── Messages & Events ──────────────────────────────────

#[derive(Debug, Clone)]
pub enum SidebarMessage {
    ToggleFocus,
    Focus(focus::Change),
    FilterFolders(String),
    SelectAccount(usize),
    SelectAllAccounts,
    CycleAccount,
    Select(SidebarSelection),
    ToggleScopeDropdown,
    /// Fold or unfold the whole folder list under the scope selector.
    ToggleFolders,
    ToggleLabelsSection,
    ToggleSmartFoldersSection,
    ToggleFavoritesSection,
    /// Click on a favourite person, by address.
    SelectFavorite(String),
    /// Add to favourites, or remove from them, from the right-click menu of
    /// a folder or a label.
    ToggleFavoritePlace(crate::favorites::Favorite),
    ToggleFolderExpand(String),
    /// Click on a folder row of the section for this scope.
    SelectIn(ViewScope, SidebarSelection),
    Compose,
    AddAccount,
    ToggleSettings,
    SelectPinnedSearch(i64),
    DismissPinnedSearch(i64),
    RefreshPinnedSearch(i64),
    ToggleMode,
    /// Right-click "Search here" on a label/folder.
    SearchHere(String),
    /// Click a smart folder - execute its query via the unified search pipeline.
    SelectSmartFolder {
        id: String,
        query: String,
    },
    /// Select a shared/delegated mailbox in the scope dropdown.
    /// Carries (account_id, mailbox_id).
    SelectSharedMailbox(String, String),
    /// Select a pinned public folder.
    /// Carries (account_id, folder_id).
    SelectPublicFolder(String, String),
    /// Left press on a folder-section row: a click or the start of a drag.
    /// A press and a release on a row, carrying the row itself rather than
    /// its place: the rows can reload in between (a draft saved, a count
    /// updated) and a place would then name the row next to it.
    RowPress(ViewScope, SidebarEntry),
    RowRelease(ViewScope, SidebarEntry),
    RowHover(ViewScope, usize),
    FolderZoneEnter(ViewScope, String, FolderZone),
    FolderZoneExit(ViewScope, String, FolderZone),
    FolderZoneRelease(ViewScope, String, FolderZone),
    ExpandHoveredFolder(ViewScope, String, SidebarEntry),
    RowExit(ViewScope, usize),
    /// The pointer entered or left a subfolder row, for dropping messages.
    FolderEnter(ViewScope, String),
    FolderExit(ViewScope, String),
    /// Left release anywhere in the folder section: drops a moved row.
    DragEnd,
    DragCancel,
    OpenRowMenu(ViewScope, usize),
    /// Right-click on a subfolder row.
    OpenChildMenu {
        scope: ViewScope,
        folder_id: String,
        root_index: usize,
    },
    /// Right-click on an account's section header.
    OpenAccountMenu(String),
    /// Right-click anywhere else in the sidebar, at this window position.
    OpenBackgroundMenu(iced::Point),
    /// Right-click on a smart folder or a label.
    OpenItemMenu(crate::sidebar_sections::HiddenItem),
    /// Right-click on the Smart Folders or Labels section, outside its rows.
    OpenSectionMenu(crate::sidebar_sections::SidebarSection),
    /// Hide a smart folder or a label from its section (`false`), or show
    /// it there again.
    SetItemShown(crate::sidebar_sections::HiddenItem, bool),
    /// Hide or show a whole section, from its title's menu.
    SetSectionShown(crate::sidebar_sections::SidebarSection, bool),
    CloseRowMenu,
    AddSeparatorBelow(ViewScope, usize),
    RemoveSeparator(ViewScope, u32),
    /// Move the top-level row at this index one place up or down.
    ShiftRow {
        scope: ViewScope,
        index: usize,
        up: bool,
    },
    /// A folder operation picked from the right-click menu.
    Folder(FolderCommand),
    ResetOrder(ViewScope),
    /// Fold or unfold a section of the all-accounts tree, by scope key.
    ToggleSection(String),
    /// Left press on an account header: a fold toggle or the start of a
    /// drag that reorders the accounts.
    SectionPress(String),
    SectionRelease(String),
    SectionHover(String),
    /// The pointer moved over a part of the column that belongs to no
    /// account (`None`), or left the column.
    PointerSection(Option<String>),
    SectionDragEnd,
    SectionDragCancel,
}

/// A provider-folder operation picked from the right-click menu, carried
/// up to the App, which asks for a name, a parent or a confirmation.
#[derive(Debug, Clone, PartialEq)]
pub enum FolderCommand {
    Create {
        account_id: String,
        /// Parent folder (id, name); `None` creates at the top level.
        parent: Option<(String, String)>,
    },
    Rename {
        account_id: String,
        folder_id: String,
        name: String,
    },
    Move {
        account_id: String,
        folder_id: String,
        name: String,
    },
    MoveInto {
        account_id: String,
        folder_id: String,
        parent_id: String,
    },
    MarkAllRead {
        account_ids: Vec<String>,
        folder_id: String,
    },
    Empty {
        account_id: String,
        folder_id: String,
        name: String,
    },
    Delete {
        account_id: String,
        folder_id: String,
        name: String,
    },
    /// List this folder as conversations, or one row per message.
    ShowConversations {
        folder_id: String,
        conversations: bool,
    },
}

/// The folder open in the thread list, for the menu bar's folder actions.
#[derive(Debug, Clone, PartialEq)]
pub struct SelectedFolder {
    /// The accounts it covers: one, or every account for a system folder
    /// of the all-accounts view.
    pub account_ids: Vec<String>,
    pub folder_id: String,
    pub name: String,
    /// One of the account's own folders, which can be renamed, moved,
    /// emptied and deleted.
    pub own: bool,
    /// A real mail folder whose messages can be marked read.
    pub holds_messages: bool,
}

/// A folder another one can move under; `parent_id: None` is the top level.
#[derive(Debug, Clone, PartialEq)]
pub struct MoveTarget {
    pub parent_id: Option<String>,
    pub name: String,
    pub depth: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FolderZone {
    Before,
    Inside,
    After,
}

/// A press on a folder-section row, tracked until release.
#[derive(Debug, Clone)]
pub struct SidebarDrag {
    personal: bool,
    top_level: bool,
    zone: Option<(String, FolderZone)>,
    pub scope: ViewScope,
    pub from: SidebarEntry,
    /// The place the row is shown in while it moves, the rows in between
    /// already shifted; release keeps it there.
    pub to: Option<usize>,
    /// The cursor reached another row, so release drops instead of clicking.
    pub moved: bool,
}

#[derive(Debug, Clone)]
struct PendingFolderMove {
    scope: ViewScope,
    folder: NavigationFolder,
    root_index: Option<usize>,
}

/// A press on an account header, tracked until release.
#[derive(Debug, Clone)]
pub struct SectionDrag {
    pub from: String,
    pub target: Option<String>,
    pub moved: bool,
}

/// Folders for the all-accounts tree: the unified section, then one
/// section per account, keyed by account id.
#[derive(Debug, Clone)]
pub struct NavigationTree {
    pub all: NavigationState,
    pub accounts: Vec<(String, NavigationState)>,
}

/// Whether the sidebar lays its folders out like Outlook: a unified
/// section, then one collapsible section per account.
pub fn shows_tree(scope: &ViewScope, account_count: usize) -> bool {
    account_count >= 2 && matches!(scope, ViewScope::AllAccounts | ViewScope::Account(_))
}

/// Events the sidebar emits upward to the App.
#[derive(Debug, Clone)]
#[allow(dead_code)] // shared-mailbox / public-folder routing is wired one variant at a time
pub enum SidebarEvent {
    Focus(focus::Change),
    AccountSelected(usize),
    AllAccountsSelected,
    SelectionChanged(SidebarSelection),
    Compose,
    AddAccount,
    ToggleSettings,
    PinnedSearchSelected(i64),
    PinnedSearchDismissed(i64),
    PinnedSearchRefreshed(i64),
    ModeToggled,
    /// "Search here" - prefill search bar with a scope query prefix.
    SearchHere {
        query_prefix: String,
    },
    /// A favourite person was clicked: show the mail they sent.
    FavoriteSelected(String),
    /// A folder or a label was added to the favourites or taken out.
    FavoritePlaceToggled(crate::favorites::Favorite),
    /// Smart folder selected - execute its query via the unified search pipeline.
    SmartFolderSelected {
        id: String,
        query: String,
    },
    /// Shared mailbox selected in scope dropdown.
    /// Carries (account_id, mailbox_id).
    SharedMailboxSelected {
        account_id: String,
        mailbox_id: String,
    },
    /// Pinned public folder selected.
    /// Carries (account_id, folder_id).
    PublicFolderSelected {
        account_id: String,
        folder_id: String,
    },
    /// The folder arrangement changed; carries the `sidebar_layout` JSON.
    LayoutChanged(String),
    /// Account sections were dragged into a new order: `(id, sort_order)`.
    AccountsReordered(Vec<(String, i64)>),
    Folder(FolderCommand),
    /// What the column hides changed from a right-click menu: the App keeps
    /// it with the settings and stores it.
    HiddenChanged(crate::sidebar_sections::HiddenSections),
}

// ── State ──────────────────────────────────────────────

#[derive(PartialEq)]
enum Branch {
    Folder(String),
    Account(String),
    All,
}

pub struct Sidebar {
    motion: super::motion::Motion<Branch>,
    pub folder_query: String,
    pub accounts: Vec<Account>,
    pub focus: focus::Focus,
    pub focus_open: bool,
    pub nav_state: Option<NavigationState>,
    pub tree: Option<NavigationTree>,
    /// Folded tree sections, by scope key.
    pub collapsed_sections: HashSet<String>,
    /// Accounts in a standing state that needs the user, whatever their
    /// provider. Their title carries a warning mark that says why.
    pub account_issues: std::collections::HashMap<String, crate::ui::status_bar::AccountIssue>,
    pub section_drag: Option<SectionDrag>,
    /// The account whose section of the tree is under the pointer, blank
    /// space below its last folder included. A right-click on blank space
    /// creates a folder in that account, as in Outlook.
    pub pointer_section: Option<String>,
    pub selected_scope: ViewScope,
    pub selection: SidebarSelection,
    pub scope_dropdown_open: bool,
    single_account: bool,
    pub folders_expanded: bool,
    pub labels_expanded: bool,
    pub smart_folders_expanded: bool,
    /// People and folders put in favourites, set by parent App.
    pub favorites: Vec<crate::favorites::Favorite>,
    /// Parts of the column the reader took out of it, in the settings.
    pub hidden_sections: crate::sidebar_sections::HiddenSections,
    pub favorites_expanded: bool,
    /// Set of folder IDs whose children are collapsed (hidden).
    pub collapsed_folders: HashSet<String>,
    /// Pinned searches, set by parent App before each view.
    pub pinned_searches: Vec<PinnedSearch>,
    /// Currently selected pinned search, set by parent App.
    pub active_pinned_search: Option<i64>,
    /// Shared/delegated mailboxes discovered via Autodiscover.
    pub shared_mailboxes: Vec<SharedMailbox>,
    /// Pinned public folders.
    pub pinned_public_folders: Vec<PinnedPublicFolder>,
    /// Saved folder arrangements per scope.
    pub layouts: SidebarLayouts,
    pub drag: Option<SidebarDrag>,
    // Display pending moves over the latest navigation snapshot until the provider replies.
    pending_folder_moves: Vec<PendingFolderMove>,
    /// Folder-section row whose right-click menu is open.
    pub row_menu: Option<RowMenuAnchor>,
    /// Messages dragged from the list, set by the App while they move.
    pub message_drop: Option<MessageDrop>,
    /// The folder row under the pointer: a drag can reach the sidebar
    /// before it starts, when the pointer moves fast.
    hovered_folder: Option<DropFolder>,
    /// Text size chosen in settings, copied by the App after each message.
    pub text_size: SidebarTextSize,
    /// Row density chosen in settings, copied by the App after each message.
    pub density: Density,
    /// The account of each sent message that has not left yet (in its undo
    /// delay, or being sent), set by the App whenever one enters or leaves
    /// the outbox. The database does not know them; the outbox count adds
    /// them.
    pub held_sends: Vec<String>,
    /// Where the list shows conversations, copied by the App when it
    /// changes: the folder menu offers the other choice.
    pub message_grouping: crate::message_grouping::MessageGrouping,
}

/// The sidebar's text size setting, as an offset from the default sizes.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct SidebarTextSize {
    offset: f32,
}

impl SidebarTextSize {
    pub fn from_setting(value: &str) -> Self {
        let offset = match value {
            "XSmall" => -2.0,
            "Small" => -1.0,
            "Large" => 1.0,
            "XLarge" => 2.0,
            _ => 0.0,
        };
        Self { offset }
    }

    /// `base` resized by the setting.
    pub fn scale(self, base: f32) -> f32 {
        base + self.offset
    }

    /// Folder rows, as `nav_button_content` draws them.
    pub fn nav(self, density: Density) -> widgets::NavSize {
        widgets::NavSize::Sized {
            text: self.scale(TEXT_XL),
            icon: self.scale(MAILBOX_ICON),
            pad: density.nav_item_padding(),
        }
    }
}

/// System folders messages can be dropped on.
const MESSAGE_DROP_SYSTEM: [&str; 4] = ["INBOX", "archive", "TRASH", "SPAM"];
/// The one system folder that takes messages from another account: a copy
/// lands as received mail, which only the Inbox is for.
const CROSS_ACCOUNT_SYSTEM_DROP: &str = "INBOX";

/// Messages being dragged over the sidebar.
#[derive(Debug, Clone, PartialEq)]
pub struct MessageDrop {
    /// The accounts the dragged messages belong to.
    pub accounts: Vec<String>,
    pub target: Option<DropFolder>,
}

/// A folder row messages would be dropped on.
#[derive(Debug, Clone, PartialEq)]
pub struct DropFolder {
    pub scope: ViewScope,
    pub folder_id: String,
}

/// Where the folder-section right-click menu is open.
#[derive(Debug, Clone, PartialEq)]
pub enum RowMenuAnchor {
    /// A top-level row, by its index in its section's folder order.
    Entry(ViewScope, usize),
    /// A subfolder row; separators go below its top-level ancestor, since
    /// only top-level rows can be reordered.
    Child {
        scope: ViewScope,
        folder_id: String,
        root_index: usize,
    },
    /// An account's section header, by account id.
    Account(String),
    /// Empty space or a non-folder row, at the clicked window position,
    /// with the account whose part of the tree was clicked, if any.
    Background(iced::Point, Option<String>),
    /// A smart folder or a label.
    Item(crate::sidebar_sections::HiddenItem),
    /// The Smart Folders or Labels section, which lists what it hides.
    Section(crate::sidebar_sections::SidebarSection),
}

impl Sidebar {
    pub fn new() -> Self {
        Self {
            accounts: Vec::new(),
            focus: Default::default(),
            focus_open: false,
            folder_query: String::new(),
            nav_state: None,
            tree: None,
            motion: Default::default(),
            collapsed_sections: HashSet::new(),
            account_issues: std::collections::HashMap::new(),
            section_drag: None,
            pointer_section: None,
            selected_scope: ViewScope::AllAccounts,
            selection: SidebarSelection::Inbox,
            scope_dropdown_open: false,
            single_account: false,
            folders_expanded: true,
            labels_expanded: true,
            smart_folders_expanded: true,
            hidden_sections: crate::sidebar_sections::HiddenSections::default(),
            favorites: Vec::new(),
            favorites_expanded: true,
            collapsed_folders: HashSet::new(),
            pinned_searches: Vec::new(),
            active_pinned_search: None,
            shared_mailboxes: Vec::new(),
            pinned_public_folders: Vec::new(),
            layouts: SidebarLayouts::default(),
            drag: None,
            pending_folder_moves: Vec::new(),
            row_menu: None,
            message_drop: None,
            hovered_folder: None,
            text_size: SidebarTextSize::default(),
            density: Density::default(),
            held_sends: Vec::new(),
            message_grouping: crate::message_grouping::MessageGrouping::default(),
        }
    }

    /// How many sent messages that have not left yet the outbox of `scope`
    /// counts: every one for all accounts, those of the account otherwise.
    pub(super) fn held_send_count(&self, scope: &ViewScope) -> i64 {
        let count = match scope {
            ViewScope::AllAccounts => self
                .held_sends
                .iter()
                .filter(|id| self.focus.allows(id))
                .count(),
            ViewScope::Account(account_id) => self
                .held_sends
                .iter()
                .filter(|held| *held == account_id && self.focus.allows(held))
                .count(),
            _ => 0,
        };
        i64::try_from(count).unwrap_or(i64::MAX)
    }

    /// Messages from these accounts start moving over the sidebar.
    pub fn start_message_drop(&mut self, accounts: Vec<String>) {
        self.message_drop = Some(MessageDrop {
            accounts,
            target: None,
        });
        self.update_drop_target();
    }

    fn hover_folder(&mut self, scope: &ViewScope, folder_id: &str) {
        self.hovered_folder = Some(DropFolder {
            scope: scope.clone(),
            folder_id: folder_id.to_string(),
        });
        self.update_drop_target();
    }

    fn leave_folder(&mut self, scope: &ViewScope, folder_id: &str) {
        if self
            .hovered_folder
            .as_ref()
            .is_some_and(|f| f.scope == *scope && f.folder_id == folder_id)
        {
            self.hovered_folder = None;
            self.update_drop_target();
        }
    }

    fn update_drop_target(&mut self) {
        let target = self
            .hovered_folder
            .clone()
            .filter(|folder| self.accepts_drop(folder));
        if let Some(drop) = self.message_drop.as_mut() {
            drop.target = target;
        }
    }

    /// The dragged messages can go to Inbox, Archive, Trash or Junk, or to
    /// a folder of the one account they all belong to. Messages of other
    /// accounts can go to the Inbox or a folder of an account none of them
    /// belongs to: they are copied there and leave their own account.
    fn accepts_drop(&self, folder: &DropFolder) -> bool {
        let Some(drop) = self.message_drop.as_ref() else {
            return false;
        };
        let own_folder = self.section_nav(&folder.scope).is_some_and(|nav| {
            nav.folders.iter().any(|f| {
                f.id == folder.folder_id && matches!(f.folder_kind, FolderKind::AccountFolder)
            })
        });
        let destination = own_folder || MESSAGE_DROP_SYSTEM.contains(&folder.folder_id.as_str());
        destination
            && match &folder.scope {
                ViewScope::AllAccounts => !own_folder,
                ViewScope::Account(id) if drop.accounts.iter().all(|a| a == id) => true,
                ViewScope::Account(id) => {
                    !drop.accounts.contains(id)
                        && (own_folder || folder.folder_id == CROSS_ACCOUNT_SYSTEM_DROP)
                }
                _ => false,
            }
    }

    /// Open the folder messages were dropped on, the way a click on its
    /// row does.
    pub(crate) fn open_drop_folder(&mut self, folder: &DropFolder) -> Option<SidebarEvent> {
        self.select_in(
            folder.scope.clone(),
            universal_folder_selection(&folder.folder_id),
        )
        .1
    }

    /// Whether this folder row is where the dragged messages would land.
    pub(super) fn is_drop_target(&self, scope: &ViewScope, folder_id: &str) -> bool {
        self.message_drop
            .as_ref()
            .and_then(|drop| drop.target.as_ref())
            .is_some_and(|t| t.scope == *scope && t.folder_id == folder_id)
    }

    fn entry_at(&self, scope: &ViewScope, index: usize) -> Option<SidebarEntry> {
        nav::displayed_order(self, scope).into_iter().nth(index)
    }

    fn save_order(
        &mut self,
        scope: &ViewScope,
        mut order: Vec<SidebarEntry>,
    ) -> (Task<SidebarMessage>, Option<SidebarEvent>) {
        self.row_menu = None;
        // A local reorder must not forget a temporarily hidden root. Resolve
        // filters out confirmed children when this layout is read back.
        for pending in self.pending_folder_moves.iter().rev() {
            if pending.scope == *scope
                && let Some(index) = pending.root_index
            {
                order.insert(
                    index.min(order.len()),
                    SidebarEntry::Folder(pending.folder.id.clone()),
                );
            }
        }
        self.layouts.set(order::scope_key(scope), order);
        (
            Task::none(),
            Some(SidebarEvent::LayoutChanged(self.layouts.to_json())),
        )
    }

    /// Whether the folders show as the all-accounts tree.
    pub fn shows_tree(&self) -> bool {
        self.tree.is_some()
            && shows_tree(
                &self.selected_scope,
                self.accounts.iter().filter(|a| !a.is_deleting).count(),
            )
    }

    /// Folders of the section for `scope`: a tree section, or the whole
    /// sidebar when it shows the selected scope alone.
    pub(super) fn section_nav(&self, scope: &ViewScope) -> Option<&NavigationState> {
        if let Some(tree) = self.tree.as_ref().filter(|_| self.shows_tree()) {
            return match scope {
                ViewScope::AllAccounts => Some(&tree.all),
                ViewScope::Account(id) => tree
                    .accounts
                    .iter()
                    .find(|(account_id, _)| account_id == id)
                    .map(|(_, nav)| nav),
                _ => None,
            };
        }
        self.nav_state
            .as_ref()
            .filter(|_| *scope == self.selected_scope)
    }

    /// Select `selection` in the section for `scope`, switching scope
    /// when the row belongs to another section of the tree.
    fn select_in(
        &mut self,
        scope: ViewScope,
        selection: SidebarSelection,
    ) -> (Task<SidebarMessage>, Option<SidebarEvent>) {
        if scope == self.selected_scope {
            return self.update(SidebarMessage::Select(selection));
        }
        let event = match &scope {
            ViewScope::Account(id) => {
                let Some(index) = self.accounts.iter().position(|a| a.id == *id) else {
                    return (Task::none(), None);
                };
                SidebarEvent::AccountSelected(index)
            }
            _ => SidebarEvent::AllAccountsSelected,
        };
        self.row_menu = None;
        self.scope_dropdown_open = false;
        self.selection = selection;
        self.selected_scope = scope;
        (Task::none(), Some(event))
    }

    /// Move the account `from` to the place of `to` and renumber.
    fn move_account(&mut self, from: &str, to: &str) -> Option<SidebarEvent> {
        let from = self.accounts.iter().position(|a| a.id == from)?;
        let to = self.accounts.iter().position(|a| a.id == to)?;
        if from == to {
            return None;
        }
        let account = self.accounts.remove(from);
        self.accounts.insert(to, account);
        let mut orders = Vec::with_capacity(self.accounts.len());
        for (position, account) in (0_i64..).zip(self.accounts.iter_mut()) {
            account.sort_order = position;
            orders.push((account.id.clone(), position));
        }
        Some(SidebarEvent::AccountsReordered(orders))
    }

    /// The folder open in the thread list, `None` for a view that is no
    /// folder (pinned search, smart folder, shared mailbox...).
    pub fn selected_folder(&self) -> Option<SelectedFolder> {
        if self.active_pinned_search.is_some() {
            return None;
        }
        let scope = &self.selected_scope;
        let folder = self.section_nav(scope)?.folders.iter().find(|f| {
            matches!(
                f.folder_kind,
                FolderKind::Universal | FolderKind::AccountFolder
            ) && universal_folder_selection(&f.id) == self.selection
        })?;
        let own = matches!(folder.folder_kind, FolderKind::AccountFolder);
        let account_ids = nav::scope_accounts(self, scope);
        if account_ids.is_empty() || (own && account_ids.len() != 1) {
            return None;
        }
        Some(SelectedFolder {
            account_ids,
            folder_id: folder.id.clone(),
            name: folder.name.clone(),
            own,
            holds_messages: own || nav::holds_messages(&folder.id),
        })
    }

    /// Return the selected account index, if scope is a single account.
    pub fn selected_account_index(&self) -> Option<usize> {
        if let ViewScope::Account(ref id) = self.selected_scope {
            self.accounts.iter().position(|a| a.id == *id)
        } else {
            None
        }
    }
}

// ── Component impl ─────────────────────────────────────

impl Component for Sidebar {
    type Message = SidebarMessage;
    type Event = SidebarEvent;

    fn update(&mut self, message: SidebarMessage) -> (Task<SidebarMessage>, Option<SidebarEvent>) {
        match message {
            SidebarMessage::ToggleFocus => {
                self.focus_open = !self.focus_open;
                (Task::none(), None)
            }
            SidebarMessage::Focus(change) => (Task::none(), Some(SidebarEvent::Focus(change))),
            SidebarMessage::SelectAccount(idx) => {
                let Some(account) = self
                    .accounts
                    .get(idx)
                    .filter(|a| !a.is_deleting && self.focus.allows(&a.id))
                else {
                    return (Task::none(), None);
                };
                self.single_account = true;
                self.folders_expanded = true;
                self.folder_query.clear();
                self.selected_scope = ViewScope::Account(account.id.clone());
                self.selection = SidebarSelection::Inbox;
                self.scope_dropdown_open = false;
                (Task::none(), Some(SidebarEvent::AccountSelected(idx)))
            }
            SidebarMessage::FilterFolders(query) => {
                self.folder_query = query;
                (Task::none(), None)
            }
            SidebarMessage::SelectAllAccounts => {
                self.single_account = false;
                self.folders_expanded = true;
                self.folder_query.clear();
                self.selected_scope = ViewScope::AllAccounts;
                self.selection = SidebarSelection::Inbox;
                self.scope_dropdown_open = false;
                (Task::none(), Some(SidebarEvent::AllAccountsSelected))
            }
            SidebarMessage::CycleAccount => {
                if self.accounts.len() > 1 {
                    let current_idx = self.selected_account_index();
                    let next = match current_idx {
                        Some(idx) => (idx + 1) % self.accounts.len(),
                        None => 0,
                    };
                    let Some(next) = (0..self.accounts.len())
                        .map(|offset| (next + offset) % self.accounts.len())
                        .find(|index| {
                            !self.accounts[*index].is_deleting
                                && self.focus.allows(&self.accounts[*index].id)
                        })
                    else {
                        return (Task::none(), None);
                    };
                    let account_id = self.accounts[next].id.clone();
                    self.selected_scope = ViewScope::Account(account_id);
                    self.selection = SidebarSelection::Inbox;
                    self.scope_dropdown_open = false;
                    (Task::none(), Some(SidebarEvent::AccountSelected(next)))
                } else {
                    (Task::none(), None)
                }
            }
            SidebarMessage::Select(sel) => {
                self.row_menu = None;
                self.selection = sel.clone();
                (Task::none(), Some(SidebarEvent::SelectionChanged(sel)))
            }
            SidebarMessage::ToggleScopeDropdown => {
                self.scope_dropdown_open = !self.scope_dropdown_open;
                (Task::none(), None)
            }
            SidebarMessage::ToggleFolders => {
                self.folders_expanded = !self.folders_expanded;
                self.motion.start(Branch::All, self.folders_expanded);
                self.row_menu = None;
                (Task::none(), None)
            }
            SidebarMessage::ToggleLabelsSection => {
                self.labels_expanded = !self.labels_expanded;
                (Task::none(), None)
            }
            SidebarMessage::ToggleSmartFoldersSection => {
                self.smart_folders_expanded = !self.smart_folders_expanded;
                (Task::none(), None)
            }
            SidebarMessage::ToggleFavoritesSection => {
                self.favorites_expanded = !self.favorites_expanded;
                (Task::none(), None)
            }
            SidebarMessage::SelectFavorite(address) => {
                (Task::none(), Some(SidebarEvent::FavoriteSelected(address)))
            }
            SidebarMessage::ToggleFavoritePlace(place) => {
                self.row_menu = None;
                (
                    Task::none(),
                    Some(SidebarEvent::FavoritePlaceToggled(place)),
                )
            }
            SidebarMessage::ToggleFolderExpand(folder_id) => {
                self.toggle_branch(&folder_id, true);
                (Task::none(), None)
            }
            SidebarMessage::Compose => (Task::none(), Some(SidebarEvent::Compose)),
            SidebarMessage::AddAccount => (Task::none(), Some(SidebarEvent::AddAccount)),
            SidebarMessage::ToggleSettings => (Task::none(), Some(SidebarEvent::ToggleSettings)),
            SidebarMessage::SelectPinnedSearch(id) => {
                (Task::none(), Some(SidebarEvent::PinnedSearchSelected(id)))
            }
            SidebarMessage::DismissPinnedSearch(id) => {
                (Task::none(), Some(SidebarEvent::PinnedSearchDismissed(id)))
            }
            SidebarMessage::RefreshPinnedSearch(id) => {
                (Task::none(), Some(SidebarEvent::PinnedSearchRefreshed(id)))
            }
            SidebarMessage::ToggleMode => (Task::none(), Some(SidebarEvent::ModeToggled)),
            SidebarMessage::SearchHere(query_prefix) => {
                self.row_menu = None;
                (
                    Task::none(),
                    Some(SidebarEvent::SearchHere { query_prefix }),
                )
            }
            SidebarMessage::SelectIn(scope, selection) => {
                self.folder_query.clear();
                self.select_in(scope, selection)
            }
            // Reject stale layout commands as well as preventing them in the view.
            SidebarMessage::RowPress(ViewScope::AllAccounts, _)
            | SidebarMessage::AddSeparatorBelow(ViewScope::AllAccounts, _)
            | SidebarMessage::RemoveSeparator(ViewScope::AllAccounts, _)
            | SidebarMessage::ShiftRow {
                scope: ViewScope::AllAccounts,
                ..
            }
            | SidebarMessage::ResetOrder(ViewScope::AllAccounts) => {
                self.row_menu = None;
                (Task::none(), None)
            }
            SidebarMessage::RowPress(scope, from) => {
                self.row_menu = None;
                let personal = matches!(&from, SidebarEntry::Folder(id)
                    if self.personal_folder(&scope, id).is_some());
                self.drag = Some(SidebarDrag {
                    personal,
                    top_level: personal && nav::current_order(self, &scope).contains(&from),
                    zone: None,
                    scope,
                    from,
                    to: None,
                    moved: false,
                });
                (Task::none(), None)
            }
            SidebarMessage::FolderZoneEnter(scope, id, zone) => {
                if let Some(drag) = self
                    .drag
                    .as_mut()
                    .filter(|drag| drag.personal && drag.scope == scope)
                {
                    drag.moved = true;
                    drag.to = None;
                    drag.zone = Some((id.clone(), zone));
                    if zone == FolderZone::Inside && self.collapsed_folders.contains(&id) {
                        let from = drag.from.clone();
                        return (
                            Task::perform(
                                async {
                                    tokio::time::sleep(std::time::Duration::from_millis(550)).await;
                                },
                                move |()| {
                                    SidebarMessage::ExpandHoveredFolder(
                                        scope.clone(),
                                        id.clone(),
                                        from.clone(),
                                    )
                                },
                            ),
                            None,
                        );
                    }
                }
                (Task::none(), None)
            }
            SidebarMessage::ExpandHoveredFolder(scope, id, from) => {
                if let SidebarEntry::Folder(source) = &from
                    && self.drag.as_ref().is_some_and(|d| {
                        d.scope == scope
                            && d.from == from
                            && d.zone.as_ref().is_some_and(|(target, z)| {
                                target == &id && *z == FolderZone::Inside
                            })
                    })
                    && self.can_nest(&scope, source, &id)
                {
                    self.toggle_branch(&id, false);
                }
                (Task::none(), None)
            }
            SidebarMessage::FolderZoneRelease(scope, id, zone) => {
                // Resolve the target under the pointer at mouse-up, even if a fast
                // drop arrived before the last hover or the row captured it.
                if let Some(drag) = self
                    .drag
                    .as_mut()
                    .filter(|d| d.personal && d.scope == scope)
                {
                    if matches!(&drag.from, SidebarEntry::Folder(source) if *source == id) {
                        return (Task::none(), None);
                    }
                    let zone = if drag.top_level {
                        zone
                    } else {
                        FolderZone::Inside
                    };
                    drag.zone = Some((id, zone));
                    drag.to = None;
                    return self.update(SidebarMessage::DragEnd);
                }
                (Task::none(), None)
            }
            SidebarMessage::FolderZoneExit(scope, id, zone) => {
                if let Some(drag) = self.drag.as_mut()
                    && drag.scope == scope
                    && drag
                        .zone
                        .as_ref()
                        .is_some_and(|(target, part)| target == &id && *part == zone)
                {
                    drag.zone = None;
                }
                (Task::none(), None)
            }
            SidebarMessage::RowHover(scope, index) => {
                if self.drag.is_none() {
                    if let Some(SidebarEntry::Folder(id)) = self.entry_at(&scope, index) {
                        self.hover_folder(&scope, &id);
                    }
                    return (Task::none(), None);
                }
                let order = nav::current_order(self, &scope);
                // Keep both rows still while choosing the middle or the edge.
                if self
                    .drag
                    .as_ref()
                    .is_some_and(|d| d.personal && d.scope == scope)
                    && let Some(SidebarEntry::Folder(id)) = order.get(index)
                    && self.personal_folder(&scope, id).is_some()
                {
                    return (Task::none(), None);
                }
                if let Some(drag) = self.drag.as_mut().filter(|drag| drag.scope == scope)
                    && let Some(from) = order.iter().position(|entry| *entry == drag.from)
                    && index < order.len()
                    && index != drag.to.unwrap_or(from)
                {
                    drag.zone = None;
                    drag.to = Some(index);
                    drag.moved = true;
                }
                if let Some(SidebarEntry::Folder(id)) = self.entry_at(&scope, index) {
                    self.hover_folder(&scope, &id);
                }
                (Task::none(), None)
            }
            SidebarMessage::RowExit(scope, index) => {
                if let Some(drag) = self.drag.as_mut()
                    && drag.personal
                    && drag.scope == scope
                    && drag.to == Some(index)
                {
                    drag.to = None;
                }
                if let Some(SidebarEntry::Folder(id)) = self.entry_at(&scope, index) {
                    self.leave_folder(&scope, &id);
                }
                (Task::none(), None)
            }
            SidebarMessage::FolderEnter(scope, folder_id) => {
                self.hover_folder(&scope, &folder_id);
                (Task::none(), None)
            }
            SidebarMessage::FolderExit(scope, folder_id) => {
                self.leave_folder(&scope, &folder_id);
                (Task::none(), None)
            }
            SidebarMessage::RowRelease(scope, entry) => {
                let clicked = self
                    .drag
                    .as_ref()
                    .is_some_and(|drag| drag.scope == scope && !drag.moved && drag.from == entry);
                if !clicked {
                    return (Task::none(), None);
                }
                self.drag = None;
                match entry {
                    SidebarEntry::Folder(id) => {
                        if let Some(folder) = self.personal_folder(&scope, &id)
                            && self.section_nav(&scope).is_some_and(|nav| {
                                nav.folders.iter().any(|child| {
                                    self.projected_folder(&scope, child).parent_id.as_deref()
                                        == Some(id.as_str())
                                })
                            })
                        {
                            let selected = folders::is_folder_active(self, &scope, folder);
                            self.toggle_branch(&id, selected);
                        }
                        self.select_in(scope, universal_folder_selection(&id))
                    }
                    SidebarEntry::Separator(_) => (Task::none(), None),
                }
            }
            SidebarMessage::DragEnd => {
                let Some(drag) = self.drag.take() else {
                    return (Task::none(), None);
                };
                if let Some((id, zone)) = drag.zone {
                    return self.finish_personal_drag(&drag.scope, &drag.from, &id, zone);
                }
                let Some(to) = drag.to.filter(|_| drag.moved) else {
                    return (Task::none(), None);
                };
                let mut order = nav::current_order(self, &drag.scope);
                match order.iter().position(|e| *e == drag.from) {
                    Some(from) if from != to => {
                        order::move_entry(&mut order, from, to);
                        self.save_order(&drag.scope, order)
                    }
                    _ => (Task::none(), None),
                }
            }
            SidebarMessage::DragCancel => {
                self.drag = None;
                (Task::none(), None)
            }
            SidebarMessage::OpenRowMenu(scope, index) => {
                self.drag = None;
                self.row_menu = Some(RowMenuAnchor::Entry(scope, index));
                (Task::none(), None)
            }
            SidebarMessage::OpenChildMenu {
                scope,
                folder_id,
                root_index,
            } => {
                self.drag = None;
                self.row_menu = Some(RowMenuAnchor::Child {
                    scope,
                    folder_id,
                    root_index,
                });
                (Task::none(), None)
            }
            SidebarMessage::OpenAccountMenu(account_id) => {
                self.drag = None;
                self.section_drag = None;
                self.row_menu = Some(RowMenuAnchor::Account(account_id));
                (Task::none(), None)
            }
            SidebarMessage::OpenBackgroundMenu(point) => {
                self.drag = None;
                // Taken now: the pointer moves over other sections on its
                // way into the menu.
                let account = if self.show_all_sections() {
                    self.pointer_section.clone()
                } else {
                    None
                };
                self.row_menu = Some(RowMenuAnchor::Background(point, account));
                (Task::none(), None)
            }
            SidebarMessage::OpenItemMenu(item) => {
                self.drag = None;
                self.row_menu = Some(RowMenuAnchor::Item(item));
                (Task::none(), None)
            }
            SidebarMessage::OpenSectionMenu(section) => {
                self.drag = None;
                self.row_menu = Some(RowMenuAnchor::Section(section));
                (Task::none(), None)
            }
            SidebarMessage::SetItemShown(item, shown) => {
                self.row_menu = None;
                self.hidden_sections.set_item_shown(&item, shown);
                (
                    Task::none(),
                    Some(SidebarEvent::HiddenChanged(self.hidden_sections.clone())),
                )
            }
            SidebarMessage::SetSectionShown(section, shown) => {
                self.row_menu = None;
                self.hidden_sections.set_shown(section, shown);
                (
                    Task::none(),
                    Some(SidebarEvent::HiddenChanged(self.hidden_sections.clone())),
                )
            }
            SidebarMessage::CloseRowMenu => {
                self.row_menu = None;
                (Task::none(), None)
            }
            SidebarMessage::AddSeparatorBelow(scope, index) => {
                let mut order = nav::current_order(self, &scope);
                order::insert_separator_after(&mut order, index);
                self.save_order(&scope, order)
            }
            SidebarMessage::RemoveSeparator(scope, id) => {
                let mut order = nav::current_order(self, &scope);
                order::remove_separator(&mut order, id);
                self.save_order(&scope, order)
            }
            SidebarMessage::ShiftRow { scope, index, up } => {
                let mut order = nav::current_order(self, &scope);
                let to = if up {
                    index.checked_sub(1)
                } else {
                    Some(index + 1).filter(|to| *to < order.len())
                };
                let Some(to) = to else {
                    self.row_menu = None;
                    return (Task::none(), None);
                };
                order::move_entry(&mut order, index, to);
                self.save_order(&scope, order)
            }
            SidebarMessage::Folder(command) => {
                self.row_menu = None;
                (Task::none(), Some(SidebarEvent::Folder(command)))
            }
            SidebarMessage::ToggleSection(key) => {
                let opening = self.collapsed_sections.remove(&key);
                if !opening {
                    self.collapsed_sections.insert(key.clone());
                }
                self.motion.start(Branch::Account(key), opening);
                (Task::none(), None)
            }
            SidebarMessage::SectionPress(id) => {
                self.row_menu = None;
                self.section_drag = Some(SectionDrag {
                    from: id,
                    target: None,
                    moved: false,
                });
                (Task::none(), None)
            }
            SidebarMessage::SectionHover(id) => {
                if let Some(drag) = self.section_drag.as_mut() {
                    drag.moved |= id != drag.from;
                    if drag.moved {
                        drag.target = Some(id.clone());
                    }
                }
                self.pointer_section = Some(id);
                (Task::none(), None)
            }
            SidebarMessage::PointerSection(section) => {
                self.pointer_section = section;
                (Task::none(), None)
            }
            SidebarMessage::SectionRelease(id) => {
                let clicked = self
                    .section_drag
                    .as_ref()
                    .is_some_and(|drag| !drag.moved && drag.from == id);
                if clicked {
                    self.section_drag = None;
                    return self.update(SidebarMessage::ToggleSection(id));
                }
                (Task::none(), None)
            }
            SidebarMessage::SectionDragEnd => {
                let Some(drag) = self.section_drag.take() else {
                    return (Task::none(), None);
                };
                match drag.target.filter(|_| drag.moved) {
                    Some(target) => (Task::none(), self.move_account(&drag.from, &target)),
                    None => (Task::none(), None),
                }
            }
            SidebarMessage::SectionDragCancel => {
                self.section_drag = None;
                (Task::none(), None)
            }
            SidebarMessage::ResetOrder(scope) => {
                self.row_menu = None;
                if !self.layouts.reset(&order::scope_key(&scope)) {
                    return (Task::none(), None);
                }
                (
                    Task::none(),
                    Some(SidebarEvent::LayoutChanged(self.layouts.to_json())),
                )
            }
            SidebarMessage::SelectSmartFolder { id, query } => {
                self.selection = SidebarSelection::SmartFolder { id: id.clone() };
                (
                    Task::none(),
                    Some(SidebarEvent::SmartFolderSelected { id, query }),
                )
            }
            SidebarMessage::SelectSharedMailbox(account_id, mailbox_id) => {
                self.selected_scope = ViewScope::SharedMailbox {
                    account_id: account_id.clone(),
                    mailbox_id: mailbox_id.clone(),
                };
                self.selection = SidebarSelection::Inbox;
                self.scope_dropdown_open = false;
                (
                    Task::none(),
                    Some(SidebarEvent::SharedMailboxSelected {
                        account_id,
                        mailbox_id,
                    }),
                )
            }
            SidebarMessage::SelectPublicFolder(account_id, folder_id) => {
                self.selected_scope = ViewScope::PublicFolder {
                    account_id: account_id.clone(),
                    folder_id: folder_id.clone(),
                };
                self.selection = SidebarSelection::Inbox;
                self.scope_dropdown_open = false;
                (
                    Task::none(),
                    Some(SidebarEvent::PublicFolderSelected {
                        account_id,
                        folder_id,
                    }),
                )
            }
        }
    }

    #[cfg_attr(feature = "hotpath", hotpath::measure)]
    fn view(&self) -> Element<'_, SidebarMessage> {
        self.folder_content(false)
    }
}
impl Sidebar {
    fn toggle_branch(&mut self, id: &str, can_close: bool) {
        let opening = self.collapsed_folders.remove(id);
        if !opening {
            if !can_close {
                return;
            }
            self.collapsed_folders.insert(id.to_owned());
        }
        self.motion.start(Branch::Folder(id.to_owned()), opening);
    }

    fn show_all_sections(&self) -> bool {
        self.shows_tree()
            && !(self.single_account && matches!(self.selected_scope, ViewScope::Account(_)))
    }

    pub(crate) fn account_switcher(&self) -> Element<'_, SidebarMessage> {
        let mut controls = row![].spacing(SPACE_XXS).align_y(Alignment::Center);
        if !self.shared_mailboxes.is_empty() {
            controls = controls.push(scope::folders_toggle(self.folders_expanded));
        }
        column![
            focus::control(self),
            controls
                .push(container(scope_dropdown(self)).width(Length::Fill))
                .push(widgets::add_button(SidebarMessage::AddAccount))
        ]
        .spacing(SPACE_XXS)
        .into()
    }
    pub(crate) fn folder_content(&self, external_switcher: bool) -> Element<'_, SidebarMessage> {
        let header_row = (!external_switcher).then(|| self.account_switcher());
        let mut scroll_content = column![Space::new().height(SPACE_XXS)]
            .spacing(0)
            .width(Length::Fill);

        // Favourite people and folders come first, as in Outlook: with
        // several accounts the end of the column is a long way down.
        use crate::sidebar_sections::SidebarSection;
        let shows = |section| self.hidden_sections.shows(section);
        if favorites::any_shown(self) && shows(SidebarSection::FavoriteContacts) {
            scroll_content = scroll_content.push(
                mouse_area(favorites::favorites(self))
                    .on_enter(SidebarMessage::PointerSection(None)),
            );
            scroll_content = scroll_content.push(widgets::section_break::<SidebarMessage>());
        }

        if self.shared_mailboxes.is_empty() {
            scroll_content = scroll_content.push(if self.show_all_sections() {
                tree::tree_view(self)
            } else {
                tree::sole_scope_section(self)
            });
            scroll_content = scroll_content.push(widgets::section_break());
        } else {
            let slide = self
                .motion
                .current()
                .and_then(|(key, slide)| (*key == Branch::All).then_some(slide));
            if self.folders_expanded || slide.is_some() {
                let folders = if self.show_all_sections() {
                    tree::tree_view(self)
                } else {
                    nav_items(self, &self.selected_scope)
                };
                let group = column![
                    Space::new().height(SPACE_XS),
                    folders,
                    widgets::section_break()
                ]
                .into();
                scroll_content = scroll_content.push(match slide {
                    Some(slide) => slide.vertical(group, 0.0),
                    None => container(group).width(Length::Fill).into(),
                });
            }
        }
        // What follows the accounts belongs to none of them.
        let mut after_accounts = column![].spacing(0).width(Length::Fill);
        if shows(SidebarSection::SmartFolders) {
            after_accounts = after_accounts.push(smart_folders(self));
        }

        let has_label_groups = self.nav_state.as_ref().is_some_and(|ns| {
            ns.folders
                .iter()
                .any(|f| matches!(f.folder_kind, FolderKind::LabelGroup))
        });
        if has_label_groups && shows(SidebarSection::Labels) {
            after_accounts = after_accounts.push(widgets::section_break::<SidebarMessage>());
            after_accounts = after_accounts.push(labels_section(self));
        }

        // Pinned public folders (if any)
        if !self.pinned_public_folders.is_empty() {
            after_accounts = after_accounts.push(widgets::section_break::<SidebarMessage>());
            after_accounts = after_accounts.push(pinned_public_folders_section(self));
        }
        scroll_content = scroll_content
            .push(mouse_area(after_accounts).on_enter(SidebarMessage::PointerSection(None)));

        let mut scroll_area = crate::ui::anchored_overlay::anchored_overlay(
            scrollable(scroll_content)
                .direction(iced::widget::scrollable::Direction::Vertical(
                    iced::widget::scrollable::Scrollbar::hidden(),
                ))
                .spacing(SCROLLBAR_SPACING)
                .height(Length::Fill),
        )
        .on_right_press(SidebarMessage::OpenBackgroundMenu);
        if let Some(RowMenuAnchor::Background(point, account)) = &self.row_menu
            && let Some(menu) = nav::background_menu(self, account.as_deref())
        {
            scroll_area = scroll_area
                .popup(menu)
                .anchor_point(*point)
                .popup_width(SIDEBAR_MIN_WIDTH)
                .on_dismiss(SidebarMessage::CloseRowMenu);
        }

        mouse_area(
            container(
                column![]
                    .push(header_row)
                    .push(scroll_area)
                    .spacing(SPACE_XS),
            )
            .padding(PAD_SIDEBAR)
            .width(Length::Fill)
            .height(Length::Fill),
        )
        .on_exit(SidebarMessage::PointerSection(None))
        .into()
    }
}

/// Truncates a query string for display, adding ellipsis if needed.
pub fn truncate_query(query: &str, max_chars: usize) -> String {
    if query.len() <= max_chars {
        query.to_string()
    } else {
        format!("{}...", &query[..query.floor_char_boundary(max_chars)])
    }
}

/// Name shown for a sidebar folder. Universal folders carry the app's own
/// English names, so they follow the interface language; provider folder
/// names are shown as the server sends them.
pub(crate) fn folder_display_name(folder: &NavigationFolder) -> Cow<'_, str> {
    if !matches!(folder.folder_kind, FolderKind::Universal) {
        if order::is_outbox_name(&folder.name) {
            return t!("main.folder.outbox");
        }
        return Cow::Borrowed(&folder.name);
    }
    match folder.id.as_str() {
        "INBOX" => t!("main.folder.inbox"),
        "OUTBOX" => t!("main.folder.outbox"),
        "SCHEDULED" => t!("main.folder.scheduled"),
        "STARRED" => t!("main.folder.starred"),
        "SNOOZED" => t!("main.folder.snoozed"),
        "SENT" => t!("main.folder.sent"),
        "DRAFT" => t!("main.folder.drafts"),
        "archive" => t!("main.folder.archive"),
        "TRASH" => t!("main.folder.trash"),
        "SPAM" => t!("main.folder.spam"),
        "all-mail" => t!("main.folder.all_mail"),
        _ => Cow::Borrowed(&folder.name),
    }
}

/// Map a universal folder's DB ID to the corresponding `SidebarSelection`.
pub(crate) fn universal_folder_selection(id: &str) -> SidebarSelection {
    use types::{Bundle, FeatureView, SystemFolder, VirtualView};
    match id {
        "INBOX" => SidebarSelection::Inbox,
        "STARRED" => SidebarSelection::VirtualView(VirtualView::Starred),
        "SENT" => SidebarSelection::Folder(SystemFolder::Sent),
        "DRAFT" => SidebarSelection::Folder(SystemFolder::Draft),
        "SNOOZED" => SidebarSelection::VirtualView(VirtualView::Snoozed),
        "TRASH" => SidebarSelection::Folder(SystemFolder::Trash),
        "SPAM" => SidebarSelection::Folder(SystemFolder::Spam),
        "all-mail" => SidebarSelection::VirtualView(VirtualView::AllMail),
        "BUNDLE_PRIMARY" => SidebarSelection::Bundle(Bundle::Primary),
        "BUNDLE_UPDATES" => SidebarSelection::Bundle(Bundle::Updates),
        "BUNDLE_PROMOTIONS" => SidebarSelection::Bundle(Bundle::Promotions),
        "BUNDLE_SOCIAL" => SidebarSelection::Bundle(Bundle::Social),
        "BUNDLE_NEWSLETTERS" => SidebarSelection::Bundle(Bundle::Newsletters),
        "TASKS" => SidebarSelection::FeatureView(FeatureView::Tasks),
        "ATTACHMENTS" => SidebarSelection::FeatureView(FeatureView::Attachments),
        other => SidebarSelection::ProviderFolder(FolderId::from(other)),
    }
}

#[cfg(test)]
mod tests {
    use super::order::SidebarEntry;
    use super::*;
    use rtsk::db::queries_extra::navigation::NavigationFolder;
    use rtsk::db::types::AccountScope;

    #[test]
    fn folder_pitch_tracks_density_and_text_size() {
        for (density, pitch) in [
            (Density::Compact, 32.),
            (Density::Comfortable, 36.),
            (Density::Spacious, 44.),
        ] {
            for (size, delta) in [("XSmall", -2.), ("Default", 0.), ("XLarge", 2.)] {
                let widgets::NavSize::Sized { text, icon, pad } =
                    SidebarTextSize::from_setting(size).nav(density)
                else {
                    panic!("Expected a sized folder row");
                };
                assert_eq!(text, TEXT_XL + delta);
                assert_eq!(
                    icon + pad.top + pad.bottom + density.nav_row_gap(),
                    pitch + delta
                );
            }
        }
    }

    #[test]
    fn text_size_setting_shifts_every_sidebar_size() {
        assert_eq!(
            SidebarTextSize::from_setting("XSmall").scale(TEXT_MD),
            TEXT_MD - 2.0
        );
        assert_eq!(
            SidebarTextSize::from_setting("Small").scale(TEXT_LG),
            TEXT_LG - 1.0
        );
        assert_eq!(
            SidebarTextSize::from_setting("Default").scale(TEXT_MD),
            TEXT_MD
        );
        assert_eq!(
            SidebarTextSize::from_setting("XLarge").scale(ICON_MD),
            ICON_MD + 2.0
        );
        assert_eq!(
            SidebarTextSize::from_setting("unknown"),
            SidebarTextSize::default()
        );
    }

    fn folder(id: &str, name: &str, kind: &str) -> NavigationFolder {
        let unread = if kind == "Universal" {
            serde_json::json!({ "universal": 0 })
        } else {
            serde_json::json!({ "general": 0 })
        };
        serde_json::from_value(serde_json::json!({
            "id": id,
            "name": name,
            "folderKind": kind,
            "unreadCount": unread,
            "accountId": null,
            "parentId": null,
            "query": null,
        }))
        .expect("valid navigation folder")
    }

    #[test]
    fn the_exchange_outbox_shows_in_the_app_language() {
        let outbox = folder("g-out", "Postausgang", "AccountFolder");
        assert_eq!(folder_display_name(&outbox), t!("main.folder.outbox"));
        let devis = folder("g-devis", "Devis", "AccountFolder");
        assert_eq!(folder_display_name(&devis), "Devis");
    }

    #[test]
    fn held_sends_count_in_the_outbox_of_their_account_and_of_all() {
        let mut sidebar = Sidebar::new();
        sidebar.held_sends = vec!["a".to_string(), "b".to_string(), "a".to_string()];
        assert_eq!(sidebar.held_send_count(&ViewScope::AllAccounts), 3);
        assert_eq!(sidebar.held_send_count(&ViewScope::Account("a".into())), 2);
        assert_eq!(sidebar.held_send_count(&ViewScope::Account("c".into())), 0);
    }

    fn sidebar() -> Sidebar {
        let mut sidebar = Sidebar::new();
        sidebar.selected_scope = ViewScope::Account("acc".to_string());
        sidebar.nav_state = Some(NavigationState {
            scope: AccountScope::Single("acc".to_string()),
            folders: vec![
                folder("INBOX", "Inbox", "Universal"),
                folder("SENT", "Sent", "Universal"),
                folder("TRASH", "Trash", "Universal"),
                folder("g-devis", "Devis", "AccountFolder"),
            ],
        });
        sidebar
    }

    fn acc() -> ViewScope {
        ViewScope::Account("acc".to_string())
    }

    fn ids(sidebar: &Sidebar) -> Vec<String> {
        nav::current_order(sidebar, &acc())
            .into_iter()
            .map(|entry| match entry {
                SidebarEntry::Folder(id) => id,
                SidebarEntry::Separator(id) => format!("sep{id}"),
            })
            .collect()
    }

    fn drop_target(sidebar: &Sidebar) -> Option<String> {
        sidebar
            .message_drop
            .as_ref()
            .and_then(|drop| drop.target.as_ref())
            .map(|target| target.folder_id.clone())
    }

    #[test]
    fn a_folder_hovered_before_the_drag_starts_is_the_drop_target() {
        let mut sidebar = sidebar();
        let _ = sidebar.update(SidebarMessage::FolderEnter(acc(), "g-devis".to_string()));
        sidebar.start_message_drop(vec!["acc".to_string()]);
        assert_eq!(drop_target(&sidebar).as_deref(), Some("g-devis"));
        let _ = sidebar.update(SidebarMessage::FolderExit(acc(), "g-devis".to_string()));
        assert_eq!(drop_target(&sidebar), None);
    }

    #[test]
    fn messages_drop_only_where_they_can_go() {
        let mut sidebar = sidebar();
        sidebar.start_message_drop(vec!["acc".to_string()]);
        let _ = sidebar.update(SidebarMessage::FolderEnter(acc(), "SENT".to_string()));
        assert_eq!(drop_target(&sidebar), None);
        let _ = sidebar.update(SidebarMessage::FolderEnter(acc(), "TRASH".to_string()));
        assert_eq!(drop_target(&sidebar).as_deref(), Some("TRASH"));

        sidebar.start_message_drop(vec!["acc".to_string(), "other".to_string()]);
        assert_eq!(drop_target(&sidebar), None);
        let _ = sidebar.update(SidebarMessage::FolderEnter(
            ViewScope::AllAccounts,
            "TRASH".to_string(),
        ));
        assert_eq!(drop_target(&sidebar).as_deref(), Some("TRASH"));
    }

    #[test]
    fn mail_of_another_account_drops_into_this_ones_inbox_and_folders() {
        let mut sidebar = sidebar();
        sidebar.start_message_drop(vec!["other".to_string()]);
        let _ = sidebar.update(SidebarMessage::FolderEnter(acc(), "INBOX".to_string()));
        assert_eq!(drop_target(&sidebar).as_deref(), Some("INBOX"));
        let _ = sidebar.update(SidebarMessage::FolderEnter(acc(), "g-devis".to_string()));
        assert_eq!(drop_target(&sidebar).as_deref(), Some("g-devis"));
        // Trashing goes through the account the mail lives in, not this one.
        let _ = sidebar.update(SidebarMessage::FolderEnter(acc(), "TRASH".to_string()));
        assert_eq!(drop_target(&sidebar), None);

        // Part of the drag already lives here: no cross-account copy.
        sidebar.start_message_drop(vec!["acc".to_string(), "other".to_string()]);
        let _ = sidebar.update(SidebarMessage::FolderEnter(acc(), "INBOX".to_string()));
        assert_eq!(drop_target(&sidebar), None);
    }

    #[test]
    fn the_drop_folder_opens_like_a_click_on_its_row() {
        let mut sidebar = sidebar();
        let event = sidebar.open_drop_folder(&DropFolder {
            scope: acc(),
            folder_id: "g-devis".to_string(),
        });
        assert!(matches!(
            event,
            Some(SidebarEvent::SelectionChanged(SidebarSelection::ProviderFolder(ref id)))
                if id.as_str() == "g-devis"
        ));
        assert!(matches!(
            sidebar.open_drop_folder(&DropFolder {
                scope: acc(),
                folder_id: "INBOX".to_string(),
            }),
            Some(SidebarEvent::SelectionChanged(SidebarSelection::Inbox))
        ));
    }

    fn row(id: &str) -> SidebarEntry {
        SidebarEntry::Folder(id.to_string())
    }

    #[test]
    fn press_and_release_on_one_row_selects_it() {
        let mut sidebar = sidebar();
        let _ = sidebar.update(SidebarMessage::RowPress(acc(), row("g-devis")));
        let (_, event) = sidebar.update(SidebarMessage::RowRelease(acc(), row("g-devis")));
        assert!(matches!(
            event,
            Some(SidebarEvent::SelectionChanged(SidebarSelection::ProviderFolder(ref id)))
                if id.as_str() == "g-devis"
        ));
        assert!(sidebar.drag.is_none());
    }

    #[test]
    fn a_click_selects_the_row_pressed_even_when_the_rows_moved_meanwhile() {
        let mut sidebar = sidebar();
        let _ = sidebar.update(SidebarMessage::RowPress(acc(), row("TRASH")));
        // The rows reload between press and release: TRASH is now third
        // but the release still names it, not whatever row took its place.
        let _ = sidebar.update(SidebarMessage::AddSeparatorBelow(acc(), 0));
        let (_, event) = sidebar.update(SidebarMessage::RowRelease(acc(), row("TRASH")));
        assert!(matches!(
            event,
            Some(SidebarEvent::SelectionChanged(SidebarSelection::Folder(
                types::SystemFolder::Trash
            )))
        ));
    }

    #[test]
    fn dragging_trash_onto_inbox_moves_it_first_and_saves() {
        let mut sidebar = sidebar();
        assert_eq!(ids(&sidebar), ["INBOX", "SENT", "TRASH", "g-devis"]);
        let _ = sidebar.update(SidebarMessage::RowPress(acc(), row("TRASH")));
        let _ = sidebar.update(SidebarMessage::RowHover(acc(), 1));
        let _ = sidebar.update(SidebarMessage::RowHover(acc(), 0));
        let (_, release) = sidebar.update(SidebarMessage::RowRelease(acc(), row("TRASH")));
        assert!(release.is_none(), "a drag release must not select");
        let (_, event) = sidebar.update(SidebarMessage::DragEnd);
        assert_eq!(ids(&sidebar), ["TRASH", "INBOX", "SENT", "g-devis"]);
        let Some(SidebarEvent::LayoutChanged(json)) = event else {
            panic!("expected LayoutChanged");
        };
        assert_eq!(order::SidebarLayouts::parse(Some(&json)), sidebar.layouts);
    }

    #[test]
    fn a_dragged_row_shows_in_place_and_the_row_below_moves_up() {
        let mut sidebar = sidebar();
        let shown = |sidebar: &Sidebar| {
            nav::displayed_order(sidebar, &acc())
                .into_iter()
                .map(|entry| match entry {
                    SidebarEntry::Folder(id) => id,
                    SidebarEntry::Separator(id) => format!("sep{id}"),
                })
                .collect::<Vec<_>>()
        };
        let _ = sidebar.update(SidebarMessage::RowPress(acc(), row("SENT")));
        let _ = sidebar.update(SidebarMessage::RowHover(acc(), 1));
        let _ = sidebar.update(SidebarMessage::RowHover(acc(), 2));
        assert_eq!(shown(&sidebar), ["INBOX", "TRASH", "SENT", "g-devis"]);
        assert_eq!(
            ids(&sidebar),
            ["INBOX", "SENT", "TRASH", "g-devis"],
            "nothing is saved before release"
        );

        let _ = sidebar.update(SidebarMessage::RowHover(acc(), 2));
        assert_eq!(shown(&sidebar), ["INBOX", "TRASH", "SENT", "g-devis"]);

        let _ = sidebar.update(SidebarMessage::RowHover(acc(), 1));
        let (_, event) = sidebar.update(SidebarMessage::DragEnd);
        assert!(event.is_none(), "back in its own place, nothing to save");
        assert_eq!(shown(&sidebar), ["INBOX", "SENT", "TRASH", "g-devis"]);

        let _ = sidebar.update(SidebarMessage::RowPress(acc(), row("SENT")));
        let _ = sidebar.update(SidebarMessage::RowHover(acc(), 3));
        let (_, event) = sidebar.update(SidebarMessage::DragEnd);
        assert!(matches!(event, Some(SidebarEvent::LayoutChanged(_))));
        assert_eq!(ids(&sidebar), ["INBOX", "TRASH", "g-devis", "SENT"]);
    }

    #[test]
    fn separators_and_reset_round_trip() {
        let mut sidebar = sidebar();
        let _ = sidebar.update(SidebarMessage::AddSeparatorBelow(acc(), 2));
        assert_eq!(ids(&sidebar), ["INBOX", "SENT", "TRASH", "sep0", "g-devis"]);
        let _ = sidebar.update(SidebarMessage::RemoveSeparator(acc(), 0));
        assert_eq!(ids(&sidebar), ["INBOX", "SENT", "TRASH", "g-devis"]);
        let (_, event) = sidebar.update(SidebarMessage::ResetOrder(acc()));
        assert!(matches!(event, Some(SidebarEvent::LayoutChanged(_))));
        assert_eq!(sidebar.layouts.get("acc"), None);
    }

    #[test]
    fn move_up_and_down_shift_one_row_and_stop_at_the_ends() {
        let mut sidebar = sidebar();
        let shift = |index, up| SidebarMessage::ShiftRow {
            scope: acc(),
            index,
            up,
        };
        let (_, event) = sidebar.update(shift(3, true));
        assert!(matches!(event, Some(SidebarEvent::LayoutChanged(_))));
        assert_eq!(ids(&sidebar), ["INBOX", "SENT", "g-devis", "TRASH"]);
        let _ = sidebar.update(shift(0, false));
        assert_eq!(ids(&sidebar), ["SENT", "INBOX", "g-devis", "TRASH"]);
        let (_, top) = sidebar.update(shift(0, true));
        let (_, bottom) = sidebar.update(shift(3, false));
        assert!(top.is_none() && bottom.is_none());
        assert_eq!(ids(&sidebar), ["SENT", "INBOX", "g-devis", "TRASH"]);
    }

    // Exercise Iced's event routing, including a fast mouse-up before a
    // rebuilt view and the normal case with redraws during the drag.
    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn folder_pointer_release_moves_once_even_before_redraw() {
        use iced::advanced::{Layout, layout, mouse, renderer, shell, widget};
        use iced::{Event, Point, Rectangle, Renderer, Size};
        let renderer =
            <Renderer as renderer::Headless>::new(renderer::Settings::default(), Some("wgpu"))
                .await
                .expect("headless renderer");
        let bounds = Rectangle::with_size(Size::new(220., 800.));
        let limits = layout::Limits::new(Size::ZERO, bounds.size());
        for (redraw, edge) in [(true, false), (false, false), (true, true), (false, true)] {
            let mut sidebar = nested_sidebar();
            sidebar
                .nav_state
                .as_mut()
                .expect("navigation")
                .folders
                .retain(|f| f.id == "other" || f.id == "g-devis");
            let scope = acc();
            let mut tree = widget::Tree::empty();
            let mut pressed = None;
            let mut target = None;
            let mut moves = Vec::new();
            let initial = ids(&sidebar);
            for frame in 0..3 {
                let mut bus = shell::Bus::new();
                {
                    let mut view = nav::nav_items(&sidebar, &scope);
                    tree.diff(view.as_widget_mut());
                    view.as_widget_mut().layout(&mut tree, &renderer, &limits);
                    let start = Point::new(85., tree.size.height * 0.75);
                    let end = Point::new(85., if edge { 1. } else { tree.size.height * 0.25 });
                    let mut send = |event, point| {
                        let layout = Layout::new(tree.size);
                        view.as_widget_mut().update(
                            &mut tree,
                            &Event::Mouse(event),
                            layout,
                            mouse::Cursor::Available(point),
                            &renderer,
                            &mut shell::Shell::new(
                                &iced::window::Headless,
                                shell::Waker::noop(),
                                &mut bus,
                            ),
                            &bounds,
                        );
                    };
                    if frame == 0 {
                        send(mouse::Event::CursorMoved { position: start }, start);
                        send(
                            mouse::Event::ButtonPressed {
                                button: mouse::Button::Left,
                                modifiers: Default::default(),
                            },
                            start,
                        );
                    }
                    if frame == 1 || !redraw {
                        send(mouse::Event::CursorMoved { position: end }, end);
                    }
                    if frame == 2 || !redraw {
                        send(mouse::Event::ButtonReleased(mouse::Button::Left), end);
                    }
                }
                for (message, _) in bus.drain() {
                    if let SidebarMessage::RowPress(_, SidebarEntry::Folder(id)) = &message {
                        pressed = Some(id.clone());
                        target = Some(if id == "other" { "g-devis" } else { "other" }.to_owned());
                    }
                    if let Some(SidebarEvent::Folder(FolderCommand::MoveInto {
                        folder_id,
                        parent_id,
                        ..
                    })) = sidebar.update(message).1
                    {
                        moves.push((folder_id, parent_id));
                    }
                }
                if !redraw {
                    break;
                }
            }
            if edge {
                assert!(
                    moves.is_empty(),
                    "edge must never reparent, redraw={redraw}"
                );
                assert_eq!(ids(&sidebar), initial.into_iter().rev().collect::<Vec<_>>());
            } else {
                assert_eq!(
                    moves,
                    vec![(pressed.expect("source"), target.expect("target"))],
                    "redraw={redraw}"
                );
            }
            assert!(sidebar.drag.is_none());
        }
    }

    fn nested_sidebar() -> Sidebar {
        let mut sidebar = sidebar();
        let mut child = folder("child", "Child", "AccountFolder");
        child.parent_id = Some("g-devis".to_owned());
        sidebar
            .nav_state
            .as_mut()
            .expect("test sidebar has a navigation state")
            .folders
            .extend([child, folder("other", "Other", "AccountFolder")]);
        sidebar
    }

    #[test]
    fn pending_move_shows_the_whole_branch_and_reverts_on_failure() {
        let mut sidebar = nested_sidebar();
        let initial = ids(&sidebar);
        sidebar.collapsed_folders.insert("other".into());
        assert!(sidebar.begin_folder_move("acc", "g-devis", "other"));
        assert!(!sidebar.folder_collapsed(&acc(), "other"));
        assert!(!ids(&sidebar).contains(&"g-devis".to_owned()));
        assert!(!sidebar.can_nest(&acc(), "other", "child"));
        assert!(!sidebar.begin_folder_move("acc", "g-devis", "other"));
        let forest = folders::account_forest(&sidebar, &acc());
        let root = forest
            .roots
            .iter()
            .find(|r| r.folder.id == "other")
            .expect("visible destination");
        assert_eq!(forest.descendant_rows(&sidebar, &acc(), root, 3).len(), 2);
        sidebar.finish_folder_move("acc", "g-devis", false);
        assert_eq!(ids(&sidebar), initial);
        assert!(sidebar.folder_collapsed(&acc(), "other"));
        assert!(sidebar.can_nest(&acc(), "g-devis", "other"));
    }

    #[test]
    fn refusing_a_move_preserves_the_original_slot_during_another_reorder() {
        let mut sidebar = nested_sidebar();
        assert!(sidebar.begin_folder_move("acc", "g-devis", "other"));
        let _ = sidebar.update(SidebarMessage::ShiftRow {
            scope: acc(),
            index: 1,
            up: true,
        });
        sidebar.finish_folder_move("acc", "g-devis", false);
        assert_eq!(
            ids(&sidebar),
            ["SENT", "INBOX", "TRASH", "g-devis", "other"]
        );
    }

    #[test]
    fn independent_moves_can_complete_in_reverse_order() {
        let mut sidebar = nested_sidebar();
        sidebar
            .nav_state
            .as_mut()
            .expect("test navigation")
            .folders
            .push(folder("extra", "Extra", "AccountFolder"));
        assert!(sidebar.begin_folder_move("acc", "extra", "other"));
        assert!(sidebar.begin_folder_move("acc", "g-devis", "other"));
        sidebar.finish_folder_move("acc", "g-devis", true);
        sidebar.finish_folder_move("acc", "extra", false);
        assert!(ids(&sidebar).contains(&"extra".to_owned()));
        assert_eq!(
            sidebar
                .personal_folder(&acc(), "g-devis")
                .expect("confirmed folder")
                .parent_id
                .as_deref(),
            Some("other")
        );
        assert!(!sidebar.can_nest(&acc(), "other", "child"));
        assert!(sidebar.pending_folder_moves.is_empty());
    }

    #[test]
    fn clicking_a_parent_name_opens_then_toggles_the_branch() {
        let mut sidebar = nested_sidebar();
        sidebar.collapsed_folders.insert("g-devis".into());
        for collapsed in [false, true, false] {
            let _ = sidebar.update(SidebarMessage::RowPress(acc(), row("g-devis")));
            let _ = sidebar.update(SidebarMessage::RowRelease(acc(), row("g-devis")));
            assert_eq!(sidebar.collapsed_folders.contains("g-devis"), collapsed);
        }
    }

    #[test]
    fn fast_release_uses_current_target_once_and_preserves_a_parent_with_children() {
        let mut sidebar = nested_sidebar();
        let _ = sidebar.update(SidebarMessage::RowPress(acc(), row("other")));
        let (_, event) = sidebar.update(SidebarMessage::FolderZoneRelease(
            acc(),
            "g-devis".into(),
            FolderZone::Inside,
        ));
        assert!(
            matches!(event,Some(SidebarEvent::Folder(FolderCommand::MoveInto{folder_id,parent_id,..})) if folder_id=="other"&&parent_id=="g-devis")
        );
        assert!(sidebar.update(SidebarMessage::DragEnd).1.is_none());
    }

    #[test]
    fn personal_folder_centers_move_subtrees_and_children_without_reordering() {
        for (from, target) in [("g-devis", "other"), ("child", "other"), ("other", "child")] {
            let mut sidebar = nested_sidebar();
            let initial = ids(&sidebar);
            let _ = sidebar.update(SidebarMessage::RowPress(acc(), row(from)));
            let _ = sidebar.update(SidebarMessage::FolderZoneEnter(
                acc(),
                target.into(),
                FolderZone::Inside,
            ));
            let _ = sidebar.update(SidebarMessage::RowHover(acc(), 4));
            let (_, event) = sidebar.update(SidebarMessage::DragEnd);
            assert!(
                matches!(event, Some(SidebarEvent::Folder(FolderCommand::MoveInto {account_id,folder_id,parent_id}))
                if account_id == "acc" && folder_id == from && parent_id == target)
            );
            assert_eq!(ids(&sidebar), initial);
            assert!(sidebar.drag.is_none());
        }
    }

    #[test]
    fn personal_folder_edges_only_change_the_layout() {
        for (from, target, zone) in [
            ("other", "g-devis", FolderZone::Before),
            ("g-devis", "other", FolderZone::After),
        ] {
            let mut sidebar = nested_sidebar();
            let _ = sidebar.update(SidebarMessage::RowPress(acc(), row(from)));
            let _ = sidebar.update(SidebarMessage::FolderZoneEnter(acc(), target.into(), zone));
            let (_, event) = sidebar.update(SidebarMessage::DragEnd);
            assert!(matches!(event, Some(SidebarEvent::LayoutChanged(_))));
            assert_eq!(
                ids(&sidebar),
                ["INBOX", "SENT", "TRASH", "other", "g-devis"]
            );
        }
    }

    #[test]
    fn personal_folder_drop_rejects_cycles_system_folders_and_other_accounts() {
        for (from, target) in [
            ("g-devis", "child"),
            ("child", "g-devis"),
            ("other", "other"),
            ("INBOX", "other"),
            ("other", "TRASH"),
            ("child", "gone"),
        ] {
            let mut sidebar = nested_sidebar();
            let _ = sidebar.update(SidebarMessage::RowPress(acc(), row(from)));
            let _ = sidebar.update(SidebarMessage::FolderZoneEnter(
                acc(),
                target.into(),
                FolderZone::Inside,
            ));
            assert!(sidebar.update(SidebarMessage::DragEnd).1.is_none());
        }
        let mut sidebar = nested_sidebar();
        let _ = sidebar.update(SidebarMessage::RowPress(acc(), row("g-devis")));
        let _ = sidebar.update(SidebarMessage::FolderZoneEnter(
            ViewScope::Account("second".into()),
            "other".into(),
            FolderZone::Inside,
        ));
        assert!(sidebar.update(SidebarMessage::DragEnd).1.is_none());
    }

    #[test]
    fn a_hidden_parent_preserves_the_visible_subtree() {
        let mut sidebar = nested_sidebar();
        let nav = sidebar.nav_state.as_mut().expect("test navigation");
        let parent = nav
            .folders
            .iter_mut()
            .find(|f| f.id == "g-devis")
            .expect("visible parent");
        parent.parent_id = Some("hidden".into());
        assert_eq!(
            ids(&sidebar),
            ["INBOX", "SENT", "TRASH", "g-devis", "other"]
        );
        let targets = sidebar.move_targets("acc", "g-devis");
        assert!(
            !targets
                .iter()
                .any(|t| t.parent_id.as_deref() == Some("child"))
        );
    }

    #[test]
    fn leaving_a_target_or_canceling_does_not_move_a_folder() {
        for end in [
            SidebarMessage::DragCancel,
            SidebarMessage::FolderZoneExit(acc(), "other".to_owned(), FolderZone::Inside),
        ] {
            let mut sidebar = nested_sidebar();
            let _ = sidebar.update(SidebarMessage::RowPress(acc(), row("g-devis")));
            let _ = sidebar.update(SidebarMessage::FolderZoneEnter(
                acc(),
                "other".to_owned(),
                FolderZone::Inside,
            ));
            let _ = sidebar.update(end);
            assert!(sidebar.update(SidebarMessage::DragEnd).1.is_none());
        }
    }

    #[test]
    fn a_folder_cannot_move_into_itself_or_its_subfolders() {
        let child = |id: &str, name: &str, parent: &str| {
            let mut f = folder(id, name, "AccountFolder");
            f.parent_id = Some(parent.to_string());
            f
        };
        let mut sidebar = sidebar();
        if let Some(nav) = sidebar.nav_state.as_mut() {
            nav.folders.extend([
                child("g-resa", "Réservations", "g-devis"),
                child("g-2026", "2026", "g-resa"),
                folder("g-admin", "Admin", "AccountFolder"),
            ]);
        }
        let targets: Vec<Option<String>> = sidebar
            .move_targets("acc", "g-resa")
            .into_iter()
            .map(|t| t.parent_id)
            .collect();
        assert_eq!(
            targets,
            [
                None,
                Some("g-devis".to_string()),
                Some("g-admin".to_string())
            ]
        );
    }

    #[test]
    fn a_folder_command_closes_the_menu_and_goes_up() {
        let mut sidebar = sidebar();
        let _ = sidebar.update(SidebarMessage::OpenRowMenu(acc(), 3));
        let (_, event) = sidebar.update(SidebarMessage::Folder(FolderCommand::Delete {
            account_id: "acc".into(),
            folder_id: "g-devis".into(),
            name: "Devis".into(),
        }));
        assert!(sidebar.row_menu.is_none());
        assert!(matches!(
            event,
            Some(SidebarEvent::Folder(FolderCommand::Delete { ref folder_id, .. }))
                if folder_id == "g-devis"
        ));
    }

    #[test]
    fn a_label_hidden_from_its_menu_is_shown_again_from_its_section() {
        use crate::sidebar_sections::{HiddenItem, SidebarSection};
        let mut sidebar = sidebar();
        let label = HiddenItem::Label("7".into());
        let _ = sidebar.update(SidebarMessage::OpenItemMenu(label.clone()));
        assert_eq!(sidebar.row_menu, Some(RowMenuAnchor::Item(label.clone())));

        let (_, event) = sidebar.update(SidebarMessage::SetItemShown(label.clone(), false));
        assert!(sidebar.row_menu.is_none());
        assert!(!sidebar.hidden_sections.shows_item(&label));
        assert!(matches!(
            event,
            Some(SidebarEvent::HiddenChanged(ref hidden)) if !hidden.shows_item(&label)
        ));

        let _ = sidebar.update(SidebarMessage::OpenSectionMenu(SidebarSection::Labels));
        assert_eq!(
            sidebar.row_menu,
            Some(RowMenuAnchor::Section(SidebarSection::Labels))
        );
        let _ = sidebar.update(SidebarMessage::SetItemShown(label.clone(), true));
        assert!(sidebar.hidden_sections.shows_item(&label));
    }

    #[test]
    fn the_labels_section_hides_itself_from_its_title_menu() {
        use crate::sidebar_sections::SidebarSection;
        let mut sidebar = sidebar();
        let _ = sidebar.update(SidebarMessage::OpenSectionMenu(SidebarSection::Labels));
        let (_, event) = sidebar.update(SidebarMessage::SetSectionShown(
            SidebarSection::Labels,
            false,
        ));
        assert!(sidebar.row_menu.is_none());
        assert!(!sidebar.hidden_sections.shows(SidebarSection::Labels));
        assert!(matches!(
            event,
            Some(SidebarEvent::HiddenChanged(ref hidden)) if !hidden.shows(SidebarSection::Labels)
        ));
    }

    #[test]
    fn a_folder_created_from_an_account_header_goes_to_that_account() {
        let mut sidebar = sidebar();
        let _ = sidebar.update(SidebarMessage::OpenAccountMenu("other".into()));
        assert_eq!(
            sidebar.row_menu,
            Some(RowMenuAnchor::Account("other".into()))
        );
        let (_, event) = sidebar.update(SidebarMessage::Folder(FolderCommand::Create {
            account_id: "other".into(),
            parent: None,
        }));
        assert!(sidebar.row_menu.is_none());
        assert!(matches!(
            event,
            Some(SidebarEvent::Folder(FolderCommand::Create { ref account_id, parent: None }))
                if account_id == "other"
        ));
    }

    fn account(id: &str, sort_order: i64) -> Account {
        Account {
            id: id.to_string(),
            email: format!("{id}@example.com"),
            display_name: None,
            provider: "imap".to_string(),
            account_name: Some(id.to_uppercase()),
            account_color: None,
            last_sync_at: None,
            token_expires_at: None,
            is_active: true,
            sort_order,
            is_deleting: false,
        }
    }

    fn nav(scope: AccountScope, folders: Vec<NavigationFolder>) -> NavigationState {
        NavigationState { scope, folders }
    }

    #[test]
    fn switcher_filters_only_explicit_account_choices() {
        let mut sidebar = tree_sidebar();
        sidebar.selected_scope = ViewScope::Account("camille".into());
        assert!(sidebar.show_all_sections());
        sidebar.folder_query = "old".into();
        sidebar.folders_expanded = false;
        let _ = sidebar.update(SidebarMessage::SelectAccount(1));
        assert!(!sidebar.show_all_sections());
        assert!(sidebar.folder_query.is_empty() && sidebar.folders_expanded);
        assert_eq!(sidebar.selected_scope, ViewScope::Account("atelier".into()));
        let _ = sidebar.update(SidebarMessage::SelectAllAccounts);
        assert!(sidebar.show_all_sections());
    }

    #[test]
    fn focus_scopes_bulk_actions_and_pending_counts() {
        use super::focus::{Change, Profile};
        let mut sidebar = tree_sidebar();
        sidebar.focus.apply(Change::Select(Some(Profile::Work)));
        sidebar
            .focus
            .apply(Change::Show(Profile::Work, "camille".into(), false));
        sidebar.held_sends = vec!["atelier".into(), "camille".into()];
        assert_eq!(
            super::nav::scope_accounts(&sidebar, &ViewScope::AllAccounts),
            ["atelier"]
        );
        assert_eq!(sidebar.held_send_count(&ViewScope::AllAccounts), 1);
        assert!(sidebar.update(SidebarMessage::SelectAccount(0)).1.is_none());
        let _ = sidebar.update(SidebarMessage::CycleAccount);
        assert_eq!(sidebar.selected_scope, ViewScope::Account("atelier".into()));
    }

    fn tree_sidebar() -> Sidebar {
        let mut sidebar = Sidebar::new();
        sidebar.accounts = vec![account("camille", 0), account("atelier", 1)];
        sidebar.selected_scope = ViewScope::AllAccounts;
        let universal = || {
            vec![
                folder("INBOX", "Inbox", "Universal"),
                folder("SENT", "Sent", "Universal"),
            ]
        };
        let mut atelier = universal();
        atelier.push(folder("v-devis", "Devis", "AccountFolder"));
        sidebar.tree = Some(NavigationTree {
            all: nav(AccountScope::All, universal()),
            accounts: vec![
                (
                    "camille".to_string(),
                    nav(AccountScope::Single("camille".to_string()), universal()),
                ),
                (
                    "atelier".to_string(),
                    nav(AccountScope::Single("atelier".to_string()), atelier),
                ),
            ],
        });
        sidebar
    }

    #[test]
    fn unified_order_ignores_saved_layout_and_rejects_rearrangement() {
        let mut sidebar = tree_sidebar();
        let all = ViewScope::AllAccounts;
        let account = ViewScope::Account("camille".into());
        sidebar.selected_scope = account.clone();
        sidebar.tree.as_mut().expect("tree").all.folders = [
            "TRASH",
            "SNOOZED",
            "SENT",
            "OUTBOX",
            "SPAM",
            "INBOX",
            "archive",
            "DRAFT",
            "all-mail",
            "STARRED",
            "SCHEDULED",
        ]
        .into_iter()
        .map(|id| folder(id, id, "Universal"))
        .collect();
        sidebar.layouts.set(
            order::scope_key(&all),
            vec![row("SPAM"), SidebarEntry::Separator(1)],
        );
        let saved = sidebar.layouts.clone();
        let expected = [
            "INBOX",
            "DRAFT",
            "OUTBOX",
            "archive",
            "SENT",
            "SNOOZED",
            "TRASH",
            "SPAM",
            "SCHEDULED",
        ]
        .map(row);
        for message in [
            SidebarMessage::RowPress(all.clone(), row("INBOX")),
            SidebarMessage::RowHover(all.clone(), 2),
            SidebarMessage::DragEnd,
            SidebarMessage::ShiftRow {
                scope: all.clone(),
                index: 0,
                up: false,
            },
            SidebarMessage::AddSeparatorBelow(all.clone(), 0),
            SidebarMessage::RemoveSeparator(all.clone(), 1),
            SidebarMessage::ResetOrder(all.clone()),
        ] {
            assert!(sidebar.update(message).1.is_none());
            assert!(sidebar.drag.is_none());
            assert_eq!(nav::displayed_order(&sidebar, &all), expected);
            assert_eq!(sidebar.layouts, saved);
        }
        let _ = sidebar.update(SidebarMessage::RowPress(account.clone(), row("SENT")));
        let _ = sidebar.update(SidebarMessage::RowHover(account.clone(), 0));
        assert!(matches!(
            sidebar.update(SidebarMessage::DragEnd).1,
            Some(SidebarEvent::LayoutChanged(_))
        ));
        assert_eq!(
            nav::current_order(&sidebar, &account),
            [row("SENT"), row("INBOX")]
        );
        assert_eq!(nav::current_order(&sidebar, &all), expected);
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn unified_rows_click_and_receive_messages_without_starting_a_folder_drag() {
        use iced::advanced::{Layout, layout, mouse, renderer, shell, widget};
        use iced::{Event, Point, Rectangle, Renderer, Size};
        let renderer =
            <Renderer as renderer::Headless>::new(renderer::Settings::default(), Some("wgpu"))
                .await
                .expect("headless renderer");
        let mut sidebar = tree_sidebar();
        let scope = ViewScope::AllAccounts;
        let bounds = Rectangle::with_size(Size::new(220., 800.));
        let mut bus = shell::Bus::new();
        {
            let mut view = nav::nav_items(&sidebar, &scope);
            let mut tree = widget::Tree::empty();
            tree.diff(view.as_widget_mut());
            view.as_widget_mut().layout(
                &mut tree,
                &renderer,
                &layout::Limits::new(Size::ZERO, bounds.size()),
            );
            let inbox = Point::new(85., tree.size.height * 0.25);
            let sent = Point::new(85., tree.size.height * 0.75);
            let press = mouse::Event::ButtonPressed {
                button: mouse::Button::Left,
                modifiers: Default::default(),
            };
            let release = mouse::Event::ButtonReleased(mouse::Button::Left);
            for (event, position) in [
                (mouse::Event::CursorMoved { position: inbox }, inbox),
                (press, inbox),
                (mouse::Event::CursorMoved { position: sent }, sent),
                (release, sent),
                (press, sent),
                (release, sent),
            ] {
                let layout = Layout::new(tree.size);
                view.as_widget_mut().update(
                    &mut tree,
                    &Event::Mouse(event),
                    layout,
                    mouse::Cursor::Available(position),
                    &renderer,
                    &mut shell::Shell::new(&iced::window::Headless, shell::Waker::noop(), &mut bus),
                    &bounds,
                );
            }
        }
        sidebar.start_message_drop(vec!["camille".into()]);
        let mut selections = Vec::new();
        let mut received_hover = false;
        for (message, _) in bus.drain() {
            assert!(!matches!(message, SidebarMessage::RowPress(..)));
            match sidebar.update(message).1 {
                Some(SidebarEvent::SelectionChanged(selection)) => selections.push(selection),
                Some(_) => panic!("unexpected sidebar action"),
                None => {}
            }
            received_hover |= sidebar.is_drop_target(&scope, "INBOX");
        }
        assert!(received_hover);
        assert_eq!(selections, [universal_folder_selection("SENT")]);
        assert_eq!(
            nav::current_order(&sidebar, &scope),
            [row("INBOX"), row("SENT")]
        );
    }

    #[test]
    fn clicking_a_folder_of_another_account_switches_to_that_account() {
        let mut sidebar = tree_sidebar();
        assert!(sidebar.shows_tree());
        let atelier = ViewScope::Account("atelier".to_string());
        assert_eq!(
            nav::current_order(&sidebar, &atelier),
            [
                SidebarEntry::Folder("INBOX".to_string()),
                SidebarEntry::Folder("SENT".to_string()),
                SidebarEntry::Folder("v-devis".to_string()),
            ]
        );
        let _ = sidebar.update(SidebarMessage::RowPress(atelier.clone(), row("v-devis")));
        let (_, event) =
            sidebar.update(SidebarMessage::RowRelease(atelier.clone(), row("v-devis")));
        assert!(matches!(event, Some(SidebarEvent::AccountSelected(1))));
        assert_eq!(sidebar.selected_scope, atelier);
        assert!(matches!(
            &sidebar.selection,
            SidebarSelection::ProviderFolder(id) if id.as_str() == "v-devis"
        ));
        assert!(sidebar.shows_tree(), "the tree stays after the switch");
    }

    #[test]
    fn right_click_on_blank_space_belongs_to_the_account_under_the_pointer() {
        let mut sidebar = tree_sidebar();
        let point = iced::Point::new(10.0, 20.0);

        let _ = sidebar.update(SidebarMessage::SectionHover("atelier".to_string()));
        let _ = sidebar.update(SidebarMessage::OpenBackgroundMenu(point));
        assert_eq!(
            sidebar.row_menu,
            Some(RowMenuAnchor::Background(
                point,
                Some("atelier".to_string())
            ))
        );

        // Leaving the section for the menu keeps the account of the click.
        let _ = sidebar.update(SidebarMessage::PointerSection(None));
        assert_eq!(
            sidebar.row_menu,
            Some(RowMenuAnchor::Background(
                point,
                Some("atelier".to_string())
            ))
        );

        assert!(nav::background_menu(&sidebar, Some("atelier")).is_some());
        // The unified section belongs to no account.
        sidebar.selected_scope = ViewScope::Account("atelier".into());
        assert!(nav::background_menu(&sidebar, None).is_none());
        let _ = sidebar.update(SidebarMessage::CloseRowMenu);
        let _ = sidebar.update(SidebarMessage::OpenBackgroundMenu(point));
        assert_eq!(
            sidebar.row_menu,
            Some(RowMenuAnchor::Background(point, None))
        );
    }

    #[test]
    fn dragging_an_account_header_reorders_the_accounts() {
        let mut sidebar = tree_sidebar();
        let _ = sidebar.update(SidebarMessage::SectionPress("atelier".to_string()));
        let _ = sidebar.update(SidebarMessage::SectionHover("camille".to_string()));
        let _ = sidebar.update(SidebarMessage::SectionRelease("camille".to_string()));
        let (_, event) = sidebar.update(SidebarMessage::SectionDragEnd);
        let Some(SidebarEvent::AccountsReordered(orders)) = event else {
            panic!("expected AccountsReordered");
        };
        assert_eq!(
            orders,
            [("atelier".to_string(), 0), ("camille".to_string(), 1)]
        );
        let ids: Vec<&str> = sidebar.accounts.iter().map(|a| a.id.as_str()).collect();
        assert_eq!(ids, ["atelier", "camille"]);
    }

    #[test]
    fn clicking_an_account_header_folds_its_section() {
        let mut sidebar = tree_sidebar();
        let _ = sidebar.update(SidebarMessage::SectionPress("camille".to_string()));
        let _ = sidebar.update(SidebarMessage::SectionRelease("camille".to_string()));
        let (_, event) = sidebar.update(SidebarMessage::SectionDragEnd);
        assert!(event.is_none());
        assert!(sidebar.collapsed_sections.contains("camille"));
        let _ = sidebar.update(SidebarMessage::SectionPress("camille".to_string()));
        let _ = sidebar.update(SidebarMessage::SectionRelease("camille".to_string()));
        assert!(!sidebar.collapsed_sections.contains("camille"));
    }
}
