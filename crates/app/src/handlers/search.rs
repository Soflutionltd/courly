use std::sync::Arc;

use iced::Task;
use rust_i18n::t;
use service_api::{PinnedSearchCreateOrUpdateParams, PinnedSearchUpdateParams, PinnedThreadRef};

use crate::db::{self, Thread};
use crate::ui::search_scope::{SearchScopeChoice, SearchScopeMessage, SearchScopeState};
use crate::ui::search_suggest::{SearchSuggestMessage, SuggestRow};
use crate::ui::sidebar::{Sidebar, truncate_query};
use crate::ui::thread_list::{ServerSearchStatus, ThreadListMode};
use crate::{Message, ReadyApp};
use rtsk::contacts::search::ContactOrigins;
use rtsk::db::types::AccountScope;
use rtsk::scope::ViewScope;
use types::{SidebarSelection, SystemFolder};

/// Coalesce rapid keystrokes before starting database and index work.
const SEARCH_TYPING_PAUSE: std::time::Duration = std::time::Duration::from_millis(100);

#[derive(Debug, Clone)]
pub(crate) enum SearchIntent {
    AdHoc {
        query: String,
        scope: ViewScope,
        folder_id: Option<String>,
    },
    SmartFolder {
        id: String,
        query: String,
    },
    PinnedActivation {
        id: i64,
    },
    PinnedRefresh {
        id: i64,
    },
}

#[derive(Debug, Clone)]
struct UiSearchContext {
    editing_pinned_search: Option<i64>,
    entered_from_scope_view: bool,
    pinned_searches: Vec<db::PinnedSearch>,
}

#[derive(Debug, Clone)]
pub(crate) enum SearchScope {
    View(ViewScope),
    QueryIntrinsic,
}

#[derive(Debug, Clone)]
pub(crate) enum SearchExecution {
    Query {
        query: String,
        scope: SearchScope,
        folder_id: Option<String>,
    },
    Snapshot {
        pinned_search_id: i64,
    },
}

#[derive(Debug, Clone)]
pub(crate) enum SearchPersistenceBehavior {
    None,
    CreatePinnedSnapshot {
        scope_account_id: Option<String>,
        scope_folder_id: Option<String>,
    },
    UpdatePinnedSnapshot {
        id: i64,
        scope_account_id: Option<String>,
        scope_folder_id: Option<String>,
    },
    RefreshPinnedSnapshot {
        id: i64,
        scope_account_id: Option<String>,
        scope_folder_id: Option<String>,
    },
}

#[derive(Debug, Clone, Copy)]
pub(crate) enum PinnedSearchRef {
    Existing(i64),
    FromPersistence,
}

#[derive(Debug, Clone)]
#[allow(dead_code)] // Clear variant + id field reserved for upcoming pinned-search edits
pub(crate) enum SearchPinnedStateBehavior {
    Clear,
    SmartFolder {
        id: String,
    },
    PinnedSearch {
        active: PinnedSearchRef,
        editing: PinnedSearchRef,
    },
}

#[derive(Debug, Clone, Copy)]
pub(crate) enum SearchPostSuccessEffect {
    None,
    RefreshPinnedSearchList,
}

#[derive(Debug, Clone, Copy)]
pub(crate) enum FolderRestoreBehavior {
    LeaveAsIs,
    EnterSearchFromFolderView,
}

#[derive(Debug, Clone)]
pub struct SearchCompletionBehavior {
    pub(crate) persistence: SearchPersistenceBehavior,
    pub(crate) pinned_state: SearchPinnedStateBehavior,
    pub(crate) post_success: SearchPostSuccessEffect,
    pub(crate) folder_restore: FolderRestoreBehavior,
    /// Results refreshed under the reader: the open conversation stays.
    pub(crate) keep_selection: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct ResolvedSearch {
    pub intent: SearchIntent,
    pub execution: SearchExecution,
    pub completion: SearchCompletionBehavior,
}

#[derive(Debug, Clone, Copy)]
pub(crate) enum SearchFreshness {
    Query(rtsk::generation::GenerationToken<rtsk::generation::Search>),
    Snapshot(rtsk::generation::GenerationToken<rtsk::generation::Nav>),
}

pub(crate) type ServerSearchKey = (Option<String>, String);

#[derive(Debug, Clone)]
pub struct SearchExecutionResult {
    pub(crate) resolved: ResolvedSearch,
    pub(crate) freshness: SearchFreshness,
    pub(crate) results: Result<Vec<Thread>, String>,
}

fn resolve_search_intent(intent: SearchIntent, ctx: &UiSearchContext) -> ResolvedSearch {
    let folder_restore = if ctx.entered_from_scope_view {
        FolderRestoreBehavior::EnterSearchFromFolderView
    } else {
        FolderRestoreBehavior::LeaveAsIs
    };

    match intent.clone() {
        SearchIntent::AdHoc {
            query,
            scope,
            folder_id,
        } => {
            let scope_account_id = scope.account_id().map(ToOwned::to_owned);
            let scope_folder_id = folder_id.clone();
            let (persistence, pinned_state) = if let Some(id) = ctx.editing_pinned_search {
                (
                    SearchPersistenceBehavior::UpdatePinnedSnapshot {
                        id,
                        scope_account_id,
                        scope_folder_id,
                    },
                    SearchPinnedStateBehavior::PinnedSearch {
                        active: PinnedSearchRef::Existing(id),
                        editing: PinnedSearchRef::Existing(id),
                    },
                )
            } else {
                (
                    SearchPersistenceBehavior::CreatePinnedSnapshot {
                        scope_account_id,
                        scope_folder_id,
                    },
                    SearchPinnedStateBehavior::PinnedSearch {
                        active: PinnedSearchRef::FromPersistence,
                        editing: PinnedSearchRef::FromPersistence,
                    },
                )
            };

            ResolvedSearch {
                intent,
                execution: SearchExecution::Query {
                    query,
                    scope: SearchScope::View(scope),
                    folder_id,
                },
                completion: SearchCompletionBehavior {
                    persistence,
                    pinned_state,
                    post_success: SearchPostSuccessEffect::RefreshPinnedSearchList,
                    folder_restore,
                    keep_selection: false,
                },
            }
        }
        SearchIntent::SmartFolder { id, query } => ResolvedSearch {
            intent,
            execution: SearchExecution::Query {
                query,
                scope: SearchScope::QueryIntrinsic,
                folder_id: None,
            },
            completion: SearchCompletionBehavior {
                persistence: SearchPersistenceBehavior::None,
                pinned_state: SearchPinnedStateBehavior::SmartFolder { id },
                post_success: SearchPostSuccessEffect::None,
                folder_restore,
                keep_selection: false,
            },
        },
        SearchIntent::PinnedActivation { id } => ResolvedSearch {
            intent,
            execution: SearchExecution::Snapshot {
                pinned_search_id: id,
            },
            completion: SearchCompletionBehavior {
                persistence: SearchPersistenceBehavior::None,
                pinned_state: SearchPinnedStateBehavior::PinnedSearch {
                    active: PinnedSearchRef::Existing(id),
                    editing: PinnedSearchRef::Existing(id),
                },
                post_success: SearchPostSuccessEffect::None,
                folder_restore,
                keep_selection: false,
            },
        },
        SearchIntent::PinnedRefresh { id } => {
            let ps = ctx
                .pinned_searches
                .iter()
                .find(|ps| ps.id == id)
                .unwrap_or_else(|| {
                    panic!("Pinned refresh intent resolved without pinned search {id}")
                });
            let scope = ps
                .scope_account_id
                .as_ref()
                .map_or(AccountScope::All, |id| AccountScope::Single(id.clone()));
            let query = ps.query.clone();

            ResolvedSearch {
                intent,
                execution: SearchExecution::Query {
                    query,
                    scope: match scope {
                        AccountScope::All => SearchScope::View(ViewScope::AllAccounts),
                        AccountScope::Single(id) => SearchScope::View(ViewScope::Account(id)),
                        AccountScope::Multiple(_) => SearchScope::QueryIntrinsic,
                    },
                    folder_id: ps.scope_folder_id.clone(),
                },
                completion: SearchCompletionBehavior {
                    persistence: SearchPersistenceBehavior::RefreshPinnedSnapshot {
                        id,
                        scope_account_id: ps.scope_account_id.clone(),
                        scope_folder_id: ps.scope_folder_id.clone(),
                    },
                    pinned_state: SearchPinnedStateBehavior::PinnedSearch {
                        active: PinnedSearchRef::Existing(id),
                        editing: PinnedSearchRef::Existing(id),
                    },
                    post_success: SearchPostSuccessEffect::RefreshPinnedSearchList,
                    folder_restore: FolderRestoreBehavior::LeaveAsIs,
                    keep_selection: false,
                },
            }
        }
    }
}

fn execution_scope_to_account_scope(scope: &SearchScope) -> AccountScope {
    match scope {
        SearchScope::QueryIntrinsic => AccountScope::All,
        SearchScope::View(ViewScope::AllAccounts) => AccountScope::All,
        SearchScope::View(ViewScope::Account(id)) => AccountScope::Single(id.clone()),
        SearchScope::View(ViewScope::SharedMailbox { account_id, .. })
        | SearchScope::View(ViewScope::PublicFolder { account_id, .. }) => {
            AccountScope::Single(account_id.clone())
        }
    }
}

// ── Search handling ────────────────────────────────────

// The sidebar determines where clearing a search returns. The field has
// its own scope, which must not inherit a previous folder or account.
fn select_global_inbox(sidebar: &mut Sidebar, scope: &mut SearchScopeState) {
    sidebar.selected_scope = ViewScope::AllAccounts;
    sidebar.selection = SidebarSelection::Inbox;
    sidebar.scope_dropdown_open = false;
    sidebar.folder_query.clear();
    scope.reset();
    scope.menu_open = false;
}

impl ReadyApp {
    fn record_search_restore_origin(&mut self) {
        if self.thread_list.mode == ThreadListMode::Scope {
            self.was_in_scope_view = true;
        }
    }

