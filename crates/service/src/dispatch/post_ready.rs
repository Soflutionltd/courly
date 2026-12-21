//! Tasks spawned at init time that park on `boot.ready` and then bring
//! up the per-subsystem post-ready work: the push task starts the
//! resident sync engine's ingress and attaches accounts, while the
//! calendar / extract / prefetch / schema-rebuild tasks construct +
//! install their runtimes. Each task holds an `out_tx` clone via the
//! `NotificationSender` it eventually hands on; the shutdown drain is
//! responsible for releasing those clones in order.
//!
//! Moved verbatim from the old monolithic `dispatch.rs` - no behaviour
//! change in Phase 1 of the bulletproofing refactor.

#[path = "mailbox_sync.rs"]
mod mailbox_sync;
use crate::boot;
use std::sync::Arc;
use tokio::sync::mpsc;

/// Post-ready resident startup.
///
/// Starts ingress and attaches sync-capable accounts after `boot.ready` so
/// readiness does not depend on provider network setup.
pub(crate) fn spawn_post_ready_push_startup(
    boot_state: Arc<boot::BootSharedState>,
    _out_tx: mpsc::Sender<Vec<u8>>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        if boot_state.wait_for_ready().await.is_err() {
            log::debug!("post-ready resident startup: boot failed, skipping setup");
            return;
        }

        let Some(sync_runtime) = boot_state.sync_runtime() else {
            log::error!(
                "post-ready resident startup: SyncRuntime missing after boot.ready - programming error",
            );
            return;
        };
        let db_state = match boot_state.write_db_state() {
            Ok(db_state) => db_state,
            Err(error) => {
                log::error!(
                    "post-ready resident startup: db_conn missing after boot.ready - programming error: {error}"
                );
                return;
            }
        };
        sync_runtime.start_resident_ingress().await;
        tokio::spawn(mailbox_sync::run(Arc::downgrade(&boot_state)));

        let resident_account_ids: Result<Vec<String>, String> = db_state
            .with_write(|conn| {
                let mut stmt = conn
                    .prepare(
                        "SELECT id FROM accounts \
                         WHERE provider IN ('jmap', 'graph', 'gmail_api', 'imap') \
                           AND COALESCE(is_deleting, 0) = 0",
                    )
                    .map_err(|e| format!("prepare resident accounts query: {e}"))?;
                let ids = stmt
                    .query_map([], |row| row.get::<_, String>(0))
                    .map_err(|e| format!("query resident accounts: {e}"))?
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(|e| format!("collect resident account ids: {e}"))?;
                Ok(ids)
            })
            .await;

        let account_ids = match resident_account_ids {
            Ok(ids) => ids,
            Err(e) => {
                log::warn!("post-ready resident startup: failed to enumerate accounts: {e}");
                return;
            }
        };

        log::info!(
            "post-ready resident startup: attaching {} account(s)",
            account_ids.len()
        );
        for account_id in account_ids {
            let sync_runtime = Arc::clone(&sync_runtime);
            let db_state = db_state.clone();
            tokio::spawn(async move {
                attach_until_live(&sync_runtime, &db_state, &account_id).await;
            });
        }
    })
}

/// First wait before attaching again an account whose attach failed.
const ATTACH_RETRY_FIRST: std::time::Duration = std::time::Duration::from_secs(2);
/// Longest wait between two attach attempts.
const ATTACH_RETRY_CAP: std::time::Duration = std::time::Duration::from_secs(60);

/// Attach `account_id`, and when that fails (no network yet after a wake,
/// a token refresh that timed out) try again on a doubling delay instead
/// of leaving the account without live mail until the app's next periodic
/// kick, minutes later. Stops once attached, at shutdown, or when the
/// account is gone or being deleted.
async fn attach_until_live(
    sync_runtime: &crate::sync::SyncRuntime,
    db_state: &service_state::WriteDbState,
    account_id: &str,
) {
    let resident = &sync_runtime.inner().resident_engine;
    let mut wait = ATTACH_RETRY_FIRST;
    let mut failures: u32 = 0;
    loop {
        match resident.attach_account(account_id).await {
            Ok(()) => {
                if failures > 0 {
                    log::info!(
                        "post-ready resident startup: attach {account_id} succeeded after {failures} failed attempt(s)"
                    );
                }
                return;
            }
            Err(e) => {
                failures += 1;
                if failures == 1 {
                    log::warn!(
                        "post-ready resident startup: attach {account_id} failed, retrying in {wait:?}: {e}"
                    );
                } else {
                    log::debug!(
                        "post-ready resident startup: attach {account_id} retry failed: {e}"
                    );
                }
            }
        }
        tokio::time::sleep(wait).await;
        wait = (wait * 2).min(ATTACH_RETRY_CAP);
        if resident.is_shutting_down() || !account_still_wanted(db_state, account_id).await {
            return;
        }
    }
}

