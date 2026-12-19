use iced::Task;

use crate::draft_wal;
use crate::pop_out::PopOutWindow;
use crate::{Message, ReadyApp};

use rtsk::db::queries_extra::SaveLocalDraftParams;

// Only local persistence is serialized. The Service uploads in the background.
// Dropping the sender also unblocks waiters on a failed or cancelled save.
async fn after_saves(previous: Option<tokio::sync::watch::Receiver<()>>) {
    if let Some(mut pending) = previous {
        let _ = pending.changed().await;
    }
}

/// Convert token input tokens into a comma-separated string of email addresses.
fn tokens_to_csv(tokens: &[crate::ui::token_input::Token]) -> Option<String> {
    let emails = crate::ui::token_input::recipient_addresses(tokens);
    (!emails.is_empty()).then(|| emails.join(","))
}

pub(super) fn draft_params_from_compose(
    state: &crate::pop_out::compose::ComposeState,
) -> SaveLocalDraftParams {
    let account_id = state
        .from_account
        .as_ref()
        .map(|a| a.id.clone())
        .unwrap_or_default();
    let body_text = state.draft_html();
    #[allow(clippy::cast_possible_wrap)]
    let sep_idx = state.signature_separator_index.map(|i| i as i64);
    SaveLocalDraftParams {
        id: state.draft_id.clone(),
        account_id,
        to_addresses: tokens_to_csv(&state.to.tokens),
        cc_addresses: tokens_to_csv(&state.cc.tokens),
        bcc_addresses: tokens_to_csv(&state.bcc.tokens),
        subject: Some(state.full_subject()).filter(|subject| !subject.is_empty()),
        body_html: if body_text.trim().is_empty() {
            None
        } else {
            Some(body_text)
        },
        from_email: state.from_account.as_ref().map(|a| a.email.clone()),
        reply_to_message_id: state.reply_message_id.clone(),
        thread_id: state.reply_thread_id.clone(),
        signature_id: state.active_signature_id.clone(),
        remote_draft_id: None,
        attachments: None,
        signature_separator_index: sep_idx,
    }
}

fn persist(
    state: &crate::pop_out::compose::ComposeState,
    data_dir: &std::path::Path,
) -> Result<SaveLocalDraftParams, String> {
    if state.missing_draft_files || state.has_unresolved_group() {
        return Err("unresolved draft content".to_owned());
    }
    let mut params = draft_params_from_compose(state);
    params.attachments = crate::draft_files::keep(data_dir, &state.draft_id, &state.attachments)?;
    draft_wal::append(data_dir, &params)?;
    Ok(params)
}

fn report_save_error(state: &mut crate::pop_out::compose::ComposeState, error: &str) {
    if state.missing_draft_files {
        state.missing_files_dialog_open = true;
        return;
    }
    state.status = Some(if state.has_unresolved_group() {
        rust_i18n::t!("compose.unresolved_group").into_owned()
    } else {
        log::error!("Failed to append compose draft to WAL: {error}");
        rust_i18n::t!("compose.draft_save_failed").into_owned()
    });
}

impl ReadyApp {
    /// Returns true if at least one compose pop-out window exists.
    /// Computed from `pop_out_windows` - no manual bookkeeping needed.
    pub(crate) fn composer_is_open(&self) -> bool {
        self.pop_out_windows
            .values()
            .any(|w| matches!(w, PopOutWindow::Compose(_)))
    }

    /// Returns true if any compose window has `draft_dirty` set.
    pub(crate) fn has_dirty_compose_drafts(&self) -> bool {
        self.pop_out_windows
            .values()
            .any(|w| matches!(w, PopOutWindow::Compose(s) if s.draft_dirty || s.pending_drops > 0))
    }

    /// Keep the main window visible and its editors alive on any failed save.
    pub(crate) fn save_changed_composes(&mut self) -> bool {
        let ids: Vec<_> = self.pop_out_windows.iter().filter_map(|(&id, window)| {
            matches!(window, PopOutWindow::Compose(state) if (state.draft_dirty || state.pending_drops > 0) && !state.sending)
                .then_some(id)
        }).collect();
        ids.into_iter().all(|id| self.save_compose_draft_sync(id)) && self.save_waiting_composes()
    }