    fn current_ui_search_context(&self) -> UiSearchContext {
        UiSearchContext {
            editing_pinned_search: self.editing_pinned_search,
            entered_from_scope_view: self.thread_list.mode == ThreadListMode::Scope,
            pinned_searches: self.pinned_searches.clone(),
        }
    }

    fn apply_search_folder_restore(&mut self, behavior: FolderRestoreBehavior) {
        if matches!(behavior, FolderRestoreBehavior::EnterSearchFromFolderView) {
            self.record_search_restore_origin();
        }
    }

    #[allow(clippy::needless_pass_by_value)]
    pub(crate) fn dispatch_resolved_search(&mut self, resolved: ResolvedSearch) -> Task<Message> {
        if !matches!(resolved.intent, SearchIntent::AdHoc { .. }) {
            // A saved search replaces both the typed address and its pending work.
            self.search_sender = None;
            self.search_debounce_deadline = None;
            self.pending_search = None;
            self.close_search_menus();
            let _ = self.search_generation.next();
        }
        self.thread_list.awaiting_results = self.thread_list.threads.is_empty();
        self.show_server_search_status();
        // Pre-boot race: SearchReadState::init is still in flight. Stash the
        // resolved intent so SearchStateReady can replay it once init lands,
        // rather than letting the search pipeline fall through to the SQL
        // LIKE fallback. The fallback is reserved for true init-failure
        // recovery (which stays an open design question - see
        // `docs/search/implementation-spec.md` § "SQL fallback"). Only the
        // Query variant uses the search index; Snapshot loads stored thread
        // IDs from `pinned_search_threads` and is safe to run pre-boot.
        if self.search_state_pending && matches!(resolved.execution, SearchExecution::Query { .. })
        {
            self.pending_search = Some(resolved);
            return Task::none();
        }

        self.apply_search_folder_restore(resolved.completion.folder_restore);

        match resolved.execution.clone() {
            SearchExecution::Query {
                query,
                scope,
                folder_id,
            } => {
                let generation = self.search_generation.next();
                let db = Arc::clone(&self.db);
                let ss = self.search_state.clone();
                let body_store = self.body_store.clone();
                let scope = execution_scope_to_account_scope(&scope);
                let resolved = resolved.clone();
                // Only the search the pill itself runs lists one message per
                // row; a saved search that happens to name a sender does not.
                let side = self.person_side();
                let sender = self
                    .search_sender
                    .clone()
                    .filter(|sender| query.starts_with(&sender_query(Some(sender), side, "")))
                    .map(|sender| (sender, side));

                Task::perform(
                    async move {
                        let result =
                            execute_search(db, ss, body_store, query, scope, folder_id, sender)
                                .await;
                        SearchExecutionResult {
                            resolved,
                            freshness: SearchFreshness::Query(generation),
                            results: result,
                        }
                    },
                    Message::SearchCompleted,
                )
            }
            SearchExecution::Snapshot { pinned_search_id } => {
                let db = Arc::clone(&self.db);
                let load_gen = self.nav_generation.next();
                let resolved = resolved.clone();
                Task::perform(
                    async move {
                        let result = match db.get_pinned_search_thread_ids(pinned_search_id).await {
                            Ok(ids) => db.get_threads_by_ids(ids).await,
                            Err(e) => Err(e),
                        };
                        SearchExecutionResult {
                            resolved,
                            freshness: SearchFreshness::Snapshot(load_gen),
                            results: result,
                        }
                    },
                    Message::SearchCompleted,
                )
            }
        }
    }

    /// What the search runs: the typed text, narrowed to the sender pill.
    pub(crate) fn effective_search_query(&self) -> String {
        sender_query(
            self.search_sender.as_deref(),
            self.person_side(),
            self.search_query.text(),
        )
    }

    /// The title bar stays mounted over Settings. Switch before resolving
    /// the first query, without loading inbox rows over the live results.
    fn start_settings_search(&mut self) -> Task<Message> {
        let mail = self.show_mail_view();
        self.commitment_list = None;
        self.release_inline_compose();
        select_global_inbox(&mut self.sidebar, &mut self.search_scope);
        self.reset_view_state();
        self.pending_search = None;
        self.close_search_menus();
        self.thread_list.set_threads(Vec::new());
        self.record_search_restore_origin();
        self.thread_list.mode = ThreadListMode::Search;
        let token = self.nav_generation.next();
        Task::batch([
            mail,
            self.fire_navigation_load(token),
            self.handle_focus_search_bar(),
        ])
    }

    pub(crate) fn handle_search_query_changed(&mut self, query: String) -> Task<Message> {
        if !query.trim().is_empty() && self.visible_reader().is_some() {
            self.side_panel.active_reader = None;
        }
        let navigation = if self.side_panel.studio.open && !query.trim().is_empty() {
            self.update(Message::SetAppMode(crate::app::AppMode::Mail))
        } else if self.show_settings && !query.trim().is_empty() {
            self.start_settings_search()
        } else {
            Task::none()
        };
        Task::batch([navigation, self.update_search_text(query)])
    }

    fn update_search_text(&mut self, query: String) -> Task<Message> {
        self.search_scope.touch_activity(iced::time::Instant::now());
        let pasted = query.chars().count() > self.search_query.text().chars().count() + 1;
        self.search_query.set_text(query);
        self.search_text_edited(pasted)
    }

    pub(crate) fn search_text_edited(&mut self, pasted: bool) -> Task<Message> {
        self.close_search_menus();
        // Reject older results even during the pause before the next search.
        let _ = self.search_generation.next();
        self.pending_search = None;
        self.thread_list.awaiting_results = false;
        self.thread_list.search_query = self.search_query.text().to_string();
        if self.search_query.text().trim().is_empty() {
            self.search_debounce_deadline = None;
            if self.search_sender.is_some() {
                return self.handle_search_execute();
            }
            if self.thread_list.mode == ThreadListMode::Search {
                let _ = self.nav_generation.next();
                // Editing back to an empty field must preserve undo and redo.
                let input = std::mem::take(&mut self.search_query);
                let restore = self.restore_folder_view();
                self.search_query = input;
                return restore;
            }
            return Task::none();
        }

        // Trigger typeahead based on cursor context (assume cursor at end)
        let text = self.search_query.text().to_string();
        let cursor_pos = text.len();
        let ctx = smart_folder::analyze_cursor_context(&text, cursor_pos);
        match ctx {
            smart_folder::CursorContext::InsideOperator {
                operator,
                partial_value,
                ..
            } if !partial_value.is_empty() => {
                // The operator menu loads first; the list refreshes on the
                // typing pause, and only if that menu came back empty.
                self.search_debounce_deadline =
                    Some(iced::time::Instant::now() + SEARCH_TYPING_PAUSE);
                return self.dispatch_typeahead_query(&operator, &partial_value);
            }
            _ => {}
        }
        if pasted {
            return self.refresh_search_suggestions();
        }
        self.thread_list.awaiting_results =
            self.thread_list.mode == ThreadListMode::Search && self.thread_list.threads.is_empty();
        self.search_debounce_deadline = Some(iced::time::Instant::now() + SEARCH_TYPING_PAUSE);
        Task::none()
    }

    /// The scope the title-bar search covers.
    pub(crate) fn search_scope_in_effect(&self) -> SearchScopeChoice {
        self.search_scope.in_effect(&self.sidebar.accounts)
    }

    /// Which side of the mail the person pill matches: the mail they sent,
    /// or, when the search covers the Sent or Drafts folder alone, the mail
    /// written to them.
    fn person_side(&self) -> PersonSide {
        let writes_to_them = matches!(
            self.sidebar.selection,
            SidebarSelection::Folder(SystemFolder::Sent | SystemFolder::Draft)
        );
        if writes_to_them && self.search_scope_in_effect() == SearchScopeChoice::ActiveFolder {
            PersonSide::To
        } else {
            PersonSide::From
        }
    }

