use crate::app::ReadyApp;
use crate::component::Component;
use crate::message::Message;
use crate::pop_out::PopOutWindow;
use crate::ui;
use crate::ui::add_account::AddAccountWizard;
use crate::ui::calendar::{CalendarMessage, CalendarWorkflow};
use crate::{app::AppMode, handlers};
use iced::Task;
use rust_i18n::t;
use std::sync::Arc;

impl ReadyApp {
    /// Central message dispatch. Each arm should be a ONE-LINE delegation
    /// to a handler method in `handlers/*.rs`. Do not inline logic here.
    #[cfg_attr(feature = "hotpath", hotpath::measure)]
    pub(crate) fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            // Component delegation
            Message::Sidebar(msg) => self.handle_sidebar(msg),
            Message::ThreadList(msg) => self.handle_thread_list(msg),
            Message::ReadingPane(msg) => self.handle_reading_pane(msg),
            Message::Settings(msg) => self.handle_settings(msg),
            Message::StatusBar(msg) => self.handle_status_bar(msg),
            Message::Updater(msg) => self.handle_updater(msg),

            // Appearance
            Message::AppearanceChanged(mode) => {
                self.mode = mode;
                Task::none()
            }

            // Data loading with generation guards
            Message::AccountsLoaded(g, _) if !self.nav_generation.is_current(g) => Task::none(),
            Message::AccountsLoaded(_, Ok(accounts)) => {
                log::info!("Loaded {} accounts", accounts.len());
                self.handle_accounts_loaded(accounts)
            }
            Message::AccountsLoaded(_, Err(e)) => {
                log::error!("AccountsLoaded error: {e}");
                self.status = format!("Error: {e}");
                Task::none()
            }
            Message::NavigationLoaded(g, _) if !self.nav_generation.is_current(g) => Task::none(),
            Message::NavigationLoaded(_, Ok(nav_state)) => {
                // The settings list the column's smart folders and labels,
                // each to hide or show.
                self.settings.sidebar_items = sidebar_items(&nav_state);
                self.sidebar.nav_state = Some(nav_state);
                // The list is named after its folder, read from the
                // navigation: a folder opened before it loaded (the one a
                // relaunch comes back to) gets its name now.
                if self.thread_list.mode == crate::ui::thread_list::ThreadListMode::Scope {
                    self.update_thread_list_context_from_sidebar();
                }
                Task::none()
            }
            Message::NavigationTreeLoaded(g, _) if !self.nav_generation.is_current(g) => {
                Task::none()
            }
            Message::NavigationTreeLoaded(_, Ok(tree)) => {
                self.sidebar.tree = tree;
                Task::none()
            }
            Message::NavigationTreeLoaded(_, Err(e)) => {
                log::error!("Navigation tree load error: {e}");
                Task::none()
            }
            Message::NavigationLoaded(_, Err(e)) => {
                log::error!("Navigation load error: {e}");
                self.status = format!("Navigation error: {e}");
                Task::none()
            }
            Message::ThreadsLoaded(g, _) if !self.nav_generation.is_current(g) => Task::none(),
            Message::ThreadsLoaded(_, Ok(mut threads)) => {
                if self.current_view_is_outbox() {
                    threads.splice(0..0, self.held_send_rows());
                }
                threads.retain(|thread| self.sidebar.focus.allows(&thread.account_id));
                if self
                    .sidebar
                    .selection
                    .folder_id_for_thread_query()
                    .as_deref()
                    == Some("DRAFT")
                    && self.thread_list.mode == crate::ui::thread_list::ThreadListMode::Scope
                {
                    threads.retain(|row| !self.draft_row_in_transit(&row.account_id, &row.id));
                }
                log::info!("Loaded {} threads", threads.len());
                self.status = format!("{} threads", threads.len());
                let now = std::time::Instant::now();
                self.recently_removed.retain(|removed| removed.until > now);
                self.deleting_drafts.retain(|(account_id, draft_id)| {
                    threads
                        .iter()
                        .any(|thread| thread.account_id == *account_id && thread.id == *draft_id)
                });
                let deleting = self
                    .deleting_drafts
                    .iter()
                    .map(|(account_id, draft_id)| (account_id.as_str(), draft_id.as_str(), None));
                let view = self.view_key();
                let in_flight = self
                    .pending_action_plans
                    .values()
                    .flat_map(|pending| &pending.plan.hidden.threads)
                    .map(|hidden| {
                        (
                            hidden.thread.account_id.as_str(),
                            hidden.thread.id.as_str(),
                            hidden.thread.message_id.as_deref(),
                        )
                    });
                let just_removed = self
                    .recently_removed
                    .iter()
                    .filter(|removed| removed.view == view)
                    .map(|removed| {
                        (
                            removed.account_id.as_str(),
                            removed.thread_id.as_str(),
                            removed.message_id.as_deref(),
                        )
                    });
                self.thread_list.pins_on_top = self.current_view_is_an_inbox();
                self.thread_list.set_threads_keeping_hidden(
                    threads,
                    in_flight.chain(just_removed).chain(deleting),
                );
                // The place the reader is in is recorded shortly after each
                // list, so quitting without closing the window keeps it.
                Task::batch([
                    self.select_pending_notified_thread(),
                    self.resume_after_list_loaded(false),
                    self.open_first_if_none(),
                    self.schedule_window_save(),
                    self.reload_unfolded_conversations(),
                ])
            }
            // The logos are read from memory when the rows are drawn: the
            // message only asks for that redraw.
            Message::SenderLogosWarmed => Task::none(),
            Message::DomainExpiryChecked(found) => self.handle_domain_expiry_checked(found),
            Message::ThreadsLoaded(_, Err(e)) => {
                log::error!("ThreadsLoaded error: {e}");
                self.status = format!("Threads error: {e}");
                Task::none()
            }

            // Divider drag
            Message::DividerDragStart(divider) => {
                self.dragging = Some(divider);
                Task::none()
            }
            Message::DividerDragMove(point) => self.handle_divider_drag(point),
            Message::DividerDragEnd => {
                self.dragging = None;
                Task::none()
            }
            Message::DividerHover(divider) => {
                self.hovered_divider = Some(divider);
                Task::none()
            }
            Message::DividerUnhover => {
                self.hovered_divider = None;
                Task::none()
            }

            // Settings and UI toggles
            Message::ToggleSettings => {
                self.side_panel.studio.open = false;
                self.side_panel.library_open = false;
                if self.show_settings {
                    self.close_settings();
                } else {
                    return self.open_settings(crate::ui::settings::Tab::Accounts);
                }
                Task::none()
            }
            Message::SidePanel(message) => self.handle_side_panel(message),
            Message::SettingsCheckFocus => {
                if !self.show_settings {
                    return Task::none();
                }
                iced::advanced::widget::operate(
                    crate::ui::settings::focus_query::find_focused_filter(),
                )
                .map(|maybe| {
                    Message::Settings(crate::ui::settings::SettingsMessage::FilterFocusUpdated(
                        maybe,
                    ))
                })
            }
            Message::SetDateDisplay(display) => {
                self.reading_pane.date_display = display;
                Task::none()
            }
            Message::EmailZoom(step) => self.step_email_zoom(step),

