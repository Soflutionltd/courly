use crate::app::ReadyApp;
use crate::db::{self, Db, Thread};
use crate::message::Message;
use crate::ui::label_paint::LabelPaint;
use iced::Task;
use rtsk::db::queries::get_threads_for_bundle;
use rtsk::db::queries_extra::navigation::{
    NavigationState, get_folder_navigation, get_navigation_state, get_shared_mailbox_navigation,
};
use rtsk::db::queries_extra::{
    ListOrder, get_active_account_ids_sync, get_snoozed_threads, get_starred_threads,
    get_threads_for_label_group, get_threads_for_namespace, get_threads_for_shared_mailbox,
    get_threads_for_shared_mailbox_label_group, get_threads_for_shared_mailbox_snoozed,
    get_threads_for_shared_mailbox_starred, get_threads_scoped_sorted,
    query_thread_list_decorations,
};
use rtsk::db::types::{AccountScope, DbThread};
use rtsk::generation::{GenerationToken, Nav};
use rtsk::scope::ViewScope;
use std::sync::Arc;
use types::{Bundle, FeatureView, NamespaceKind, SidebarSelection, VirtualView};

impl ReadyApp {
    pub(crate) fn current_scope(&self) -> &ViewScope {
        &self.sidebar.selected_scope
    }

    fn mail_scope(&self) -> AccountScope {
        if self.sidebar.focus.active() {
            AccountScope::Multiple(
                self.sidebar
                    .accounts
                    .iter()
                    .filter(|a| !a.is_deleting && self.sidebar.focus.allows(&a.id))
                    .map(|a| a.id.clone())
                    .collect(),
            )
        } else {
            AccountScope::All
        }
    }

    pub(crate) fn fire_navigation_load(&self, load_gen: GenerationToken<Nav>) -> Task<Message> {
        let mail_scope = self.mail_scope();
        let db = Arc::clone(&self.db);
        let view_scope = self.sidebar.selected_scope.clone();
        let nav_task = Task::perform(
            async move {
                let r = match &view_scope {
                    ViewScope::SharedMailbox {
                        account_id,
                        mailbox_id,
                    } => {
                        let aid = account_id.clone();
                        let mid = mailbox_id.clone();
                        load_shared_mailbox_navigation(db, aid, mid).await
                    }
                    ViewScope::PublicFolder { account_id, .. } => {
                        // Public folders have no sub-navigation - return
                        // an empty navigation state scoped to the parent account.
                        Ok(NavigationState {
                            scope: AccountScope::Single(account_id.clone()),
                            folders: Vec::new(),
                        })
                    }
                    ViewScope::AllAccounts => load_navigation(db, mail_scope).await,
                    ViewScope::Account(account_id) => {
                        load_navigation(db, AccountScope::Single(account_id.clone())).await
                    }
                };
                (load_gen, r)
            },
            |(g, result)| Message::NavigationLoaded(g, result),
        );
        Task::batch([nav_task, self.fire_navigation_tree_load(load_gen)])
    }

    /// Loads one folder section per account (plus the unified one) when the
    /// sidebar shows them as a tree; otherwise clears the tree.
    fn fire_navigation_tree_load(&self, load_gen: GenerationToken<Nav>) -> Task<Message> {
        let mail_scope = self.mail_scope();
        let account_ids: Vec<String> = self
            .sidebar
            .accounts
            .iter()
            .filter(|a| !a.is_deleting && self.sidebar.focus.allows(&a.id))
            .map(|a| a.id.clone())
            .collect();
        if !crate::ui::sidebar::shows_tree(
            &self.sidebar.selected_scope,
            self.sidebar
                .accounts
                .iter()
                .filter(|account| !account.is_deleting)
                .count(),
        ) {
            return Task::done(Message::NavigationTreeLoaded(load_gen, Ok(None)));
        }
        let db = Arc::clone(&self.db);
        Task::perform(
            async move {
                let tree = db
                    .with_read(move |conn| {
                        let all = get_folder_navigation(conn, &mail_scope)?;
                        let accounts = account_ids
                            .into_iter()
                            .map(|id| {
                                let nav =
                                    get_folder_navigation(conn, &AccountScope::Single(id.clone()))?;
                                Ok((id, nav))
                            })
                            .collect::<Result<Vec<_>, String>>()?;
                        Ok(crate::ui::sidebar::NavigationTree { all, accounts })
                    })
                    .await;
                (load_gen, tree.map(Some))
            },
            |(g, result)| Message::NavigationTreeLoaded(g, result),
        )
    }