    /// Accounts and exact folder the title-bar search covers, from the
    /// scope pill rather than from the sidebar account.
    fn search_target(&self) -> (ViewScope, Option<String>) {
        match self.search_scope_in_effect() {
            SearchScopeChoice::AllMailboxes => (ViewScope::AllAccounts, None),
            SearchScopeChoice::Mailbox { account_id } => (ViewScope::Account(account_id), None),
            SearchScopeChoice::ActiveFolder => {
                let scope = self.current_scope().clone();
                let folder_id = match scope {
                    ViewScope::AllAccounts | ViewScope::Account(_) => {
                        self.sidebar.selection.folder_id_for_thread_query()
                    }
                    ViewScope::SharedMailbox { .. } | ViewScope::PublicFolder { .. } => None,
                };
                (scope, folder_id)
            }
        }
    }

    pub(crate) fn handle_search_scope(&mut self, message: SearchScopeMessage) -> Task<Message> {
        match message {
            SearchScopeMessage::ToggleMenu => {
                self.search_scope.menu_open = !self.search_scope.menu_open;
                Task::none()
            }
            SearchScopeMessage::CloseMenu => {
                self.search_scope.menu_open = false;
                Task::none()
            }
            SearchScopeMessage::Select(choice) => {
                self.search_scope.menu_open = false;
                self.set_search_scope(choice)
            }
            SearchScopeMessage::CheckInactivityTimeout => {
                self.search_scope
                    .reset_if_expired(iced::time::Instant::now());
                Task::none()
            }
        }
    }

    /// Update the search scope, arm the inactivity timer, and rerun the search
    /// currently on screen under it. Not persisted so restarts start wide.
    pub(crate) fn set_search_scope(&mut self, choice: SearchScopeChoice) -> Task<Message> {
        let changed = self.search_scope.choice != choice;
        self.search_scope
            .set_choice(choice, iced::time::Instant::now());
        if changed
            && self.thread_list.mode == ThreadListMode::Search
            && !self.effective_search_query().is_empty()
        {
            self.handle_search_execute()
        } else {
            Task::none()
        }
    }

    pub(crate) fn handle_search_execute(&mut self) -> Task<Message> {
        self.search_scope.touch_activity(iced::time::Instant::now());
        self.search_debounce_deadline = None;
        self.close_search_menus();
        let query = self.effective_search_query();
        if query.is_empty() {
            return self.restore_folder_view();
        }

        let (scope, folder_id) = self.search_target();
        let intent = SearchIntent::AdHoc {
            query,
            scope,
            folder_id,
        };
        let resolved = resolve_search_intent(intent, &self.current_ui_search_context());
        self.dispatch_resolved_search(resolved)
    }

    pub(crate) fn handle_search_completed(
        &mut self,
        result: SearchExecutionResult,
    ) -> Task<Message> {
        let is_fresh = match result.freshness {
            SearchFreshness::Query(token) => self.search_generation.is_current(token),
            SearchFreshness::Snapshot(token) => self.nav_generation.is_current(token),
        };
        if !is_fresh {
            return Task::none();
        }

        match result.results {
            Ok(mut threads) => {
                threads.retain(|thread| self.sidebar.focus.allows(&thread.account_id));
                self.thread_list.mode = ThreadListMode::Search;
                self.thread_list.search_covers_all = match &result.resolved.execution {
                    SearchExecution::Query {
                        scope, folder_id, ..
                    } => {
                        folder_id.is_none()
                            && matches!(execution_scope_to_account_scope(scope), AccountScope::All)
                    }
                    SearchExecution::Snapshot { .. } => true,
                };

                self.thread_list.set_threads(threads);
                if !result.resolved.completion.keep_selection {
                    self.clear_thread_selection();
                }
                self.show_server_search_status();
                // The search a relaunch brought back: its results are the
                // list the reader was in.
                let resume = self.resume_after_list_loaded(true);

                match &result.resolved.intent {
                    SearchIntent::PinnedActivation { id } | SearchIntent::PinnedRefresh { id } => {
                        if let Some(ps) = self.pinned_searches.iter().find(|p| p.id == *id) {
                            let label = truncate_query(&ps.query, 30);
                            self.search_sender = None;
                            self.search_query.reset(ps.query.clone());
                            self.thread_list.search_query.clone_from(&ps.query);
                            self.thread_list.set_context(
                                t!("main.search.pinned_title", query = label).into_owned(),
                                pinned_search_scope_name(self, ps),
                                false,
                                false,
                            );
                            self.status = format!(
                                "{} threads (pinned search)",
                                self.thread_list.threads.len()
                            );
                        }
                    }
                    _ => {
                        self.status = format!("{} results", self.thread_list.threads.len());
                    }
                }

                let thread_ids: Vec<(String, String)> = self
                    .thread_list
                    .threads
                    .iter()
                    .map(|t| (t.id.clone(), t.account_id.clone()))
                    .collect();

                let persistence_task = match (
                    &result.resolved.completion.persistence,
                    &result.resolved.execution,
                ) {
                    (SearchPersistenceBehavior::None, _) => Task::none(),
                    (
                        SearchPersistenceBehavior::CreatePinnedSnapshot {
                            scope_account_id,
                            scope_folder_id,
                        },
                        SearchExecution::Query { query, .. },
                    ) => {
                        if let Some(client) = self.service_client.as_ref().cloned() {
                            let query = query.clone();
                            let scope_account_id = scope_account_id.clone();
                            let scope_folder_id = scope_folder_id.clone();
                            let completion = result.resolved.completion.clone();
                            let params = PinnedSearchCreateOrUpdateParams {
                                query,
                                thread_ids: thread_ids
                                    .into_iter()
                                    .map(|(thread_id, account_id)| PinnedThreadRef {
                                        thread_id,
                                        account_id,
                                    })
                                    .collect(),
                                scope_account_id,
                                scope_folder_id,
                            };
                            Task::perform(
                                async move {
                                    client
                                        .create_or_update_pinned_search(params)
                                        .await
                                        .map_err(|e| e.to_string())
                                },
                                move |save_result| {
                                    Message::PinnedSearchCreateOrUpdateAck(
                                        completion.clone(),
                                        save_result,
                                    )
                                },
                            )
                        } else {
                            log::warn!(
                                "pinned_search.create_or_update: no ServiceClient yet; \
                                 snapshot not persisted (next reload reconciles)"
                            );
                            Task::none()
                        }
                    }
                    (
                        SearchPersistenceBehavior::UpdatePinnedSnapshot {
                            id,
                            scope_account_id,
                            scope_folder_id,
                        },
                        SearchExecution::Query { query, .. },
                    ) => {
                        if let Some(client) = self.service_client.as_ref().cloned() {
                            let query = query.clone();
                            let scope_account_id = scope_account_id.clone();
                            let scope_folder_id = scope_folder_id.clone();
                            let id = *id;
                            let completion = result.resolved.completion.clone();
                            let params = PinnedSearchUpdateParams {
                                id,
                                query,
                                thread_ids: thread_ids
                                    .into_iter()
                                    .map(|(thread_id, account_id)| PinnedThreadRef {
                                        thread_id,
                                        account_id,
                                    })
                                    .collect(),
                                scope_account_id,
                                scope_folder_id,
                            };
                            Task::perform(
                                async move {
                                    client
                                        .update_pinned_search(params)
                                        .await
                                        .map_err(|e| e.to_string())
                                        .map(|()| id)
                                },
                                move |save_result| {
                                    Message::PinnedSearchUpdateAck(completion.clone(), save_result)
                                },
                            )
                        } else {
                            log::warn!(
                                "pinned_search.update: no ServiceClient yet; \
                                 snapshot not persisted (next reload reconciles)"
                            );
                            Task::none()
                        }
                    }
                    (
                        SearchPersistenceBehavior::RefreshPinnedSnapshot {
                            id,
                            scope_account_id,
                            scope_folder_id,
                        },
                        SearchExecution::Query { query, .. },
                    ) => {
                        if let Some(client) = self.service_client.as_ref().cloned() {
                            let query = query.clone();
                            let scope_account_id = scope_account_id.clone();
                            let scope_folder_id = scope_folder_id.clone();
                            let id = *id;
                            let completion = result.resolved.completion.clone();
                            let params = PinnedSearchUpdateParams {
                                id,
                                query,
                                thread_ids: thread_ids
                                    .into_iter()
                                    .map(|(thread_id, account_id)| PinnedThreadRef {
                                        thread_id,
                                        account_id,
                                    })
                                    .collect(),
                                scope_account_id,
                                scope_folder_id,
                            };
                            Task::perform(
                                async move {
                                    client
                                        .update_pinned_search(params)
                                        .await
                                        .map_err(|e| e.to_string())
                                        .map(|()| id)
                                },
                                move |save_result| {
                                    Message::PinnedSearchUpdateAck(completion.clone(), save_result)
                                },
                            )
                        } else {
                            log::warn!(
                                "pinned_search.update (refresh): no ServiceClient yet; \
                                 snapshot not persisted (next reload reconciles)"
                            );
                            Task::none()
                        }
                    }
                    _ => Task::none(),
                };

                if matches!(
                    result.resolved.completion.persistence,
                    SearchPersistenceBehavior::None
                ) {
                    self.apply_search_pinned_state(&result.resolved.completion.pinned_state, None);
                    let post =
                        self.apply_search_post_success(result.resolved.completion.post_success);
                    return Task::batch([post, resume, self.open_first_if_none()]);
                }

                Task::batch([persistence_task, resume, self.open_first_if_none()])
            }
            Err(e) => {
                self.status = format!("Search error: {e}");
                self.thread_list.awaiting_results = false;
                Task::none()
            }
        }
    }