            // Window management
            Message::WindowResized(id, size) => {
                if id == self.main_window_id {
                    self.window.set_size(size);
                    return self.schedule_window_save();
                } else {
                    match self.pop_out_windows.get_mut(&id) {
                        Some(PopOutWindow::MessageView(state)) => {
                            state.width = size.width;
                            state.height = size.height;
                        }
                        Some(PopOutWindow::Compose(state)) => {
                            state.width = size.width;
                            state.height = size.height;
                        }
                        Some(PopOutWindow::Calendar(geom)) => {
                            geom.width = size.width;
                            geom.height = size.height;
                        }
                        None => {}
                    }
                }
                Task::none()
            }
            Message::WindowMoved(id, point) => {
                if id == self.main_window_id {
                    self.window.set_position(point);
                    return self.schedule_window_save();
                } else {
                    match self.pop_out_windows.get_mut(&id) {
                        Some(PopOutWindow::MessageView(state)) => {
                            state.x = Some(point.x);
                            state.y = Some(point.y);
                        }
                        Some(PopOutWindow::Compose(state)) => {
                            state.x = Some(point.x);
                            state.y = Some(point.y);
                        }
                        Some(PopOutWindow::Calendar(geom)) => {
                            geom.x = Some(point.x);
                            geom.y = Some(point.y);
                        }
                        None => {}
                    }
                }
                Task::none()
            }
            Message::WindowStateSettled => {
                self.window_save_pending = false;
                self.measure_view_offsets().map(Message::ViewMeasured)
            }
            Message::ViewMeasured(place) => {
                self.note_view_offsets(&place);
                self.persist_window_state();
                Task::none()
            }
            Message::MainCloseMeasured(place) => self.finish_main_close(&place),
            Message::InlineComposeResumed { detail, result } => {
                self.handle_inline_compose_resumed(&detail, result)
            }
            Message::WindowCloseRequested(id) => self.handle_window_close(id),

