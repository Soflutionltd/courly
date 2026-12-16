use std::sync::Arc;

use iced::Task;

use crate::command_dispatch;
use crate::{APP_DATA_DIR, Message, ReadyApp};
use cmdk::{CommandArgs, CommandId, KeyBinding, OptionItem};
use rtsk::scope::ViewScope;
use rust_i18n::t;
use service_api::actions::{ActionOutcome, FolderId, LabelGroupId};

#[allow(dead_code)] // Keybinding override API; not yet wired into the settings UI.
impl ReadyApp {
    /// Save keybinding overrides to disk. Call this after any mutation
    /// to `self.binding_table` overrides (`set_override`, `unbind`,
    /// `remove_override`, `reset_all`).
    pub(crate) fn save_keybinding_overrides(&self) {
        let data_dir = APP_DATA_DIR.get().expect("APP_DATA_DIR not set");
        let path = data_dir.join("keybindings.json");
        if let Err(e) = self.binding_table.save_overrides(&path) {
            eprintln!("warning: failed to save keybinding overrides: {e}");
        }
    }

    /// Set a keybinding override and persist to disk.
    /// Returns `Err(conflicting_id)` if the binding conflicts.
    pub(crate) fn set_keybinding(
        &mut self,
        id: CommandId,
        binding: KeyBinding,
    ) -> Result<(), CommandId> {
        self.binding_table.set_override(id, binding)?;
        self.save_keybinding_overrides();
        Ok(())
    }

    /// Unbind a command (explicit, no fallback to default) and persist.
    pub(crate) fn unbind_keybinding(&mut self, id: CommandId) {
        self.binding_table.unbind(id);
        self.save_keybinding_overrides();
    }

    /// Remove a keybinding override (revert to default) and persist.
    pub(crate) fn remove_keybinding_override(&mut self, id: CommandId) {
        self.binding_table.remove_override(id);
        self.save_keybinding_overrides();
    }

    /// Reset all keybinding overrides to defaults and persist.
    pub(crate) fn reset_all_keybindings(&mut self) {
        self.binding_table.reset_all();
        self.save_keybinding_overrides();
    }

    pub(crate) fn handle_execute_command(&mut self, id: CommandId) -> Task<Message> {
        log::debug!("Executing command: {id:?}");
        self.registry.usage.record_usage(id);
        self.save_usage_counts();
        if id == CommandId::EmailMoveToFolder {
            return self.open_move_menu();
        }
        if id == CommandId::EmailAddLabel {
            return self.open_category_menu();
        }
        match command_dispatch::dispatch_command(id, self) {
            Some(msg) => self.update(msg),
            // A folder, label or date is needed first: ask in the palette.
            None if self
                .registry
                .get(id)
                .is_some_and(|desc| desc.input_schema.is_some()) =>
            {
                self.handle_palette(crate::ui::palette::PaletteMessage::OpenCommand(
                    id,
                    cmdk::CommandContext::default(),
                ))
            }
            None => Task::none(),
        }
    }

    pub(crate) fn handle_execute_parameterized(
        &mut self,
        id: CommandId,
        args: CommandArgs,
    ) -> Task<Message> {
        log::debug!("Executing parameterized command: {id:?}");
        self.registry.usage.record_usage(id);
        self.save_usage_counts();
        match command_dispatch::dispatch_parameterized(id, args) {
            Some(msg) => self.update(msg),
            None => Task::none(),
        }
    }

    /// Save usage counts to disk.
    fn save_usage_counts(&self) {
        let data_dir = APP_DATA_DIR.get().expect("APP_DATA_DIR not set");
        let path = data_dir.join("command_usage.json");
        let map = self.registry.usage.to_map();
        match serde_json::to_string(&map) {
            Ok(json) => {
                if let Err(e) = std::fs::write(&path, json) {
                    log::warn!("Failed to save usage counts: {e}");
                }
            }
            Err(e) => log::warn!("Failed to serialize usage counts: {e}"),
        }
    }

    pub(crate) fn handle_email_action(
        &mut self,
        intent: crate::action_resolve::MailActionIntent,
    ) -> Task<Message> {
        // Public folder items are not real threads - actions don't apply.
        if matches!(self.sidebar.selected_scope, ViewScope::PublicFolder { .. }) {
            return Task::none();
        }

        // Collect selected thread info. A draft not yet synced is no server
        // conversation: the action pipeline cannot delete it (the row came
        // back as a failed action), so a delete takes those out on its own.
        let deletes = matches!(
            intent,
            crate::action_resolve::MailActionIntent::Trash
                | crate::action_resolve::MailActionIntent::PermanentDelete
        );
        let mut local_drafts: Vec<(String, String)> = Vec::new();
        let mut scheduled_cancels: Vec<(String, String)> = Vec::new();
        let mut selected_threads: Vec<(String, String)> = Vec::new();
        // A list showing one row per message acts on the messages of the
        // rows selected: two rows of one conversation are one target with
        // those two messages.
        let mut messages = crate::action_resolve::MessageTargets::new();
        for thread in self
            .thread_list
            .selected_indices()
            .iter()
            .filter_map(|&i| self.thread_list.threads.get(i))
        {
            // A sent message still held is in no store an action could reach.
            if thread.is_held_send() {
                continue;
            }
            if deletes
                && let Some(handle_id) = thread.id.strip_prefix(types::outbox::SCHEDULED_ROW_PREFIX)
            {
                scheduled_cancels.push((thread.account_id.clone(), handle_id.to_string()));
                continue;
            }
            let key = (thread.account_id.clone(), thread.id.clone());
            if deletes && thread.is_local_draft {
                local_drafts.push(key);
                continue;
            }
            if let Some(message_id) = &thread.message_id {
                messages
                    .entry(key.clone())
                    .or_default()
                    .push(message_id.clone());
            }
            if !selected_threads.contains(&key) {
                selected_threads.push(key);
            }
        }
        // Advancing the selection usually saves the editor we leave. For a
        // server draft being trashed that would create a new local copy.
        // Match the source row, never the conversation a reply belongs to.
        let mut tasks = Vec::new();
        if deletes
            && self
                .sidebar
                .selection
                .folder_id_for_thread_query()
                .as_deref()
                == Some("DRAFT")
            && let Some(id) = self.inline_compose
            && let Some(crate::pop_out::PopOutWindow::Compose(compose)) =
                self.pop_out_windows.get(&id)
            && !compose.sending
            && let Some(source) = &compose.source_draft_thread
            && selected_threads.contains(source)
        {
            tasks.push(self.close_compose(id));
        }
        for (account_id, draft_id) in local_drafts {
            tasks.push(self.delete_local_draft(account_id, draft_id));
        }
        for (account_id, handle_id) in scheduled_cancels {
            if let Some(client) = self.service_client.clone() {
                tasks.push(Task::perform(
                    async move {
                        if let Err(e) = client.cancel_scheduled_send(account_id, handle_id).await {
                            log::warn!("Cancel scheduled send failed: {e}");
                        }
                    },
                    |()| Message::SnoozeTick,
                ));
            }
        }

        if selected_threads.is_empty() {
            return Task::batch(tasks);
        }

        // Deleting from the trash cannot be undone: ask first.
        if matches!(
            intent,
            crate::action_resolve::MailActionIntent::PermanentDelete
        ) {
            self.pending_permanent_delete = Some((selected_threads, messages));
            return Task::batch(tasks);
        }

        tasks.push(self.run_email_action(intent, &selected_threads, &messages, false));
        Task::batch(tasks)
    }

    /// Perform again the action undone last, on the threads it was given.
    pub(crate) fn redo_last_action(&mut self) -> Task<Message> {
        let Some(entry) = self.undo_stack.pop_undone() else {
            return Task::none();
        };
        let Some(redo) = entry.redo.redo else {
            return Task::none();
        };
        self.run_email_action(redo.intent, &redo.threads, &redo.messages, true)
    }