    /// Whether the open view is an inbox (or one of its bundles): the only
    /// views whose queries float pinned threads to the top.
    pub(crate) fn current_view_is_an_inbox(&self) -> bool {
        if matches!(self.sidebar.selected_scope, ViewScope::PublicFolder { .. }) {
            return false;
        }
        match &self.sidebar.selection {
            SidebarSelection::Inbox | SidebarSelection::Bundle(_) => true,
            other => other.folder_id_for_thread_query().as_deref() == Some("INBOX"),
        }
    }

    #[cfg_attr(feature = "hotpath", hotpath::measure)]
    pub(crate) fn load_threads_for_current_view(
        &self,
        load_gen: GenerationToken<Nav>,
    ) -> Task<Message> {
        let mail_scope = self.mail_scope();
        let db = Arc::clone(&self.db);
        let view_scope = self.sidebar.selected_scope.clone();
        let selection = self.sidebar.selection.clone();
        let grouping = self.settings.message_grouping.clone();
        let order = if self.settings.list_oldest_first {
            ListOrder::OldestFirst
        } else {
            ListOrder::NewestFirst
        };
        Task::perform(
            async move {
                let r = match &view_scope {
                    ViewScope::SharedMailbox {
                        account_id,
                        mailbox_id,
                    } => {
                        let aid = account_id.clone();
                        let mid = mailbox_id.clone();
                        match &selection {
                            SidebarSelection::LabelGroup(group_id) => {
                                load_shared_mailbox_label_group_threads(
                                    db,
                                    aid,
                                    mid,
                                    group_id.as_i64(),
                                )
                                .await
                            }
                            // Type-routed virtual dispatch - mirrors the
                            // personal-account path. No string-passing of
                            // "STARRED" / "SNOOZED" / "all-mail" through
                            // the folder-id parameter.
                            SidebarSelection::VirtualView(VirtualView::Starred) => {
                                load_shared_mailbox_starred(db, aid, mid).await
                            }
                            SidebarSelection::VirtualView(VirtualView::Snoozed) => {
                                load_shared_mailbox_snoozed(db, aid, mid).await
                            }
                            SidebarSelection::VirtualView(VirtualView::AllMail) => {
                                load_shared_mailbox_threads(db, aid, mid, None).await
                            }
                            SidebarSelection::SmartFolder { .. } => Ok(Vec::new()),
                            _ => {
                                let label_id = selection.folder_id_for_thread_query();
                                load_shared_mailbox_threads(db, aid, mid, label_id).await
                            }
                        }
                        .map(|threads| in_order(threads, order))
                    }
                    ViewScope::PublicFolder {
                        account_id,
                        folder_id,
                    } => {
                        let aid = account_id.clone();
                        let fid = folder_id.clone();
                        load_namespace_threads(db, aid, NamespaceKind::Public, fid)
                            .await
                            .map(|threads| in_order(threads, order))
                    }
                    ViewScope::AllAccounts => {
                        load_personal_scope_threads(db, mail_scope, selection, &grouping, order)
                            .await
                    }
                    ViewScope::Account(account_id) => {
                        load_personal_scope_threads(
                            db,
                            AccountScope::Single(account_id.clone()),
                            selection,
                            &grouping,
                            order,
                        )
                        .await
                    }
                };
                (load_gen, r)
            },
            |(g, result)| Message::ThreadsLoaded(g, result),
        )
    }

    pub(crate) fn load_navigation_and_threads(&mut self) -> Task<Message> {
        let token = self.nav_generation.next();
        self.threads_then_navigation(token)
    }

    /// Load the thread list, then the sidebar counts. Both read through the
    /// one reader connection, so they run one after the other whatever the
    /// order asked: the counts of every folder take about ten times longer
    /// than the list (240 ms against 25 ms on a 25,000 message store), and
    /// the list is what the user is waiting for.
    fn threads_then_navigation(&mut self, token: GenerationToken<Nav>) -> Task<Message> {
        self.load_threads_for_current_view(token)
            .chain(self.fire_navigation_load(token))
    }