    /// On two simultaneous save failures, retain the returned message in
    /// memory until the editor is free, and prevent quitting in the meantime.
    pub(super) fn save_waiting_composes(&mut self) -> bool {
        while let Some(state) = self.waiting_composes.front_mut() {
            let Some(data_dir) = crate::APP_DATA_DIR.get() else {
                return false;
            };
            match persist(state, data_dir) {
                Ok(params) => self.drafts_to_save.push(params),
                Err(error) => {
                    report_save_error(state, &error);
                    self.status = rust_i18n::t!("compose.draft_save_failed").into_owned();
                    return false;
                }
            }
            self.waiting_composes.pop_front();
        }
        true
    }

    /// Save a single compose window's state by appending to the
    /// UI-side draft WAL. Used by the periodic auto-save timer and
    /// the manual Save button. The append is synchronous and
    /// sub-millisecond (the file is local + we only flush+fsync one
    /// short line); the Service drains the WAL on next boot via
    /// `BootPhase::DrainingDraftWal`.
    ///
    /// Returns `Task::none()` because the WAL append is the
    /// durability point - there is nothing async to await. Phase
    /// 6a-part-2 deletes the synchronous SQLite write that used to
    /// run from this path; the WAL is the only UI write that
    /// survives the lockdown.
    pub(crate) fn save_compose_draft(&mut self, window_id: iced::window::Id) -> Task<Message> {
        let Some(PopOutWindow::Compose(state)) = self.pop_out_windows.get_mut(&window_id) else {
            return Task::none();
        };
        if state.sending || state.from_account.is_none() {
            return Task::none();
        }
        let data_dir = match crate::APP_DATA_DIR.get() {
            Some(d) => d,
            None => {
                log::error!("Failed to auto-save compose draft: APP_DATA_DIR not set");
                return Task::none();
            }
        };
        match persist(state, data_dir) {
            Ok(params) => {
                state.draft_dirty = false;
                state.saved_draft = true;
                self.legacy_draft_files
                    .retain(|entry| entry.draft_id != state.draft_id);
                self.drafts_to_save.push(params);
            }
            Err(e) => {
                report_save_error(state, &e);
            }
        }
        Task::none()
    }

    /// Synchronously save a compose window's draft before the
    /// window is destroyed. Same code path as the auto-save tick;
    /// kept distinct so call sites can express intent.
    ///
    /// Returns `true` if the draft was appended (or didn't need
    /// saving), `false` if the WAL write failed and the draft is
    /// still dirty.
    pub(crate) fn save_compose_draft_sync(&mut self, window_id: iced::window::Id) -> bool {
        let Some(PopOutWindow::Compose(state)) = self.pop_out_windows.get_mut(&window_id) else {
            return true;
        };
        // The asynchronous result still targets this composer. Keep it alive.
        if state.pending_drops > 0 {
            return false;
        }
        if state.sending || !state.draft_dirty {
            return true;
        }
        if state.from_account.is_none() {
            state.status = Some(rust_i18n::t!("compose.no_sending_account").into_owned());
            return false;
        }
        let data_dir = match crate::APP_DATA_DIR.get() {
            Some(d) => d,
            None => {
                state.status = Some(rust_i18n::t!("compose.draft_save_failed").into_owned());
                log::error!("Failed to save compose draft on close: APP_DATA_DIR not set");
                return false;
            }
        };
        match persist(state, data_dir) {
            Ok(params) => {
                state.draft_dirty = false;
                state.saved_draft = true;
                self.legacy_draft_files
                    .retain(|entry| entry.draft_id != state.draft_id);
                self.drafts_to_save.push(params);
                true
            }
            Err(e) => {
                report_save_error(state, &e);
                false
            }
        }
    }