    /// Delete a draft not yet synced. Its row goes at the click; the store
    /// and the server copy follow in the background.
    pub(crate) fn delete_local_draft(
        &mut self,
        account_id: String,
        draft_id: String,
    ) -> Task<Message> {
        // A compose open on the draft goes with it, unsaved: left open in the
        // reading pane, it kept showing the draft after its row was gone,
        // and leaving it would have saved the draft back.
        let open_on_draft: Vec<iced::window::Id> = self
            .pop_out_windows
            .iter()
            .filter(|(_, window)| {
                matches!(window, crate::pop_out::PopOutWindow::Compose(compose)
                    if compose.draft_id == draft_id)
            })
            .map(|(&id, _)| id)
            .collect();
        let mut tasks: Vec<Task<Message>> = open_on_draft
            .into_iter()
            .map(|id| self.close_compose(id))
            .collect();
        tasks.push(self.hide_local_draft(account_id.clone(), draft_id.clone()));
        tasks.push(self.delete_draft(account_id, draft_id));
        Task::batch(tasks)
    }

    /// Take the row of a draft that is going, deleted or sent, out of the
    /// list, and keep it out across reloads until the Service has dropped
    /// it. When it was the row shown, the next one is shown in its place,
    /// as after any delete.
    pub(crate) fn hide_local_draft(
        &mut self,
        account_id: String,
        draft_id: String,
    ) -> Task<Message> {
        let key = (account_id, draft_id);
        let hidden = self.thread_list.hide_threads(std::slice::from_ref(&key));
        if !self.deleting_drafts.contains(&key) {
            self.deleting_drafts.push(key);
        }
        if hidden.held_selection {
            self.handle_thread_list(crate::ui::thread_list::ThreadListMessage::AutoAdvance)
        } else {
            Task::none()
        }
    }

    /// A list that comes in with nothing selected, a folder's or a search's,
    /// opens its top conversation, so the reading pane is never left empty
    /// (in Drafts, the top draft). A place being restored after a relaunch,
    /// a selection already made and a message being written in the reading
    /// pane are left alone.
    pub(crate) fn open_first_if_none(&mut self) -> Task<Message> {
        if self.thread_list.selection_count() > 0
            || self.resume_point.is_some()
            || self.inline_compose.is_some()
        {
            return Task::none();
        }
        self.handle_thread_list(crate::ui::thread_list::ThreadListMessage::SelectFirst)
    }

    /// Let a draft hidden by `hide_local_draft` show again: its send was
    /// taken back or failed, so it is still a draft. The next reload of the
    /// list brings its row back.
    pub(crate) fn show_local_draft_again(&mut self, account_id: &str, draft_id: &str) {
        self.deleting_drafts
            .retain(|(account, draft)| account != account_id || draft != draft_id);
    }

    pub(crate) fn confirm_permanent_delete(&mut self) -> Task<Message> {
        let Some((threads, messages)) = self.pending_permanent_delete.take() else {
            return Task::none();
        };
        self.run_email_action(
            crate::action_resolve::MailActionIntent::PermanentDelete,
            &threads,
            &messages,
            false,
        )
    }

    /// Resolve, plan and dispatch an intent on threads, or on the messages
    /// of them `messages` names. `redone` marks a replay by redo, which
    /// keeps the rest of the redo list.
    pub(crate) fn run_email_action(
        &mut self,
        intent: crate::action_resolve::MailActionIntent,
        selected_threads: &[(String, String)],
        messages: &crate::action_resolve::MessageTargets,
        redone: bool,
    ) -> Task<Message> {
        // ── Resolve → Plan → Dispatch ───────────────────────────
        use crate::action_resolve::{self as ar, OptimisticMutation, UiContext};
        let ui_ctx = UiContext {
            selection: self.sidebar.selection.clone(),
        };
        let redo = ar::RedoAction {
            intent: intent.clone(),
            threads: selected_threads.to_vec(),
            messages: messages.clone(),
        };
        let outcome = ar::resolve_intent(intent, &ui_ctx);

        let Some(mut plan) =
            ar::build_execution_plan(outcome, selected_threads, messages, &mut self.thread_list)
        else {
            // NoOp (Unsubscribe): no core operation, the open thread's
            // list headers say how to leave. The result toast comes from
            // `finish_unsubscribe` once it is actually done.
            return match self.reading_pane.unsubscribe_from_open_thread() {
                Some(event) => self.handle_reading_pane_event(event),
                // Already done or under way: its bar says so.
                None if self.reading_pane.offers_unsubscribe() => Task::none(),
                None => {
                    self.status_bar.show_confirmation(
                        t!("main.reading_pane.unsubscribe_unavailable").into_owned(),
                    );
                    Task::none()
                }
            };
        };

        // Star optimistic UI → sync reading pane
        if plan
            .optimistic
            .iter()
            .any(|m| matches!(m, OptimisticMutation::SetStarred { .. }))
        {
            for m in &plan.optimistic {
                if let OptimisticMutation::SetStarred {
                    account_id,
                    thread_id,
                    previous,
                } = m
                {
                    self.reading_pane
                        .update_star(account_id, thread_id, !previous);
                }
            }
        }

        plan.replay = if redone {
            ar::Replay::Redone(redo)
        } else {
            ar::Replay::Fresh(redo)
        };
        self.dispatch_plan_advancing(plan)
    }

    /// Dispatch, then move the selection on when the plan took the selected
    /// threads out of the list. Dispatching invalidates in-flight loads, so
    /// advancing first would drop the new selection's messages.
    pub(crate) fn dispatch_plan_advancing(
        &mut self,
        plan: crate::action_resolve::ActionExecutionPlan,
    ) -> Task<Message> {
        let held_selection = plan.hidden.held_selection;
        let dispatch = self.dispatch_plan(plan);
        let advance = if held_selection {
            self.handle_thread_list(crate::ui::thread_list::ThreadListMessage::AutoAdvance)
        } else {
            Task::none()
        };
        Task::batch([dispatch, advance])
    }

    /// Dispatch an execution plan via IPC to the Service-side action
    /// service. The Service journals the plan into `action_jobs` /
    /// `action_job_ops`, returns `ActionPlanAck`, then the worker
    /// drives execution and streams `OperationOutcome` /
    /// `ActionCompleted` notifications back. Notifications hit
    /// `Message::ServiceNotification` -> the per-plan outcomes
    /// accumulate in `ReadyApp.pending_action_plans`, and
    /// `Notification::ActionCompleted` fires `Message::ActionCompleted`
    /// so the existing `handle_action_completed` flow runs unchanged.
    ///
    /// Pre-dispatch:
    /// - Generation counters bump BEFORE the IPC call so a stale
    ///   `ThreadsLoaded` / `NavigationLoaded` landing during the
    ///   round-trip cannot overwrite the optimistic state.
    /// - The plan is stashed in `pending_action_plans` keyed by the
    ///   freshly-generated `PlanId` so notifications can find it.
    pub(crate) fn dispatch_plan(
        &mut self,
        plan: crate::action_resolve::ActionExecutionPlan,
    ) -> Task<Message> {
        self.dispatch_plan_with_undo(plan, None)
    }