    /// Refresh after the background sync wrote server-side changes. Search
    /// results and the chat timeline are not a scope listing, so only the
    /// sidebar counts reload under them.
    pub(crate) fn reload_after_server_change(&mut self) -> Task<Message> {
        let token = self.nav_generation.next();
        let templates = Task::batch([self.reload_templates(), self.reload_synced_signatures()]);
        if self.active_chat.is_some()
            || matches!(
                self.thread_list.mode,
                crate::ui::thread_list::ThreadListMode::Search
            )
        {
            return Task::batch([self.fire_navigation_load(token), templates]);
        }
        Task::batch([self.threads_then_navigation(token), templates])
    }
}

#[cfg_attr(feature = "hotpath", hotpath::measure)]
pub(crate) async fn load_accounts(db: Arc<Db>) -> Result<Vec<db::Account>, String> {
    db.get_accounts().await
}

#[cfg_attr(feature = "hotpath", hotpath::measure)]
async fn load_navigation(db: Arc<Db>, scope: AccountScope) -> Result<NavigationState, String> {
    db.with_read(move |conn| get_navigation_state(conn, &scope))
        .await
}

/// `threads`, loaded newest first, in `order`. The lists sorted by the
/// database itself are not passed through here: theirs is exact past the
/// 1000 rows loaded, a reversal is exact only below.
fn in_order(mut threads: Vec<Thread>, order: ListOrder) -> Vec<Thread> {
    if order == ListOrder::OldestFirst {
        threads.reverse();
    }
    threads
}

async fn load_personal_scope_threads(
    db: Arc<Db>,
    scope: AccountScope,
    selection: SidebarSelection,
    grouping: &crate::message_grouping::MessageGrouping,
    order: ListOrder,
) -> Result<Vec<Thread>, String> {
    let newest_first = match &selection {
        SidebarSelection::Bundle(bundle) => load_threads_for_bundle_view(db, scope, *bundle).await,
        SidebarSelection::FeatureView(feature) => load_threads_for_feature_view(*feature).await,
        SidebarSelection::LabelGroup(group_id) => {
            load_threads_for_label_group_view(db, scope, group_id.as_i64()).await
        }
        // Virtual views are not folders; they route to the helpers that read
        // `threads.is_starred` / `is_snoozed` / no filter rather than joining
        // `thread_folders`.
        SidebarSelection::VirtualView(VirtualView::Starred) => {
            load_threads_starred(db, scope).await
        }
        SidebarSelection::VirtualView(VirtualView::Snoozed) => {
            load_threads_snoozed(db, scope).await
        }
        SidebarSelection::VirtualView(VirtualView::AllMail) => {
            return load_threads_scoped(db, scope, None, order).await;
        }
        // Smart folders are search results, not folder-membership queries.
        // The threads loader cannot resolve them; the search path
        // (`handle_smart_folder_selected`) owns this. Return an empty list as
        // a no-op rather than either passing the smart-folder id to a folder
        // query (silent 0 rows) or returning every thread under the scope
        // (worse). The search engine re-fires on the events that matter
        // (initial click; explicit refresh).
        SidebarSelection::SmartFolder { .. } => Ok(Vec::new()),
        _ => {
            let label_id = selection.folder_id_for_thread_query();
            return match label_id {
                // Drafts and the outbox list what is not sent yet: each is
                // one message already, whatever the choice.
                Some(folder_id)
                    if folder_id != "DRAFT"
                        && folder_id != types::outbox::OUTBOX_VIEW_ID
                        && folder_id != types::outbox::SCHEDULED_VIEW_ID
                        && !grouping.shows_conversations(&folder_id) =>
                {
                    load_folder_messages(db, scope, folder_id, order).await
                }
                label_id => load_threads_scoped(db, scope, label_id, order).await,
            };
        }
    };
    newest_first.map(|threads| in_order(threads, order))
}