            // Compose
            Message::Compose if self.sidebar.accounts.is_empty() => {
                self.handle_open_add_account_wizard()
            }
            Message::Compose => self.open_new_message(),
            #[cfg(target_os = "macos")]
            Message::LocalVaultDraft(request) => self.open_localvault_draft(request),
            #[cfg(target_os = "macos")]
            Message::Mailto(draft) => {
                if self.sidebar.accounts.is_empty() {
                    draft.queue(&mut self.pending_mailto);
                    Task::none()
                } else {
                    self.open_mailto(draft)
                }
            }
            Message::Noop => Task::none(),
            Message::BlockSelectedSender => self.block_menu_sender(),
            Message::ForwardAsAttachmentReady(request, result) => {
                self.handle_forward_as_attachment_ready(&request, result)
            }
            Message::MarkOpenFolderRead => self.mark_open_folder_read(),
            Message::SenderBlocked(result) => self.handle_sender_blocked(result),
            Message::SenderUnblocked(result) => self.handle_sender_unblocked(result),
            Message::BlockedSendersLoaded(result) => {
                match result {
                    Ok(senders) => self.settings.blocked_senders = senders,
                    Err(error) => log::warn!("blocked senders not loaded: {error}"),
                }
                Task::none()
            }
            Message::AgentServerStatus(result) => self.handle_agent_server_status(result),
            Message::AiConfigLoaded(result) => self.handle_ai_config_loaded(result),
            Message::CloudStorageConfigLoaded(result) => {
                self.handle_cloud_storage_config_loaded(result)
            }
            Message::AiThreadSummaryLoaded { thread_id, result } => {
                self.reading_pane.apply_ai_summary(&thread_id, result);
                Task::none()
            }
            Message::AiSuggestedRepliesLoaded { thread_id, result } => {
                self.reading_pane.apply_ai_replies(&thread_id, result);
                Task::none()
            }
            Message::AiComposeTransformDone { window_id, result } => {
                self.handle_compose_ai_transform_done(window_id, result)
            }
            Message::ImportPicked { pick, path } => self.handle_import_picked(pick, path),
            Message::RestorePointsLoaded(result) => {
                self.settings.apply_restore_points(result);
                Task::none()
            }
            Message::ImportStarted(result) => self.handle_import_started(result),
            Message::MigrationsLoaded(result) => {
                self.settings.apply_migrations(result);
                Task::none()
            }
            Message::MigrationCallDone(result) => self.handle_migration_call_done(result),
            Message::BackupLoaded(result) => {
                self.settings.apply_backup_status(result);
                Task::none()
            }
            Message::BackupCallDone(result) => self.handle_backup_call_done(result),
            Message::BackupPasswordLoaded(result) => self.handle_backup_password_loaded(result),
            Message::AgentLinksLoaded(links) => {
                self.settings.agent_links = links;
                self.migrate_agent_accesses()
            }
            Message::AgentConnected(agent, result) => self.handle_agent_connected(agent, result),
            Message::AgentRestarted(agent, result) => self.handle_agent_restarted(agent, result),
            Message::RulesAnswered(op, result) => self.handle_rules_answered(op, result),
            Message::AgentsAnswered(op, seq, result) => {
                self.handle_agents_answered(op, seq, result)
            }
            Message::SubscriptionsLoaded(result) => {
                self.handle_subscriptions_loaded(result);
                Task::none()
            }
            Message::AttachmentDragReady(key, result) => {
                self.handle_attachment_drag_ready(key, result)
            }
            Message::AttachmentSaveFolderRemembered(key, folder) => {
                self.attachment_last_folders.remember(key, folder);
                Task::none()
            }
            // ServiceChildSpawned re-fires post-handshake on every
            // respawn cycle. The notification subscription is bound to
            // the same Arc<NotificationQueue> across respawns, so this
            // is informational - log a breadcrumb and move on.
            Message::ServiceChildSpawned(_) => {
                log::debug!("ReadyApp observed post-handshake respawn event");
                Task::none()
            }
            // ServiceBootReady re-fires after every successful respawn
            // handshake (Phase 1.5 scope item 14). Phase 2 scope item 11
            // / 18d: this is the trigger for `action.job_status`
            // reconciliation - any plan stuck in `AckUnknown` since the
            // last incarnation needs to resolve before the UI dispatches
            // any new action against the same accounts.
            Message::ServiceBootReady(_response) => {
                log::debug!("ReadyApp observed post-handshake respawn event");
                // Phase 7-6: catch-up kick for cached-but-unindexed
                // attachments left over from a prior Service crash
                // mid-extraction. Idempotent on repeat (the SELECT
                // returns 0 rows after the first kick drains the
                // backlog).
                Task::batch(vec![
                    self.kickoff_post_respawn_reconcile(),
                    self.kick_extract_backfill(),
                ])
            }
            // ServiceBootFailed reaching ReadyApp means a respawn attempt
            // failed (e.g., the new Service exited with a deterministic
            // BootExitCode, or the new boot.ready handshake itself errored).
            // Phase 1.5 surfaces this as a fatal error and exits cleanly,
            // identical to the boot-time path; Phase 8's UI status indicator
            // will replace the iced::exit() with an in-app banner.
            Message::ServiceBootFailed(reason) => {
                let _ = crate::service_client::surface_terminal_failure(&reason);
                iced::exit()
            }
            // Phase 8-1: store the latest health and let the status-bar
            // component render. PersistentlyFailing is an authoritative
            // "Service is gone, take action" surface; the rest are
            // transient transition markers (Booting / Respawning) that
            // resolve back to Healthy on the next successful BootReady.
            Message::ServiceHealthChanged(health) => {
                log::info!("service health: {health:?}");
                if matches!(
                    health,
                    crate::service_client::ServiceHealth::PersistentlyFailing { .. }
                ) {
                    for account in &self.sidebar.accounts {
                        if account.is_active && !account.is_deleting {
                            self.status_bar.set_mail_health(
                                &account.id,
                                service_api::MailSyncState::Interrupted,
                            );
                        }
                    }
                    self.refresh_account_marks();
                }
                self.service_health = health;
                Task::none()
            }
            // Phase 8-1: async store-init completion. UI surfaces that
            // depend on a store render "loading..." until these arms
            // populate the corresponding `Option<...>` field.
            Message::BodyStoreReady(Ok(store)) => {
                self.body_store = Some(store);
                self.reload_open_thread()
            }
            Message::BodyStoreReady(Err(e)) => {
                log::error!("body store async init failed: {e}");
                Task::none()
            }
            Message::InlineImageStoreReady(Ok(store)) => {
                self.inline_image_store = Some(store);
                self.reload_open_thread()
            }
            Message::InlineImageStoreReady(Err(e)) => {
                log::error!("inline image store async init failed: {e}");
                Task::none()
            }
            Message::SearchStateReady(Ok(state)) => {
                self.search_state = Some(state);
                self.search_state_pending = false;
                if let Some(pending) = self.pending_search.take() {
                    self.dispatch_resolved_search(pending)
                } else {
                    Task::none()
                }
            }
            Message::SearchStateReady(Err(e)) => {
                log::error!("search state async init failed: {e}");
                self.search_state_pending = false;
                // Init failed; search_state stays None and the dispatch
                // will fall through to the SQL LIKE fallback (today's
                // behaviour for the init-failure tail). The pending intent,
                // if any, is replayed so the user gets *something* back
                // rather than a stuck-pending state.
                if let Some(pending) = self.pending_search.take() {
                    self.dispatch_resolved_search(pending)
                } else {
                    Task::none()
                }
            }
            Message::ServiceNotification(notification) => {
                // Drop notifications from a dying-but-still-flushing reader
                // after a respawn (item 15 of phase-1.5-plan.md). The
                // generation check applies to every variant; per-variant
                // dispatch happens after the gen-filter.
                let current_gen = self
                    .service_client
                    .as_ref()
                    .map(|c| c.current_generation())
                    .unwrap_or(0);
                if !crate::service_client::notification_should_dispatch(&notification, current_gen)
                {
                    return Task::none();
                }
                match notification {
                    service_api::Notification::OperationOutcome(outcome) => {
                        self.handle_notification_operation_outcome(outcome)
                    }
                    service_api::Notification::ActionCompleted(completion) => {
                        self.handle_notification_action_completed(&completion)
                    }
                    service_api::Notification::SyncProgress(_)
                    | service_api::Notification::BootProgress(_) => {
                        // BootProgress is uninteresting post-Ready;
                        // SyncProgress is a Phase 3 surface (no UI
                        // consumer wired yet).
                        log::debug!("Service notification: {}", notification.method_name());
                        Task::none()
                    }
                    service_api::Notification::SyncCompleted(_) => {
                        // Phase 3 task 14: SyncCompleted is consumed
                        // inside `ServiceClient::route_sync_completed`
                        // before the reader task enqueues. Reaching
                        // this arm means the routing was bypassed
                        // (test path that bumps the queue directly,
                        // or a stale notification past respawn) - drop
                        // with a debug log.
                        log::debug!(
                            "SyncCompleted reached update arm; routing already consumed it",
                        );
                        Task::none()
                    }
                    service_api::Notification::AccountPaused(paused) => {
                        let email = self.email_for_account(&paused.account_id);
                        let kind = match paused.reason {
                            service_api::SyncPauseReason::NeedsReauth => {
                                ui::status_bar::WarningKind::TokenExpiry
                            }
                            // Automatic retries may be caused by connectivity. The
                            // delivery monitor confirms isolated failures separately.
                            service_api::SyncPauseReason::NeedsAttention
                                if paused.retry_exhausted =>
                            {
                                return Task::none();
                            }
                            service_api::SyncPauseReason::NeedsAttention => {
                                ui::status_bar::WarningKind::Paused
                            }
                        };
                        self.status_bar.set_warning(ui::status_bar::AccountWarning {
                            account_id: paused.account_id,
                            email,
                            kind,
                        });
                        self.refresh_account_marks();
                        Task::none()
                    }
                    service_api::Notification::NetworkStatus(status) => {
                        let reconnect = self.status_bar.disconnected && !status.disconnected;
                        self.status_bar.set_disconnected(status.disconnected);
                        self.refresh_account_marks();
                        if reconnect {
                            self.sync_all_accounts()
                        } else {
                            Task::none()
                        }
                    }
                    service_api::Notification::MailSyncHealth(health) => {
                        self.status_bar
                            .set_mail_health(&health.account_id, health.state);
                        self.refresh_account_marks();
                        Task::none()
                    }
                    service_api::Notification::SubscriptionState(state) => {
                        log::info!(
                            "subscription of {}: at_risk={} state={}",
                            state.account_id,
                            state.at_risk,
                            state.state
                        );
                        let email = self.email_for_account(&state.account_id);
                        self.status_bar.set_subscription_state(&state, email);
                        self.refresh_account_marks();
                        Task::none()
                    }
                    service_api::Notification::MailboxChanged(changed) => {
                        self.pending_mailbox_reload = Some(std::time::Instant::now());
                        self.look_for_new_mail(Some(&changed.account_id))
                    }
                    service_api::Notification::IndexCommitted(_) => {
                        // Phase 3 task 17: stamp the pending reload
                        // deadline; the 200 ms `ReaderReloadTick`
                        // handler calls `reader.reload()` once the
                        // stamp has aged past one tick. Debounces a
                        // commit storm under heavy initial sync.
                        self.pending_reader_reload = Some(std::time::Instant::now());
                        Task::none()
                    }
                    service_api::Notification::PushEvent(event) => {
                        // Phase 4 task 8 + review-pass: stamp the
                        // most-recent-push timestamp and fire a
                        // rate-limited "New mail in <email>"
                        // confirmation. The Service has already kicked
                        // sync by the time we get here; this arm is
                        // purely UI.
                        let label = self.email_for_account(&event.account_id);
                        self.status_bar.record_push_event(event.account_id, &label);
                        Task::none()
                    }
                    service_api::Notification::CalendarRunCompleted(_) => {
                        // Phase 5: CalendarRunCompleted is consumed inside
                        // ServiceClient (per-run_id awaiters) before the
                        // reader task enqueues - mirrors SyncCompleted's
                        // routing. Reaching this arm means the routing was
                        // bypassed (test path or a stale notification past
                        // respawn); drop with a debug log.
                        log::debug!(
                            "CalendarRunCompleted reached update arm; routing already consumed it",
                        );
                        Task::none()
                    }
                    service_api::Notification::CalendarChanged(_) => {
                        // Phase 5 task 11: stamp the pending reload deadline.
                        // The 250 ms `CalendarReloadTick` handler calls
                        // `reload_calendar_events()` once the stamp has aged
                        // past one tick. Debounces a kick batch's worth of
                        // CalendarChanged notifications into a single reload.
                        self.pending_calendar_reload = Some(std::time::Instant::now());
                        Task::none()
                    }
                    service_api::Notification::CalendarOperationOutcome(_) => {
                        // Phase 6c-9: per-op outcomes are advisory in
                        // the 1:1-plan world. The completion frame
                        // (CalendarActionCompleted) is what the UI
                        // awaits via `pending_calendar_actions`.
                        // Phase 6d may grow a per-op consumer if
                        // N-op plans land.
                        Task::none()
                    }
                    service_api::Notification::CalendarActionCompleted(_) => {
                        // Phase 6c-9: consumed inside
                        // `ServiceClient::route_calendar_action_completed`
                        // before the reader task enqueues. Reaching this
                        // arm means routing was bypassed (test path or a
                        // stale notification past respawn) - drop with
                        // a debug log.
                        log::debug!(
                            "CalendarActionCompleted reached update arm; routing already \
                             consumed it",
                        );
                        Task::none()
                    }
                    service_api::Notification::ExtractProgress(p) => {
                        log::debug!(
                            "extract progress: remaining={}, indexed_in_session={}",
                            p.remaining,
                            p.indexed_in_session,
                        );
                        Task::none()
                    }
                    service_api::Notification::ExtractCompleted(c) => {
                        log::info!(
                            "extract completed: indexed={}, skipped={}, failed={}",
                            c.indexed,
                            c.skipped,
                            c.failed,
                        );
                        Task::none()
                    }
                    service_api::Notification::PrefetchProgress(p) => {
                        log::debug!(
                            "prefetch progress: remaining={}, fetched_in_session={}",
                            p.remaining,
                            p.fetched_in_session,
                        );
                        Task::none()
                    }
                    service_api::Notification::PrefetchCompleted(c) => {
                        log::info!(
                            "prefetch completed: fetched={}, skipped={}, failed={}",
                            c.fetched,
                            c.skipped,
                            c.failed,
                        );
                        Task::none()
                    }
                    service_api::Notification::EvictionCompleted(c) => {
                        log::info!(
                            "eviction completed: trigger={}, tombstoned={}, pages={}, superseded={}",
                            c.trigger,
                            c.blobs_tombstoned,
                            c.pages_walked,
                            c.superseded,
                        );
                        Task::none()
                    }
                    service_api::Notification::GcCompleted(c) => {
                        log::info!(
                            "gc completed: trigger={}, packs_compacted={}, blobs_dropped={}, bytes_reclaimed={}",
                            c.trigger,
                            c.packs_compacted,
                            c.blobs_dropped,
                            c.bytes_reclaimed,
                        );
                        Task::none()
                    }
                    service_api::Notification::IndexRebuildProgress(p) => {
                        log::debug!(
                            "index rebuild {}: {}/{}",
                            p.rebuild_id,
                            p.processed,
                            p.total,
                        );
                        // Phase 8-4: store the latest progress for the
                        // status-bar component. The component renders a
                        // small banner when this is `Some`; cleared on
                        // IndexRebuildCompleted.
                        self.index_rebuild_progress = Some(crate::app::RebuildProgressState {
                            rebuild_id: p.rebuild_id,
                            processed: p.processed,
                            total: p.total,
                        });
                        Task::none()
                    }
                    service_api::Notification::IndexRebuildCompleted(c) => {
                        log::info!("index rebuild {} completed", c.rebuild_id);
                        // Phase 8-4: clear the progress state and
                        // re-init `SearchReadState` so the new index
                        // is reachable in-session. Without the
                        // re-init the UI keeps the stale reader
                        // handle until the next launch.
                        self.index_rebuild_progress = None;
                        let data_dir = match crate::APP_DATA_DIR.get() {
                            Some(d) => d.clone(),
                            None => return Task::none(),
                        };
                        Task::perform(
                            async move {
                                tokio::task::spawn_blocking(move || {
                                    rtsk::search::SearchReadState::init(&data_dir).map(Arc::new)
                                })
                                .await
                                .map_err(|e| format!("search re-init join: {e}"))?
                            },
                            Message::SearchStateReady,
                        )
                    }
                    service_api::Notification::AgentApprovalPending(pending) => {
                        self.handle_agent_approval_pending(&pending)
                    }
                }
            }
            Message::ActionDispatched { plan_id, outcome } => {
                self.handle_action_dispatched(plan_id, outcome)
            }
            Message::JobStatusResolved { plan_id, result } => {
                self.handle_job_status_resolved(plan_id, result)
            }
            Message::ServiceShutdownComplete(result) => {
                if let Err(error) = result {
                    log::warn!("Service shutdown failed: {error}");
                }
                iced::exit()
            }
            Message::AccountResyncComplete(result) => {
                let confirmation = match result {
                    Ok(()) => t!("settings.accounts.resync_running").into_owned(),
                    Err(error) => {
                        log::warn!("Account resync failed: {error}");
                        t!("settings.accounts.resync_failed", error = error).into_owned()
                    }
                };
                self.status_bar.show_confirmation(confirmation);
                self.refresh_managed_accounts()
            }
            Message::ManagedAccountsRefreshed(Ok(accounts)) => {
                self.handle_managed_accounts_refreshed(&accounts);
                Task::none()
            }
            Message::ManagedAccountsRefreshed(Err(e)) => {
                log::warn!("Refreshing the settings account list failed: {e}");
                Task::none()
            }