    /// Hand the drafts written to the WAL since the last call to the
    /// Service, which saves them into `local_drafts` and announces the
    /// change: the Drafts folder lists a draft as soon as it is saved, not
    /// only after the next boot drains the WAL. Run after every message.
    ///
    /// The WAL stays the durability point. A draft the Service could not
    /// save is replayed by the next boot's drain, so a failure is logged and
    /// nothing else.
    pub(crate) fn save_drafts_in_service(&mut self) -> Task<Message> {
        if self.drafts_to_save.is_empty() {
            return Task::none();
        }
        let Some(client) = self.service_client.clone() else {
            return Task::none();
        };
        // Only the latest state of each draft is worth a write.
        let mut latest: Vec<SaveLocalDraftParams> = Vec::new();
        for params in std::mem::take(&mut self.drafts_to_save) {
            latest.retain(|kept| kept.id != params.id);
            latest.push(params);
        }
        let (done, pending) = tokio::sync::watch::channel(());
        let previous = self.draft_save_barrier.replace(pending);
        Task::perform(
            async move {
                let _done = done;
                after_saves(previous).await;
                for params in latest {
                    let draft_json = serde_json::to_string(&params).map_err(|e| e.to_string())?;
                    client
                        .save_draft(draft_json)
                        .await
                        .map_err(|e| format!("draft {}: {e}", params.id))?;
                }
                Ok(())
            },
            Message::DraftsSavedInService,
        )
    }

    /// Delete the saved draft `draft_id` of `account_id`: its entries in the
    /// UI-side WAL first, so the next boot's drain does not bring it back,
    /// then the `local_drafts` row and its server copy through the Service.
    pub(crate) fn delete_draft(&mut self, account_id: String, draft_id: String) -> Task<Message> {
        let Some(data_dir) = crate::APP_DATA_DIR.get() else {
            return Task::done(Message::DraftDeleted(Err(
                "APP_DATA_DIR not set".to_string()
            )));
        };
        self.drafts_to_save.retain(|params| params.id != draft_id);
        self.legacy_draft_files
            .retain(|entry| entry.draft_id != draft_id);
        if let Err(error) = draft_wal::forget(data_dir, &draft_id) {
            return Task::done(Message::DraftDeleted(Err(error)));
        }
        let Some(client) = self.service_client.clone() else {
            return Task::done(Message::DraftDeleted(
                Err("service unavailable".to_string()),
            ));
        };
        let previous = self.draft_save_barrier.clone();
        Task::perform(
            async move {
                after_saves(previous).await;
                client
                    .delete_draft(account_id, draft_id.clone())
                    .await
                    .map_err(|e| e.to_string())?;
                crate::draft_files::forget(data_dir, &draft_id);
                Ok(())
            },
            Message::DraftDeleted,
        )
    }

    /// Auto-save all dirty compose drafts. Called from subscription tick.
    pub(crate) fn auto_save_compose_drafts(&mut self) -> Task<Message> {
        let dirty_windows: Vec<iced::window::Id> = self
            .pop_out_windows
            .iter()
            .filter_map(|(&id, w)| {
                // A message being sent is no draft any more: saving it would
                // bring its copy back into Drafts.
                if let PopOutWindow::Compose(s) = w {
                    // Only an explicit save, close or send may interrupt editing.
                    if s.draft_dirty && !s.sending && !s.missing_draft_files {
                        Some(id)
                    } else {
                        None
                    }
                } else {
                    None
                }
            })
            .collect();

        let mut tasks = Vec::new();
        for win_id in dirty_windows {
            tasks.push(self.save_compose_draft(win_id));
        }
        Task::batch(tasks)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn incomplete_draft_needs_a_decision_before_replacing_saved_files() {
        use crate::pop_out::compose::{ComposeMessage, ComposeState, update_compose};

        let profile = tempfile::tempdir().expect("profile");
        let mut state = ComposeState::new(&[]);
        state.missing_draft_files = true;
        assert!(!state.missing_files_dialog_open);
        let failure = super::persist(&state, profile.path()).expect_err("incomplete draft");
        super::report_save_error(&mut state, &failure);
        assert!(state.missing_files_dialog_open);
        assert!(state.status.is_none());
        update_compose(&mut state, ComposeMessage::DismissMissingDraftFiles);
        assert!(!state.missing_files_dialog_open);
        assert!(super::persist(&state, profile.path()).is_err());
    }

    #[tokio::test]
    async fn draft_delete_waits_for_dispatched_saves_even_if_polled_first() {
        let (done, pending) = tokio::sync::watch::channel(());
        let mut deletion = std::pin::pin!(super::after_saves(Some(pending)));
        assert!(iced::futures::poll!(&mut deletion).is_pending());
        drop(done);
        assert!(iced::futures::poll!(&mut deletion).is_ready());
        super::after_saves(None).await;
    }
}