    /// Variant of `dispatch_plan` that marks the plan as the inverse
    /// of a previously-completed action. The completion handler fires
    /// `Message::UndoCompleted` (toast + nav + thread-list reload)
    /// instead of `Message::ActionCompleted` (per-behavior
    /// post-success effects), preserving the pre-Phase-2 undo UX.
    pub(crate) fn dispatch_plan_with_undo(
        &mut self,
        plan: crate::action_resolve::ActionExecutionPlan,
        undo_description: Option<String>,
    ) -> Task<Message> {
        if plan.operations.is_empty() {
            return Task::none();
        }

        // Service rejects cross-account plans (one journal row =
        // one parent account_id; ops inherit it). When the user
        // selects threads from multiple accounts (typical from the
        // all-accounts unified view), split into one plan per
        // account before dispatch. Each split plan gets its own
        // plan_id, its own subset of operations, and its own subset
        // of optimistic mutations; behavior / compensation /
        // undo_description are shared. Each split's ActionCompleted
        // pushes its own undo-stack entry, so an N-account bulk
        // undo takes N Ctrl+Z presses; that's a minor UX wart and
        // beats the alternative (Service rejects, optimistic state
        // already applied, user lands in a confusing partial state).
        let mut accounts: std::collections::BTreeSet<&str> = std::collections::BTreeSet::new();
        for (account_id, _, _) in &plan.operations {
            accounts.insert(account_id.as_str());
        }
        if accounts.len() > 1 {
            return self.dispatch_plan_split_by_account(plan, undo_description.as_ref());
        }

        let Some(client) = self.service_client.as_ref().cloned() else {
            // Pre-Ready (no client) or Service crashed without respawn:
            // roll back optimistic state and surface a toast.
            self.rollback_optimistic(&plan.optimistic, &plan.messages);
            self.thread_list.restore_threads(&plan.hidden.threads);
            self.status_bar
                .show_confirmation(t!("main.action.unavailable_not_connected").into_owned());
            return Task::none();
        };

        // Client-side action throttle (Phase 2 plan scope item 12).
        // Absorbs fast double-clicks before they hit the wire. Entries
        // expire when `ActionCompleted` arrives, OR after 200 ms as the
        // safety valve for dropped notifications. Same target inside
        // the window -> drop and roll back optimistic state silently
        // (the user cannot perceive the difference between "the click
        // didn't take" and "the click took but is mid-IPC", and the
        // first click's outcome will land normally).
        let now = std::time::Instant::now();
        let throttle_window = std::time::Duration::from_millis(200);
        self.action_throttle
            .retain(|_, t| now.duration_since(*t) < throttle_window);
        let throttled = plan.operations.iter().any(|(account_id, thread_id, _)| {
            self.action_throttle
                .contains_key(&(account_id.clone(), thread_id.clone()))
        });
        if throttled {
            log::debug!(
                "dispatch_plan dropped: target inside 200ms throttle window (double-click absorbed)",
            );
            self.rollback_optimistic(&plan.optimistic, &plan.messages);
            self.thread_list.restore_threads(&plan.hidden.threads);
            return Task::none();
        }

        // Account-level reconciliation gate (Phase 2 plan scope item 14):
        // if any plan touching one of these accounts is in `AckUnknown`
        // state, dispatching now would let optimistic state pile on top
        // of unresolved state. Surface a toast and bail; the user can
        // retry once reconciliation finishes (the post-respawn
        // `action.job_status` round-trip resolves AckUnknown plans).
        let touched: std::collections::HashSet<&str> = plan
            .operations
            .iter()
            .map(|(account_id, _, _)| account_id.as_str())
            .collect();
        let blocking: Vec<service_api::PlanId> = self
            .pending_action_plans
            .iter()
            .filter(|(_, p)| matches!(p.state, crate::app::PlanState::AckUnknown))
            .filter(|(_, p)| {
                p.plan
                    .operations
                    .iter()
                    .any(|(acct, _, _)| touched.contains(acct.as_str()))
            })
            .map(|(id, _)| *id)
            .collect();
        if !blocking.is_empty() {
            log::warn!(
                "dispatch_plan blocked: {} plan(s) on these accounts pending reconciliation",
                blocking.len(),
            );
            self.rollback_optimistic(&plan.optimistic, &plan.messages);
            self.thread_list.restore_threads(&plan.hidden.threads);
            self.status_bar
                .show_confirmation(t!("main.action.deferred_reconciling").into_owned());
            return Task::none();
        }

        // Pre-dispatch invalidation - PRE-IPC, not post-completion.
        // Without these bumps, a stale ThreadsLoaded landing between
        // dispatch and OperationOutcome would overwrite the optimistic
        // update.
        let _ = self.nav_generation.next();
        let _ = self.thread_generation.next();

        // A new action on a thread, an undo included, decides where it goes
        // from here on: it is no longer kept out of the view it had left.
        self.recently_removed.retain(|removed| {
            !plan.operations.iter().any(|(account_id, thread_id, _)| {
                *account_id == removed.account_id && *thread_id == removed.thread_id
            })
        });

        // Mark each (account, thread) as recently dispatched so a
        // double-click within 200 ms is dropped at the throttle gate.
        for (account_id, thread_id, _) in &plan.operations {
            self.action_throttle
                .insert((account_id.clone(), thread_id.clone()), now);
        }

        let plan_id = service_api::PlanId::new_v7();
        let wire_plan = crate::action_wire::to_wire_plan(plan_id, &plan);
        self.pending_action_plans.insert(
            plan_id,
            crate::app::PendingActionPlan {
                plan,
                outcomes: Vec::new(),
                state: crate::app::PlanState::Pending,
                applied_outcomes: std::collections::HashSet::new(),
                undo_description,
            },
        );

        Task::perform(
            async move {
                let result = client.execute_plan(wire_plan).await;
                crate::service_client::classify_dispatch(result)
            },
            move |outcome| Message::ActionDispatched { plan_id, outcome },
        )
    }

    /// Split a multi-account plan into per-account sub-plans and
    /// dispatch each. Operations group by account_id; optimistic
    /// mutations partition the same way (each `OptimisticMutation`
    /// variant carries an `account_id`). `behavior`, `compensation`,
    /// and `undo_description` clone for each split.
    fn dispatch_plan_split_by_account(
        &mut self,
        plan: crate::action_resolve::ActionExecutionPlan,
        undo_description: Option<&String>,
    ) -> Task<Message> {
        use std::collections::BTreeMap;

        // Group operations by account, preserving original order
        // within each group.
        let mut ops_by_account: BTreeMap<
            String,
            Vec<(String, String, service_api::actions::MailOperation)>,
        > = BTreeMap::new();
        for op in plan.operations {
            ops_by_account.entry(op.0.clone()).or_default().push(op);
        }

        // Partition optimistic mutations the same way.
        let mut opt_by_account: BTreeMap<String, Vec<crate::action_resolve::OptimisticMutation>> =
            BTreeMap::new();
        for mutation in plan.optimistic {
            let account_id = match &mutation {
                crate::action_resolve::OptimisticMutation::SetStarred { account_id, .. }
                | crate::action_resolve::OptimisticMutation::SetRead { account_id, .. }
                | crate::action_resolve::OptimisticMutation::SetPinned { account_id, .. }
                | crate::action_resolve::OptimisticMutation::SetMuted { account_id, .. } => {
                    account_id.clone()
                }
            };
            opt_by_account.entry(account_id).or_default().push(mutation);
        }

        log::info!(
            "splitting cross-account plan into {} sub-plans by account",
            ops_by_account.len(),
        );

        let mut tasks: Vec<Task<Message>> = Vec::new();
        for (account_id, operations) in ops_by_account {
            let sub_plan = crate::action_resolve::ActionExecutionPlan {
                operations,
                behavior: plan.behavior.clone(),
                compensation: plan.compensation.clone(),
                optimistic: opt_by_account.remove(&account_id).unwrap_or_default(),
                hidden: crate::action_resolve::HiddenThreads {
                    threads: plan
                        .hidden
                        .threads
                        .iter()
                        .filter(|h| h.thread.account_id == account_id)
                        .cloned()
                        .collect(),
                    held_selection: false,
                },
                replay: plan.replay.for_account(&account_id),
                messages: crate::action_resolve::messages_of_account(&plan.messages, &account_id),
            };
            tasks.push(self.dispatch_plan_with_undo(sub_plan, undo_description.cloned()));
        }
        Task::batch(tasks)
    }