            // Command system
            Message::KeyEvent(msg) => self.handle_key_event(msg),
            Message::ExecuteCommand(id) => self.handle_execute_command(id),
            Message::ExecuteParameterized(id, args) => self.handle_execute_parameterized(id, args),
            Message::NavigateTo(target) => self.handle_navigate_to(target),
            Message::Escape if self.side_panel.library_open => {
                self.handle_side_panel(ui::side_panel::SidePanelMessage::BackToMail)
            }
            Message::Escape => {
                // Route calendar Escape through the calendar's own handlers
                // so workflow-aware behavior runs - importantly, Escape from
                // the editor's ConfirmDiscard returns to the editor with
                // the draft intact instead of nuking workflow back to Idle.
                if self.calendar.active_popover.is_some() {
                    return self.update(Message::Calendar(Box::new(
                        crate::ui::calendar::CalendarMessage::ClosePopover,
                    )));
                }
                if self.calendar.active_modal.is_some() {
                    return self.update(Message::Calendar(Box::new(
                        crate::ui::calendar::CalendarMessage::CloseModal,
                    )));
                }
                if !matches!(
                    self.calendar.workflow,
                    crate::ui::calendar::CalendarWorkflow::Idle
                ) {
                    // Workflow is non-Idle but no surface is showing -
                    // fall back to the blunt reset rather than stranding
                    // an unreachable workflow state.
                    self.calendar.workflow = crate::ui::calendar::CalendarWorkflow::Idle;
                    self.calendar.sync_surfaces();
                    return Task::none();
                }
                if self.show_settings {
                    self.close_settings();
                    return Task::none();
                }
                if !self.search_query.text().is_empty()
                    || self.search_sender.is_some()
                    || self.sidebar.active_pinned_search.is_some()
                {
                    return self.update(Message::SearchClear);
                }
                Task::none()
            }
            Message::EmailAction(action) => self.handle_email_action(action),
            Message::ConfirmPermanentDelete => self.confirm_permanent_delete(),
            Message::FolderDialog(msg) => self.handle_folder_dialog(msg),
            Message::CommitmentDialog(msg) => self.handle_commitment_dialog(msg),
            Message::OpenCommitments => {
                self.side_panel.library_open = false;
                self.open_commitments()
            }
            Message::CommitmentList(msg) => self.handle_commitment_list(msg),
            Message::RecipientsDialog(msg) => {
                use crate::ui::recipients::RecipientsMessage;
                match msg {
                    RecipientsMessage::Query(query) => {
                        if let Some(dialog) = self.recipients_dialog.as_mut() {
                            dialog.set_query(query);
                        }
                    }
                    RecipientsMessage::Write(address) => {
                        self.recipients_dialog = None;
                        return self.open_new_message_to(address);
                    }
                    RecipientsMessage::Close => self.recipients_dialog = None,
                }
                Task::none()
            }
            Message::MoveMenu(msg) => self.handle_move_menu(msg),
            Message::CategoryMenu(msg) => self.handle_category_menu(msg),
            Message::ThreadDrag(msg) => self.handle_thread_drag(msg),
            Message::CrossAccountCopied(result) => self.handle_cross_account_copied(result),
            Message::SearchSuggest(msg) => self.handle_search_suggest(msg),
            Message::FolderMarkedRead(result) => self.finish_folder_mark_read(result),
            Message::Toolbar(msg) => self.handle_toolbar(msg),
            Message::SearchScope(msg) => self.handle_search_scope(msg),
            Message::CancelPermanentDelete => {
                self.pending_permanent_delete = None;
                Task::none()
            }
            Message::ActionCompleted {
                ref plan,
                ref outcomes,
            } => self.handle_action_completed(plan, outcomes),
            Message::SendCompleted {
                window_id,
                ref outcome,
            } => self.handle_send_completed(window_id, outcome),
            Message::LocalScheduleAccepted(send_id) => {
                let Some(crate::handlers::pop_out::SendOrigin::Window(id)) =
                    self.in_flight_sends.remove(&send_id)
                else {
                    return Task::none();
                };
                Task::batch([
                    self.finish_send(
                        crate::handlers::pop_out::SendOrigin::Window(id),
                        &service_api::actions::ActionOutcome::Success,
                    ),
                    self.refresh_outbox(),
                ])
            }
            Message::SendDispatchFailed {
                send_id,
                error,
                uncertain,
            } => self.handle_send_dispatch_failed(send_id, &error, uncertain),
            Message::DelayedSendDue(send_id) => self.dispatch_delayed_send(send_id),
            Message::UnsubscribeFinished {
                account_id,
                message_id,
                result,
            } => self.handle_unsubscribe_finished(&account_id, &message_id, result),
            Message::NewMailLoaded(result) => self.handle_new_mail_loaded(result),
            Message::DesktopNotificationClicked(identifier) => {
                match crate::desktop_notifications::copied_code(&identifier) {
                    Some(code) => iced::clipboard::write(code.to_owned()).discard(),
                    None => self.open_notified_thread(&identifier),
                }
            }
            Message::ComposeAction(ref action) => self.handle_compose_action(action),
            Message::TaskAction(_action) => Task::none(),
            Message::SetTheme(theme) => {
                self.settings.set_theme(theme);
                Task::none()
            }
            Message::ToggleSidebar => Task::none(),
            Message::FocusSearch => self.update(Message::FocusSearchBar),
            Message::ShowHelp => self.open_settings(crate::ui::settings::Tab::Shortcuts),
            Message::ShowTranslator => self.open_settings(crate::ui::settings::Tab::Translator),
            Message::InstallFonts(origin) => {
                Task::perform(crate::font_install::pick_and_install(), move |outcome| {
                    Message::FontsInstalled(origin, outcome)
                })
            }
            Message::FontsInstalled(origin, outcome) => {
                self.handle_fonts_installed(origin, outcome)
            }
            Message::FontsLoaded(origin, count, errors) => {
                self.handle_fonts_loaded(origin, count, errors);
                Task::none()
            }
            Message::OpenFontManager(origin) => Task::perform(
                crate::font_install::open_font_manager(),
                move |result| match result {
                    Ok(()) => Message::Noop,
                    Err(error) => Message::FontManagerFailed(origin, error),
                },
            ),
            Message::FontManagerFailed(origin, error) => {
                self.show_font_feedback(origin, error);
                Task::none()
            }
            Message::SyncCurrentFolder => {
                // Manual "sync now" bypasses staleness gates: explicit
                // request fan-out for both email and calendar.
                Task::batch([self.sync_all_accounts(), self.calendar_sync_all_accounts()])
            }
            Message::SyncTick => {
                // Phase 5 task 10 + Phase 6a + 6b: SyncTick collapses to
                // five notifications + one request fan-out. Calendar,
                // GAL, pinned-search expiry, and attachment-cache
                // eviction all relocated Service-side; the UI's only
                // role is to fire the cadence. Service-side staleness
                // gates (calendar: 1h per-account last_completed; GAL:
                // 24h cache check; pinned-search: 14-day creation age;
                // attachment eviction: 200 MB per-kick reclaim cap)
                // keep the actual work bounded.
                let sync_task = self.sync_all_accounts();
                let pending_task = self.process_pending_ops();
                let gal_task = self.kick_gal_refresh();
                let cal_task = self.kick_calendar_sync();
                let pinned_task = self.kick_pinned_search_expire();
                let attachment_task = self.kick_attachment_eviction();
                Task::batch([
                    sync_task,
                    pending_task,
                    gal_task,
                    cal_task,
                    pinned_task,
                    attachment_task,
                ])
            }
            Message::SyncComplete(account_id, result) => {
                // Phase 3 task 15: per-account "already-in-flight" gating
                // moved Service-side (`SyncRuntime` keys runs by
                // `SyncRunId`); no UI-side handle to free here.
                // If the account was deleted while sync was in-flight, drop
                // the result silently. The status-bar warning, navigation
                // reload, and chat-view refresh below all assume the account
                // still exists.
                if !self.sidebar.accounts.iter().any(|a| a.id == account_id) {
                    log::debug!("Dropping sync result for unknown/deleted account {account_id}");
                    return Task::none();
                }
                match result {
                    Err(ref e) => {
                        log::error!("Sync failed for {account_id}: {e}");
                        if let Some(kind) = ui::status_bar::WarningKind::from_sync_failure(e) {
                            self.status_bar.set_warning(ui::status_bar::AccountWarning {
                                account_id: account_id.clone(),
                                email: self.email_for_account(&account_id),
                                kind,
                            });
                        }
                    }
                    Ok(()) => {
                        self.status_bar.finish_run(&account_id);
                    }
                }
                self.refresh_account_marks();
                // Reload navigation + threads (or chat timeline) to reflect sync changes
                if let Some(email) = self.active_chat.clone() {
                    return self.enter_chat_view(&email);
                }
                let _ = self.nav_generation.next();
                let nav_task = self.reload_after_server_change();
                let auto_reply_task = self.check_auto_reply_status();
                let domains_task = self.check_domains_when_due();
                Task::batch([nav_task, auto_reply_task, domains_task])
            }
            Message::SetReadingPanePosition(_pos) => Task::none(),
            Message::Palette(msg) => self.handle_palette(msg),