/// The messages of one folder, one row each, in `order`. A row keeps the
/// id of its conversation and names its message in `message_id`, so that
/// opening it shows that message and an action on it touches it alone.
async fn load_folder_messages(
    db: Arc<Db>,
    scope: AccountScope,
    folder_id: String,
    order: ListOrder,
) -> Result<Vec<Thread>, String> {
    db.with_read(move |conn| {
        let rows = rtsk::db::queries_extra::get_folder_messages_sorted(
            conn, &scope, &folder_id, 1000, order,
        )?;
        let replies: Vec<(bool, bool)> = rows
            .iter()
            .map(|row| (row.is_replied, row.is_forwarded))
            .collect();
        let mut threads: Vec<Thread> = rows
            .into_iter()
            .map(|row| Thread {
                message_id: Some(row.message_id),
                ..db_thread_to_app_thread(row.thread)
            })
            .collect();
        apply_thread_decorations(conn, &mut threads)?;
        // Answered and forwarded are the message's own, not its
        // conversation's.
        for (thread, (replied, forwarded)) in threads.iter_mut().zip(replies) {
            thread.is_replied = replied;
            thread.is_forwarded = forwarded;
        }
        Ok(threads)
    })
    .await
}

#[cfg_attr(feature = "hotpath", hotpath::measure)]
async fn load_threads_scoped(
    db: Arc<Db>,
    scope: AccountScope,
    label_id: Option<String>,
    order: ListOrder,
) -> Result<Vec<Thread>, String> {
    db.with_read(move |conn| {
        // `label_id` here is a real `folders.id` value (or None for All Mail).
        // Virtual views (Starred / Snoozed) are dispatched upstream because
        // they are backed by `threads.is_starred` / `is_snoozed`, not by
        // `thread_folders` membership.
        let label = label_id.as_deref();
        if label == Some("DRAFT") {
            let drafts = rtsk::db::queries_extra::get_drafts_view(conn, &scope, Some(1000), None)?;
            let (synced_threads, local_drafts) = drafts.into_parts();
            let mut threads: Vec<Thread> = synced_threads
                .into_iter()
                .map(db_thread_to_app_thread)
                .collect();
            let local_threads: Vec<Thread> = local_drafts
                .into_iter()
                .map(local_draft_to_app_thread)
                .collect();
            threads.extend(local_threads);
            threads.sort_by_key(|t| std::cmp::Reverse(t.last_message_at));
            let mut threads = in_order(threads, order);
            apply_thread_decorations(conn, &mut threads)?;
            return Ok(threads);
        }

        let db_threads = get_threads_scoped_sorted(conn, &scope, label, Some(1000), None, order)?;
        let mut threads: Vec<Thread> = db_threads
            .into_iter()
            .map(db_thread_to_app_thread)
            .collect();
        apply_thread_decorations(conn, &mut threads)?;
        Ok(threads)
    })
    .await
}

#[cfg_attr(feature = "hotpath", hotpath::measure)]
async fn load_threads_for_label_group_view(
    db: Arc<Db>,
    scope: AccountScope,
    group_id: i64,
) -> Result<Vec<Thread>, String> {
    db.with_read(move |conn| {
        let db_threads = get_threads_for_label_group(conn, &scope, group_id, Some(1000), None)?;
        let mut threads: Vec<Thread> = db_threads
            .into_iter()
            .map(db_thread_to_app_thread)
            .collect();
        apply_thread_decorations(conn, &mut threads)?;
        Ok(threads)
    })
    .await
}

#[cfg_attr(feature = "hotpath", hotpath::measure)]
async fn load_threads_starred(db: Arc<Db>, scope: AccountScope) -> Result<Vec<Thread>, String> {
    db.with_read(move |conn| {
        let db_threads = get_starred_threads(conn, &scope, Some(1000), None)?;
        let mut threads: Vec<Thread> = db_threads
            .into_iter()
            .map(db_thread_to_app_thread)
            .collect();
        apply_thread_decorations(conn, &mut threads)?;
        Ok(threads)
    })
    .await
}

#[cfg_attr(feature = "hotpath", hotpath::measure)]
async fn load_threads_snoozed(db: Arc<Db>, scope: AccountScope) -> Result<Vec<Thread>, String> {
    db.with_read(move |conn| {
        let db_threads = get_snoozed_threads(conn, &scope, Some(1000), None)?;
        let mut threads: Vec<Thread> = db_threads
            .into_iter()
            .map(db_thread_to_app_thread)
            .collect();
        apply_thread_decorations(conn, &mut threads)?;
        Ok(threads)
    })
    .await
}