    pub(crate) fn handle_search_suggest(&mut self, message: SearchSuggestMessage) -> Task<Message> {
        match message {
            SearchSuggestMessage::Refresh => {
                if self
                    .search_debounce_deadline
                    .is_some_and(|deadline| iced::time::Instant::now() >= deadline)
                {
                    self.refresh_search_suggestions()
                } else {
                    Task::none()
                }
            }
            SearchSuggestMessage::Loaded {
                generation,
                query,
                mut contacts,
            } => {
                if !self.thread_list.typeahead.generation.is_current(generation) {
                    return Task::none();
                }
                contacts.retain(|contact| !self.hidden_addresses.hides(&contact.insert_value));
                let current = self.search_query.text().to_string();
                if !self.thread_list.typeahead.visible {
                    self.search_suggest.load(query, &current, contacts);
                }
                Task::none()
            }
            SearchSuggestMessage::Navigate(direction) => {
                self.search_suggest.navigate(direction);
                Task::none()
            }
            SearchSuggestMessage::Activate => {
                let row = if self.search_suggest.open {
                    self.search_suggest.selected_row()
                } else {
                    None
                };
                match row {
                    Some(SuggestRow::Contact(index)) => self.pick_suggested_contact(index),
                    Some(SuggestRow::Recent(index)) => self.run_recent_search(index),
                    Some(SuggestRow::ShowAll) | None => self.execute_typed_search(),
                }
            }
            SearchSuggestMessage::PickContact(index) => self.pick_suggested_contact(index),
            SearchSuggestMessage::AskHide(index) => {
                self.search_suggest.ask_hide(Some(index));
                Task::none()
            }
            SearchSuggestMessage::CancelHide => {
                self.search_suggest.ask_hide(None);
                Task::none()
            }
            SearchSuggestMessage::ConfirmHide(index) => {
                match self.search_suggest.remove_contact(index) {
                    Some(address) => self.hide_address(&address),
                    None => Task::none(),
                }
            }
            SearchSuggestMessage::ShowAll => self.execute_typed_search(),
            SearchSuggestMessage::Close => {
                self.close_search_menus();
                Task::none()
            }
            SearchSuggestMessage::ClearSender => {
                self.search_sender = None;
                Task::batch([self.handle_search_execute(), self.handle_focus_search_bar()])
            }
            SearchSuggestMessage::ToggleFavorite => {
                let Some(person) = self.search_person() else {
                    return Task::none();
                };
                // Unstarred, the person keeps the name the card shows.
                self.search_sender_name = Some((person.address.clone(), person.name.clone()));
                self.favorites.toggle(&person.address, &person.name);
                self.sync_sidebar_favorites();
                self.persist_favorites()
            }
            SearchSuggestMessage::ComposeToSender => match self.search_sender.clone() {
                Some(address) => self.open_new_message_to(address),
                None => Task::none(),
            },
            SearchSuggestMessage::FieldPressed => {
                let empty = self.search_query.text().trim().is_empty()
                    && self.search_sender.is_none()
                    && !self.thread_list.typeahead.visible;
                if empty && self.settings.search_history && !self.search_suggest.shows_recent() {
                    self.search_suggest
                        .show_recent(self.recent_searches.entries());
                }
                Task::none()
            }
            SearchSuggestMessage::PickRecent(index) => self.run_recent_search(index),
            SearchSuggestMessage::ForgetRecent(index) => {
                let Some(query) = self.search_suggest.recent(index).map(str::to_owned) else {
                    return Task::none();
                };
                if !self.recent_searches.remove(&query) {
                    return Task::none();
                }
                self.search_suggest
                    .show_recent(self.recent_searches.entries());
                Task::batch([
                    self.persist_search_history(),
                    self.handle_focus_search_bar(),
                ])
            }
            SearchSuggestMessage::ClearHistory => {
                self.search_suggest.close();
                if !self.recent_searches.clear() {
                    return Task::none();
                }
                Task::batch([
                    self.persist_search_history(),
                    self.handle_focus_search_bar(),
                ])
            }
        }
    }

    /// Enter or Show all: the typed words searched, and kept in the history.
    fn execute_typed_search(&mut self) -> Task<Message> {
        let typed = self.search_query.text().to_owned();
        let navigation = if self.show_settings && !self.effective_search_query().is_empty() {
            let sender = self.search_sender.take();
            let navigation = self.start_settings_search();
            self.search_sender = sender;
            self.search_query.reset(typed.clone());
            self.thread_list.search_query.clone_from(&typed);
            navigation
        } else {
            Task::none()
        };
        Task::batch([
            navigation,
            self.handle_search_execute(),
            self.remember_search(&typed),
        ])
    }

    /// A recent search run again: an address alone shows the person's mail,
    /// as when they were picked; anything else is searched as typed words.
    fn run_recent_search(&mut self, index: usize) -> Task<Message> {
        let Some(query) = self.search_suggest.recent(index).map(str::to_owned) else {
            return Task::none();
        };
        self.search_suggest.close();
        if is_lone_address(&query) {
            let remember = self.remember_search(&query);
            return Task::batch([self.show_mail_sent_by(query), remember]);
        }
        self.clear_pinned_search_context();
        self.search_sender = None;
        self.search_query.set_text(query.clone());
        self.thread_list.search_query.clone_from(&query);
        self.execute_typed_search()
    }

    /// Put a search at the top of the history, when Settings keeps one.
    fn remember_search(&mut self, query: &str) -> Task<Message> {
        if !self.settings.search_history || !self.recent_searches.record(query) {
            return Task::none();
        }
        self.persist_search_history()
    }

    /// Search history turned off in Settings: what was kept goes.
    pub(crate) fn forget_search_history_if_off(&mut self) -> Task<Message> {
        if self.settings.search_history || !self.recent_searches.clear() {
            return Task::none();
        }
        self.search_suggest.close();
        self.persist_search_history()
    }

    fn persist_search_history(&self) -> Task<Message> {
        let Some(client) = self.service_client.as_ref().cloned() else {
            log::warn!("settings.set: no ServiceClient yet; search history not persisted");
            return Task::none();
        };
        let json = self.recent_searches.to_json();
        Task::perform(
            async move {
                client
                    .set_settings(vec![service_api::SettingValue::SearchHistory(json)])
                    .await
            },
            |result| {
                if let Err(e) = result {
                    log::warn!("settings.set search_history failed: {e}");
                }
                Message::Noop
            },
        )
    }

    pub(crate) fn close_search_menus(&mut self) {
        self.thread_list.typeahead.close();
        self.search_suggest.close();
    }

    /// Runs on each typing pause: the list shows the results at once, and
    /// matching people show under the search field. Nothing is saved as a
    /// pinned search until Enter or a pick.
    fn refresh_search_suggestions(&mut self) -> Task<Message> {
        self.search_debounce_deadline = None;
        let query = self.search_query.text().trim().to_string();
        if query.is_empty() || self.thread_list.typeahead.visible {
            self.search_suggest.close();
            return Task::none();
        }
        let live = self.run_live_search();
        let db = Arc::clone(&self.db);
        let generation = self.thread_list.typeahead.generation.next();
        let suggestions = Task::perform(
            async move {
                let contacts = db.search_contacts_for_typeahead(query.clone()).await;
                (query, contacts)
            },
            move |(query, contacts)| {
                let contacts = contacts.unwrap_or_else(|e| {
                    log::warn!("search suggestions: people lookup failed: {e}");
                    Vec::new()
                });
                Message::SearchSuggest(SearchSuggestMessage::Loaded {
                    generation,
                    query,
                    contacts,
                })
            },
        );
        Task::batch([live, suggestions])
    }

    /// The typed query run into the list without saving it: Enter or a pick
    /// still goes through `handle_search_execute`, which saves it once.
    fn run_live_search(&mut self) -> Task<Message> {
        self.search_without_saving(false)
    }

