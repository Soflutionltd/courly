use std::collections::{HashMap, HashSet};

use iced::widget::{Space, button, column, container, row, scrollable, text, text_input, tooltip};
use iced::{Element, Length, Task};
use rust_i18n::t;

use crate::component::Component;
use crate::db::Thread;
use crate::icon;
use crate::ui::layout::*;
use crate::ui::theme;
use crate::ui::thread_date_groups::{DateGroup, GroupKey};
use crate::ui::thread_menu::{RowMenu, RowMenuItem, RowMenuPage, RowMenuPages};
use crate::ui::widgets;

// ── Auto-advance direction ─────────────────────────────

/// Which direction to advance after an email action removes the current thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)] // Previous variant kept for symmetry; only Next is dispatched today
pub enum AutoAdvanceDirection {
    /// Select the next thread (below) after action.
    Next,
    /// Select the previous thread (above) after action.
    Previous,
}

// ── Typeahead types ───────────────────────────────────

/// A single typeahead suggestion item.
#[derive(Debug, Clone)]
pub struct TypeaheadItem {
    pub label: String,
    pub detail: Option<String>,
    pub insert_value: String,
    /// Address books holding a suggested person; empty for other values.
    pub origins: rtsk::contacts::search::ContactOrigins,
}

/// A thread taken out of the list by an action still in flight.
#[derive(Debug, Clone)]
pub struct HiddenThread {
    pub index: usize,
    pub thread: Thread,
}

/// Threads an action took out of the list, kept to put back on failure.
#[derive(Debug, Clone, Default)]
pub struct HiddenThreads {
    pub threads: Vec<HiddenThread>,
    /// The selection went with them, so the list should auto-advance.
    pub held_selection: bool,
}

/// Direction for navigating typeahead suggestions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TypeaheadDirection {
    Up,
    Down,
}

/// State for the typeahead suggestion dropdown.
#[derive(Debug)]
pub struct TypeaheadState {
    pub visible: bool,
    pub items: Vec<TypeaheadItem>,
    pub selected: usize,
    /// Generation counter for stale typeahead result detection.
    pub generation: rtsk::generation::GenerationCounter<rtsk::generation::Typeahead>,
}

impl TypeaheadState {
    pub(crate) fn close(&mut self) {
        let _ = self.generation.next();
        self.visible = false;
        self.selected = 0;
        self.items.clear();
    }
}

impl Default for TypeaheadState {
    fn default() -> Self {
        Self {
            visible: false,
            items: Vec::new(),
            selected: 0,
            generation: rtsk::generation::GenerationCounter::new(),
        }
    }
}

// ── Messages & Events ──────────────────────────────────

#[derive(Debug, Clone)]
pub enum ThreadListMessage {
    CopyFeedback(crate::ui::widgets::FeedbackChange),
    SelectThread(usize),
    /// Left press on a row: a click, or the start of a drag.
    RowPress(usize),
    /// Left release on a row: a click when that row was pressed.
    RowRelease(usize),
    /// The pointer left a row: a drag when that row is pressed.
    RowExit(usize),
    /// Ctrl+click: toggle a thread in/out of multi-selection.
    ToggleThread(usize),
    /// Shift+click: range-select from last selected to this index.
    RangeSelectThread(usize),
    /// Select all threads (Ctrl+A).
    SelectAll,
    /// Select from the current thread to the end of the list (Ctrl+Shift+A).
    SelectFromHere,
    /// Clear multi-selection.
    SelectNone,
    /// The search bar text changed.
    SearchInput(String),
    /// The user pressed Enter in the search bar.
    SearchSubmit,
    QuickFilter(Option<&'static str>),
    /// A press in the search field, which keeps the press for its focus.
    SearchFieldPressed,
    /// Move selection up by one.
    SelectPrevious,
    /// Move selection down by one.
    SelectNext,
    /// Jump to first thread.
    SelectFirst,
    /// Jump to last thread.
    SelectLast,
    /// Open/activate the selected thread (Enter).
    ActivateSelected,
    /// Deselect current thread (Escape).
    Deselect,
    /// Widen search scope to "All" accounts.
    WidenSearchScope,
    /// Show the oldest mail first, or the newest.
    SetOldestFirst(bool),
    /// Auto-advance after an email action removed the actioned thread(s).
    AutoAdvance,
    /// Navigate typeahead suggestions up or down.
    TypeaheadNavigate(TypeaheadDirection),
    /// Typeahead suggestion items loaded from async query (carries generation).
    TypeaheadItemsLoaded(
        rtsk::generation::GenerationToken<rtsk::generation::Typeahead>,
        Vec<TypeaheadItem>,
    ),
    /// User selected a typeahead suggestion by index.
    TypeaheadSelect(usize),
    /// Pin, flag or delete from the buttons on one row. Acts on that row
    /// alone, whatever else is selected.
    RowAction {
        index: usize,
        action: widgets::ThreadRowAction,
    },
    /// Right-click on a row, `offset` measured from the row's corner.
    OpenRowMenu {
        index: usize,
        offset: iced::Vector,
    },
    RowMenuShowPage(RowMenuPage),
    RowMenuPick(RowMenuItem),
    CloseRowMenu,
    /// Fold or unfold the rows under a date header.
    ToggleDateGroup(DateGroup),
    /// The arrow of a conversation's row: unfold its messages under it, or
    /// fold them back.
    ToggleConversation(usize),
    /// The messages of an unfolded conversation were read, as rows each
    /// standing for one message.
    ConversationLoaded {
        account_id: String,
        thread_id: String,
        messages: Vec<Thread>,
    },
    /// A message unfolded under the conversation at `index` was clicked.
    OpenConversationMessage {
        index: usize,
        message_id: String,
    },
    /// Dismiss the typeahead dropdown.
    TypeaheadDismiss,
}

/// Events the thread list emits upward to the App.
#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(dead_code)] // BatchAction / TypeaheadQuery / SearchUndo / SearchRedo land per follow-up
pub enum ThreadListEvent {
    ThreadSelected(usize),
    /// The reader clicked the row that is already selected.
    SelectedRowClicked(usize),
    /// The search query text changed (propagated to App for debounce).
    SearchQueryChanged(String),
    /// The user pressed Enter - execute search immediately.
    SearchExecute,
    QuickFilter(Option<&'static str>),
    SearchFieldPressed,
    /// Thread deselected.
    ThreadDeselected,
    /// User clicked "All" to widen search scope.
    WidenSearchScope,
    /// The order was switched from the list header: save it and reload.
    OldestFirstChanged(bool),
    /// Multi-selection changed - App may want to update action availability.
    MultiSelectionChanged(usize),
    /// Auto-advance selected a new thread after action.
    AutoAdvance {
        /// The index that was auto-selected (None if list is now empty).
        new_index: Option<usize>,
    },
    /// Batch action: apply email action to all selected thread indices.
    BatchAction(Vec<usize>),
    /// Typeahead operator query needs async data.
    TypeaheadQuery {
        operator: String,
        partial_value: String,
    },
    /// User selected a typeahead suggestion.
    TypeaheadSelected(usize),
    /// Search undo requested.
    SearchUndo,
    /// Search redo requested.
    SearchRedo,
    /// A row button (pin, flag, delete) was pressed.
    RowAction {
        index: usize,
        action: widgets::ThreadRowAction,
    },
    /// The right-click menu opened; the app fills its pages. A row outside
    /// the selection became the only selected one.
    RowMenuOpened {
        index: usize,
        selection_changed: bool,
    },
    RowMenuPicked(RowMenuItem),
    /// A row was pressed; the App follows the pointer for a drag.
    RowPressed(usize),
    /// The pointer left the pressed row: the press became a drag.
    PressedRowLeft,
    /// A conversation was unfolded: the app reads its messages.
    LoadConversation {
        account_id: String,
        thread_id: String,
    },
    /// A message unfolded under the conversation at `index` was clicked:
    /// the conversation opens on that message.
    ConversationMessageOpened {
        index: usize,
        message_id: String,
    },
}

// ── Thread list mode ───────────────────────────────────

/// What the thread list is currently displaying.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ThreadListMode {
    /// Browsing a sidebar scope - threads loaded from scoped DB query.
    Scope,
    /// Displaying search results - threads came from the unified search pipeline.
    Search,
}

/// The Microsoft server search for the person in the search pill.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServerSearchStatus {
    Idle,
    Running,
    Failed,
}

// ── State ──────────────────────────────────────────────

pub struct ThreadList {
    copied_code: widgets::ButtonFeedback<(String, String)>,
    pub threads: Vec<Thread>,
    pub selected_thread: Option<usize>,
    /// Multi-selection set (indices into `threads`). Empty when single-select.
    pub selected_threads: HashSet<usize>,
    /// The last index that was clicked/toggled, used as anchor for shift-click range select.
    pub last_selected_anchor: Option<usize>,
    pub folder_name: String,
    pub(crate) inbox_filters: bool,
    /// Sent and Drafts name each row by its recipients, like Outlook.
    pub shows_recipients: bool,
    /// The list shows the Drafts folder, where every row has the same
    /// single action.
    pub in_drafts: bool,
    pub scope_name: String,
    /// Current display mode (folder view vs search results).
    pub mode: ThreadListMode,
    /// The search query string, set by App before view() is called.
    pub search_query: String,
    /// The search already covers every mailbox, so the widen link is hidden.
    pub search_covers_all: bool,
    pub server_search: ServerSearchStatus,
    /// A new search replaced the list and its results are not in yet: the
    /// list stays blank rather than showing the previous results or saying
    /// nothing was found.
    pub awaiting_results: bool,
    /// `updated_at` of the active pinned search (unix seconds), when the
    /// thread list is showing a pinned-search snapshot. Drives the
    /// "Last updated …" indicator under the search bar. `None` means
    /// no pinned search is active.
    pub pinned_search_updated_at: Option<i64>,
    /// Whether this view floats pinned threads under their own header. Only
    /// an inbox does: elsewhere a pinned thread sits at its date like any
    /// other, and the loader sorts it that way.
    pub pins_on_top: bool,
    /// Direction to auto-advance after an email action removes a thread.
    pub auto_advance_direction: AutoAdvanceDirection,
    /// Typeahead suggestion state.
    pub typeahead: TypeaheadState,
    /// Show Today / Yesterday / ... headers. Mirrors the user preference.
    pub date_groups: bool,
    pub show_message_preview: bool,
    /// The oldest mail is listed first. Mirrors the user preference.
    pub oldest_first: bool,
    /// Row density. Mirrors the user preference.
    pub density: Density,
    /// Date headers folded by the user, for every folder of the session.
    pub collapsed_groups: HashSet<DateGroup>,
    /// Open right-click menu, if any.
    pub row_menu: Option<RowMenu>,
    /// Row under a left press not yet released or turned into a drag.
    pressed: Option<usize>,
    /// The list was replaced since its senders were last handed out.
    senders_unseen: bool,
    /// Conversations unfolded under their row, by account id and thread
    /// id, with their messages once read: empty while they are read.
    unfolded: HashMap<(String, String), Vec<Thread>>,
    /// The unfolded message open in the reading pane, by message id.
    open_message: Option<String>,
}