    /// Synchronous response to `dispatch_plan`'s IPC call.
    ///
    /// Drives the tri-state per Phase 2 plan scope item 14:
    /// - `Acked`: transition `Pending -> Acked`. Plan is durable; do
    ///   nothing else - notifications will drive completion.
    /// - `AckUnknown`: transition `Pending -> AckUnknown`. Hold
    ///   optimistic state. The post-`boot.ready` reconciliation flow
    ///   (`handle_post_respawn_reconcile`) will fire
    ///   `action.job_status` and resolve to either Acked or rollback.
    /// - `Failed`: roll back optimistic state and remove the plan
    ///   from `pending_action_plans`. The Service either rejected the
    ///   plan or the request never went out.
    pub(crate) fn handle_action_dispatched(
        &mut self,
        plan_id: service_api::PlanId,
        outcome: crate::service_client::DispatchOutcome,
    ) -> Task<Message> {
        use crate::service_client::DispatchOutcome;
        match outcome {
            DispatchOutcome::Acked(_ack) => {
                if let Some(state) = self.pending_action_plans.get_mut(&plan_id) {
                    state.state = crate::app::PlanState::Acked;
                } else {
                    // Plan disappeared between dispatch and ack - the
                    // ActionCompleted notification raced ahead (plan
                    // already drained). Nothing to do.
                    log::debug!("ActionDispatched(Acked) for plan {plan_id:?} - already drained",);
                }
                Task::none()
            }
            DispatchOutcome::AckUnknown { reason } => {
                if let Some(state) = self.pending_action_plans.get_mut(&plan_id) {
                    state.state = crate::app::PlanState::AckUnknown;
                    log::warn!(
                        "action plan {plan_id} entered AckUnknown ({reason}); awaiting reconciliation",
                    );
                } else {
                    log::debug!(
                        "ActionDispatched(AckUnknown) for plan {plan_id:?} - already drained",
                    );
                }
                Task::none()
            }
            DispatchOutcome::Failed { reason } => {
                let pending = self.pending_action_plans.remove(&plan_id);
                if let Some(state) = pending {
                    for (account_id, thread_id, _) in &state.plan.operations {
                        self.action_throttle
                            .remove(&(account_id.clone(), thread_id.clone()));
                    }
                    self.rollback_optimistic(&state.plan.optimistic, &state.plan.messages);
                    self.thread_list.restore_threads(&state.plan.hidden.threads);
                }
                log::warn!("action plan {plan_id} dispatch failed: {reason}");
                self.status_bar.show_confirmation(
                    t!("main.action.dispatch_failed", reason = reason).into_owned(),
                );
                Task::none()
            }
        }
    }

    /// Fire one `action.job_status` query per plan in `AckUnknown`
    /// state (Phase 2 plan scope item 11 / 18d).
    ///
    /// Triggered by `Message::ServiceBootReady` after every respawn
    /// (initial + every subsequent). On the very first boot there are
    /// no `AckUnknown` plans (nothing has been dispatched yet), so the
    /// returned task is `Task::none()` - the reconciliation only fires
    /// on actual respawns. Per-plan response lands as
    /// `Message::JobStatusResolved` and feeds
    /// `handle_job_status_resolved`, which drains optimistic state per
    /// the response.
    pub(crate) fn kickoff_post_respawn_reconcile(&mut self) -> Task<Message> {
        let Some(client) = self.service_client.as_ref().cloned() else {
            return Task::none();
        };
        // Sweep both AckUnknown and Acked plans, plus every in-flight
        // compose-send. AckUnknown is the documented case (pre-ack
        // crash). Acked covers the post-ack-finalize-then-crash
        // window: the journal row is terminal, but the Service died
        // before delivering `ActionCompleted`. `replay_unemitted`
        // filters out terminal jobs, so without this sweep the UI's
        // `pending_action_plans` / `in_flight_sends` entry leaks
        // forever. `handle_job_status_resolved` synthesizes an
        // `ActionCompleted` from the terminal `Journaled` response,
        // which routes to `Message::SendCompleted` for sends or
        // through the standard completion pipeline for mail plans;
        // a duplicate that arrives later is dropped at the unknown-
        // plan-id check.
        let mut plan_ids: Vec<service_api::PlanId> = self
            .pending_action_plans
            .iter()
            .filter(|(_, p)| {
                matches!(
                    p.state,
                    crate::app::PlanState::AckUnknown | crate::app::PlanState::Acked
                )
            })
            .map(|(id, _)| *id)
            .collect();
        plan_ids.extend(self.in_flight_sends.keys().copied());
        if plan_ids.is_empty() {
            return Task::none();
        }
        log::info!(
            "post-respawn reconcile: querying action.job_status for {} plan(s) (AckUnknown + Acked + in-flight sends)",
            plan_ids.len(),
        );
        let tasks: Vec<Task<Message>> = plan_ids
            .into_iter()
            .map(|plan_id| {
                let client = Arc::clone(&client);
                Task::perform(
                    async move { client.job_status(plan_id).await.map_err(|e| e.to_string()) },
                    move |result| Message::JobStatusResolved { plan_id, result },
                )
            })
            .collect();
        Task::batch(tasks)
    }