#[cfg_attr(feature = "hotpath", hotpath::measure)]
async fn load_threads_for_bundle_view(
    db: Arc<Db>,
    scope: AccountScope,
    bundle: Bundle,
) -> Result<Vec<Thread>, String> {
    db.with_read(move |conn| {
        let bundle_name = match bundle {
            Bundle::Primary => "Primary",
            Bundle::Updates => "Updates",
            Bundle::Promotions => "Promotions",
            Bundle::Social => "Social",
            Bundle::Newsletters => "Newsletters",
        };

        let account_ids: Vec<String> = match &scope {
            AccountScope::Single(id) => vec![id.clone()],
            AccountScope::Multiple(ids) => ids.clone(),
            AccountScope::All => get_active_account_ids_sync(conn)?,
        };

        let mut threads = Vec::new();
        for account_id in &account_ids {
            let db_threads =
                get_threads_for_bundle(conn, account_id, bundle_name, Some(1000), None)?;
            threads.extend(db_threads.into_iter().map(db_thread_to_app_thread));
        }

        threads.sort_by_key(|t| std::cmp::Reverse(t.last_message_at));
        apply_thread_decorations(conn, &mut threads)?;
        Ok(threads)
    })
    .await
}

#[cfg_attr(feature = "hotpath", hotpath::measure)]
async fn load_threads_for_feature_view(feature: FeatureView) -> Result<Vec<Thread>, String> {
    match feature {
        // These sidebar destinations do not map to the mail thread list yet.
        FeatureView::Tasks | FeatureView::Attachments => Ok(Vec::new()),
    }
}

#[cfg_attr(feature = "hotpath", hotpath::measure)]
async fn load_shared_mailbox_navigation(
    db: Arc<Db>,
    account_id: String,
    mailbox_id: String,
) -> Result<NavigationState, String> {
    db.with_read(move |conn| get_shared_mailbox_navigation(conn, &account_id, &mailbox_id))
        .await
}

#[cfg_attr(feature = "hotpath", hotpath::measure)]
async fn load_shared_mailbox_threads(
    db: Arc<Db>,
    account_id: String,
    mailbox_id: String,
    label_id: Option<String>,
) -> Result<Vec<Thread>, String> {
    db.with_read(move |conn| {
        let db_threads = get_threads_for_shared_mailbox(
            conn,
            &account_id,
            &mailbox_id,
            label_id.as_deref(),
            Some(1000),
        )?;
        let mut threads: Vec<Thread> = db_threads
            .into_iter()
            .map(db_thread_to_app_thread)
            .collect();
        apply_thread_decorations(conn, &mut threads)?;
        Ok(threads)
    })
    .await
}

#[cfg_attr(feature = "hotpath", hotpath::measure)]
async fn load_shared_mailbox_starred(
    db: Arc<Db>,
    account_id: String,
    mailbox_id: String,
) -> Result<Vec<Thread>, String> {
    db.with_read(move |conn| {
        let db_threads =
            get_threads_for_shared_mailbox_starred(conn, &account_id, &mailbox_id, Some(1000))?;
        let mut threads: Vec<Thread> = db_threads
            .into_iter()
            .map(db_thread_to_app_thread)
            .collect();
        apply_thread_decorations(conn, &mut threads)?;
        Ok(threads)
    })
    .await
}

#[cfg_attr(feature = "hotpath", hotpath::measure)]
async fn load_shared_mailbox_snoozed(
    db: Arc<Db>,
    account_id: String,
    mailbox_id: String,
) -> Result<Vec<Thread>, String> {
    db.with_read(move |conn| {
        let db_threads =
            get_threads_for_shared_mailbox_snoozed(conn, &account_id, &mailbox_id, Some(1000))?;
        let mut threads: Vec<Thread> = db_threads
            .into_iter()
            .map(db_thread_to_app_thread)
            .collect();
        apply_thread_decorations(conn, &mut threads)?;
        Ok(threads)
    })
    .await
}