impl ThreadList {
    /// An empty local page is provisional until the provider and any
    /// subsequent local refresh finish. Keep local hits visible throughout.
    fn empty_search_status(&self) -> Option<String> {
        if !self.threads.is_empty() {
            return None;
        }
        if self.awaiting_results {
            return Some(t!("main.search.loading").to_string());
        }
        match (&self.mode, self.server_search) {
            (ThreadListMode::Search, ServerSearchStatus::Running) => {
                Some(t!("main.search.server_running").to_string())
            }
            (ThreadListMode::Search, ServerSearchStatus::Failed) => {
                Some(t!("main.search.server_failed").to_string())
            }
            _ => None,
        }
    }

    pub fn new() -> Self {
        Self {
            threads: Vec::new(),
            copied_code: Default::default(),
            selected_thread: None,
            selected_threads: HashSet::new(),
            last_selected_anchor: None,
            folder_name: t!("main.folder.inbox").into_owned(),
            inbox_filters: false,
            shows_recipients: false,
            in_drafts: false,
            scope_name: t!("main.thread_list.scope_all").into_owned(),
            mode: ThreadListMode::Scope,
            search_query: String::new(),
            search_covers_all: true,
            server_search: ServerSearchStatus::Idle,
            awaiting_results: false,
            pinned_search_updated_at: None,
            pins_on_top: true,
            auto_advance_direction: AutoAdvanceDirection::Next,
            typeahead: TypeaheadState::default(),
            date_groups: true,
            show_message_preview: true,
            oldest_first: false,
            density: Density::default(),
            collapsed_groups: HashSet::new(),
            row_menu: None,
            pressed: None,
            senders_unseen: false,
            unfolded: HashMap::new(),
            open_message: None,
        }
    }

    /// The press became a drag, so its release is no click.
    pub fn cancel_press(&mut self) {
        self.pressed = None;
    }

    /// Put the rows back in the order the list loads them in: pinned mail
    /// first where pins go on top, then by date in the order chosen. Called
    /// as soon as a mail is pinned or unpinned, so it moves at the click
    /// instead of at the next reload. The selection stays on its rows.
    pub fn reorder_pins(&mut self) {
        let pins_on_top = self.pins_on_top;
        let oldest_first = self.oldest_first;
        let mut threads = self.threads.clone();
        threads.sort_by(|a, b| {
            let by_date = if oldest_first {
                a.last_message_at.cmp(&b.last_message_at)
            } else {
                b.last_message_at.cmp(&a.last_message_at)
            };
            (!(pins_on_top && a.is_pinned))
                .cmp(&!(pins_on_top && b.is_pinned))
                .then(by_date)
        });
        self.set_threads(threads);
    }

    /// The date group of each row, `None` when the list shows no headers.
    fn row_groups(&self) -> Option<Vec<DateGroup>> {
        if !self.date_groups {
            return None;
        }
        let keys: Vec<GroupKey> = self
            .threads
            .iter()
            .map(|thread| GroupKey {
                pinned: thread.is_pinned && self.pins_on_top,
                last_message_at: thread.last_message_at,
            })
            .collect();
        let now = jiff::Zoned::now();
        super::thread_date_groups::groups(&keys, now.date(), now.time_zone())
    }

    /// Whether each row is shown, i.e. not under a folded header.
    fn visible_rows(&self) -> Vec<bool> {
        match self.row_groups() {
            Some(groups) => groups
                .iter()
                .map(|group| !self.collapsed_groups.contains(group))
                .collect(),
            None => vec![true; self.threads.len()],
        }
    }

    fn toggle_date_group(&mut self, group: DateGroup) -> Option<ThreadListEvent> {
        if self.collapsed_groups.remove(&group) {
            return None;
        }
        self.collapsed_groups.insert(group);
        let visible = self.visible_rows();
        let is_hidden = |idx: &usize| !visible.get(*idx).copied().unwrap_or(false);
        if self
            .row_menu
            .as_ref()
            .is_some_and(|menu| is_hidden(&menu.index))
        {
            self.row_menu = None;
        }
        // Actions must not reach rows the user no longer sees. As in
        // Outlook, folding the open conversation away closes it.
        if self.selected_thread.as_ref().is_some_and(is_hidden) {
            self.selected_thread = None;
            self.clear_multi_select();
            return Some(ThreadListEvent::ThreadDeselected);
        }
        let before = self.selected_threads.len();
        self.selected_threads.retain(|idx| !is_hidden(idx));
        (self.selected_threads.len() != before).then_some(ThreadListEvent::MultiSelectionChanged(
            self.selected_threads.len(),
        ))
    }

    pub fn set_row_menu_pages(&mut self, pages: RowMenuPages) {
        if let Some(menu) = self.row_menu.as_mut() {
            menu.pages = pages;
        }
    }