            // Search - delegated to handlers/search.rs
            Message::SearchQueryChanged(query) => self.handle_search_query_changed(query),
            Message::SearchExecute => self.handle_search_execute(),
            Message::SearchCompleted(result) => self.handle_search_completed(result),
            Message::ServerSearchDone(key, result) => self.handle_server_search_done(&key, result),
            Message::SearchClear => self.handle_search_clear(),
            Message::FocusSearchBar => self.handle_focus_search_bar(),
            Message::SearchBlur => {
                self.close_search_menus();
                // Focus a non-existent widget to remove focus from the search bar.
                // iced ignores focus operations on unknown IDs, but the act of
                // issuing any focus operation clears the current focus.
                iced::widget::operation::focus::<Message>("blur-sink".to_string())
            }

            Message::SearchHistoryLoaded(Ok(queries)) => {
                self.search_history = queries;
                Task::none()
            }
            Message::SearchHistoryLoaded(Err(_)) => Task::none(),

            // Pinned searches - delegated to handlers/search.rs
            Message::PinnedSearchesLoaded(result) => self.handle_pinned_searches_loaded(result),
            Message::SelectPinnedSearch(id) => self.handle_select_pinned_search(id),
            Message::DismissPinnedSearch(id) => self.handle_dismiss_pinned_search(id),
            Message::PinnedSearchDeleteAck(id, result) => {
                self.handle_pinned_search_dismissed(id, result)
            }
            Message::PinnedSearchCreateOrUpdateAck(completion, result)
            | Message::PinnedSearchUpdateAck(completion, result) => {
                // Both IPCs share the post-persist UI behavior (reload
                // sidebar, surface error in status). Wire-level
                // distinction is preserved via the variant; behavioural
                // divergence is a one-line edit if it ever lands.
                self.handle_pinned_search_persisted(completion, result)
            }
            Message::PinnedSearchDeleteAllAck(result) => {
                if let Err(e) = result {
                    log::error!("Failed to clear pinned searches: {e}");
                }
                Task::none()
            }
            Message::RefreshPinnedSearch(id) => self.handle_refresh_pinned_search(id),
            Message::SearchHere(prefix) => self.handle_search_here(prefix),
            Message::SaveAsSmartFolder(name) => self.handle_save_as_smart_folder(name),
            Message::SmartFolderCreateAck(result) => self.handle_smart_folder_saved(result),