    pub(crate) fn search_without_saving(&mut self, keep_selection: bool) -> Task<Message> {
        let query = self.effective_search_query();
        if query.is_empty() {
            return Task::none();
        }
        let (scope, folder_id) = self.search_target();
        let ctx = self.current_ui_search_context();
        let pinned_state = match ctx.editing_pinned_search {
            Some(id) => SearchPinnedStateBehavior::PinnedSearch {
                active: PinnedSearchRef::Existing(id),
                editing: PinnedSearchRef::Existing(id),
            },
            None => SearchPinnedStateBehavior::Clear,
        };
        let mut resolved = resolve_search_intent(
            SearchIntent::AdHoc {
                query,
                scope,
                folder_id,
            },
            &ctx,
        );
        resolved.completion.persistence = SearchPersistenceBehavior::None;
        resolved.completion.pinned_state = pinned_state;
        resolved.completion.post_success = SearchPostSuccessEffect::None;
        resolved.completion.keep_selection = keep_selection;
        self.dispatch_resolved_search(resolved)
    }

    /// A person from the menu: every message they sent or received, with the person
    /// as a pill and the field emptied for more words.
    fn pick_suggested_contact(&mut self, index: usize) -> Task<Message> {
        let Some(contact) = self.search_suggest.contact(index) else {
            return Task::none();
        };
        let address = contact.insert_value.clone();
        self.search_sender_name = Some((address.clone(), contact.label.clone()));
        let remember = self.remember_search(&address);
        Task::batch([self.show_mail_sent_by(address), remember])
    }

    /// Show the mail a person sent, with the person as a pill and the field
    /// emptied for more words.
    pub(crate) fn show_mail_sent_by(&mut self, address: String) -> Task<Message> {
        let navigation = if self.show_settings {
            self.start_settings_search()
        } else {
            Task::none()
        };
        self.record_search_restore_origin();
        self.clear_pinned_search_context();
        self.search_sender = Some(address.clone());
        self.search_query.set_text(String::new());
        self.thread_list.search_query.clear();
        // The list held the results of the typed words, which are not this
        // person's mail: it empties now and fills when their mail is found.
        self.thread_list.set_threads(Vec::new());
        self.thread_list.mode = ThreadListMode::Search;
        Task::batch([
            self.handle_search_execute(),
            self.handle_focus_search_bar(),
            self.start_server_search(address),
            navigation,
        ])
    }

    /// The person whose mail the list shows, named from the favourites or
    /// from the suggestion they were picked in.
    pub(crate) fn search_person(&self) -> Option<crate::ui::search_person::SearchPerson> {
        let address = self.search_sender.as_deref()?;
        let favorite = self.favorites.get(address);
        let name = favorite
            .map(|favorite| favorite.name.as_str())
            .or_else(|| {
                self.search_sender_name
                    .as_ref()
                    .filter(|(known, _)| known == address)
                    .map(|(_, name)| name.as_str())
            })
            .unwrap_or(address);
        Some(crate::ui::search_person::SearchPerson {
            address: address.to_owned(),
            name: name.to_owned(),
            is_favorite: favorite.is_some(),
        })
    }

    /// Hand the favourites to the folder column.
    pub(crate) fn sync_sidebar_favorites(&mut self) {
        self.sidebar.favorites = self.favorites.entries().to_vec();
    }

    /// Stop suggesting an address while typing, and say where to undo it.
    pub(crate) fn hide_address(&mut self, address: &str) -> Task<Message> {
        if !self.hidden_addresses.hide(address) {
            return Task::none();
        }
        self.settings.hidden_addresses = self.hidden_addresses.addresses().to_vec();
        self.status_bar
            .show_confirmation(t!("main.search.suggest.hidden", address = address).into_owned());
        self.persist_hidden_addresses()
    }

    /// Suggest an address again.
    pub(crate) fn restore_address(&mut self, address: &str) -> Task<Message> {
        if !self.hidden_addresses.restore(address) {
            return Task::none();
        }
        self.settings.hidden_addresses = self.hidden_addresses.addresses().to_vec();
        self.persist_hidden_addresses()
    }

    fn persist_hidden_addresses(&self) -> Task<Message> {
        let Some(client) = self.service_client.as_ref().cloned() else {
            log::warn!("settings.set: no ServiceClient yet; hidden addresses not persisted");
            return Task::none();
        };
        let json = self.hidden_addresses.to_json();
        Task::perform(
            async move {
                client
                    .set_settings(vec![service_api::SettingValue::HiddenAddresses(json)])
                    .await
            },
            |result| {
                if let Err(e) = result {
                    log::warn!("settings.set hidden_addresses failed: {e}");
                }
                Message::Noop
            },
        )
    }

    pub(crate) fn persist_favorites(&self) -> Task<Message> {
        let Some(client) = self.service_client.as_ref().cloned() else {
            log::warn!("settings.set: no ServiceClient yet; favourites not persisted");
            return Task::none();
        };
        let json = self.favorites.to_json();
        Task::perform(
            async move {
                client
                    .set_settings(vec![service_api::SettingValue::FavoriteContacts(json)])
                    .await
            },
            |result| {
                if let Err(e) = result {
                    log::warn!("settings.set favorite_contacts failed: {e}");
                }
                Message::Noop
            },
        )
    }

    fn server_search_key(&self, address: &str) -> ServerSearchKey {
        let account_id = match self.search_target().0 {
            ViewScope::Account(id) => Some(id),
            _ => None,
        };
        (account_id, address.to_lowercase())
    }

    /// Keep in-flight lookups separate when switching people or mailboxes.
    fn start_server_search(&mut self, address: String) -> Task<Message> {
        if !address.contains('@') {
            return Task::none();
        }
        let Some(client) = self.service_client.as_ref().cloned() else {
            log::warn!("sync.server_search: no ServiceClient yet; searching local mail only");
            return Task::none();
        };
        const MAX_SERVER_SEARCHED: usize = 512;
        let key = self.server_search_key(&address);
        if matches!(
            self.server_searches.get(&key),
            Some(ServerSearchStatus::Idle | ServerSearchStatus::Running)
        ) {
            return Task::none();
        }
        if self.server_searches.len() >= MAX_SERVER_SEARCHED
            && let Some(evict) = self
                .server_searches
                .iter()
                .find(|(_, status)| **status != ServerSearchStatus::Running)
                .map(|(key, _)| key.clone())
        {
            self.server_searches.remove(&evict);
        }
        self.server_searches
            .insert(key.clone(), ServerSearchStatus::Running);
        self.show_server_search_status();
        let account_id = key.0.clone();
        Task::perform(
            async move {
                client
                    .server_search(account_id, address)
                    .await
                    .map(|ack| ack.fetched)
                    .map_err(|error| error.to_string())
            },
            move |result| Message::ServerSearchDone(key.clone(), result),
        )
    }

    pub(crate) fn handle_server_search_done(
        &mut self,
        key: &ServerSearchKey,
        result: Result<usize, String>,
    ) -> Task<Message> {
        let Some(status) = self.server_searches.get_mut(key) else {
            return Task::none();
        };
        *status = if result.is_ok() {
            ServerSearchStatus::Idle
        } else {
            log::warn!("sync.server_search failed");
            ServerSearchStatus::Failed
        };
        if !self
            .search_sender
            .as_deref()
            .is_some_and(|address| self.server_search_key(address) == *key)
        {
            return Task::none();
        }
        self.show_server_search_status();
        if result.is_ok_and(|fetched| fetched > 0)
            && self.thread_list.mode == ThreadListMode::Search
        {
            return self.search_without_saving(true);
        }
        Task::none()
    }

    fn show_server_search_status(&mut self) {
        self.thread_list.server_search = self
            .search_sender
            .as_deref()
            .and_then(|address| self.server_searches.get(&self.server_search_key(address)))
            .copied()
            .unwrap_or(ServerSearchStatus::Idle);
    }

    fn apply_search_pinned_state(
        &mut self,
        behavior: &SearchPinnedStateBehavior,
        persisted_id: Option<i64>,
    ) {
        match behavior {
            SearchPinnedStateBehavior::Clear => {
                self.sidebar.active_pinned_search = None;
                self.editing_pinned_search = None;
                self.thread_list.pinned_search_updated_at = None;
            }
            SearchPinnedStateBehavior::SmartFolder { .. } => {
                self.sidebar.active_pinned_search = None;
                self.editing_pinned_search = None;
                self.thread_list.pinned_search_updated_at = None;
            }
            SearchPinnedStateBehavior::PinnedSearch { active, editing } => {
                let resolve_ref = |r: PinnedSearchRef, persisted_id: Option<i64>| match r {
                    PinnedSearchRef::Existing(id) => Some(id),
                    PinnedSearchRef::FromPersistence => persisted_id,
                };
                let active_id = resolve_ref(*active, persisted_id);
                self.sidebar.active_pinned_search = active_id;
                self.editing_pinned_search = resolve_ref(*editing, persisted_id);
                // Mirror the active pinned search's `updated_at` onto
                // the thread list so the "Last updated …" indicator
                // under the search bar can render. Fall back to "now"
                // for freshly created rows whose `pinned_searches`
                // entry has not yet round-tripped through the list
                // reload - the subsequent `handle_pinned_searches_loaded`
                // re-syncs the canonical value.
                self.thread_list.pinned_search_updated_at = active_id.map(|id| {
                    self.pinned_searches
                        .iter()
                        .find(|p| p.id == id)
                        .map_or_else(|| jiff::Timestamp::now().as_second(), |ps| ps.updated_at)
                });
            }
        }
    }