    /// The search field, rendered in the window's title bar rather than
    /// in the list header. Keeps the `search-bar` id that focus commands
    /// target.
    pub fn search_bar(&self) -> Element<'_, ThreadListMessage> {
        crate::ui::widgets::press_through::press_through(
            text_input(t!("azur.find_mail"), &self.search_query)
                .id("search-bar")
                .on_input(ThreadListMessage::SearchInput)
                .on_submit(ThreadListMessage::SearchSubmit)
                .size(TEXT_MD)
                .padding(PAD_INPUT)
                .style(theme::TextInputClass::TitleSearch.style()),
            ThreadListMessage::SearchFieldPressed,
        )
        .into()
    }

    /// The distinct sender addresses of the list, once per list: `None`
    /// until the list is replaced again.
    pub fn take_new_senders(&mut self) -> Option<Vec<String>> {
        if !std::mem::take(&mut self.senders_unseen) {
            return None;
        }
        let senders: HashSet<&str> = self
            .threads
            .iter()
            .filter_map(|thread| thread.from_address.as_deref())
            .collect();
        Some(senders.into_iter().map(str::to_owned).collect())
    }

    #[cfg_attr(feature = "hotpath", hotpath::measure)]
    /// Replace the list, carrying every selection index over to the same
    /// thread in the new list. Background sync reloads the list while the
    /// user reads, so an index kept as-is would jump to a neighbour as soon
    /// as a thread above it is added or removed.
    pub fn set_threads(&mut self, threads: Vec<Thread>) {
        self.awaiting_results = false;
        self.pressed = None;
        self.senders_unseen = true;
        // A row is its thread, and its message in a list showing one row
        // per message, where one thread has several rows.
        let key_at = |idx: usize| {
            self.threads
                .get(idx)
                .map(|t| (t.account_id.clone(), t.id.clone(), t.message_id.clone()))
        };
        let selected = self.selected_thread.and_then(key_at);
        let anchor = self.last_selected_anchor.and_then(key_at);
        let menu_row = self.row_menu.as_ref().and_then(|menu| key_at(menu.index));
        let multi: Vec<_> = self
            .selected_threads
            .iter()
            .filter_map(|&idx| key_at(idx))
            .collect();
        self.threads = threads;
        let index_of = |key: &(String, String, Option<String>)| {
            self.threads
                .iter()
                .position(|t| t.account_id == key.0 && t.id == key.1 && t.message_id == key.2)
                .or_else(|| {
                    // The list changed between conversations and messages:
                    // the thread's first row.
                    self.threads
                        .iter()
                        .position(|t| t.account_id == key.0 && t.id == key.1)
                })
        };
        self.selected_thread = selected.as_ref().and_then(index_of);
        self.last_selected_anchor = anchor.as_ref().and_then(index_of);
        self.selected_threads = multi.iter().filter_map(index_of).collect();
        match (menu_row.as_ref().and_then(index_of), self.row_menu.as_mut()) {
            (Some(index), Some(menu)) => menu.index = index,
            _ => self.row_menu = None,
        }
        // A conversation stays unfolded while its row is in the list.
        let threads = &self.threads;
        let mode = &self.mode;
        self.unfolded.retain(|(account_id, thread_id), _| {
            threads.iter().any(|thread| {
                Self::folds(mode, thread)
                    && thread.account_id == *account_id
                    && thread.id == *thread_id
            })
        });
        if self.unfolded.is_empty() {
            self.open_message = None;
        }
    }

    /// Whether `thread`'s row has the arrow's place: a row of a folder that
    /// shows conversations. A search result or a row standing for one
    /// message has none.
    fn folds(mode: &ThreadListMode, thread: &Thread) -> bool {
        *mode == ThreadListMode::Scope && thread.message_id.is_none() && !thread.is_local_draft
    }

    /// The conversations unfolded in the list, as `(account id, thread
    /// id)`: read again after the list is, so their messages stay current.
    pub fn unfolded_conversations(&self) -> Vec<(String, String)> {
        self.unfolded.keys().cloned().collect()
    }

    /// Replace the list, leaving out the threads that actions took out of
    /// it, given as `(account id, thread id)`: those of actions still in
    /// flight and those just removed. A reload that read the database before
    /// the move was written, or after a sync pass briefly wrote the thread
    /// back, would otherwise show them again.
    ///
    /// A key naming a message leaves out the row of that message only, in a
    /// list showing one row per message; without one, every row of the
    /// thread goes.
    pub fn set_threads_keeping_hidden<'h>(
        &mut self,
        mut threads: Vec<Thread>,
        hidden: impl IntoIterator<Item = (&'h str, &'h str, Option<&'h str>)>,
    ) {
        let mut whole: HashSet<(&str, &str)> = HashSet::new();
        let mut rows: HashSet<(&str, &str, &str)> = HashSet::new();
        for (account_id, thread_id, message_id) in hidden {
            match message_id {
                Some(message_id) => rows.insert((account_id, thread_id, message_id)),
                None => whole.insert((account_id, thread_id)),
            };
        }
        if !whole.is_empty() || !rows.is_empty() {
            threads.retain(|t| {
                let thread = (t.account_id.as_str(), t.id.as_str());
                let row = t
                    .message_id
                    .as_deref()
                    .map(|message_id| (thread.0, thread.1, message_id));
                !whole.contains(&thread) && !row.is_some_and(|row| rows.contains(&row))
            });
        }
        self.set_threads(threads);
    }

    /// Drop the threads an action moves out of this view before the server
    /// answers. When the selection goes with them, the cursor stays on the
    /// first selected row so auto-advance picks its neighbour.
    pub fn hide_threads(&mut self, keys: &[(String, String)]) -> HiddenThreads {
        self.hide_rows(keys, &crate::action_resolve::MessageTargets::new())
    }

    /// Like [`ThreadList::hide_threads`], but a thread listed in `only`
    /// loses the rows of those messages alone: the list shows one row per
    /// message and the action reaches the messages selected.
    pub fn hide_rows(
        &mut self,
        keys: &[(String, String)],
        only: &crate::action_resolve::MessageTargets,
    ) -> HiddenThreads {
        let gone: Vec<usize> = self
            .threads
            .iter()
            .enumerate()
            .filter(|(_, t)| {
                keys.iter().any(|(account_id, id)| {
                    *account_id == t.account_id
                        && *id == t.id
                        && only
                            .get(&(account_id.clone(), id.clone()))
                            .is_none_or(|ids| {
                                t.message_id.as_ref().is_some_and(|m| ids.contains(m))
                            })
                })
            })
            .map(|(idx, _)| idx)
            .collect();
        if gone.is_empty() {
            return HiddenThreads::default();
        }
        let is_gone = |idx: usize| gone.binary_search(&idx).is_ok();
        let shift = |idx: usize| idx - gone.partition_point(|&g| g < idx);
        let kept = |idx: usize| (!is_gone(idx)).then(|| shift(idx));

        let first_selected_gone = self
            .selected_thread
            .into_iter()
            .chain(self.selected_threads.iter().copied())
            .filter(|&idx| is_gone(idx))
            .min();
        if let Some(idx) = first_selected_gone {
            self.selected_thread = Some(shift(idx));
            self.selected_threads.clear();
        } else {
            self.selected_thread = self.selected_thread.and_then(kept);
            self.selected_threads = self
                .selected_threads
                .iter()
                .filter_map(|&idx| kept(idx))
                .collect();
        }
        self.last_selected_anchor = self.last_selected_anchor.and_then(kept);
        self.row_menu = self.row_menu.take().and_then(|mut menu| {
            kept(menu.index).map(|index| {
                menu.index = index;
                menu
            })
        });
        self.pressed = None;

        let mut threads = Vec::with_capacity(gone.len());
        for (index, thread) in std::mem::take(&mut self.threads).into_iter().enumerate() {
            if is_gone(index) {
                threads.push(HiddenThread { index, thread });
            } else {
                self.threads.push(thread);
            }
        }
        HiddenThreads {
            threads,
            held_selection: first_selected_gone.is_some(),
        }
    }

    /// Put hidden threads back where they were, after a failed action.
    /// Threads a reload already brought back are skipped.
    pub fn restore_threads<'h>(&mut self, hidden: impl IntoIterator<Item = &'h HiddenThread>) {
        let mut hidden: Vec<&HiddenThread> = hidden
            .into_iter()
            .filter(|h| {
                !self
                    .threads
                    .iter()
                    .any(|t| t.account_id == h.thread.account_id && t.id == h.thread.id)
            })
            .collect();
        if hidden.is_empty() {
            return;
        }
        hidden.sort_by_key(|h| h.index);
        let mut threads = self.threads.clone();
        for h in hidden {
            threads.insert(h.index.min(threads.len()), h.thread.clone());
        }
        self.set_threads(threads);
    }

    pub fn set_context(
        &mut self,
        folder_name: String,
        scope_name: String,
        shows_recipients: bool,
        in_drafts: bool,
    ) {
        self.folder_name = folder_name;
        self.shows_recipients = shows_recipients;
        self.in_drafts = in_drafts;
        self.scope_name = scope_name;
    }

    /// Clear multi-selection state, keeping only single selection.
    pub fn clear_multi_select(&mut self) {
        self.selected_threads.clear();
    }

    /// Number of selected threads (multi-select or single).
    pub fn selection_count(&self) -> usize {
        if self.selected_threads.is_empty() {
            if self.selected_thread.is_some() { 1 } else { 0 }
        } else {
            self.selected_threads.len()
        }
    }

    /// Returns all selected indices (multi-select or single).
    pub fn selected_indices(&self) -> Vec<usize> {
        if self.selected_threads.is_empty() {
            self.selected_thread.into_iter().collect()
        } else {
            let mut indices: Vec<usize> = self.selected_threads.iter().copied().collect();
            indices.sort_unstable();
            indices
        }
    }

    /// Whether a thread at the given index is selected (single or multi).
    fn is_selected(&self, idx: usize) -> bool {
        if self.selected_threads.is_empty() {
            self.selected_thread == Some(idx)
        } else {
            self.selected_threads.contains(&idx)
        }
    }

    /// Move selection to the next thread (down).
    fn select_next(&mut self) -> Option<ThreadListEvent> {
        let visible = self.visible_rows();
        let start = self.selected_thread.map_or(0, |i| i + 1);
        let next = (start..visible.len()).find(|&i| visible[i])?;
        self.select_only(next)
    }

    /// Move selection to the previous thread (up).
    fn select_previous(&mut self) -> Option<ThreadListEvent> {
        let visible = self.visible_rows();
        let prev = match self.selected_thread {
            Some(i) => (0..i).rev().find(|&j| visible[j])?,
            None => visible.iter().position(|&shown| shown)?,
        };
        self.select_only(prev)
    }

    fn select_only(&mut self, idx: usize) -> Option<ThreadListEvent> {
        self.clear_multi_select();
        self.open_message = None;
        self.selected_thread = Some(idx);
        self.last_selected_anchor = Some(idx);
        Some(ThreadListEvent::ThreadSelected(idx))
    }

    /// Auto-advance: select the next (or previous) thread after the current
    /// selection was removed by an email action.
    fn auto_advance(&mut self) -> Option<ThreadListEvent> {
        if self.threads.is_empty() {
            self.selected_thread = None;
            self.clear_multi_select();
            return Some(ThreadListEvent::AutoAdvance { new_index: None });
        }

        let prev_idx = self.selected_thread.unwrap_or(0);
        let visible = self.visible_rows();
        let at_or_after = |from: usize| (from..visible.len()).find(|&i| visible[i]);
        let before = |to: usize| (0..to.min(visible.len())).rev().find(|&i| visible[i]);
        let new_idx = match self.auto_advance_direction {
            AutoAdvanceDirection::Next => at_or_after(prev_idx).or_else(|| before(prev_idx)),
            AutoAdvanceDirection::Previous => before(prev_idx).or_else(|| at_or_after(prev_idx)),
        };
        let Some(new_idx) = new_idx else {
            self.selected_thread = None;
            self.clear_multi_select();
            return Some(ThreadListEvent::AutoAdvance { new_index: None });
        };

        self.selected_thread = Some(new_idx);
        self.clear_multi_select();
        self.last_selected_anchor = Some(new_idx);
        Some(ThreadListEvent::AutoAdvance {
            new_index: Some(new_idx),
        })
    }
}

// ── Component impl ─────────────────────────────────────

impl Component for ThreadList {
    type Message = ThreadListMessage;
    type Event = ThreadListEvent;