#[cfg_attr(feature = "hotpath", hotpath::measure)]
async fn load_shared_mailbox_label_group_threads(
    db: Arc<Db>,
    account_id: String,
    mailbox_id: String,
    group_id: i64,
) -> Result<Vec<Thread>, String> {
    db.with_read(move |conn| {
        let db_threads = get_threads_for_shared_mailbox_label_group(
            conn,
            &account_id,
            &mailbox_id,
            group_id,
            Some(1000),
        )?;
        let mut threads: Vec<Thread> = db_threads
            .into_iter()
            .map(db_thread_to_app_thread)
            .collect();
        apply_thread_decorations(conn, &mut threads)?;
        Ok(threads)
    })
    .await
}

pub(crate) fn apply_thread_decorations(
    conn: &rtsk::db::ReadConn<'_>,
    threads: &mut [Thread],
) -> Result<(), String> {
    let keys: Vec<(String, String)> = threads
        .iter()
        .map(|thread| (thread.account_id.clone(), thread.id.clone()))
        .collect();
    let decorations = query_thread_list_decorations(conn, &keys)?;
    let by_key: std::collections::HashMap<(String, String), _> = decorations
        .into_iter()
        .map(|decoration| {
            (
                (decoration.account_id.clone(), decoration.thread_id.clone()),
                decoration,
            )
        })
        .collect();

    for thread in threads {
        if let Some(decoration) = by_key.get(&(thread.account_id.clone(), thread.id.clone())) {
            thread.is_replied = decoration.is_replied;
            thread.is_forwarded = decoration.is_forwarded;
            // A row of one message is crossed out for that message alone.
            thread.is_undelivered = match thread.message_id.as_deref() {
                Some(message_id) => decoration
                    .undelivered_message_ids
                    .iter()
                    .any(|undelivered| undelivered == message_id),
                None => !decoration.undelivered_message_ids.is_empty(),
            };
            thread.label_paints = decoration
                .label_colors
                .iter()
                .map(|color| {
                    (
                        color.name.clone(),
                        LabelPaint::from_hex_pair(&color.color_bg, &color.color_fg),
                    )
                })
                .collect();
        }
    }
    Ok(())
}

/// Name each search result by the folder of its latest message, as Outlook
/// labels its results ("Boîte de réception", "Éléments supprimés").
pub(crate) fn apply_thread_folder_names(
    conn: &rtsk::db::ReadConn<'_>,
    threads: &mut [Thread],
) -> Result<(), String> {
    // CROSS JOIN pins the join order to the thread's own messages first.
    // Left to choose, SQLite starts from every folder row of the account and
    // looks each message up to test its thread, once per result row.
    let mut statement = conn
        .prepare(
            "SELECT f.name
             FROM messages m
             CROSS JOIN message_folders mf
               ON mf.account_id = m.account_id AND mf.message_id = m.id
             CROSS JOIN folders f ON f.account_id = mf.account_id AND f.id = mf.folder_id
             WHERE m.account_id = ?1 AND m.thread_id = ?2
             ORDER BY m.date DESC, f.sort_order
             LIMIT 1",
        )
        .map_err(|e| format!("prepare thread folder names: {e}"))?;
    for thread in threads {
        let mut rows = statement
            .query([&thread.account_id, &thread.id])
            .map_err(|e| format!("query thread folder names: {e}"))?;
        thread.folder_name = rows
            .next()
            .map_err(|e| format!("read thread folder names: {e}"))?
            .map(|row| row.get::<_, String>(0))
            .transpose()
            .map_err(|e| format!("map thread folder names: {e}"))?;
    }
    Ok(())
}

#[cfg_attr(feature = "hotpath", hotpath::measure)]
async fn load_namespace_threads(
    db: Arc<Db>,
    account_id: String,
    kind: NamespaceKind,
    namespace_id: String,
) -> Result<Vec<Thread>, String> {
    db.with_read(move |conn| {
        let mut threads: Vec<Thread> =
            get_threads_for_namespace(conn, &account_id, kind, &namespace_id, Some(1000))?
                .into_iter()
                .map(Thread::from_db_thread)
                .collect();
        apply_thread_decorations(conn, &mut threads)?;
        Ok(threads)
    })
    .await
}

pub(crate) fn db_thread_to_app_thread(t: DbThread) -> Thread {
    Thread::from_db_thread(t)
}

pub(crate) fn local_draft_to_app_thread(d: rtsk::db::queries_extra::LocalDraftSummary) -> Thread {
    Thread::from_local_draft(d)
}