/// Whether `account_id` still exists and is not being deleted.
async fn account_still_wanted(db_state: &service_state::WriteDbState, account_id: &str) -> bool {
    let id = account_id.to_string();
    db_state
        .with_write(move |conn| {
            conn.query_row(
                "SELECT COALESCE(is_deleting, 0) = 0 FROM accounts WHERE id = ?1",
                rusqlite::params![id],
                |row| row.get::<_, bool>(0),
            )
            .or_else(|error| match error {
                rusqlite::Error::QueryReturnedNoRows => Ok(false),
                other => Err(format!("read account {id}: {other}")),
            })
        })
        .await
        .unwrap_or_else(|error| {
            log::warn!("post-ready resident startup: {error}; retrying the attach anyway");
            true
        })
}

/// Post-ready: start the local MCP server when the user left it switched on.
///
/// Parks until `boot.ready`, since the switch lives in the `settings` table
/// and the tools need the database. Off by default, so on most machines this
/// reads one setting and ends.
pub(crate) fn spawn_post_ready_mcp_startup(
    boot_state: Arc<boot::BootSharedState>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        if boot_state.wait_for_ready().await.is_err() {
            log::debug!("post-ready mcp startup: boot failed, skipping");
            return;
        }
        crate::mcp::start_if_enabled(&boot_state).await;
    })
}

/// How often the backup schedule checks whether an account is owed a run.
const BACKUP_CHECK_EVERY: std::time::Duration = std::time::Duration::from_secs(600);
/// Room left to the launch's own work (sync attach, calendar, prefetch)
/// before the first backup check.
const BACKUP_FIRST_CHECK_AFTER: std::time::Duration = std::time::Duration::from_secs(60);

/// Post-ready: start again every mailbox migration a previous run left half
/// done, then check the backup schedule until shutdown, so a backup missed
/// while Courly was closed runs shortly after launch.
pub(crate) fn spawn_post_ready_mailbox_startup(
    boot_state: Arc<boot::BootSharedState>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        if boot_state.wait_for_ready().await.is_err() {
            log::debug!("post-ready mailbox startup: boot failed, skipping");
            return;
        }
        if let Err(error) = boot_state.migration_service() {
            log::warn!("post-ready mailbox startup: open migrations: {error}");
        }
        tokio::time::sleep(BACKUP_FIRST_CHECK_AFTER).await;
        loop {
            let checked = boot_state
                .backup_service()
                .map_err(|error| error.to_string())
                .and_then(|service| service.tick());
            if let Err(error) = checked {
                log::warn!("backup schedule check: {error}");
            }
            tokio::time::sleep(BACKUP_CHECK_EVERY).await;
        }
    })
}

/// Phase 5 task 8: post-ready calendar startup.
///
/// Parks until `boot.ready`, constructs the `CalendarRuntime`, and
/// installs it on `BootSharedState` so calendar handlers can reach it.
/// Unlike push startup, this does NOT iterate accounts - calendar is
/// kick-driven (`calendar.kick` notification from the UI's `SyncTick`),
/// and the kick handler enumerates accounts itself.
pub(crate) fn spawn_post_ready_calendar_startup(
    boot_state: Arc<boot::BootSharedState>,
    out_tx: mpsc::Sender<Vec<u8>>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        if boot_state.wait_for_ready().await.is_err() {
            log::debug!("post-ready calendar startup: boot failed, skipping");
            return;
        }

        let db_state = match boot_state.write_db_state() {
            Ok(db_state) => db_state,
            Err(error) => {
                log::error!(
                    "post-ready calendar startup: db_conn missing after boot.ready - programming error: {error}"
                );
                return;
            }
        };
        let Some(key_bytes) = boot_state.encryption_key() else {
            log::error!(
                "post-ready calendar startup: encryption key missing after boot.ready - programming error",
            );
            return;
        };
        let encryption_key = crypto_key::SecretKey::from_bytes(key_bytes);
        let notification_tx = crate::boot_progress::NotificationSender::with_activity(
            out_tx,
            boot_state.idle_activity(),
        );

        let calendar_runtime = Arc::new(crate::calendar::CalendarRuntime::new(
            db_state,
            boot_state
                .read_db_state()
                .expect("read db installed after boot.ready"),
            &encryption_key,
            notification_tx,
            0,
        ));
        boot_state.install_calendar_runtime(Arc::clone(&calendar_runtime));

        log::info!("post-ready calendar startup: CalendarRuntime installed");
    })
}