    fn update(
        &mut self,
        message: ThreadListMessage,
    ) -> (Task<ThreadListMessage>, Option<ThreadListEvent>) {
        match message {
            ThreadListMessage::RowPress(idx) => {
                self.pressed = Some(idx);
                (Task::none(), Some(ThreadListEvent::RowPressed(idx)))
            }
            ThreadListMessage::RowRelease(idx) => {
                if self.pressed.take() == Some(idx) {
                    // Selecting the row already selected changes nothing, but
                    // the click still means "show me this conversation".
                    if self.selected_thread == Some(idx) && self.selected_threads.is_empty() {
                        self.open_message = None;
                        return (Task::none(), Some(ThreadListEvent::SelectedRowClicked(idx)));
                    }
                    return self.update(ThreadListMessage::SelectThread(idx));
                }
                (Task::none(), None)
            }
            ThreadListMessage::RowExit(idx) => {
                let left = (self.pressed == Some(idx)).then_some(ThreadListEvent::PressedRowLeft);
                (Task::none(), left)
            }
            ThreadListMessage::SelectThread(idx) => {
                if self.selected_thread == Some(idx) && self.selected_threads.is_empty() {
                    return (Task::none(), None);
                }

                (Task::none(), self.select_only(idx))
            }
            ThreadListMessage::ToggleThread(idx) => {
                // Ctrl+click: toggle individual thread in/out.
                if self.selected_threads.is_empty() {
                    // Entering multi-select: seed with current selection.
                    if let Some(prev) = self.selected_thread {
                        self.selected_threads.insert(prev);
                    }
                }
                if self.selected_threads.contains(&idx) {
                    self.selected_threads.remove(&idx);
                } else {
                    self.selected_threads.insert(idx);
                }
                self.last_selected_anchor = Some(idx);
                self.selected_thread = Some(idx);
                let count = self.selected_threads.len();
                (
                    Task::none(),
                    Some(ThreadListEvent::MultiSelectionChanged(count)),
                )
            }
            ThreadListMessage::RangeSelectThread(idx) => {
                // Shift+click: range select from anchor to idx.
                let anchor = self.last_selected_anchor.unwrap_or(0);
                let (start, end) = if anchor <= idx {
                    (anchor, idx)
                } else {
                    (idx, anchor)
                };
                if self.selected_threads.is_empty()
                    && let Some(prev) = self.selected_thread
                {
                    self.selected_threads.insert(prev);
                }
                let visible = self.visible_rows();
                for i in (start..=end).filter(|&i| visible.get(i).copied().unwrap_or(false)) {
                    self.selected_threads.insert(i);
                }
                self.selected_thread = Some(idx);
                let count = self.selected_threads.len();
                (
                    Task::none(),
                    Some(ThreadListEvent::MultiSelectionChanged(count)),
                )
            }
            ThreadListMessage::SelectAll => {
                if self.threads.is_empty() {
                    return (Task::none(), None);
                }
                let visible = self.visible_rows();
                self.selected_threads = (0..visible.len()).filter(|&i| visible[i]).collect();
                let count = self.selected_threads.len();
                (
                    Task::none(),
                    Some(ThreadListEvent::MultiSelectionChanged(count)),
                )
            }
            ThreadListMessage::SelectFromHere => {
                if self.threads.is_empty() {
                    return (Task::none(), None);
                }
                let start = self
                    .selected_thread
                    .or(self.last_selected_anchor)
                    .unwrap_or(0);
                let visible = self.visible_rows();
                for idx in (start..visible.len()).filter(|&i| visible[i]) {
                    self.selected_threads.insert(idx);
                }
                let count = self.selected_threads.len();
                (
                    Task::none(),
                    Some(ThreadListEvent::MultiSelectionChanged(count)),
                )
            }
            ThreadListMessage::SelectNone => {
                self.clear_multi_select();
                (
                    Task::none(),
                    Some(ThreadListEvent::MultiSelectionChanged(0)),
                )
            }
            ThreadListMessage::AutoAdvance => {
                let event = self.auto_advance();
                (Task::none(), event)
            }
            ThreadListMessage::SearchInput(query) => (
                Task::none(),
                Some(ThreadListEvent::SearchQueryChanged(query)),
            ),
            ThreadListMessage::QuickFilter(query) => {
                (Task::none(), Some(ThreadListEvent::QuickFilter(query)))
            }
            ThreadListMessage::SearchSubmit => (Task::none(), Some(ThreadListEvent::SearchExecute)),
            ThreadListMessage::SearchFieldPressed => {
                (Task::none(), Some(ThreadListEvent::SearchFieldPressed))
            }
            ThreadListMessage::SelectNext => {
                let event = self.select_next();
                (Task::none(), event)
            }
            ThreadListMessage::SelectPrevious => {
                let event = self.select_previous();
                (Task::none(), event)
            }
            ThreadListMessage::SelectFirst => {
                let first = self.visible_rows().iter().position(|&shown| shown);
                (Task::none(), first.and_then(|idx| self.select_only(idx)))
            }
            ThreadListMessage::SelectLast => {
                let last = self.visible_rows().iter().rposition(|&shown| shown);
                (Task::none(), last.and_then(|idx| self.select_only(idx)))
            }
            ThreadListMessage::ActivateSelected => {
                if let Some(idx) = self.selected_thread {
                    (Task::none(), Some(ThreadListEvent::ThreadSelected(idx)))
                } else {
                    (Task::none(), None)
                }
            }
            ThreadListMessage::Deselect => {
                self.selected_thread = None;
                self.clear_multi_select();
                (Task::none(), Some(ThreadListEvent::ThreadDeselected))
            }
            ThreadListMessage::SetOldestFirst(oldest_first) => {
                if oldest_first == self.oldest_first {
                    return (Task::none(), None);
                }
                self.oldest_first = oldest_first;
                (
                    Task::none(),
                    Some(ThreadListEvent::OldestFirstChanged(oldest_first)),
                )
            }
            ThreadListMessage::WidenSearchScope => {
                (Task::none(), Some(ThreadListEvent::WidenSearchScope))
            }
            ThreadListMessage::TypeaheadNavigate(direction) => {
                if !self.typeahead.items.is_empty() {
                    match direction {
                        TypeaheadDirection::Up => {
                            if self.typeahead.selected > 0 {
                                self.typeahead.selected -= 1;
                            }
                        }
                        TypeaheadDirection::Down => {
                            if self.typeahead.selected + 1 < self.typeahead.items.len() {
                                self.typeahead.selected += 1;
                            }
                        }
                    }
                }
                (Task::none(), None)
            }
            ThreadListMessage::TypeaheadItemsLoaded(load_gen, items) => {
                if !self.typeahead.generation.is_current(load_gen) {
                    return (Task::none(), None); // stale
                }
                self.typeahead.items = items;
                self.typeahead.selected = 0;
                self.typeahead.visible = !self.typeahead.items.is_empty();
                (Task::none(), None)
            }
            ThreadListMessage::TypeaheadSelect(idx) => {
                self.typeahead.visible = false;
                (Task::none(), Some(ThreadListEvent::TypeaheadSelected(idx)))
            }
            ThreadListMessage::TypeaheadDismiss => {
                self.typeahead.visible = false;
                (Task::none(), None)
            }
            ThreadListMessage::RowAction {
                index,
                action: widgets::ThreadRowAction::CopyCode,
            } => {
                let Some(thread) = self.threads.get(index) else {
                    return (Task::none(), None);
                };
                let Some(code) = widgets::list_code(thread) else {
                    return (Task::none(), None);
                };
                let key = (thread.account_id.clone(), thread.id.clone());
                let task = self.copied_code.copy_code(key, code);
                (task.map(ThreadListMessage::CopyFeedback), None)
            }
            ThreadListMessage::CopyFeedback(change) => {
                self.copied_code.update(change);
                (Task::none(), None)
            }
            ThreadListMessage::RowAction { index, action } => {
                if self.threads.get(index).is_none() {
                    return (Task::none(), None);
                }
                self.clear_multi_select();
                self.selected_thread = Some(index);
                self.last_selected_anchor = Some(index);
                (
                    Task::none(),
                    Some(ThreadListEvent::RowAction { index, action }),
                )
            }
            ThreadListMessage::OpenRowMenu { index, offset } => {
                // Selecting a local draft opens it in a compose window.
                if self.threads.get(index).is_none_or(|t| t.is_local_draft) {
                    return (Task::none(), None);
                }
                // As in Outlook: inside the selection the menu acts on all
                // of it, outside it selects that row alone.
                let selection_changed = !self.is_selected(index);
                if selection_changed {
                    self.clear_multi_select();
                    self.selected_thread = Some(index);
                    self.last_selected_anchor = Some(index);
                }
                self.row_menu = Some(RowMenu::new(index, offset));
                (
                    Task::none(),
                    Some(ThreadListEvent::RowMenuOpened {
                        index,
                        selection_changed,
                    }),
                )
            }
            ThreadListMessage::RowMenuShowPage(page) => {
                if let Some(menu) = self.row_menu.as_mut() {
                    menu.page = page;
                }
                (Task::none(), None)
            }
            ThreadListMessage::RowMenuPick(item) => {
                if self.row_menu.take().is_none() {
                    return (Task::none(), None);
                }
                (Task::none(), Some(ThreadListEvent::RowMenuPicked(item)))
            }
            ThreadListMessage::CloseRowMenu => {
                self.row_menu = None;
                (Task::none(), None)
            }
            ThreadListMessage::ToggleDateGroup(group) => {
                let event = self.toggle_date_group(group);
                (Task::none(), event)
            }
            ThreadListMessage::ToggleConversation(idx) => {
                let Some(thread) = self.threads.get(idx) else {
                    return (Task::none(), None);
                };
                let key = (thread.account_id.clone(), thread.id.clone());
                if self.unfolded.remove(&key).is_some() {
                    return (Task::none(), None);
                }
                self.unfolded.insert(key.clone(), Vec::new());
                let (account_id, thread_id) = key;
                (
                    Task::none(),
                    Some(ThreadListEvent::LoadConversation {
                        account_id,
                        thread_id,
                    }),
                )
            }
            ThreadListMessage::ConversationLoaded {
                account_id,
                thread_id,
                messages,
            } => {
                let key = (account_id, thread_id);
                if messages.is_empty() {
                    // Nothing could be read: the arrow folds back rather
                    // than showing an empty conversation.
                    self.unfolded.remove(&key);
                } else if let Some(rows) = self.unfolded.get_mut(&key) {
                    // Folded back while it was read, it stays folded.
                    *rows = messages;
                }
                (Task::none(), None)
            }
            ThreadListMessage::OpenConversationMessage { index, message_id } => {
                if index >= self.threads.len() {
                    return (Task::none(), None);
                }
                self.clear_multi_select();
                self.selected_thread = Some(index);
                self.last_selected_anchor = Some(index);
                self.open_message = Some(message_id.clone());
                (
                    Task::none(),
                    Some(ThreadListEvent::ConversationMessageOpened { index, message_id }),
                )
            }
        }
    }