    fn apply_search_post_success(&mut self, effect: SearchPostSuccessEffect) -> Task<Message> {
        match effect {
            SearchPostSuccessEffect::None => Task::none(),
            SearchPostSuccessEffect::RefreshPinnedSearchList => {
                let db = Arc::clone(&self.db);
                Task::perform(
                    async move { db.list_pinned_searches().await },
                    Message::PinnedSearchesLoaded,
                )
            }
        }
    }

    pub(crate) fn handle_search_clear(&mut self) -> Task<Message> {
        self.restore_folder_view()
    }

    pub(crate) fn handle_focus_search_bar(&self) -> Task<Message> {
        iced::widget::operation::focus::<Message>("search-bar".to_string())
    }

    /// Handle smart folder selection from the sidebar - fill the search bar
    /// and execute the query via the unified search pipeline.
    pub(crate) fn handle_smart_folder_selected(
        &mut self,
        id: String,
        query: String,
    ) -> Task<Message> {
        self.clear_pinned_search_context();
        self.search_sender = None;
        self.search_query.set_text(query.clone());
        self.thread_list.search_query = query;
        let intent = SearchIntent::SmartFolder {
            id,
            query: self.search_query.text().to_string(),
        };
        let resolved = resolve_search_intent(intent, &self.current_ui_search_context());
        self.dispatch_resolved_search(resolved)
    }

    /// Dispatch an async typeahead query based on operator type.
    fn dispatch_typeahead_query(&mut self, operator: &str, partial: &str) -> Task<Message> {
        use crate::ui::thread_list::{ThreadListMessage, TypeaheadItem};

        let load_gen = self.thread_list.typeahead.generation.next();

        // Static operators - resolve immediately
        let static_items: Option<Vec<TypeaheadItem>> = match operator {
            "in" => Some(
                [
                    "inbox", "sent", "drafts", "trash", "spam", "starred", "snoozed",
                ]
                .iter()
                .filter(|s| s.starts_with(&partial.to_lowercase()))
                .map(|s| TypeaheadItem {
                    label: s.to_string(),
                    detail: None,
                    insert_value: s.to_string(),
                    origins: ContactOrigins::default(),
                })
                .collect(),
            ),
            "is" => Some(
                [
                    "unread", "read", "starred", "snoozed", "pinned", "muted", "tagged",
                ]
                .iter()
                .filter(|s| s.starts_with(&partial.to_lowercase()))
                .map(|s| TypeaheadItem {
                    label: s.to_string(),
                    detail: None,
                    insert_value: s.to_string(),
                    origins: ContactOrigins::default(),
                })
                .collect(),
            ),
            "has" => Some(
                [
                    "attachment",
                    "pdf",
                    "image",
                    "excel",
                    "word",
                    "document",
                    "archive",
                    "video",
                    "audio",
                    "powerpoint",
                    "spreadsheet",
                    "calendar",
                    "contact",
                ]
                .iter()
                .filter(|s| s.starts_with(&partial.to_lowercase()))
                .map(|s| TypeaheadItem {
                    label: s.to_string(),
                    detail: None,
                    insert_value: s.to_string(),
                    origins: ContactOrigins::default(),
                })
                .collect(),
            ),
            "before" | "after" => Some(
                [
                    (t!("date.today"), "0"),
                    (t!("date.yesterday"), "-1"),
                    (t!("main.search.date.last_7_days"), "-7"),
                    (t!("main.search.date.last_30_days"), "-30"),
                    (t!("main.search.date.last_3_months"), "-90"),
                    (t!("main.search.date.last_year"), "-365"),
                ]
                .iter()
                .filter(|(label, _)| label.to_lowercase().contains(&partial.to_lowercase()))
                .map(|(label, value)| TypeaheadItem {
                    label: label.to_string(),
                    detail: Some(format!("{operator}:{value}")),
                    insert_value: value.to_string(),
                    origins: ContactOrigins::default(),
                })
                .collect(),
            ),
            _ => None,
        };

        if let Some(items) = static_items {
            return Task::done(Message::ThreadList(
                ThreadListMessage::TypeaheadItemsLoaded(load_gen, items),
            ));
        }

        // Dynamic operators - query DB asynchronously
        let db = Arc::clone(&self.db);
        let partial = partial.to_string();
        let op = operator.to_string();
        Task::perform(
            async move {
                match op.as_str() {
                    "from" | "to" | "with" => db.search_contacts_for_typeahead(partial).await,
                    "label" | "folder" => db.search_labels_for_typeahead(partial).await,
                    "account" => db.search_accounts_for_typeahead(partial).await,
                    _ => Ok(Vec::new()),
                }
            },
            move |result| {
                let items = result.unwrap_or_default();
                Message::ThreadList(ThreadListMessage::TypeaheadItemsLoaded(load_gen, items))
            },
        )
    }

    /// Handle typeahead selection - insert the value into the query.
    pub(crate) fn handle_typeahead_select(&mut self, idx: usize) -> Task<Message> {
        let Some(item) = self.thread_list.typeahead.items.get(idx) else {
            return Task::none();
        };

        let query = self.search_query.text().to_string();
        let cursor_pos = query.len();
        let ctx = smart_folder::analyze_cursor_context(&query, cursor_pos);

        if let smart_folder::CursorContext::InsideOperator {
            value_start,
            value_end,
            ..
        } = ctx
        {
            let value = if item.insert_value.contains(' ') {
                format!("\"{}\" ", item.insert_value)
            } else {
                format!("{} ", item.insert_value)
            };
            let new_query = format!("{}{}{}", &query[..value_start], value, &query[value_end..]);
            self.search_query.set_text(new_query);
            return self.search_text_edited(true);
        }
        Task::none()
    }
}

/// One address and nothing else, as a person picked from the menu is kept.
fn is_lone_address(query: &str) -> bool {
    !query.contains(char::is_whitespace) && query.contains('@') && !query.contains(':')
}

// ── Pinned search handling ─────────────────────────────

impl ReadyApp {
    pub(crate) fn handle_pinned_searches_loaded(
        &mut self,
        result: Result<Vec<db::PinnedSearch>, String>,
    ) -> Task<Message> {
        match result {
            Ok(searches) => {
                self.pinned_searches = searches;
                self.sidebar
                    .pinned_searches
                    .clone_from(&self.pinned_searches);

                // Re-sync the staleness indicator if a pinned search is
                // active - the list reload is the authoritative source
                // for `updated_at` after fresh create / refresh.
                if let Some(active_id) = self.sidebar.active_pinned_search {
                    self.thread_list.pinned_search_updated_at = self
                        .pinned_searches
                        .iter()
                        .find(|p| p.id == active_id)
                        .map(|ps| ps.updated_at);
                }

                let db = Arc::clone(&self.db);
                Task::perform(
                    async move { db.get_recent_search_queries(10).await },
                    Message::SearchHistoryLoaded,
                )
            }
            Err(e) => {
                self.status = format!("Pinned searches error: {e}");
                Task::none()
            }
        }
    }

    pub(crate) fn handle_select_pinned_search(&mut self, id: i64) -> Task<Message> {
        let _ = self.nav_generation.next();
        let _ = self.thread_generation.next();
        self.clear_thread_selection();
        let intent = SearchIntent::PinnedActivation { id };
        let resolved = resolve_search_intent(intent, &self.current_ui_search_context());
        self.dispatch_resolved_search(resolved)
    }

    pub(crate) fn handle_dismiss_pinned_search(&self, id: i64) -> Task<Message> {
        let Some(client) = self.service_client.as_ref().cloned() else {
            log::warn!(
                "pinned_search.delete: no ServiceClient yet; \
                 dismiss not persisted (next reload reconciles)"
            );
            return Task::none();
        };
        Task::perform(
            async move {
                let result = client
                    .delete_pinned_search(id)
                    .await
                    .map_err(|e| e.to_string());
                (id, result)
            },
            |(id, result)| Message::PinnedSearchDeleteAck(id, result),
        )
    }