    /// Resolve one `AckUnknown` plan via the `action.job_status`
    /// response.
    ///
    /// - `Journaled`: the Service has the plan; transition to `Acked`
    ///   and let the worker's outcome replay drive completion.
    /// - `NotFound`: the Service never journaled the plan (it crashed
    ///   before commit, or the request was dropped); roll back the
    ///   optimistic state and remove the plan.
    /// - `Err`: leave the plan in `AckUnknown`. The next respawn will
    ///   retry the query.
    pub(crate) fn handle_job_status_resolved(
        &mut self,
        plan_id: service_api::PlanId,
        result: Result<service_api::JobStatusResponse, String>,
    ) -> Task<Message> {
        match result {
            Ok(service_api::JobStatusResponse::Journaled { status, summary }) => {
                if matches!(
                    status,
                    service_api::WireJobStatus::Completed
                        | service_api::WireJobStatus::Partial
                        | service_api::WireJobStatus::Failed
                ) {
                    // Job is terminal but the UI never saw `ActionCompleted` -
                    // either the Service crashed between finalize-commit and
                    // notification-send, or the notification was lost on the
                    // wire. Synthesize the completion so the existing
                    // pipeline (toast, undo eligibility, optimistic rollback
                    // on failure, auto-advance) runs against whatever
                    // outcomes the UI accumulated. A duplicate that arrives
                    // later is dropped at the unknown-plan-id check in
                    // `handle_notification_action_completed`.
                    let summary_struct = match summary
                        .as_ref()
                        .map(|blob| serde_json::from_slice::<service_api::PlanSummary>(blob))
                    {
                        Some(Ok(s)) => s,
                        Some(Err(error)) => {
                            log::warn!(
                                "reconcile plan {plan_id}: PlanSummary deserialize failed ({error}); using empty summary",
                            );
                            service_api::PlanSummary::default()
                        }
                        None => {
                            log::warn!(
                                "reconcile plan {plan_id}: terminal status {status:?} with no summary; using empty",
                            );
                            service_api::PlanSummary::default()
                        }
                    };
                    log::info!(
                        "reconcile plan {plan_id}: Journaled (terminal status={status:?}); synthesizing ActionCompleted",
                    );
                    let synthetic = service_api::ActionCompleted {
                        plan_id,
                        summary: summary_struct,
                        service_generation: 0,
                    };
                    return self.handle_notification_action_completed(&synthetic);
                }
                log::info!(
                    "reconcile plan {plan_id}: Journaled (in-flight status={status:?}); promoting to Acked",
                );
                if let Some(state) = self.pending_action_plans.get_mut(&plan_id) {
                    state.state = crate::app::PlanState::Acked;
                }
                Task::none()
            }
            Ok(service_api::JobStatusResponse::NotFound) => {
                if let Some(state) = self.pending_action_plans.remove(&plan_id) {
                    log::info!("reconcile plan {plan_id}: NotFound; rolling back optimistic state",);
                    for (account_id, thread_id, _) in &state.plan.operations {
                        self.action_throttle
                            .remove(&(account_id.clone(), thread_id.clone()));
                    }
                    self.rollback_optimistic(&state.plan.optimistic, &state.plan.messages);
                    self.thread_list.restore_threads(&state.plan.hidden.threads);
                    self.status_bar
                        .show_confirmation(t!("main.action.lost_on_restart").into_owned());
                } else if let Some(origin) = self.in_flight_sends.remove(&plan_id) {
                    self.sync_held_sends();
                    // Compose-send whose ack never arrived. The local
                    // Err path of the send_email future already fired
                    // SendCompleted with a failure outcome and the
                    // compose window is back in editable state; nothing
                    // more to do here, just drop the orphan entry so
                    // the in_flight_sends map stays bounded. An
                    // unsubscribe message has no compose to fall back
                    // to, so its reading pane bar must not stay busy.
                    log::info!(
                        "reconcile plan {plan_id}: NotFound on in-flight send; dropping orphan entry",
                    );
                    if let crate::handlers::pop_out::SendOrigin::Unsubscribe(message_id) = origin {
                        self.finish_unsubscribe(
                            &message_id,
                            crate::unsubscribe::UnsubscribeStatus::Failed(
                                t!("main.action.lost_on_restart").into_owned(),
                            ),
                        );
                    }
                } else {
                    log::debug!(
                        "reconcile plan {plan_id}: NotFound but no pending entry to roll back",
                    );
                }
                Task::none()
            }
            Err(error) => {
                log::warn!(
                    "reconcile plan {plan_id}: query failed ({error}); will retry on next respawn",
                );
                Task::none()
            }
        }
    }

    /// Wire `OperationOutcome` notification arrival to the per-plan
    /// outcomes accumulator. The companion `ActionCompleted`
    /// notification (handled in `handle_notification_action_completed`)
    /// drains the accumulator and fires `Message::ActionCompleted`.
    ///
    /// Idempotency contract per Phase 2 plan scope item 17: replay
    /// from the journal can re-emit an outcome the UI already saw
    /// (post-respawn the worker drains every `action_job_ops` row
    /// whose `outcome IS NOT NULL` for any non-terminal job). The
    /// `applied_outcomes` set drops the duplicate.
    pub(crate) fn handle_notification_operation_outcome(
        &mut self,
        outcome: service_api::OperationOutcome,
    ) -> Task<Message> {
        let Some(state) = self.pending_action_plans.get_mut(&outcome.plan_id) else {
            // Outcome for an unknown plan - either the plan was already
            // completed (race), or this is a replay from a previous
            // incarnation whose plan never crossed into `pending_action_plans`
            // (UI restarted between dispatch and outcome). Drop quietly.
            log::debug!(
                "OperationOutcome for unknown plan {:?} (op {}) - dropping",
                outcome.plan_id,
                outcome.operation_id.0,
            );
            return Task::none();
        };
        if !state.applied_outcomes.insert(outcome.operation_id.0) {
            log::debug!(
                "OperationOutcome plan {:?} op {} already applied - dropping duplicate",
                outcome.plan_id,
                outcome.operation_id.0,
            );
            return Task::none();
        }
        let action_outcome = crate::action_wire::wire_outcome_to_action_outcome(outcome.result);
        state
            .outcomes
            .push((outcome.operation_id.0, action_outcome));
        Task::none()
    }

    /// Wire `ActionCompleted` notification arrival to
    /// `Message::ActionCompleted` so the existing post-completion
    /// pipeline (toast, undo eligibility, optimistic rollback on
    /// failure, auto-advance) runs against the assembled outcomes.
    pub(crate) fn handle_notification_action_completed(
        &mut self,
        completion: &service_api::ActionCompleted,
    ) -> Task<Message> {
        // Send jobs are quiet (no per-op OperationOutcome); the
        // ActionCompleted's `plan_id` field carries the UI-generated
        // `send_id`. Route to the compose window if we have one
        // tracking this id; the worker's PlanSummary tells us
        // success vs failure.
        if let Some(origin) = self.in_flight_sends.remove(&completion.plan_id) {
            let outcome = if completion.summary.remote_succeeded > 0 {
                service_api::actions::ActionOutcome::Success
            } else {
                service_api::actions::ActionOutcome::Failed {
                    error: service_api::actions::ActionError::remote(t!(
                        "main.errors.send_failed_see_log"
                    )),
                }
            };
            return self.finish_send(origin, &outcome);
        }
        let Some(state) = self.pending_action_plans.remove(&completion.plan_id) else {
            log::debug!(
                "ActionCompleted for unknown plan {:?} - dropping",
                completion.plan_id,
            );
            return Task::none();
        };
        let crate::app::PendingActionPlan {
            plan,
            mut outcomes,
            state: _,
            applied_outcomes: _,
            undo_description,
        } = state;
        // Release the per-target throttle entries so a follow-up action
        // against the same threads dispatches without the 200 ms wait.
        for (account_id, thread_id, _) in &plan.operations {
            self.action_throttle
                .remove(&(account_id.clone(), thread_id.clone()));
        }
        // Sort by operation_id so the outcomes Vec aligns with the
        // plan.operations order (op_id == index into operations).
        outcomes.sort_by_key(|(op_id, _)| *op_id);

        let expected = u32::try_from(plan.operations.len()).unwrap_or(u32::MAX);
        if outcomes.len() < plan.operations.len() {
            // Some OperationOutcome notifications were dropped or arrived
            // after ActionCompleted. Backfill the missing slots with a
            // synthetic LocalOnly so the existing handler doesn't index
            // off the end. Logged at warn so the gap is visible.
            log::warn!(
                "plan {:?} completed with only {} of {} outcomes",
                completion.plan_id,
                outcomes.len(),
                plan.operations.len(),
            );
            let present: std::collections::HashSet<u32> =
                outcomes.iter().map(|(id, _)| *id).collect();
            for op_id in 0..expected {
                if !present.contains(&op_id) {
                    outcomes.push((
                        op_id,
                        service_api::actions::ActionOutcome::LocalOnly {
                            reason: service_api::actions::ActionError::remote(
                                "OperationOutcome notification missing on the wire",
                            ),
                            retryable: false,
                        },
                    ));
                }
            }
            outcomes.sort_by_key(|(op_id, _)| *op_id);
        }
        let outcomes_vec: Vec<service_api::actions::ActionOutcome> =
            outcomes.into_iter().map(|(_, o)| o).collect();
        // Phase 2 task 14: inverse plans dispatched by an undo route
        // through `Message::UndoCompleted` (toast + nav + thread-list
        // reload) so the pre-Phase-2 undo UX is preserved.
        if let Some(desc) = undo_description {
            Task::done(Message::UndoCompleted {
                desc,
                outcomes: outcomes_vec,
            })
        } else {
            Task::done(Message::ActionCompleted {
                plan,
                outcomes: outcomes_vec,
            })
        }
    }