    #[cfg_attr(feature = "hotpath", hotpath::measure)]
    fn view(&self) -> Element<'_, ThreadListMessage> {
        let status = self.empty_search_status();
        let waiting = status.is_some();
        let header = thread_list_header(self, status);

        let body: Element<'_, ThreadListMessage> = if waiting {
            Space::new().width(Length::Fill).height(Length::Fill).into()
        } else if self.threads.is_empty() {
            let (title, subtitle) = match self.mode {
                ThreadListMode::Scope => (
                    t!("main.thread_list.empty_title"),
                    t!("main.thread_list.empty_subtitle"),
                ),
                ThreadListMode::Search => (
                    t!("main.search.no_results_title"),
                    t!("main.search.no_results_subtitle"),
                ),
            };
            widgets::empty_placeholder(title, subtitle)
        } else {
            thread_list_body(self)
        };

        container(column![header, body].spacing(0).width(Length::Fill))
            .width(Length::Fill)
            .height(Length::Fill)
            .style(theme::ContainerClass::Base.style())
            .into()
    }
}

// ── View helpers ────────────────────────────────────────

fn thread_list_header<'a>(
    state: &'a ThreadList,
    status: Option<String>,
) -> Element<'a, ThreadListMessage> {
    let folder_name = state.folder_name.as_str();
    let scope_name = state.scope_name.as_str();
    let mode = &state.mode;
    let thread_count = state.threads.len();
    let selection_count = state.selection_count();
    let pinned_search_updated_at = state.pinned_search_updated_at;
    let search_covers_all = state.search_covers_all;
    let server_search = state.server_search;
    let staleness: Option<Element<'a, ThreadListMessage>> = pinned_search_updated_at.map(|ts| {
        text(t!(
            "main.search.last_updated",
            time = crate::ui::sidebar::format_relative_time(ts)
        ))
        .size(TEXT_XS)
        .style(theme::TextClass::Tertiary.style())
        .into()
    });

    let quick_filter = move |query: Option<&'static str>| {
        let active = match query {
            Some(query) => *mode == ThreadListMode::Search && state.search_query == query,
            None => *mode == ThreadListMode::Scope,
        };
        let (glyph, label) = match query {
            None => (icon::inbox(), t!("main.thread_list.scope_all")),
            Some("is:unread") => (icon::mail(), t!("main.thread_list.unread")),
            _ => (icon::star(), t!("main.folder.starred")),
        };
        let mut face = button(
            row![glyph.size(ICON_SM), text(label).size(TEXT_LG)]
                .spacing(SPACE_XXS)
                .align_y(iced::Alignment::Center),
        )
        .style(theme::ButtonClass::Nav { active }.style())
        .padding(PAD_ICON_BTN);
        if !active {
            face = face.on_press(ThreadListMessage::QuickFilter(query));
        }
        face
    };
    let filters = || -> Element<'a, ThreadListMessage> {
        iced::widget::responsive(move |size| -> Element<'_, ThreadListMessage> {
            let mut filters = row![quick_filter(None), quick_filter(Some("is:unread"))]
                .spacing(SPACE_XXS)
                .align_y(iced::Alignment::Center);
            if size.width >= THREAD_LIST_MIN_WIDTH + SPACE_XL {
                filters = filters.push(quick_filter(Some("is:starred")));
            }
            filters
                .push(Space::new().width(Length::Fill))
                .push((*mode == ThreadListMode::Scope).then(|| order_buttons(state.oldest_first)))
                .into()
        })
        .height(AZUR_BAR_BUTTON)
        .into()
    };
    let context_row: Element<'a, ThreadListMessage> = if selection_count > 1 {
        // Multi-selection: show count and deselect link.
        let count_text = text(t!("main.thread_list.selected", count = selection_count))
            .size(TEXT_SM)
            .style(theme::TextClass::Accent.style());

        let deselect_link = button(
            text(t!("main.thread_list.deselect"))
                .size(TEXT_SM)
                .style(theme::TextClass::Tertiary.style()),
        )
        .on_press(ThreadListMessage::SelectNone)
        .padding(0)
        .style(theme::ButtonClass::Ghost.style());

        row![count_text, Space::new().width(Length::Fill), deselect_link,]
            .align_y(iced::Alignment::Center)
            .into()
    } else if *mode == ThreadListMode::Scope && state.inbox_filters {
        filters()
    } else {
        match mode {
            ThreadListMode::Scope => row![
                text(folder_name)
                    .size(TEXT_TITLE)
                    .font(crate::font::text_semibold()),
                Space::new().width(Length::Fill),
                order_buttons(state.oldest_first),
                text(scope_name)
                    .size(TEXT_SM)
                    .style(theme::TextClass::Tertiary.style()),
            ]
            .spacing(SPACE_XS)
            .align_y(iced::Alignment::Center)
            .into(),
            ThreadListMode::Search => {
                let show_note = status.is_none();
                let results_text = text(if let Some(status) = status {
                    status
                } else if thread_count == 1 {
                    t!("main.search.results_one", count = thread_count).to_string()
                } else {
                    t!("main.search.results_other", count = thread_count).to_string()
                })
                .size(TEXT_SM)
                .style(theme::TextClass::Tertiary.style());

                let server_note = match server_search {
                    ServerSearchStatus::Idle => None,
                    ServerSearchStatus::Running => Some(t!("main.search.server_running")),
                    ServerSearchStatus::Failed => Some(t!("main.search.server_failed")),
                };
                let mut header = row![results_text].spacing(SPACE_XS);
                if show_note && let Some(note) = server_note {
                    header = header.push(
                        text(format!("· {note}"))
                            .size(TEXT_SM)
                            .style(theme::TextClass::Tertiary.style()),
                    );
                }
                let mut header = header
                    .push(Space::new().width(Length::Fill))
                    .align_y(iced::Alignment::Center);
                if !search_covers_all {
                    header = header.push(
                        button(
                            text(t!("main.search.widen_all"))
                                .size(TEXT_SM)
                                .style(theme::TextClass::Accent.style()),
                        )
                        .on_press(ThreadListMessage::WidenSearchScope)
                        .padding(0)
                        .style(theme::ButtonClass::Ghost.style()),
                    );
                }
                header.into()
            }
        }
    };

    let mut header_col = column![].spacing(SPACE_XXS);
    if let Some(label) = staleness {
        header_col = header_col.push(label);
    }
    if selection_count <= 1
        && state.inbox_filters
        && *mode == ThreadListMode::Search
        && matches!(state.search_query.as_str(), "is:unread" | "is:starred")
        && !search_covers_all
        && pinned_search_updated_at.is_none()
    {
        header_col = header_col.push(filters());
    }
    header_col = header_col.push(context_row);

    container(header_col).padding(PAD_PANEL_HEADER).into()
}

/// The two arrows of the list order: down for the newest mail first, up
/// for the oldest first. The order shown is lit; the other switches to it.
fn order_buttons<'a>(oldest_first: bool) -> Element<'a, ThreadListMessage> {
    let arrow = |glyph: iced::widget::Text<'a>, oldest: bool, tip: String| {
        let current = oldest == oldest_first;
        let glyph = glyph.size(ICON_MD).style(if current {
            theme::TextClass::Accent.style()
        } else {
            theme::TextClass::Tertiary.style()
        });
        let mut arrow = button(glyph)
            .padding(PAD_ICON_BTN)
            .style(theme::ButtonClass::Ghost.style());
        if !current {
            arrow = arrow.on_press(ThreadListMessage::SetOldestFirst(oldest));
        }
        tooltip(
            arrow,
            container(
                text(tip)
                    .size(TEXT_XS)
                    .style(theme::TextClass::OnPrimary.style()),
            )
            .padding(PAD_BADGE)
            .style(theme::ContainerClass::Floating.style()),
            tooltip::Position::Bottom,
        )
    };
    row![
        arrow(
            icon::arrow_down(),
            false,
            t!("main.thread_list.newest_first").into_owned()
        ),
        arrow(
            icon::arrow_up(),
            true,
            t!("main.thread_list.oldest_first").into_owned()
        ),
    ]
    .align_y(iced::Alignment::Center)
    .into()
}