    pub(crate) fn handle_pinned_search_dismissed(
        &mut self,
        id: i64,
        result: Result<(), String>,
    ) -> Task<Message> {
        match result {
            Ok(()) => {
                self.pinned_searches.retain(|ps| ps.id != id);
                self.sidebar.pinned_searches.retain(|ps| ps.id != id);
                if self.sidebar.active_pinned_search == Some(id) {
                    self.sidebar.active_pinned_search = None;
                    self.editing_pinned_search = None;
                    return self.restore_folder_view();
                }
                Task::none()
            }
            Err(e) => {
                self.status = format!("Dismiss error: {e}");
                Task::none()
            }
        }
    }

    #[allow(clippy::needless_pass_by_value)]
    pub(crate) fn handle_pinned_search_persisted(
        &mut self,
        completion: SearchCompletionBehavior,
        result: Result<i64, String>,
    ) -> Task<Message> {
        match result {
            Ok(id) => {
                self.apply_search_pinned_state(&completion.pinned_state, Some(id));
                self.apply_search_post_success(completion.post_success)
            }
            Err(e) => {
                self.status = format!("Save pinned search error: {e}");
                Task::none()
            }
        }
    }

    /// Clear pinned search context on navigate-away.
    pub(crate) fn clear_pinned_search_context(&mut self) {
        self.sidebar.active_pinned_search = None;
        self.editing_pinned_search = None;
        self.thread_list.pinned_search_updated_at = None;
    }

    /// Clear all search-related state without restoring pre-search threads.
    pub(crate) fn clear_search_state(&mut self) {
        self.close_search_menus();
        self.search_scope.finish_filter(iced::time::Instant::now());
        self.search_sender = None;
        self.pending_search = None;
        self.search_query.reset(String::new());
        self.thread_list.search_query.clear();
        self.search_debounce_deadline = None;
        let _ = self.search_generation.next();
        self.thread_list.awaiting_results = false;
        self.thread_list.server_search = ServerSearchStatus::Idle;
        self.thread_list.mode = ThreadListMode::Scope;
        self.was_in_scope_view = false;
    }

    /// Restore the thread list to folder view after clearing search.
    ///
    /// Instead of restoring a stale clone of the pre-search thread list,
    /// this reloads from the database using the current navigation state.
    /// This avoids the O(n) clone on every search entry and ensures the
    /// thread list reflects any changes that happened during the search.
    pub(crate) fn restore_folder_view(&mut self) -> Task<Message> {
        let reload = self.was_in_scope_view;
        self.clear_search_state();
        self.clear_pinned_search_context();
        self.clear_thread_selection();
        if reload {
            let token = self.nav_generation.next();
            return self.load_threads_for_current_view(token);
        }
        Task::none()
    }
}

/// Execute search off the main thread via spawn_blocking.
///
/// Uses the provided SearchReadState (initialized once at boot) for Tantivy.
/// Falls back to SQL-only if no SearchReadState is available.
pub(crate) async fn execute_search(
    db: Arc<db::Db>,
    search_state: Option<Arc<rtsk::search::SearchReadState>>,
    body_store: Option<rtsk::body_store::BodyStoreReadState>,
    query: String,
    scope: rtsk::db::types::AccountScope,
    folder_id: Option<String>,
    sender: Option<(String, PersonSide)>,
) -> Result<Vec<Thread>, String> {
    let queued = std::time::Instant::now();
    db.with_read(move |conn| {
        let waited_ms = queued.elapsed().as_millis();
        let pipeline_started = std::time::Instant::now();
        // M2 fix: pass body_store so per-message attribution can score body
        // matches. Without it, body+attachment co-matches skewed toward
        // attachment attribution and the documented "matched in body +
        // also_matched: [Attachment]" outcome never appeared. Optional
        // because body_store init can fail at boot; the attribution falls
        // back to subject/from/attachments-only when None.
        let results = rtsk::search_pipeline::search(
            &query,
            search_state.as_deref(),
            conn,
            &scope,
            folder_id.as_deref(),
            body_store.as_ref(),
        )?;
        let results = match results {
            rtsk::search_pipeline::SearchResults::FullIndex(results) => results,
            rtsk::search_pipeline::SearchResults::Degraded(results) => {
                // Keep the match at the UI boundary so degraded search can
                // grow a banner here without changing the search API again.
                results
            }
        };
        let mut threads = results
            .into_iter()
            .map(Thread::from_search_result)
            .filter(|thread| thread_matches_scope(thread, &scope))
            .collect::<Vec<_>>();
        let pipeline_ms = pipeline_started.elapsed().as_millis();
        let decorations_started = std::time::Instant::now();
        crate::helpers::apply_thread_decorations(conn, &mut threads)?;
        crate::helpers::apply_thread_folder_names(conn, &mut threads)?;
        if let Some((sender, side)) = sender.as_ref() {
            threads = messages_of_person(conn, threads, sender, *side)?;
        }
        log::info!(
            "Search timing app: waited {waited_ms} ms for a read connection, pipeline {pipeline_ms} ms, decorations {} ms, {} threads",
            decorations_started.elapsed().as_millis(),
            threads.len()
        );
        Ok(threads)
    })
    .await
}

/// The side of the mail the person pill matches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PersonSide {
    /// The mail the person sent.
    From,
    /// The mail written to the person, in To, Cc or Bcc.
    To,
}

/// The mail a person sent, or the mail written to them, narrowed to the
/// typed words.
fn sender_query(sender: Option<&str>, side: PersonSide, text: &str) -> String {
    let text = text.trim();
    let operator = match side {
        PersonSide::From => "from",
        PersonSide::To => "to",
    };
    match sender {
        Some(email) if text.is_empty() => format!("{operator}:{email}"),
        Some(email) => format!("{operator}:{email} {text}"),
        None => text.to_string(),
    }
}

/// Turn the conversations found for a person into their messages on `side`,
/// one row each, newest first: a row shows that message's subject, date,
/// preview and folder, and opens its conversation. A conversation found
/// through the person's contact card alone, with no message carrying the
/// searched name or address, keeps its own row.
fn messages_of_person(
    conn: &rtsk::db::ReadConn<'_>,
    conversations: Vec<Thread>,
    person: &str,
    side: PersonSide,
) -> Result<Vec<Thread>, String> {
    let matches_person = match side {
        PersonSide::From => {
            "(m.from_address LIKE '%' || ?3 || '%' OR m.from_name LIKE '%' || ?3 || '%')"
        }
        PersonSide::To => {
            "(m.to_addresses LIKE '%' || ?3 || '%' OR m.cc_addresses LIKE '%' || ?3 || '%'
              OR m.bcc_addresses LIKE '%' || ?3 || '%')"
        }
    };
    let mut statement = conn
        .prepare(&format!(
            "SELECT m.subject, m.snippet, m.date, m.from_name, m.from_address, m.is_read,
                    (SELECT f.name
                     FROM message_folders mf
                     CROSS JOIN folders f
                       ON f.account_id = mf.account_id AND f.id = mf.folder_id
                     WHERE mf.account_id = m.account_id AND mf.message_id = m.id
                     ORDER BY f.sort_order
                     LIMIT 1),
                    m.id,
                    m.to_addresses,
                    EXISTS (SELECT 1 FROM attachments a
                            WHERE a.account_id = m.account_id AND a.message_id = m.id
                              AND a.is_inline = 0)
             FROM messages m
             WHERE m.account_id = ?1 AND m.thread_id = ?2
               AND {matches_person}
             ORDER BY m.date DESC"
        ))
        .map_err(|e| format!("prepare messages sent by: {e}"))?;
    let mut messages = Vec::with_capacity(conversations.len());
    for conversation in conversations {
        let before = messages.len();
        let mut rows = statement
            .query([&conversation.account_id, &conversation.id, person])
            .map_err(|e| format!("query messages sent by: {e}"))?;
        while let Some(row) = rows
            .next()
            .map_err(|e| format!("read messages sent by: {e}"))?
        {
            let read = |e| format!("map messages sent by: {e}");
            messages.push(Thread {
                subject: row.get(0).map_err(read)?,
                snippet: row.get(1).map_err(read)?,
                last_message_at: row.get(2).map_err(read)?,
                from_name: row.get(3).map_err(read)?,
                from_address: row.get(4).map_err(read)?,
                is_read: row.get(5).map_err(read)?,
                folder_name: row.get(6).map_err(read)?,
                message_id: Some(row.get(7).map_err(read)?),
                // The recipients and paper clip of this message, not of its
                // conversation.
                to_addresses: row.get(8).map_err(read)?,
                has_attachments: row.get(9).map_err(read)?,
                message_count: 1,
                ..conversation.clone()
            });
        }
        drop(rows);
        if messages.len() == before {
            messages.push(conversation);
        }
    }
    messages.sort_by_key(|message| std::cmp::Reverse(message.last_message_at));
    Ok(messages)
}

fn thread_matches_scope(thread: &Thread, scope: &AccountScope) -> bool {
    match scope {
        AccountScope::All => true,
        AccountScope::Single(id) => thread.account_id == *id,
        AccountScope::Multiple(ids) => ids.contains(&thread.account_id),
    }
}