    /// Rollback optimistic mutations when dispatch cannot proceed (I4).
    /// Every row the mutation flipped goes back: all the rows of the
    /// thread, or those of the messages `messages` names for it.
    fn rollback_optimistic(
        &mut self,
        mutations: &[crate::action_resolve::OptimisticMutation],
        messages: &crate::action_resolve::MessageTargets,
    ) {
        use crate::action_resolve::OptimisticMutation;
        for m in mutations {
            let (OptimisticMutation::SetStarred {
                account_id,
                thread_id,
                previous,
            }
            | OptimisticMutation::SetRead {
                account_id,
                thread_id,
                previous,
            }
            | OptimisticMutation::SetPinned {
                account_id,
                thread_id,
                previous,
            }
            | OptimisticMutation::SetMuted {
                account_id,
                thread_id,
                previous,
            }) = m;
            let only = messages.get(&(account_id.clone(), thread_id.clone()));
            let rows = self.thread_list.threads.iter_mut().filter(|t| {
                t.account_id == *account_id
                    && t.id == *thread_id
                    && only
                        .is_none_or(|ids| t.message_id.as_ref().is_some_and(|id| ids.contains(id)))
            });
            for t in rows {
                match m {
                    OptimisticMutation::SetStarred { .. } => t.is_starred = *previous,
                    OptimisticMutation::SetRead { .. } => t.is_read = *previous,
                    OptimisticMutation::SetPinned { .. } => t.is_pinned = *previous,
                    OptimisticMutation::SetMuted { .. } => t.is_muted = *previous,
                }
            }
            if matches!(m, OptimisticMutation::SetStarred { .. }) {
                self.reading_pane
                    .update_star(account_id, thread_id, *previous);
            }
        }
        // A pin put back moves its row back to where it belongs.
        if mutations
            .iter()
            .any(|m| matches!(m, OptimisticMutation::SetPinned { .. }))
        {
            self.thread_list.reorder_pins();
        }
    }

    /// What the thread list is showing, to tell one view from another.
    pub(crate) fn view_key(&self) -> String {
        format!(
            "{:?} in {:?}",
            self.sidebar.selection, self.sidebar.selected_scope
        )
    }

    // ── Unified completion handler (Phase C) ────────────────

    pub(crate) fn handle_action_completed(
        &mut self,
        plan: &crate::action_resolve::ActionExecutionPlan,
        outcomes: &[ActionOutcome],
    ) -> Task<Message> {
        use crate::action_resolve::{self as ar, PostSuccessEffect, UndoBehavior, ViewEffect};

        let behavior = &plan.behavior;

        // Outcome summary
        let all_noop = outcomes.iter().all(ActionOutcome::is_noop);
        let all_failed = outcomes.iter().all(ActionOutcome::is_failed);
        let any_failed = outcomes.iter().any(ActionOutcome::is_failed);

        if all_noop {
            return Task::none();
        }

        // All failed → show detailed error, rollback toggles, don't advance
        if all_failed {
            let errors: Vec<String> = outcomes
                .iter()
                .filter_map(|o| match o {
                    ActionOutcome::Failed { error } => Some(error.user_message()),
                    _ => None,
                })
                .collect();
            self.status_bar.show_confirmation(
                t!(
                    "main.action.toast_failed_with_errors",
                    action = behavior.success_label(),
                    errors = errors.join("; ")
                )
                .into_owned(),
            );
            // Rollback all optimistic toggle mutations on total failure
            if !plan.optimistic.is_empty() {
                self.rollback_optimistic(&plan.optimistic, &plan.messages);
            }
            self.thread_list.restore_threads(&plan.hidden.threads);
            return Task::none();
        }

        // Show toast - all text policy centralized in format_outcome_toast (C3/D3)
        let toast = ar::format_outcome_toast(behavior, outcomes);
        if !toast.is_empty() {
            self.status_bar.show_confirmation(toast);
        }

        // Rollback failed toggle optimistic mutations
        if any_failed && !plan.optimistic.is_empty() {
            let failed_mutations: Vec<_> = plan
                .optimistic
                .iter()
                .zip(outcomes.iter())
                .filter(|(_, o)| o.is_failed())
                .map(|(m, _)| m.clone())
                .collect();
            if all_failed {
                self.rollback_optimistic(&plan.optimistic, &plan.messages);
            } else {
                self.rollback_optimistic(&failed_mutations, &plan.messages);
            }
        }

        if any_failed {
            let failed: Vec<(&str, &str)> = plan
                .operations
                .iter()
                .zip(outcomes.iter())
                .filter(|(_, outcome)| outcome.is_failed())
                .map(|((account_id, thread_id, _), _)| (account_id.as_str(), thread_id.as_str()))
                .collect();
            self.thread_list
                .restore_threads(plan.hidden.threads.iter().filter(|h| {
                    failed.contains(&(h.thread.account_id.as_str(), h.thread.id.as_str()))
                }));
        }

        // The threads that did leave stay out of this view for a while: a
        // sync pass can briefly file them back in their old folder.
        let view = self.view_key();
        let until = std::time::Instant::now() + crate::app::RECENTLY_REMOVED_GRACE;
        let removed = plan
            .hidden
            .threads
            .iter()
            .map(|hidden| &hidden.thread)
            .filter(|row| {
                !plan.operations.iter().zip(outcomes.iter()).any(
                    |((account, thread, _), outcome)| {
                        outcome.is_failed() && *account == row.account_id && *thread == row.id
                    },
                )
            })
            .map(|row| crate::app::RecentlyRemoved {
                account_id: row.account_id.clone(),
                thread_id: row.id.clone(),
                message_id: row.message_id.clone(),
                view: view.clone(),
                until,
            })
            .collect::<Vec<_>>();
        self.recently_removed.extend(removed);

        // Build and push undo payloads (C2, C4, C5). The undo aims at the
        // messages the action was aimed at.
        if matches!(behavior.undo, UndoBehavior::Reversible) {
            let payloads = ar::build_undo_payloads(plan, outcomes);
            if !payloads.is_empty() {
                let desc = ar::undo_description(&payloads);
                let context = |redo: Option<&ar::RedoAction>| ar::UndoContext {
                    redo: redo.cloned(),
                    messages: plan.messages.clone(),
                };
                match &plan.replay {
                    ar::Replay::Redone(redo) => {
                        self.undo_stack
                            .push_redone(desc, payloads, context(Some(redo)));
                    }
                    ar::Replay::Fresh(redo) => {
                        self.undo_stack
                            .push_action(desc, payloads, context(Some(redo)));
                    }
                    ar::Replay::None => self.undo_stack.push_action(desc, payloads, context(None)),
                }
            }
        }

        // Post-success effects
        match behavior.view_effect {
            ViewEffect::LeavesCurrentView if !all_failed && plan.hidden.threads.is_empty() => {
                return self
                    .handle_thread_list(crate::ui::thread_list::ThreadListMessage::AutoAdvance);
            }
            _ => {}
        }
        match behavior.post_success {
            PostSuccessEffect::RefreshJunk if !all_failed => {
                for msg in &mut self.reading_pane.thread_messages {
                    if plan
                        .messages
                        .get(&(msg.account_id.clone(), msg.thread_id.clone()))
                        .is_some_and(|ids| ids.contains(&msg.id))
                    {
                        msg.in_junk = false;
                    }
                }
                return self.reload_after_server_change();
            }
            PostSuccessEffect::RefreshNav if !all_failed => {
                let token = self.nav_generation.next();
                return self.fire_navigation_load(token);
            }
            _ => {}
        }

        Task::none()
    }

    // ── Undo dispatch ───────────────────────────────────────