#[cfg_attr(feature = "hotpath", hotpath::measure)]
fn thread_list_body(state: &ThreadList) -> Element<'_, ThreadListMessage> {
    let row_groups = state.row_groups();
    let group_headers =
        super::thread_date_groups::headers(row_groups.as_deref(), state.threads.len());
    let is_folded = |i: usize| {
        row_groups
            .as_ref()
            .and_then(|groups| groups.get(i))
            .is_some_and(|group| state.collapsed_groups.contains(group))
    };

    let highlight_terms = if state.mode == ThreadListMode::Search {
        widgets::query_terms(&state.search_query)
    } else {
        Vec::new()
    };
    let mut list = column![].spacing(0).padding([0., SPACE_XS]);
    for (i, thread) in state.threads.iter().enumerate() {
        match group_headers.get(i).copied().flatten() {
            Some(group) => {
                // As in Outlook, a header sits between two lines across the
                // list, stronger than the one between two mails, so Pinned,
                // Today, Last Week... read apart from the mails. A folded
                // group's lower line is the next header's upper one.
                if i > 0 {
                    list = list.push(group_rule());
                }
                list = list.push(date_group_header(group, is_folded(i)));
                if !is_folded(i) {
                    list = list.push(group_rule());
                }
            }
            None if is_folded(i) => {}
            None if i > 0 => {
                list = list.push(
                    container(iced::widget::rule::horizontal(1).style(|theme| {
                        let mut rule = theme::RuleClass::Subtle.style()(theme);
                        if theme::azur::active(theme) {
                            rule.color = iced::Color::TRANSPARENT;
                        }
                        rule
                    }))
                    .padding(PAD_THREAD_SEPARATOR),
                );
            }
            None => {}
        }
        if is_folded(i) {
            continue;
        }
        // In a folder showing conversations, as in Outlook, a conversation
        // of several messages has an arrow that unfolds them under its row.
        let key = (thread.account_id.clone(), thread.id.clone());
        let unfolded = state.unfolded.get(&key);
        let fold = (!state.in_drafts && ThreadList::folds(&state.mode, thread)).then(|| {
            if thread.message_count > 1 {
                widgets::ConversationFold::Toggle {
                    open: unfolded.is_some(),
                    on_press: ThreadListMessage::ToggleConversation(i),
                }
            } else {
                widgets::ConversationFold::Single
            }
        });
        // The row of a conversation one of whose unfolded messages is open
        // is not highlighted: that message's row is.
        let row_selected =
            state.is_selected(i) && !(unfolded.is_some() && state.open_message.is_some());
        let card = widgets::thread_card(
            thread,
            i,
            row_selected,
            fold,
            widgets::ThreadCardMarks {
                code_copied: state.copied_code.state(&key),
                label_paints: &thread.label_paints,
                highlight_terms: &highlight_terms,
                shows_recipients: state.shows_recipients,
                in_drafts: state.in_drafts,
                density: state.density,
                show_message_preview: state.show_message_preview,
            },
            (
                ThreadListMessage::RowPress,
                ThreadListMessage::RowRelease,
                ThreadListMessage::RowExit,
            ),
            |index, action| ThreadListMessage::RowAction { index, action },
        );
        let mut row_el =
            super::anchored_overlay::anchored_overlay(card).on_right_press_offset(move |offset| {
                ThreadListMessage::OpenRowMenu { index: i, offset }
            });
        if let Some(menu) = state.row_menu.as_ref().filter(|menu| menu.index == i) {
            row_el = row_el
                .popup(super::thread_menu::row_menu_card(menu))
                .anchor_offset(menu.offset)
                .popup_width(ROW_MENU_WIDTH)
                .on_dismiss(ThreadListMessage::CloseRowMenu);
        }
        list = list.push(row_el);
        for message in unfolded.into_iter().flatten() {
            let Some(message_id) = message.message_id.clone() else {
                continue;
            };
            let selected =
                state.is_selected(i) && state.open_message.as_deref() == Some(message_id.as_str());
            list = list.push(widgets::conversation_message_row(
                message,
                selected,
                state.density,
                state.show_message_preview,
                ThreadListMessage::OpenConversationMessage {
                    index: i,
                    message_id,
                },
            ));
        }
    }
    scrollable(list)
        .direction(iced::widget::scrollable::Direction::Vertical(
            iced::widget::scrollable::Scrollbar::hidden(),
        ))
        .id(THREAD_LIST_SCROLL_ID)
        .spacing(SCROLLBAR_SPACING)
        .height(Length::Fill)
        .into()
}

/// Id of the scrollable that holds the rows, to read and restore how far
/// down the list is.
pub(crate) const THREAD_LIST_SCROLL_ID: &str = "thread-list-rows";

/// The line above and below a date header.
fn group_rule<'a>() -> Element<'a, ThreadListMessage> {
    container(
        iced::widget::rule::horizontal(THREAD_GROUP_RULE).style(|theme| {
            let mut rule = theme::RuleClass::SidebarDivider.style()(theme);
            if theme::azur::active(theme) {
                rule.color = iced::Color::TRANSPARENT;
            }
            rule
        }),
    )
    .padding(PAD_THREAD_GROUP_RULE)
    .into()
}