/// Phase 7-4d: post-ready extract startup. Mirrors
/// `spawn_post_ready_calendar_startup` - waits for boot.ready,
/// snapshots the search-writer + body-store + db handles, constructs
/// `ExtractRuntime`, installs it on `BootSharedState`. Extract is
/// kick-driven (`extract.backfill_kick` and per-`attachment.fetch`
/// enqueues), so the post-ready task does not iterate accounts.
pub(crate) fn spawn_post_ready_extract_startup(
    boot_state: Arc<boot::BootSharedState>,
    out_tx: mpsc::Sender<Vec<u8>>,
    app_data_dir: std::path::PathBuf,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        if boot_state.wait_for_ready().await.is_err() {
            log::debug!("post-ready extract startup: boot failed, skipping");
            return;
        }

        let db_state = match boot_state.write_db_state() {
            Ok(db_state) => db_state,
            Err(error) => {
                log::error!(
                    "post-ready extract startup: db_conn missing after boot.ready - programming error: {error}"
                );
                return;
            }
        };
        let Some(search_write) = boot_state.take_search_write() else {
            log::error!("post-ready extract startup: search_write slot empty (shutdown raced)",);
            return;
        };
        let body_read = match store::body_store::BodyStoreReadState::init(&app_data_dir) {
            Ok(b) => b,
            Err(e) => {
                log::error!("post-ready extract startup: body_store init failed: {e}");
                return;
            }
        };
        let notification_tx = crate::boot_progress::NotificationSender::with_activity(
            out_tx,
            boot_state.idle_activity(),
        );

        // ExtractRuntime shares the parent shutdown token via a child:
        // when `Subsystems::drain_runtimes` fires the parent at step 0,
        // the child fires too and the extract worker exits cleanly. A
        // child token (not the parent itself) so a future caller of
        // `extract_runtime.shutdown()` outside the consolidated drain
        // doesn't accidentally cascade to other shutdown_token
        // subscribers.
        let cancellation = boot_state.shutdown_token().child_token();
        let extract_runtime = crate::extract::ExtractRuntime::new(
            db_state,
            boot_state
                .read_db_state()
                .expect("read db installed after boot.ready"),
            app_data_dir,
            Arc::clone(&boot_state),
            search_write,
            body_read,
            notification_tx,
            0,
            cancellation,
        );
        boot_state.install_extract_runtime(extract_runtime);

        log::info!("post-ready extract startup: ExtractRuntime installed");

        // L6 fix: fire the initial backfill kick from inside the
        // post-ready spawn so a UI-side `extract.backfill_kick` that
        // landed before runtime install (race against ServiceBootReady)
        // doesn't get silently no-op'd.
        if let Err(e) = crate::handlers::extract::handle_backfill_kick(&boot_state).await {
            log::warn!(
                "post-ready extract startup: initial backfill kick failed: {e} \
                 (next hourly tick will retry)",
            );
        }
    })
}