            // Calendar - delegated to handlers/calendar.rs
            Message::Calendar(cal_msg) => self.handle_calendar(*cal_msg),
            Message::DragMainWindow => iced::window::drag(self.main_window_id),
            Message::ToggleMaximizeMainWindow => iced::window::toggle_maximize(self.main_window_id),
            Message::ToggleAppMode => {
                // If calendar is popped out, focus the pop-out instead of toggling
                if self.app_mode == AppMode::Mail
                    && let Some(win_id) = self.calendar_pop_out_id()
                {
                    return iced::window::gain_focus(win_id);
                }
                let target = match self.app_mode {
                    AppMode::Mail => AppMode::Calendar,
                    AppMode::Calendar => AppMode::Mail,
                };
                self.update(Message::SetAppMode(target))
            }
            Message::SetAppMode(mode) => {
                if mode == AppMode::Mail {
                    self.side_panel.active_reader = None;
                }
                self.side_panel.tab_menu = false;
                self.side_panel.studio.open = false;
                self.side_panel.library_open = false;
                // If switching to calendar while it's popped out, focus the pop-out
                if mode == AppMode::Calendar
                    && let Some(win_id) = self.calendar_pop_out_id()
                {
                    return iced::window::gain_focus(win_id);
                }
                if mode == AppMode::Calendar {
                    self.side_panel.calendar_tab = true;
                }
                if self.show_settings {
                    self.close_settings();
                }
                if self.app_mode == mode {
                    return Task::none();
                }
                self.app_mode = mode;
                // An event glance belongs to the view it was opened from.
                if matches!(
                    self.calendar.workflow,
                    CalendarWorkflow::ViewingEvent { .. }
                ) {
                    self.calendar.workflow = CalendarWorkflow::Idle;
                    self.calendar.sync_surfaces();
                }
                if self.app_mode == AppMode::Calendar {
                    return self.reload_calendar_events();
                }
                Task::none()
            }
            Message::SetCalendarView(view) => {
                // Route to pop-out if calendar is popped out
                if let Some(win_id) = self.calendar_pop_out_id() {
                    return iced::window::gain_focus(win_id);
                }
                if self.app_mode != AppMode::Calendar {
                    self.app_mode = AppMode::Calendar;
                }
                self.update(Message::Calendar(Box::new(CalendarMessage::SetView(view))))
            }
            Message::CalendarToday => {
                // Route to pop-out if calendar is popped out
                if let Some(win_id) = self.calendar_pop_out_id() {
                    return iced::window::gain_focus(win_id);
                }
                self.update(Message::Calendar(Box::new(CalendarMessage::Today)))
            }
            Message::CalendarSyncComplete => self.reload_calendar_events(),

            // Account management
            Message::AddAccount(msg) => self.handle_add_account(msg),
            Message::AccountDeleted(Ok(())) | Message::AccountUpdated(Ok(())) => {
                // Reload accounts after delete or update
                let db = Arc::clone(&self.db);
                let load_gen = self.nav_generation.next();
                Task::perform(
                    async move { (load_gen, crate::helpers::load_accounts(db).await) },
                    |(g, result)| Message::AccountsLoaded(g, result),
                )
            }
            Message::AccountDeleted(Err(e)) => {
                log::error!("Failed to delete account: {e}");
                Task::none()
            }
            Message::AccountUpdated(Err(e)) => {
                log::error!("Failed to update account: {e}");
                Task::none()
            }
            Message::OpenAddAccount => {
                let used_colors = self
                    .sidebar
                    .accounts
                    .iter()
                    .filter_map(|a| a.account_color.clone())
                    .collect();
                self.add_account_wizard = Some(AddAccountWizard::new_add_account(
                    used_colors,
                    Arc::clone(&self.db),
                    self.service_client.clone(),
                ));
                Task::none()
            }
            Message::ReloadSignatures => {
                handlers::signatures::load_signatures_async(&self.db).map(Message::SignatureOp)
            }
            Message::SignatureOp(result) => self.handle_signature_op(result),
            Message::LabelOp(op) => self.handle_label_op(op),