    /// Undo a previously-completed action by dispatching the inverse
    /// plan via the standard `action.execute_plan` IPC path.
    ///
    /// Phase 2 task 14: undo no longer runs in-process via
    /// `ActionContext`; instead each `MailUndoPayload` is converted to
    /// an `ActionExecutionPlan` whose operations are the per-payload
    /// inverses, and dispatched through the same `dispatch_plan` that
    /// regular actions use. The plan's `behavior.undo` is set to
    /// `Irreversible` so the inverse plan does not push another undo
    /// entry (no redo support today).
    ///
    /// When the original action's retryable failure has parked it in
    /// `pending_operations`, the inverse arriving Service-side would
    /// race the retry. The UI sends best-effort Service notifications
    /// to cancel those retry rows before dispatching the inverse plan.
    pub(crate) fn dispatch_undo(
        &mut self,
        entry: &cmdk::UndoEntry<
            crate::action_resolve::MailUndoPayload,
            crate::action_resolve::UndoContext,
        >,
    ) -> Task<Message> {
        use crate::action_resolve as ar;
        use service_api::actions::MailOperation;

        // Cancel any pending-ops entries that would re-fire the
        // original action while the inverse runs. Best-effort: a
        // failed cancel just means a redundant retry, not a
        // correctness bug (the inverse and the retry would both write
        // to the same end-state and the worker's idempotent
        // application drops the duplicate outcome).
        let cancel_targets: Vec<(String, String, &'static str)> = entry
            .payloads
            .iter()
            .flat_map(undo_cancel_targets)
            .collect();
        let cancel_task = if !cancel_targets.is_empty() {
            if let Some(client) = self.service_client.as_ref().cloned() {
                Task::perform(
                    async move {
                        for (account_id, resource_id, op_type) in cancel_targets {
                            let result = client
                                .send_notification(
                                    service_api::ClientNotification::PendingOpsCancelForResource {
                                        account_id,
                                        resource_id,
                                        operation_type: op_type.to_string(),
                                    },
                                )
                                .await;
                            if let Err(error) = result {
                                log::debug!("pending_ops.cancel_for_resource send failed: {error}");
                            }
                        }
                    },
                    |()| Message::Noop,
                )
            } else {
                Task::none()
            }
        } else {
            Task::none()
        };

        // Build operations from the payload list. Each payload yields
        // one MailOperation per thread (uniform inverse). The plan's
        // behavior is keyed off the first op's category for the toast
        // text; we override `undo` to `Irreversible` so no redo entry
        // gets pushed.
        let mut operations: Vec<(String, String, MailOperation)> = Vec::new();
        for payload in &entry.payloads {
            for (account_id, thread_id, op) in undo_payload_to_ops(payload) {
                operations.push((account_id, thread_id, op));
            }
        }
        if operations.is_empty() {
            log::debug!("dispatch_undo: empty inverse plan; nothing to do");
            return Task::none();
        }
        // Inverse plans don't push another undo entry (no redo). The
        // success_label and post-success effect don't matter for the
        // inverse plan because `undo_description` routes the
        // completion to `Message::UndoCompleted`, which has its own
        // toast + nav + thread-list reload logic.
        let mut behavior = ar::completion_behavior(&operations[0].2);
        behavior.undo = ar::UndoBehavior::Irreversible;

        let plan = ar::ActionExecutionPlan {
            operations,
            behavior,
            compensation: ar::CompensationContext::None,
            optimistic: Vec::new(),
            hidden: ar::HiddenThreads::default(),
            replay: ar::Replay::None,
            messages: entry.redo.messages.clone(),
        };
        Task::batch([
            cancel_task,
            self.dispatch_plan_with_undo(plan, Some(entry.description.clone())),
        ])
    }
}

// ── Undo helpers ────────────────────────────────────────────────────

/// Convert a `MailUndoPayload` to a list of `(account, thread, MailOperation)`
/// inverse operations. One `MailOperation` per `(payload variant, thread_id)`
/// pair.
fn undo_payload_to_ops(
    payload: &crate::action_resolve::MailUndoPayload,
) -> Vec<(String, String, service_api::actions::MailOperation)> {
    use crate::action_resolve::MailUndoPayload;
    use service_api::actions::MailOperation;
    match payload {
        MailUndoPayload::Archive {
            account_id,
            thread_ids,
        } => {
            // Undo-archive is "put the thread back in INBOX". INBOX is the
            // canonical inbox folder ID across all four providers, so this
            // routes through MoveToFolder rather than AddLabel - the typed
            // boundary in `LabelKind::parse` rejects system folder IDs as
            // labels.
            let inbox = FolderId::from("INBOX");
            thread_ids
                .iter()
                .map(|tid| {
                    (
                        account_id.clone(),
                        tid.clone(),
                        MailOperation::MoveToFolder {
                            dest: inbox.clone(),
                            source: None,
                        },
                    )
                })
                .collect()
        }
        MailUndoPayload::Trash {
            account_id,
            thread_ids,
            source,
        } => thread_ids
            .iter()
            .map(|tid| {
                let dest = source.clone().unwrap_or_else(|| FolderId::from("INBOX"));
                (
                    account_id.clone(),
                    tid.clone(),
                    MailOperation::MoveToFolder { dest, source: None },
                )
            })
            .collect(),
        MailUndoPayload::MoveToFolder {
            account_id,
            thread_ids,
            source,
            moved_to,
        } => thread_ids
            .iter()
            .map(|tid| {
                (
                    account_id.clone(),
                    tid.clone(),
                    MailOperation::MoveToFolder {
                        dest: source.clone(),
                        source: Some(moved_to.clone()),
                    },
                )
            })
            .collect(),
        MailUndoPayload::SetSpam {
            account_id,
            thread_ids,
            was_spam,
        } => thread_ids
            .iter()
            .map(|tid| {
                (
                    account_id.clone(),
                    tid.clone(),
                    MailOperation::SetSpam { to: *was_spam },
                )
            })
            .collect(),
        MailUndoPayload::SetRead {
            account_id,
            thread_ids,
            was_read,
        } => thread_ids
            .iter()
            .map(|tid| {
                (
                    account_id.clone(),
                    tid.clone(),
                    MailOperation::SetRead { to: *was_read },
                )
            })
            .collect(),
        MailUndoPayload::SetStarred {
            account_id,
            thread_ids,
            was_starred,
        } => thread_ids
            .iter()
            .map(|tid| {
                (
                    account_id.clone(),
                    tid.clone(),
                    MailOperation::SetStarred { to: *was_starred },
                )
            })
            .collect(),
        MailUndoPayload::SetPinned {
            account_id,
            thread_ids,
            was_pinned,
        } => thread_ids
            .iter()
            .map(|tid| {
                (
                    account_id.clone(),
                    tid.clone(),
                    MailOperation::SetPinned { to: *was_pinned },
                )
            })
            .collect(),
        MailUndoPayload::SetMuted {
            account_id,
            thread_ids,
            was_muted,
        } => thread_ids
            .iter()
            .map(|tid| {
                (
                    account_id.clone(),
                    tid.clone(),
                    MailOperation::SetMuted { to: *was_muted },
                )
            })
            .collect(),
        MailUndoPayload::AddLabel {
            account_id,
            thread_ids,
            label_id,
        } => thread_ids
            .iter()
            .map(|tid| {
                (
                    account_id.clone(),
                    tid.clone(),
                    MailOperation::RemoveLabel {
                        label_id: label_id.clone(),
                    },
                )
            })
            .collect(),
        MailUndoPayload::RemoveLabel {
            account_id,
            thread_ids,
            label_id,
        } => thread_ids
            .iter()
            .map(|tid| {
                (
                    account_id.clone(),
                    tid.clone(),
                    MailOperation::AddLabel {
                        label_id: label_id.clone(),
                    },
                )
            })
            .collect(),
        MailUndoPayload::ApplyLabelGroup {
            account_id,
            thread_ids,
            group_id,
        } => thread_ids
            .iter()
            .map(|tid| {
                (
                    account_id.clone(),
                    tid.clone(),
                    MailOperation::RemoveLabelGroup {
                        group_id: *group_id,
                    },
                )
            })
            .collect(),
        MailUndoPayload::RemoveLabelGroup {
            account_id,
            thread_ids,
            group_id,
        } => thread_ids
            .iter()
            .map(|tid| {
                (
                    account_id.clone(),
                    tid.clone(),
                    MailOperation::ApplyLabelGroup {
                        group_id: *group_id,
                    },
                )
            })
            .collect(),
        MailUndoPayload::Snooze {
            account_id,
            thread_ids,
        } => thread_ids
            .iter()
            .map(|tid| (account_id.clone(), tid.clone(), MailOperation::Unsnooze))
            .collect(),
    }
}

/// `(account_id, resource_id, operation_type)` triples whose
/// pending-ops entries should be cancelled before the inverse plan
/// dispatches. The original action's pending retry would otherwise
/// fight the inverse on the next drainer pass.
fn undo_cancel_targets(
    payload: &crate::action_resolve::MailUndoPayload,
) -> Vec<(String, String, &'static str)> {
    use crate::action_resolve::MailUndoPayload;
    let (account_id, thread_ids, op_type): (&String, &Vec<String>, &'static str) = match payload {
        MailUndoPayload::Archive {
            account_id,
            thread_ids,
        } => (account_id, thread_ids, "archive"),
        MailUndoPayload::Trash {
            account_id,
            thread_ids,
            ..
        } => (account_id, thread_ids, "trash"),
        MailUndoPayload::MoveToFolder {
            account_id,
            thread_ids,
            ..
        } => (account_id, thread_ids, "moveToFolder"),
        MailUndoPayload::SetSpam {
            account_id,
            thread_ids,
            ..
        } => (account_id, thread_ids, "spam"),
        MailUndoPayload::SetRead {
            account_id,
            thread_ids,
            ..
        } => (account_id, thread_ids, "markRead"),
        MailUndoPayload::SetStarred {
            account_id,
            thread_ids,
            ..
        } => (account_id, thread_ids, "star"),
        MailUndoPayload::AddLabel {
            account_id,
            thread_ids,
            ..
        } => (account_id, thread_ids, "addLabel"),
        MailUndoPayload::RemoveLabel {
            account_id,
            thread_ids,
            ..
        } => (account_id, thread_ids, "removeLabel"),
        MailUndoPayload::ApplyLabelGroup {
            account_id,
            thread_ids,
            ..
        } => (account_id, thread_ids, "applyLabelGroup"),
        MailUndoPayload::RemoveLabelGroup {
            account_id,
            thread_ids,
            ..
        } => (account_id, thread_ids, "removeLabelGroup"),
        // Pin/Mute/Snooze are local-only: they never enqueue into
        // pending_operations, so there is nothing to cancel.
        MailUndoPayload::SetPinned { .. }
        | MailUndoPayload::SetMuted { .. }
        | MailUndoPayload::Snooze { .. } => return Vec::new(),
    };
    thread_ids
        .iter()
        .map(|tid| (account_id.clone(), tid.clone(), op_type))
        .collect()
}

// ── Snooze resurface ─────────────────────────────────────────

// ── Snooze resurface ─────────────────────────────────────────

impl ReadyApp {
    /// Phase 2 task 17: snooze resurfacing runs Service-side. The UI's
    /// 60 s `SnoozeTick` fires a `pending_ops.kick` that wakes the
    /// action worker; the worker walks the snooze table and unsnoozes
    /// due threads via the relocated `snooze::unsnooze` action.
    ///
    /// The follow-up nav + thread-list reload runs after a 1.5 s
    /// delay so the worker's drain has time to commit. The 1.5 s is
    /// invisible to the user (the cadence is 60 s; a 1.5 s lag is
    /// well below perception). A future Phase 3 refinement could
    /// introduce a `nav.changed` notification that closes this
    /// window; for v1 the timer is enough.
    pub(crate) fn handle_snooze_tick(&self) -> Task<Message> {
        let Some(client) = self.service_client.as_ref().cloned() else {
            return Task::none();
        };
        let kick = Task::perform(
            async move {
                if let Err(error) = client
                    .send_notification(service_api::ClientNotification::PendingOpsKick)
                    .await
                {
                    log::debug!("snooze tick kick failed: {error}");
                }
            },
            |()| Message::Noop,
        );
        // Schedule the follow-up reload via a synthetic
        // SnoozeResurfaceComplete with `Ok(1)` (any non-zero count
        // triggers the reload). 1.5 s gives the worker time to drain.
        let reload = Task::perform(
            async {
                tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
            },
            |()| Message::SnoozeResurfaceComplete(Ok(1)),
        );
        Task::batch([kick, reload])
    }