/// Attachments roadmap Phase 4: post-ready prefetch startup. Mirrors
/// `spawn_post_ready_extract_startup`. Waits for boot.ready, builds a
/// `PrefetchRuntime`, installs it on `BootSharedState`, then fires a
/// boot-recovery backfill kick for every JMAP account inside the
/// configured `sync_period_days` window.
pub(crate) fn spawn_post_ready_prefetch_startup(
    boot_state: Arc<boot::BootSharedState>,
    out_tx: mpsc::Sender<Vec<u8>>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        if boot_state.wait_for_ready().await.is_err() {
            log::debug!("post-ready prefetch startup: boot failed, skipping");
            return;
        }
        let db_state = match boot_state.write_db_state() {
            Ok(db_state) => db_state,
            Err(error) => {
                log::error!(
                    "post-ready prefetch startup: db_conn missing after boot.ready - programming error: {error}"
                );
                return;
            }
        };
        let notification_tx = crate::boot_progress::NotificationSender::with_activity(
            out_tx,
            boot_state.idle_activity(),
        );
        let cancellation = boot_state.shutdown_token().child_token();
        let runtime = crate::prefetch::PrefetchRuntime::new(
            db_state.clone(),
            Arc::clone(&boot_state),
            notification_tx.clone(),
            0,
            cancellation,
        );
        boot_state.install_prefetch_runtime(runtime);
        let Some(runtime) = boot_state.prefetch_runtime() else {
            // Lost the race with drain. Nothing to do.
            log::debug!("post-ready prefetch startup: runtime was drained before backfill kick",);
            return;
        };

        log::info!("post-ready prefetch startup: PrefetchRuntime installed");

        // Boot recovery kick: for every JMAP account, walk every
        // attachment row with NULL content_hash inside the retention
        // window and enqueue. Idempotent w.r.t. the post-sync sweep
        // (in-flight dedupe blocks duplicates).
        let window_days = match db_state
            .with_write(|conn| Ok(sync::config::get_sync_period_days(conn)))
            .await
        {
            Ok(v) => v,
            Err(e) => {
                log::warn!("post-ready prefetch startup: sync_period_days read failed: {e}");
                return;
            }
        };
        let window_start_unix =
            jiff::Timestamp::now().as_second() - window_days.saturating_mul(86_400);

        // Attachments roadmap Phase 8a: eviction sweep BEFORE the
        // backfill kick, so we don't pre-fetch bytes only to tombstone
        // them moments later. max_pages=128 mirrors MAX_BACKFILL_PAGES
        // for the bulk-work startup pass.
        if let Some(pack_store) = boot_state.pack_store() {
            let epoch_arc = boot_state.eviction_epoch();
            let epoch_at_start = epoch_arc.load(std::sync::atomic::Ordering::Relaxed);
            let _ = crate::eviction::run_eviction_sweep(
                db_state.clone(),
                Arc::clone(&pack_store),
                notification_tx.clone(),
                0,
                crate::eviction::EvictionTrigger::Startup,
                window_start_unix,
                128,
                epoch_arc,
                epoch_at_start,
            )
            .await;

            // Attachments roadmap Phase 8b: reclaim bytes from packs
            // that were tombstoned in a previous session (or by the
            // eviction sweep that just finished). The pack store's
            // `gc(threshold)` primitive is a no-op when no pack
            // exceeds the threshold, so this is cheap on healthy
            // mailboxes.
            let _ = crate::gc::run_gc_pass(
                pack_store,
                notification_tx.clone(),
                0,
                crate::gc::GcTrigger::Startup,
                crate::gc::DEFAULT_DENSITY_THRESHOLD,
            )
            .await;
        }

        // Attachments roadmap Phase 8c: opened-files reaper. Walks
        // `<app_data>/opened_attachments/` and unlinks files older
        // than the `opened_files_cleanup_days` setting. Cheap
        // filesystem scan, runs once per boot.
        let cleanup_days: i64 = match db_state
            .with_read(|conn| rtsk::db::queries::get_setting(conn, "opened_files_cleanup_days"))
            .await
        {
            Ok(Some(s)) => s.parse::<i64>().unwrap_or(7).max(1),
            _ => 7,
        };
        let max_age_secs: u64 = u64::try_from(cleanup_days)
            .unwrap_or(7)
            .saturating_mul(86_400);
        let boot_state_for_reap = Arc::clone(&boot_state);
        tokio::spawn(async move {
            match crate::attachment_materialize::reap_stale_opened_files(
                &boot_state_for_reap,
                max_age_secs,
            )
            .await
            {
                Ok(n) if n > 0 => log::info!("opened_attachments reap: removed {n}"),
                Ok(_) => {}
                Err(e) => log::warn!("opened_attachments reap failed: {e}"),
            }
        });

        // Phase 7: enumerate every provider, not just JMAP. The
        // per-provider concurrency caps and the IMAP folder-batch
        // worker handle the differences inside `PrefetchRuntime`.
        let accounts: Vec<(String, String)> = match db_state
            .with_write(move |conn| {
                let mut stmt = conn
                    .prepare(
                        "SELECT id, COALESCE(provider, '') FROM accounts \
                         WHERE COALESCE(is_active, 1) = 1 \
                           AND COALESCE(is_deleting, 0) = 0 \
                           AND COALESCE(cache_attachments_enabled, 1) = 1",
                    )
                    .map_err(|e| format!("prepare prefetch boot-kick: {e}"))?;
                let it = stmt
                    .query_map([], |row| {
                        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                    })
                    .map_err(|e| format!("query prefetch boot-kick: {e}"))?;
                let mut out = Vec::new();
                for r in it {
                    out.push(r.map_err(|e| format!("row prefetch boot-kick: {e}"))?);
                }
                Ok(out)
            })
            .await
        {
            Ok(v) => v,
            Err(e) => {
                log::warn!("post-ready prefetch startup: account enum failed: {e}");
                return;
            }
        };
        for (account_id, provider) in accounts {
            if provider.is_empty() {
                continue;
            }
            if let Err(e) = runtime
                .kick_backfill_account(&account_id, &provider, window_start_unix)
                .await
            {
                log::debug!("post-ready prefetch startup: backfill kick {account_id} failed: {e}",);
            }
        }
    })
}