fn pinned_search_scope_name(app: &ReadyApp, ps: &db::PinnedSearch) -> String {
    let Some(account_id) = ps.scope_account_id.as_deref() else {
        return t!("main.sidebar.all_accounts").into_owned();
    };

    app.sidebar
        .accounts
        .iter()
        .find(|account| account.id == account_id)
        .map(|account| {
            account
                .account_name
                .clone()
                .or_else(|| account.display_name.clone())
                .unwrap_or_else(|| account.email.clone())
        })
        .unwrap_or_else(|| t!("main.sidebar.all_accounts").into_owned())
}

// ── Search phases 2+4 methods ──────────────────────────

impl ReadyApp {
    pub(crate) fn handle_refresh_pinned_search(&mut self, id: i64) -> Task<Message> {
        if !self.pinned_searches.iter().any(|ps| ps.id == id) {
            return Task::none();
        }

        let intent = SearchIntent::PinnedRefresh { id };
        let resolved = resolve_search_intent(intent, &self.current_ui_search_context());
        self.dispatch_resolved_search(resolved)
    }

    pub(crate) fn handle_search_here(&mut self, query_prefix: String) -> Task<Message> {
        self.record_search_restore_origin();
        self.search_sender = None;
        self.search_query.reset(query_prefix.clone());
        self.thread_list.search_query = query_prefix;
        self.clear_pinned_search_context();
        iced::widget::operation::focus::<Message>("search-bar".to_string())
    }

    pub(crate) fn handle_save_as_smart_folder(&mut self, name: String) -> Task<Message> {
        let query = self.effective_search_query();
        if query.is_empty() {
            return Task::none();
        }
        let Some(client) = self.service_client.as_ref().cloned() else {
            log::warn!(
                "smart_folder.create: no ServiceClient yet; \
                 smart folder not saved (next reload reconciles)"
            );
            return Task::none();
        };
        Task::perform(
            async move {
                client
                    .create_smart_folder(name, query)
                    .await
                    .map_err(|e| e.to_string())
            },
            Message::SmartFolderCreateAck,
        )
    }

    pub(crate) fn handle_smart_folder_saved(
        &mut self,
        result: Result<String, String>,
    ) -> Task<Message> {
        match result {
            Ok(_id) => {
                log::info!("Smart folder saved");

                // Graduation: the smart folder was created from a pinned
                // search, so the source pinned search is no longer
                // needed. We clear the local state inline (rather than
                // routing through handle_dismiss_pinned_search) for two
                // reasons: (a) the dismiss-ack would call
                // restore_folder_view, which bumps nav_generation and
                // would invalidate the navigation reload we kick off
                // below, dropping the new smart folder from the
                // sidebar; (b) after graduation the thread list is
                // already showing what the smart folder will surface,
                // so jumping the user back to the prior folder view
                // would be a regression. The Service-side delete is
                // still issued; its ack runs through
                // handle_pinned_search_dismissed but short-circuits
                // because sidebar.active_pinned_search is now None.
                let delete_task = if let Some(id) = self.editing_pinned_search.take() {
                    self.pinned_searches.retain(|ps| ps.id != id);
                    self.sidebar.pinned_searches.retain(|ps| ps.id != id);
                    if self.sidebar.active_pinned_search == Some(id) {
                        self.sidebar.active_pinned_search = None;
                        self.thread_list.pinned_search_updated_at = None;
                    }
                    self.handle_dismiss_pinned_search(id)
                } else {
                    Task::none()
                };

                let token = self.nav_generation.next();
                let nav_task = self.fire_navigation_load(token);
                Task::batch([delete_task, nav_task])
            }
            Err(e) => {
                log::error!("Save smart folder error: {e}");
                Task::none()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{PersonSide, messages_of_person, sender_query};
    use crate::db::Thread;

    #[test]
    fn settings_search_leaves_sent_and_resets_both_scopes() {
        use super::{
            SearchScopeChoice, SearchScopeState, Sidebar, SidebarSelection, SystemFolder,
            ViewScope, select_global_inbox,
        };
        for choice in [
            SearchScopeChoice::ActiveFolder,
            SearchScopeChoice::Mailbox {
                account_id: "one".into(),
            },
        ] {
            let mut sidebar = Sidebar::new();
            sidebar.selected_scope = ViewScope::Account("one".into());
            sidebar.selection = SidebarSelection::Folder(SystemFolder::Sent);
            sidebar.scope_dropdown_open = true;
            sidebar.folder_query = "old".into();
            let mut scope = SearchScopeState::default();
            scope.set_choice(choice, iced::time::Instant::now());
            scope.menu_open = true;
            select_global_inbox(&mut sidebar, &mut scope);
            assert_eq!(sidebar.selected_scope, ViewScope::AllAccounts);
            assert_eq!(sidebar.selection, SidebarSelection::Inbox);
            assert!(sidebar.folder_query.is_empty());
            assert_eq!(scope.choice, SearchScopeChoice::AllMailboxes);
            assert!(scope.reset_deadline.is_none());
            assert!(!scope.menu_open && !sidebar.scope_dropdown_open);
        }
    }

    #[test]
    fn the_sender_pill_narrows_the_typed_words() {
        assert_eq!(sender_query(None, PersonSide::From, "  colis "), "colis");
        assert_eq!(
            sender_query(Some("a@x.fr"), PersonSide::From, " "),
            "from:a@x.fr"
        );
        assert_eq!(
            sender_query(Some("a@x.fr"), PersonSide::From, "colis"),
            "from:a@x.fr colis"
        );
    }

    #[test]
    fn in_sent_mail_the_pill_finds_the_mail_written_to_the_person() {
        assert_eq!(
            sender_query(Some("a@x.fr"), PersonSide::To, ""),
            "to:a@x.fr"
        );
        assert_eq!(
            sender_query(Some("a@x.fr"), PersonSide::To, "devis"),
            "to:a@x.fr devis"
        );
    }

    fn conversation() -> Thread {
        Thread {
            id: "t1".to_owned(),
            account_id: "acc1".to_owned(),
            subject: Some("Dossier permis".to_owned()),
            snippet: None,
            last_message_at: Some(3),
            message_count: 2,
            is_read: true,
            is_starred: false,
            is_replied: false,
            is_forwarded: false,
            is_undelivered: false,
            is_pinned: false,
            is_muted: false,
            is_flag_complete: false,
            has_attachments: true,
            label_paints: Vec::new(),
            from_name: None,
            from_address: Some("claire@x.fr".to_owned()),
            to_addresses: Some("me@x.fr".to_owned()),
            is_local_draft: false,
            match_kind: None,
            also_matched: Vec::new(),
            folder_name: None,
            message_id: None,
            match_message_id: None,
        }
    }

    #[test]
    fn each_row_shows_the_paper_clip_and_recipients_of_its_own_message()
    -> Result<(), Box<dyn std::error::Error>> {
        let raw = rusqlite::Connection::open_in_memory()?;
        raw.execute_batch(
            "CREATE TABLE messages (id TEXT, account_id TEXT, thread_id TEXT, subject TEXT,
                 snippet TEXT, date INTEGER, from_name TEXT, from_address TEXT,
                 to_addresses TEXT, cc_addresses TEXT, bcc_addresses TEXT, is_read INTEGER);
             CREATE TABLE message_folders (account_id TEXT, message_id TEXT, folder_id TEXT);
             CREATE TABLE folders (account_id TEXT, id TEXT, name TEXT, sort_order INTEGER);
             CREATE TABLE attachments (account_id TEXT, message_id TEXT, is_inline INTEGER);
             INSERT INTO messages VALUES
                 ('m1', 'acc1', 't1', 'Dossier permis', '', 1, 'Me', 'me@x.fr',
                  'fs@x.fr, claire@x.fr', NULL, NULL, 1),
                 ('m2', 'acc1', 't1', 'Re: Dossier permis', '', 2, 'Me', 'me@x.fr',
                  'fs@x.fr', NULL, NULL, 1),
                 ('m3', 'acc1', 't1', 'Re: Dossier permis', '', 3, 'Claire', 'claire@x.fr',
                  'me@x.fr', NULL, NULL, 1);
             INSERT INTO attachments VALUES ('acc1', 'm2', 0), ('acc1', 'm1', 1);",
        )?;
        let conn = rtsk::db::ReadConn::from_raw(&raw);
        let rows = messages_of_person(&conn, vec![conversation()], "fs@x.fr", PersonSide::To)?;
        let found: Vec<_> = rows
            .iter()
            .map(|row| {
                (
                    row.message_id.as_deref(),
                    row.has_attachments,
                    row.to_addresses.as_deref(),
                )
            })
            .collect();
        assert_eq!(
            found,
            [
                (Some("m2"), true, Some("fs@x.fr")),
                (Some("m1"), false, Some("fs@x.fr, claire@x.fr")),
            ]
        );
        Ok(())
    }
}