            // Pop-out windows - delegated to handlers/pop_out.rs
            Message::PopOut(window_id, pop_out_msg) => {
                self.handle_pop_out_message(window_id, pop_out_msg)
            }
            Message::OpenMessageView(message_index) => self.open_message_view_window(message_index),
            Message::ComposeDraftTick => self.auto_save_compose_drafts(),
            Message::LocalDraftLoaded(g, _) if !self.thread_generation.is_current(g) => {
                Task::none()
            }
            Message::LocalDraftLoaded(_, result) => self.draft_ready(result),
            Message::DraftsSavedInService(result) => {
                // The Service announces the change itself; on failure the
                // next boot replays the WAL.
                if let Err(error) = result {
                    log::warn!("Saving drafts in the Service failed: {error}");
                }
                Task::none()
            }
            Message::DraftDeleted(Ok(())) => self.reload_after_server_change(),
            Message::DraftDeleted(Err(error)) => {
                log::error!("Deleting a draft failed: {error}");
                // Which deletion failed is not known here: show them all
                // again, the reload drops the ones that did go.
                self.deleting_drafts.clear();
                self.status = t!("main.drafts.delete_failed", error = error).into_owned();
                self.reload_after_server_change()
            }
            Message::QuotedOriginalLooked(lookup) => self.act_on_quoted_original(*lookup),

            // Thread detail via core (replaces separate messages/attachments loads)
            Message::ThreadDetailLoaded(g, _) if !self.thread_generation.is_current(g) => {
                Task::none()
            }
            Message::ThreadDetailLoaded(_, Ok(mut detail)) => {
                // A row of a person's mail stands for one message: show that
                // one, not the conversation with someone else's reply on top.
                let row = self
                    .thread_list
                    .selected_thread
                    .and_then(|index| self.thread_list.threads.get(index))
                    .filter(|row| {
                        row.id == detail.thread_id && row.account_id == detail.account_id
                    });
                let only = row.and_then(|row| row.message_id.as_deref());
                // A search result opens on the message it was found
                // through, wherever it sits in the conversation.
                let matched = row.and_then(|row| row.match_message_id.clone());
                if let Some(only) = only
                    && detail.messages.iter().any(|message| message.id == only)
                {
                    detail.messages.retain(|message| message.id == only);
                }
                let resumed = self.reading_offset_to_resume(&detail.account_id, &detail.thread_id);
                self.reading_pane.load_thread_detail(detail);
                // After a relaunch the conversation goes back to where it
                // was scrolled, rather than to the message a search found.
                let scroll = match (resumed, matched) {
                    (Some((offset, anchor)), _) => self
                        .reading_pane
                        .resume_at(offset, anchor)
                        .map(Message::ReadingPane),
                    (None, Some(message_id)) => self
                        .reading_pane
                        .open_on_match(&message_id)
                        .map(Message::ReadingPane),
                    (None, None) => Task::none(),
                };
                let invites = self.load_meeting_invites();
                Task::batch([scroll, invites, self.run_pending_row_action()])
            }
            Message::MeetingInviteResponded {
                message_id,
                notified,
                result,
            } => {
                let confirmation = match &result {
                    Ok(()) if notified => t!("main.status.invite_response_sent"),
                    Ok(()) => t!("main.status.invite_response_saved"),
                    Err(error) => t!("main.status.invite_response_failed", error = error),
                }
                .into_owned();
                self.status_bar.show_confirmation(confirmation);
                let succeeded = result.is_ok();
                self.reading_pane
                    .finish_invite_response(&message_id, result);
                if succeeded {
                    self.reload_calendar_events()
                } else {
                    Task::none()
                }
            }
            Message::ThreadDetailLoaded(_, Err(e)) => {
                log::error!("ThreadDetailLoaded error: {e}");
                self.status = format!("Thread detail error: {e}");
                Task::none()
            }

            // Chat timeline
            Message::ChatTimeline(msg) => {
                if let Some(ref mut timeline) = self.chat_timeline {
                    let (task, event) = timeline.update(msg);
                    let task = task.map(Message::ChatTimeline);
                    if let Some(event) = event {
                        return Task::batch([task, self.handle_chat_timeline_event(event)]);
                    }
                    return task;
                }
                Task::none()
            }
            Message::ChatTimelineLoaded(g, _) if !self.chat_generation.is_current(g) => {
                Task::none()
            }
            Message::ChatTimelineLoaded(_, Ok(messages)) => {
                self.handle_chat_timeline_loaded(messages)
            }
            Message::ChatTimelineLoaded(_, Err(e)) => {
                log::error!("ChatTimelineLoaded error: {e}");
                if let Some(ref mut tl) = self.chat_timeline {
                    tl.loading = false;
                }
                Task::none()
            }
            Message::ChatOlderLoaded(ref email, Ok(ref messages))
                if self
                    .chat_timeline
                    .as_ref()
                    .is_some_and(|t| t.contact_email == *email) =>
            {
                let msgs = messages.clone();
                self.handle_chat_older_loaded(msgs)
            }
            Message::ChatOlderLoaded(_, Ok(_)) => Task::none(), // stale - different chat
            Message::ChatOlderLoaded(_, Err(e)) => {
                log::error!("ChatOlderLoaded error: {e}");
                Task::none()
            }
            Message::MarkOpenedThreadRead {
                account_id,
                thread_id,
            } => self.finish_read_on_open(account_id, thread_id),
            Message::OpenedThreadReadMarked {
                account_id,
                thread_id,
            } => {
                if let Some(thread) = self
                    .thread_list
                    .threads
                    .iter_mut()
                    .find(|t| t.account_id == account_id && t.id == thread_id)
                {
                    thread.is_read = true;
                }
                let nav = self.nav_generation.next();
                self.fire_navigation_load(nav)
            }
            Message::ChatReadMarked => Task::none(),

            // Clear all pinned searches
            Message::ClearAllPinnedSearches => self.handle_clear_all_pinned_searches(),