/// Phase 7-9c: post-ready schema-version rebuild dispatcher.
///
/// If `check_schema_version_and_dispatch` marked a pending rebuild
/// during boot (the persisted `.version` differs from
/// `INDEX_SCHEMA_VERSION`), this task dispatches a PreserveExisting
/// rebuild via the in-process IPC handler. The rebuild writes the new
/// `.version` into its staging slot before publishing the active-index
/// pointer.
///
/// On no-flag: the task immediately exits (steady-state boot).
pub(crate) fn spawn_post_ready_schema_rebuild(
    boot_state: Arc<boot::BootSharedState>,
    app_data_dir: std::path::PathBuf,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        if boot_state.wait_for_ready().await.is_err() {
            return;
        }
        if !boot_state.take_pending_schema_rebuild() {
            return;
        }
        log::info!(
            "post-ready schema rebuild: dispatching PreserveExisting rebuild for INDEX_SCHEMA_VERSION change",
        );

        // M7 fix: if a rebuild is already in flight (the user fired
        // the palette command between boot.ready and our reach here),
        // adopt that rebuild_id rather than trying to dispatch a new
        // one (which would Err with "already in flight" and leave us
        // unable to bump .version - next boot would redundantly
        // re-fire the schema rebuild).
        let rebuild_id = if let Some(in_flight) = boot_state.rebuild_in_flight_id() {
            log::info!(
                "post-ready schema rebuild: adopting in-flight rebuild {in_flight} \
                 (palette racing post-ready) instead of dispatching a new one",
            );
            in_flight
        } else {
            let params = service_api::IndexRebuildParams {
                policy: service_api::RebuildPolicy::PreserveExisting,
                force: false,
            };
            match crate::handlers::extract::handle_rebuild(&boot_state, params).await {
                Ok(value) => match value
                    .get("rebuild_id")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_owned)
                {
                    Some(id) => id,
                    None => {
                        log::warn!(
                            "post-ready schema rebuild: handle_rebuild ack missing rebuild_id; \
                             skipping .version bookkeeping",
                        );
                        return;
                    }
                },
                Err(e) => {
                    log::warn!("post-ready schema rebuild: dispatch failed: {e:?}");
                    return;
                }
            }
        };

        // Poll the slot for completion. The rebuild task itself calls
        // `take_rebuild_task` on graceful exit; on shutdown drain the
        // slot is also taken. Slot becoming None signals the rebuild
        // ended - cross-check `last_completed_rebuild_id` before
        // writing `.version`.
        let poll_interval = std::time::Duration::from_millis(500);
        loop {
            if boot_state.rebuild_in_flight_id().is_none() {
                break;
            }
            tokio::time::sleep(poll_interval).await;
        }

        // C4 fix: gate the `.version` write to "this specific rebuild
        // ran to clean completion." Cancellation, drain abort, and
        // run_wipe_rebuild_inner errors all leave
        // last_completed_rebuild_id unchanged.
        let completed = boot_state.last_completed_rebuild_id();
        if completed.as_deref() != Some(rebuild_id.as_str()) {
            log::warn!(
                "post-ready schema rebuild {rebuild_id}: did not complete cleanly \
                 (last completed rebuild_id: {completed:?}); leaving .version unchanged \
                 so next boot re-fires",
            );
            return;
        }
        if let Err(e) = boot::write_current_search_index_version(&app_data_dir) {
            log::warn!("post-ready schema rebuild: .version write failed: {e}");
            return;
        }
        log::info!(
            "post-ready schema rebuild {rebuild_id}: .version updated to {}",
            search::INDEX_SCHEMA_VERSION,
        );
    })
}