    /// After unsnoozing due threads, reload navigation (unread counts) and
    /// the thread list, leaving search results on screen.
    pub(crate) fn handle_snooze_resurface_complete(
        &mut self,
        result: Result<usize, String>,
    ) -> Task<Message> {
        match result {
            Ok(0) => Task::none(),
            Ok(_count) => self.reload_after_server_change(),
            Err(e) => {
                log::error!("Snooze resurface check failed: {e}");
                Task::none()
            }
        }
    }
}

// ── Command argument helpers ─────────────────────────────────────────

/// Build `CommandArgs` from a palette option selection.
///
/// Group-targeting commands (EmailAddLabel, EmailRemoveLabel,
/// NavigateToLabel) expect `item.id` to be a stringified
/// `label_groups.id` (i64). The only palette producer for these commands
/// is `get_label_groups_for_palette`, which always emits
/// `i64::to_string()`, so a non-numeric id reaching here is a
/// programmer error rather than user input - logged loudly so a future
/// palette entry that surfaces non-group items can't silently drop.
pub(crate) fn build_command_args(command_id: CommandId, item: &OptionItem) -> Option<CommandArgs> {
    fn group_id_from(item: &OptionItem, ctx: &str) -> Option<LabelGroupId> {
        match item.id.parse::<i64>() {
            Ok(id) => Some(LabelGroupId::from(id)),
            Err(e) => {
                log::warn!(
                    "{ctx}: non-numeric palette item id `{}` (label group ids must be i64): {e}",
                    item.id
                );
                None
            }
        }
    }
    match command_id {
        CommandId::EmailMoveToFolder => Some(CommandArgs::MoveToFolder {
            folder_id: item.id.clone().into(),
        }),
        CommandId::EmailAddLabel => {
            group_id_from(item, "EmailAddLabel").map(|group_id| CommandArgs::AddLabel { group_id })
        }
        CommandId::EmailRemoveLabel => group_id_from(item, "EmailRemoveLabel")
            .map(|group_id| CommandArgs::RemoveLabel { group_id }),
        CommandId::EmailSnooze => item
            .id
            .parse::<i64>()
            .ok()
            .map(|ts| CommandArgs::Snooze { until: ts }),
        CommandId::NavigateToLabel => group_id_from(item, "NavigateToLabel")
            .map(|group_id| CommandArgs::NavigateToLabel { group_id }),
        _ => None,
    }
}

/// Build `CommandArgs` from free text input for Text-param commands.
pub(crate) fn build_command_args_from_text(
    command_id: CommandId,
    text: &str,
) -> Option<CommandArgs> {
    match command_id {
        CommandId::SmartFolderSave => Some(CommandArgs::SmartFolderSave {
            name: text.to_string(),
        }),
        _ => None,
    }
}