            // Sync progress pipeline
            Message::SyncProgress(event) => {
                self.handle_sync_event(event);
                Task::none()
            }
            Message::Undo => {
                if let Some(entry) = self.undo_stack.pop() {
                    let task = self.dispatch_undo(&entry);
                    if entry.redo.redo.is_some() {
                        self.undo_stack.stash_undone(entry);
                    }
                    return task;
                }
                Task::none()
            }
            Message::Redo => self.redo_last_action(),
            Message::MeetingFromEmail => self.create_meeting_from_email(),
            Message::PrintMessage => self.print_open_message(),
            Message::UndoCompleted { desc, ref outcomes } => {
                if outcomes.is_empty() {
                    return Task::none();
                }
                let all_failed = outcomes
                    .iter()
                    .all(service_api::actions::ActionOutcome::is_failed);
                let any_failed = outcomes
                    .iter()
                    .any(service_api::actions::ActionOutcome::is_failed);
                if all_failed {
                    self.status_bar.show_confirmation(
                        t!("main.status.undo_failed", action = desc).into_owned(),
                    );
                } else if any_failed {
                    self.status_bar
                        .show_confirmation(t!("main.status.undo_partially_failed").into_owned());
                } else {
                    self.status_bar
                        .show_confirmation(t!("main.status.undone", action = desc).into_owned());
                }
                {
                    let token = self.nav_generation.next();
                    Task::batch([
                        self.fire_navigation_load(token),
                        self.load_threads_for_current_view(token),
                    ])
                }
            }
            Message::SharedMailboxesLoaded(Ok(mailboxes)) => {
                self.sidebar.shared_mailboxes = mailboxes;
                Task::none()
            }
            Message::SharedMailboxesLoaded(Err(e)) => {
                log::warn!("Failed to load shared mailboxes: {e}");
                Task::none()
            }
            Message::PinnedPublicFoldersLoaded(Ok(pins)) => {
                self.sidebar.pinned_public_folders = pins;
                Task::none()
            }
            Message::PinnedPublicFoldersLoaded(Err(e)) => {
                log::warn!("Failed to load pinned public folders: {e}");
                Task::none()
            }
            Message::SnoozeTick => self.handle_snooze_tick(),
            Message::SnoozeResurfaceComplete(result) => {
                self.handle_snooze_resurface_complete(result)
            }
            Message::ExtractBackfillTick => self.kick_extract_backfill(),
            Message::RebuildSearchIndex => self.dispatch_rebuild_search_index(),
            Message::RebuildSearchIndexDispatched(result) => {
                match result {
                    Ok(id) => log::info!("rebuild dispatched: {id}"),
                    Err(e) => log::warn!("rebuild dispatch failed: {e}"),
                }
                Task::none()
            }
            Message::ReaderReloadTick => {
                // Phase 3 task 17: debounced reader reload. Skip when
                // there is no pending stamp (idle) or when the stamp
                // was set within the last tick window (a fresh
                // IndexCommitted just landed; the next tick will run
                // the reload).
                let Some(stamp) = self.pending_reader_reload else {
                    return Task::none();
                };
                if stamp.elapsed() < std::time::Duration::from_millis(200) {
                    return Task::none();
                }
                if let Some(reader) = self.search_state.as_ref()
                    && let Err(e) = reader.reload()
                {
                    log::warn!("SearchReadState::reload failed: {e}");
                }
                self.pending_reader_reload = None;
                Task::none()
            }
            Message::CalendarReloadTick => {
                // Phase 5 task 11: debounced calendar reload. Skip when
                // there's no pending stamp (idle) or when the stamp was
                // set within the last tick window (a fresh CalendarChanged
                // just landed; the next tick will run the reload).
                let Some(stamp) = self.pending_calendar_reload else {
                    return Task::none();
                };
                if stamp.elapsed() < std::time::Duration::from_millis(250) {
                    return Task::none();
                }
                self.pending_calendar_reload = None;
                self.reload_calendar_events()
            }
            Message::FilesHovering(id, hovering) => self.handle_files_hovering(id, hovering),
            Message::FileDropped(id, path) => self.handle_file_dropped(id, path),
            Message::WindowFocused(id) => {
                self.focused_window = id;
                #[cfg(target_os = "macos")]
                if self.show_settings && id == self.main_window_id {
                    self.settings.default_mail.refresh();
                }
                if matches!(
                    self.pop_out_windows.get(&id),
                    Some(PopOutWindow::Compose(_))
                ) {
                    self.last_compose_window = Some(id);
                }
                let updater =
                    self.update(Message::Updater(crate::updater::UpdaterMessage::Check {
                        forced: false,
                    }));
                let restore = self.handle_app_foregrounded();
                Task::batch([updater, self.sync_on_window_focus(), restore])
            }
            Message::WindowClosed(id) => {
                if id != self.main_window_id {
                    self.pop_out_windows.remove(&id);
                }
                if id == self.main_window_id && self.pop_out_windows.is_empty() {
                    return self.schedule_background_trim();
                }
                Task::none()
            }
            Message::AppVisibilityChanged(visibility) => match visibility {
                crate::memory_trim::AppVisibility::Hidden => {
                    Task::batch([self.resume_send_clocks(), self.schedule_background_trim()])
                }
                crate::memory_trim::AppVisibility::Visible => self.handle_app_foregrounded(),
            },
            Message::BackgroundTrimElapsed => {
                self.background_trim_task = None;
                self.trim_app_caches();
                self.suspend_window_surfaces()
            }
            Message::SystemMemoryPressure => self.handle_system_memory_pressure(),
            Message::ContactPhotosReloaded => Task::none(),
            Message::ReadingPaneInlineImagesRestored {
                account_id,
                thread_id,
                images,
            } => self.handle_reading_pane_inline_images_restored(&account_id, &thread_id, images),
            Message::PopOutInlineImagesRestored { window_id, images } => {
                self.handle_pop_out_inline_images_restored(window_id, images)
            }
            #[cfg(target_os = "macos")]
            Message::MenuBar(id) => self.handle_menu_bar(&id),
            #[cfg(not(target_os = "macos"))]
            Message::MenuBar(_) => Task::none(),
            Message::MailboxReloadTick => {
                let Some(stamp) = self.pending_mailbox_reload else {
                    return Task::none();
                };
                if stamp.elapsed() < std::time::Duration::from_millis(250) {
                    return Task::none();
                }
                self.pending_mailbox_reload = None;
                self.reload_after_server_change()
            }
            Message::ModifiersChanged(modifiers) => {
                self.current_modifiers = modifiers;
                Task::none()
            }
            Message::AutoReplyChecked(active) => {
                self.status_bar.set_auto_reply_active(active);
                Task::none()
            }
            Message::BootstrapSnapshotsLoaded(result) => {
                self.handle_bootstrap_snapshots_loaded(result);
                self.look_for_new_mail(None)
            }
        }
    }
}

/// The smart folders and labels of the folder column, by name, in its
/// order: what the settings let the reader hide or show one by one.
fn sidebar_items(
    nav_state: &rtsk::db::queries_extra::navigation::NavigationState,
) -> Vec<(crate::sidebar_sections::HiddenItem, String)> {
    use crate::sidebar_sections::HiddenItem;
    use rtsk::db::queries_extra::navigation::FolderKind;
    nav_state
        .folders
        .iter()
        .filter_map(|folder| {
            let item = match folder.folder_kind {
                FolderKind::SmartFolder => HiddenItem::SmartFolder(folder.id.clone()),
                FolderKind::LabelGroup => HiddenItem::Label(folder.id.clone()),
                _ => return None,
            };
            Some((item, folder.name.clone()))
        })
        .collect()
}