/// "Today", "Yesterday", ... with a chevron; a click folds the group.
fn date_group_header<'a>(group: DateGroup, folded: bool) -> Element<'a, ThreadListMessage> {
    let chevron = if folded {
        crate::icon::chevron_right()
    } else {
        crate::icon::chevron_down()
    };
    button(
        row![
            container(
                chevron
                    .size(ICON_XS)
                    .style(theme::TextClass::Tertiary.style())
            )
            .width(THREAD_GROUP_CHEVRON_SLOT)
            .align_x(iced::Alignment::Center),
            text(group.label().to_uppercase())
                .size(TEXT_SM)
                .font(crate::font::section())
                .style(theme::TextClass::Tertiary.style()),
        ]
        .spacing(SPACE_XXS)
        .align_y(iced::Alignment::Center),
    )
    .on_press(ThreadListMessage::ToggleDateGroup(group))
    .padding(PAD_THREAD_GROUP_HEADER)
    .style(theme::ButtonClass::Ghost.style())
    .width(Length::Fill)
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn thread(account_id: &str, id: &str) -> Thread {
        Thread {
            id: id.to_string(),
            account_id: account_id.to_string(),
            subject: None,
            snippet: None,
            last_message_at: None,
            message_count: 1,
            is_read: true,
            is_starred: false,
            is_replied: false,
            is_forwarded: false,
            is_undelivered: false,
            is_pinned: false,
            is_muted: false,
            is_flag_complete: false,
            has_attachments: false,
            label_paints: Vec::new(),
            from_name: None,
            from_address: None,
            to_addresses: None,
            is_local_draft: false,
            match_kind: None,
            also_matched: Vec::new(),
            folder_name: None,
            message_id: None,
            match_message_id: None,
        }
    }

    fn list(ids: &[&str]) -> Vec<Thread> {
        ids.iter().map(|id| thread("acc", id)).collect()
    }

    fn message_row(thread_id: &str, message_id: &str) -> Thread {
        Thread {
            message_id: Some(message_id.to_owned()),
            ..thread("acc", thread_id)
        }
    }

    #[test]
    fn the_arrow_unfolds_a_conversation_and_folds_it_back() {
        let mut threads = ThreadList::new();
        threads.set_threads(list(&["a", "b"]));
        let (_, event) = threads.update(ThreadListMessage::ToggleConversation(1));
        assert_eq!(
            event,
            Some(ThreadListEvent::LoadConversation {
                account_id: "acc".into(),
                thread_id: "b".into(),
            })
        );
        let _ = threads.update(ThreadListMessage::ConversationLoaded {
            account_id: "acc".into(),
            thread_id: "b".into(),
            messages: vec![message_row("b", "m2"), message_row("b", "m1")],
        });
        assert_eq!(
            threads.unfolded_conversations(),
            [("acc".into(), "b".into())]
        );

        let (_, event) = threads.update(ThreadListMessage::ToggleConversation(1));
        assert_eq!(event, None);
        assert!(threads.unfolded_conversations().is_empty());
    }

    #[test]
    fn late_operator_suggestions_cannot_block_a_new_plain_search() {
        let mut threads = ThreadList::new();
        let old = threads.typeahead.generation.next();
        threads.typeahead.close();
        let suggestion = TypeaheadItem {
            label: "Previous".into(),
            detail: None,
            insert_value: "previous@example.org".into(),
            origins: Default::default(),
        };
        let _ = threads.update(ThreadListMessage::TypeaheadItemsLoaded(
            old,
            vec![suggestion],
        ));
        assert!(!threads.typeahead.visible);
        assert!(threads.typeahead.items.is_empty());
    }

    #[test]
    fn search_shows_no_results_only_after_both_sources_finish() {
        let mut threads = ThreadList::new();
        threads.mode = ThreadListMode::Search;
        threads.awaiting_results = true;
        assert!(threads.empty_search_status().is_some());
        threads.server_search = ServerSearchStatus::Running;
        threads.set_threads(Vec::new());
        assert!(threads.empty_search_status().is_some());
        threads.set_threads(list(&["local"]));
        assert!(threads.empty_search_status().is_none());
        threads.set_threads(Vec::new());
        threads.server_search = ServerSearchStatus::Failed;
        assert!(threads.empty_search_status().is_some());
        threads.server_search = ServerSearchStatus::Idle;
        threads.awaiting_results = true;
        assert!(threads.empty_search_status().is_some());
        threads.set_threads(Vec::new());
        assert!(threads.empty_search_status().is_none());
    }

    #[test]
    fn a_list_awaiting_a_search_waits_only_until_its_results_land() {
        let mut threads = ThreadList::new();
        threads.set_threads(Vec::new());
        threads.awaiting_results = true;
        threads.set_threads(list(&["a"]));
        assert!(!threads.awaiting_results);
        assert_eq!(threads.threads.len(), 1);
    }

    #[test]
    fn a_conversation_that_cannot_be_read_folds_back() {
        let mut threads = ThreadList::new();
        threads.set_threads(list(&["a"]));
        let _ = threads.update(ThreadListMessage::ToggleConversation(0));
        let _ = threads.update(ThreadListMessage::ConversationLoaded {
            account_id: "acc".into(),
            thread_id: "a".into(),
            messages: Vec::new(),
        });
        assert!(threads.unfolded_conversations().is_empty());
    }

    #[test]
    fn clicking_mail_opens_the_row_even_after_a_multi_selection_or_a_repeat_click() {
        let mut threads = ThreadList::new();
        threads.set_threads(list(&["a", "b"]));
        let _ = threads.update(ThreadListMessage::SelectAll);
        assert_eq!(threads.selected_threads.len(), 2);
        for expected in [
            ThreadListEvent::ThreadSelected(1),
            ThreadListEvent::SelectedRowClicked(1),
        ] {
            let _ = threads.update(ThreadListMessage::RowPress(1));
            let (_, event) = threads.update(ThreadListMessage::RowRelease(1));
            assert_eq!(event, Some(expected));
            assert_eq!(threads.selected_thread, Some(1));
            assert!(threads.selected_threads.is_empty());
        }
    }

    #[test]
    fn clicking_an_unfolded_message_opens_its_conversation_on_it() {
        let mut threads = ThreadList::new();
        threads.set_threads(list(&["a", "b"]));
        let _ = threads.update(ThreadListMessage::ToggleConversation(1));
        let (_, event) = threads.update(ThreadListMessage::OpenConversationMessage {
            index: 1,
            message_id: "m1".into(),
        });
        assert_eq!(
            event,
            Some(ThreadListEvent::ConversationMessageOpened {
                index: 1,
                message_id: "m1".into(),
            })
        );
        assert_eq!(threads.selected_thread, Some(1));
        assert_eq!(threads.open_message.as_deref(), Some("m1"));

        // Choosing another row leaves the message behind.
        let _ = threads.update(ThreadListMessage::SelectThread(0));
        assert_eq!(threads.open_message, None);
    }

    #[test]
    fn a_conversation_stays_unfolded_while_its_row_is_listed() {
        let mut threads = ThreadList::new();
        threads.set_threads(list(&["a", "b"]));
        let _ = threads.update(ThreadListMessage::ToggleConversation(0));
        let _ = threads.update(ThreadListMessage::ToggleConversation(1));
        threads.set_threads(list(&["b", "c"]));
        assert_eq!(
            threads.unfolded_conversations(),
            [("acc".into(), "b".into())]
        );

        // A list of one row per message has no conversation to unfold.
        threads.set_threads(vec![message_row("b", "m1")]);
        assert!(threads.unfolded_conversations().is_empty());
    }

    #[test]
    fn a_reload_keeps_the_selection_on_the_same_thread() {
        let mut threads = ThreadList::new();
        threads.set_threads(list(&["a", "b", "c", "d"]));
        threads.selected_thread = Some(2);
        threads.last_selected_anchor = Some(2);
        threads.selected_threads = HashSet::from([2, 3]);

        threads.set_threads(list(&["b", "c", "d"]));

        assert_eq!(threads.selected_thread, Some(1));
        assert_eq!(threads.last_selected_anchor, Some(1));
        assert_eq!(threads.selected_threads, HashSet::from([1, 2]));
    }

    fn ids(threads: &ThreadList) -> Vec<&str> {
        threads.threads.iter().map(|t| t.id.as_str()).collect()
    }

    fn key(id: &str) -> (String, String) {
        ("acc".to_string(), id.to_string())
    }

    #[test]
    fn deleting_the_open_thread_removes_it_and_opens_the_next() {
        let mut threads = ThreadList::new();
        threads.set_threads(list(&["a", "b", "c"]));
        threads.selected_thread = Some(1);

        let hidden = threads.hide_threads(&[key("b")]);
        assert!(hidden.held_selection);
        assert_eq!(ids(&threads), ["a", "c"]);

        let (_, event) = threads.update(ThreadListMessage::AutoAdvance);
        assert!(matches!(
            event,
            Some(ThreadListEvent::AutoAdvance { new_index: Some(1) })
        ));
        assert_eq!(threads.threads[1].id, "c");
    }

    #[test]
    fn hiding_other_threads_keeps_the_selection_on_its_thread() {
        let mut threads = ThreadList::new();
        threads.set_threads(list(&["a", "b", "c", "d"]));
        threads.selected_thread = Some(3);

        let hidden = threads.hide_threads(&[key("a"), key("c")]);
        assert!(!hidden.held_selection);
        assert_eq!(ids(&threads), ["b", "d"]);
        assert_eq!(threads.selected_thread, Some(1));
    }

    #[test]
    fn a_mail_pinned_in_the_inbox_goes_up_at_once_and_back_when_unpinned() {
        let mut threads = ThreadList::new();
        threads.pins_on_top = true;
        threads.set_threads(
            ["a", "b", "c"]
                .iter()
                .zip([3, 2, 1])
                .map(|(id, at)| Thread {
                    last_message_at: Some(at),
                    ..thread("acc", id)
                })
                .collect(),
        );
        threads.selected_thread = Some(2);

        threads.threads[2].is_pinned = true;
        threads.reorder_pins();
        assert_eq!(ids(&threads), ["c", "a", "b"]);
        // The selection follows its mail.
        assert_eq!(threads.selected_thread, Some(0));

        threads.threads[0].is_pinned = false;
        threads.reorder_pins();
        assert_eq!(ids(&threads), ["a", "b", "c"]);
    }

    #[test]
    fn outside_an_inbox_a_pinned_thread_gets_no_group_of_its_own() {
        let mut threads = pinned_then_older();
        assert_eq!(
            threads.row_groups().map(|groups| groups[0]),
            Some(DateGroup::Pinned)
        );

        threads.pins_on_top = false;
        let groups = threads.row_groups().expect("date headers still shown");
        assert!(!groups.contains(&DateGroup::Pinned));
    }

    #[test]
    fn a_reload_during_a_delete_does_not_bring_the_thread_back() {
        let mut threads = ThreadList::new();
        threads.set_threads(list(&["a", "b", "c"]));
        threads.selected_thread = Some(2);
        let hidden = threads.hide_threads(&[key("b")]);

        threads.set_threads_keeping_hidden(
            list(&["a", "b", "c"]),
            hidden.threads.iter().map(|h| {
                (
                    h.thread.account_id.as_str(),
                    h.thread.id.as_str(),
                    h.thread.message_id.as_deref(),
                )
            }),
        );
        assert_eq!(ids(&threads), ["a", "c"]);
        assert_eq!(threads.selected_thread, Some(1));

        threads.restore_threads(&hidden.threads);
        assert_eq!(ids(&threads), ["a", "b", "c"]);
    }

    /// Two mails sent in one conversation, listed one row per message.
    fn two_sent_mails() -> Vec<Thread> {
        list(&["t", "t"])
            .into_iter()
            .zip(["m1", "m2"])
            .map(|(row, message_id)| Thread {
                message_id: Some(message_id.to_owned()),
                ..row
            })
            .collect()
    }

    #[test]
    fn an_action_on_a_message_row_reaches_that_message_alone() {
        use crate::action_resolve::{
            CompensationContext, MessageTargets, ResolveOutcome, ResolvedIntent, ToggleField,
            build_execution_plan,
        };
        use service_api::actions::{FolderId, MailOperation};

        let only = MessageTargets::from([(key("t"), vec!["m1".to_owned()])]);
        let wire_ids = |plan: &crate::action_resolve::ActionExecutionPlan| {
            crate::action_wire::to_wire_plan(service_api::PlanId::new_v7(), plan)
                .operations
                .into_iter()
                .map(|op| op.message_ids)
                .collect::<Vec<_>>()
        };

        // A delete from Sent: the first mail leaves, the second stays, and
        // the Service is told which mail.
        let mut threads = ThreadList::new();
        threads.set_threads(two_sent_mails());
        let delete = ResolveOutcome::Resolved(ResolvedIntent {
            operation: MailOperation::MoveToFolder {
                dest: FolderId::from("TRASH"),
                source: Some(FolderId::from("SENT")),
            },
            compensation: CompensationContext::None,
        });
        let plan = build_execution_plan(delete, &[key("t")], &only, &mut threads)
            .expect("a delete has a plan");
        assert_eq!(threads.threads.len(), 1);
        assert_eq!(threads.threads[0].message_id.as_deref(), Some("m2"));
        assert_eq!(wire_ids(&plan), [Some(vec!["m1".to_owned()])]);

        // Marking it unread flips its row only.
        let mut threads = ThreadList::new();
        threads.set_threads(two_sent_mails());
        let unread = ResolveOutcome::PerThreadToggle {
            field: ToggleField::Read,
            compensation: CompensationContext::None,
        };
        let plan = build_execution_plan(unread, &[key("t")], &only, &mut threads)
            .expect("a toggle has a plan");
        assert!(!threads.threads[0].is_read);
        assert!(threads.threads[1].is_read);
        assert_eq!(wire_ids(&plan), [Some(vec!["m1".to_owned()])]);

        // Pinning belongs to the conversation: every row, no message list.
        let mut threads = ThreadList::new();
        threads.set_threads(two_sent_mails());
        let pin = ResolveOutcome::PerThreadToggle {
            field: ToggleField::Pin,
            compensation: CompensationContext::None,
        };
        let plan = build_execution_plan(pin, &[key("t")], &only, &mut threads)
            .expect("a toggle has a plan");
        assert!(threads.threads.iter().all(|t| t.is_pinned));
        assert_eq!(wire_ids(&plan), [None]);
    }

    #[test]
    fn a_reload_keeps_the_selection_on_the_same_message() {
        let mut threads = ThreadList::new();
        threads.set_threads(two_sent_mails());
        threads.selected_thread = Some(1);
        threads.set_threads(two_sent_mails());
        assert_eq!(threads.selected_thread, Some(1));
    }

    #[test]
    fn deleting_one_mail_of_a_conversation_keeps_the_others_row() {
        let mut threads = ThreadList::new();
        threads.set_threads(two_sent_mails());
        let only = crate::action_resolve::MessageTargets::from([(key("t"), vec!["m1".to_owned()])]);
        let hidden = threads.hide_rows(&[key("t")], &only);
        let left = |threads: &ThreadList| {
            threads
                .threads
                .iter()
                .map(|t| t.message_id.clone().unwrap_or_default())
                .collect::<Vec<_>>()
        };
        assert_eq!(left(&threads), ["m2"]);

        // A reload before the delete is written keeps the deleted one out,
        // and the other in.
        threads.set_threads_keeping_hidden(
            two_sent_mails(),
            hidden.threads.iter().map(|h| {
                (
                    h.thread.account_id.as_str(),
                    h.thread.id.as_str(),
                    h.thread.message_id.as_deref(),
                )
            }),
        );
        assert_eq!(left(&threads), ["m2"]);
    }

    #[test]
    fn a_failed_delete_puts_the_threads_back_in_place() {
        let mut threads = ThreadList::new();
        threads.set_threads(list(&["a", "b", "c", "d"]));
        threads.selected_thread = Some(1);
        let hidden = threads.hide_threads(&[key("b"), key("c")]);
        let (_, event) = threads.update(ThreadListMessage::AutoAdvance);
        assert!(matches!(
            event,
            Some(ThreadListEvent::AutoAdvance { new_index: Some(1) })
        ));

        threads.restore_threads(&hidden.threads);
        assert_eq!(ids(&threads), ["a", "b", "c", "d"]);
        assert_eq!(threads.selected_thread, Some(3));

        threads.restore_threads(&hidden.threads);
        assert_eq!(ids(&threads), ["a", "b", "c", "d"]);
    }

    #[test]
    fn copying_a_code_preserves_the_selection() {
        let mut threads = ThreadList::new();
        threads.set_threads(list(&["a", "b"]));
        threads.selected_thread = Some(0);
        threads.threads[1].subject = Some("Your verification code is 482913".into());
        threads.threads[1].last_message_at = Some(jiff::Timestamp::now().as_millisecond());
        assert_eq!(
            crate::ui::widgets::list_code(&threads.threads[1]).as_deref(),
            Some("482913")
        );
        let (_, event) = threads.update(ThreadListMessage::RowAction {
            index: 1,
            action: widgets::ThreadRowAction::CopyCode,
        });
        assert!(event.is_none());
        assert_eq!(threads.selected_thread, Some(0));
        threads.threads[1].last_message_at = Some(0);
        assert!(crate::ui::widgets::list_code(&threads.threads[1]).is_none());
    }

    #[test]
    fn a_row_action_selects_only_that_thread() {
        let mut threads = ThreadList::new();
        threads.set_threads(list(&["a", "b", "c"]));
        threads.selected_thread = Some(0);
        threads.selected_threads = HashSet::from([0, 1]);

        let (_, event) = threads.update(ThreadListMessage::RowAction {
            index: 2,
            action: widgets::ThreadRowAction::Trash,
        });

        assert_eq!(threads.selected_thread, Some(2));
        assert!(threads.selected_threads.is_empty());
        assert_eq!(
            event,
            Some(ThreadListEvent::RowAction {
                index: 2,
                action: widgets::ThreadRowAction::Trash,
            })
        );
    }

    #[test]
    fn a_row_action_on_a_missing_index_does_nothing() {
        let mut threads = ThreadList::new();
        threads.set_threads(list(&["a"]));
        threads.selected_thread = Some(0);

        let (_, event) = threads.update(ThreadListMessage::RowAction {
            index: 4,
            action: widgets::ThreadRowAction::Pin,
        });

        assert_eq!(threads.selected_thread, Some(0));
        assert_eq!(event, None);
    }

    #[test]
    fn a_thread_deleted_elsewhere_drops_out_of_the_selection() {
        let mut threads = ThreadList::new();
        threads.set_threads(list(&["a", "b", "c"]));
        threads.selected_thread = Some(1);
        threads.selected_threads = HashSet::from([1, 2]);

        threads.set_threads(list(&["a", "c"]));

        assert_eq!(threads.selected_thread, None);
        assert_eq!(threads.selected_threads, HashSet::from([1]));
    }

    #[test]
    fn the_same_thread_id_in_another_account_is_a_different_thread() {
        let mut threads = ThreadList::new();
        threads.set_threads(vec![thread("one", "t"), thread("two", "t")]);
        threads.selected_thread = Some(1);

        threads.set_threads(vec![thread("two", "t"), thread("one", "t")]);

        assert_eq!(threads.selected_thread, Some(0));
    }

    fn open_menu(threads: &mut ThreadList, index: usize) -> Option<ThreadListEvent> {
        threads
            .update(ThreadListMessage::OpenRowMenu {
                index,
                offset: iced::Vector::new(10.0, 5.0),
            })
            .1
    }

    #[test]
    fn a_right_click_inside_the_selection_keeps_all_of_it() {
        let mut threads = ThreadList::new();
        threads.set_threads(list(&["a", "b", "c"]));
        threads.selected_thread = Some(0);
        threads.selected_threads = HashSet::from([0, 1]);

        let event = open_menu(&mut threads, 1);

        assert_eq!(threads.selected_threads, HashSet::from([0, 1]));
        assert_eq!(threads.row_menu.as_ref().map(|menu| menu.index), Some(1));
        assert_eq!(
            event,
            Some(ThreadListEvent::RowMenuOpened {
                index: 1,
                selection_changed: false,
            })
        );
    }

    #[test]
    fn a_right_click_outside_the_selection_selects_that_row_alone() {
        let mut threads = ThreadList::new();
        threads.set_threads(list(&["a", "b", "c"]));
        threads.selected_thread = Some(0);
        threads.selected_threads = HashSet::from([0, 1]);

        let event = open_menu(&mut threads, 2);

        assert_eq!(threads.selected_thread, Some(2));
        assert!(threads.selected_threads.is_empty());
        assert_eq!(
            event,
            Some(ThreadListEvent::RowMenuOpened {
                index: 2,
                selection_changed: true,
            })
        );
    }

    #[test]
    fn a_local_draft_has_no_right_click_menu() {
        let mut threads = ThreadList::new();
        let mut draft = thread("acc", "draft");
        draft.is_local_draft = true;
        threads.set_threads(vec![thread("acc", "a"), draft]);
        threads.selected_thread = Some(0);

        assert_eq!(open_menu(&mut threads, 1), None);
        assert_eq!(threads.selected_thread, Some(0));
        assert!(threads.row_menu.is_none());
    }

    #[test]
    fn picking_an_entry_closes_the_menu_and_reports_it_once() {
        let mut threads = ThreadList::new();
        threads.set_threads(list(&["a"]));
        open_menu(&mut threads, 0);
        let (_, shown) = threads.update(ThreadListMessage::RowMenuShowPage(RowMenuPage::Snooze));
        assert_eq!(shown, None);
        assert_eq!(
            threads.row_menu.as_ref().map(|menu| menu.page),
            Some(RowMenuPage::Snooze)
        );

        let (_, event) = threads.update(ThreadListMessage::RowMenuPick(RowMenuItem::Archive));
        assert_eq!(
            event,
            Some(ThreadListEvent::RowMenuPicked(RowMenuItem::Archive))
        );
        assert!(threads.row_menu.is_none());

        let (_, again) = threads.update(ThreadListMessage::RowMenuPick(RowMenuItem::Archive));
        assert_eq!(again, None);
    }

    #[test]
    fn the_menu_follows_its_row_through_a_reload_and_closes_when_it_goes() {
        let mut threads = ThreadList::new();
        threads.set_threads(list(&["a", "b", "c"]));
        open_menu(&mut threads, 2);

        threads.set_threads(list(&["b", "c"]));
        assert_eq!(threads.row_menu.as_ref().map(|menu| menu.index), Some(1));

        threads.set_threads(list(&["b"]));
        assert!(threads.row_menu.is_none());
    }

    /// One pinned thread, then two undated ones in the "Older" group.
    fn pinned_then_older() -> ThreadList {
        let mut threads = ThreadList::new();
        let mut pinned = thread("acc", "pinned");
        pinned.is_pinned = true;
        threads.set_threads(vec![pinned, thread("acc", "b"), thread("acc", "c")]);
        threads
    }

    fn fold(threads: &mut ThreadList, group: DateGroup) -> Option<ThreadListEvent> {
        threads.update(ThreadListMessage::ToggleDateGroup(group)).1
    }

    #[test]
    fn the_keyboard_skips_a_folded_group() {
        let mut threads = pinned_then_older();
        fold(&mut threads, DateGroup::Older);

        let (_, first) = threads.update(ThreadListMessage::SelectNext);
        assert_eq!(first, Some(ThreadListEvent::ThreadSelected(0)));
        let (_, past_end) = threads.update(ThreadListMessage::SelectNext);
        assert_eq!(past_end, None);
        let (_, last) = threads.update(ThreadListMessage::SelectLast);
        assert_eq!(last, Some(ThreadListEvent::ThreadSelected(0)));

        fold(&mut threads, DateGroup::Older);
        let (_, unfolded) = threads.update(ThreadListMessage::SelectNext);
        assert_eq!(unfolded, Some(ThreadListEvent::ThreadSelected(1)));
    }

    #[test]
    fn folding_drops_hidden_rows_from_the_multi_selection() {
        let mut threads = pinned_then_older();
        threads.selected_thread = Some(0);
        threads.selected_threads = HashSet::from([0, 1, 2]);

        let event = fold(&mut threads, DateGroup::Older);

        assert_eq!(threads.selected_threads, HashSet::from([0]));
        assert_eq!(event, Some(ThreadListEvent::MultiSelectionChanged(1)));
    }

    #[test]
    fn folding_the_open_conversation_away_closes_it() {
        let mut threads = pinned_then_older();
        threads.selected_thread = Some(1);

        let event = fold(&mut threads, DateGroup::Older);

        assert_eq!(threads.selected_thread, None);
        assert_eq!(threads.selected_indices(), Vec::<usize>::new());
        assert_eq!(event, Some(ThreadListEvent::ThreadDeselected));
    }

    #[test]
    fn select_all_leaves_folded_rows_out() {
        let mut threads = pinned_then_older();
        fold(&mut threads, DateGroup::Pinned);

        let (_, _) = threads.update(ThreadListMessage::SelectAll);

        assert_eq!(threads.selected_threads, HashSet::from([1, 2]));
    }

    #[test]
    fn auto_advance_lands_on_a_shown_row() {
        let mut threads = pinned_then_older();
        fold(&mut threads, DateGroup::Older);
        threads.selected_thread = Some(1);

        let (_, event) = threads.update(ThreadListMessage::AutoAdvance);

        assert_eq!(
            event,
            Some(ThreadListEvent::AutoAdvance { new_index: Some(0) })
        );
    }

    #[test]
    fn without_date_headers_nothing_is_folded() {
        let mut threads = pinned_then_older();
        fold(&mut threads, DateGroup::Older);
        threads.date_groups = false;

        let (_, _) = threads.update(ThreadListMessage::SelectAll);

        assert_eq!(threads.selected_threads, HashSet::from([0, 1, 2]));
    }
}
