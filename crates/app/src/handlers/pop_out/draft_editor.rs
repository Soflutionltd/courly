//! Local and synchronized draft rows reuse the matching open editor.
use crate::pop_out::{
    PopOutWindow,
    compose::{AttachmentData, ComposeAttachment, ComposeState, text_to_html},
};
use crate::{Message, ReadyApp};
use iced::Task;
use rtsk::db::types::DbLocalDraft;
use rust_i18n::t;
use std::sync::Arc;

#[derive(Clone)]
pub struct LoadedDraft {
    row_id: String,
    draft: DbLocalDraft,
    files: Vec<ComposeAttachment>,
    missing_files: bool,
    unlinked: bool,
}

impl std::fmt::Debug for LoadedDraft {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Loaded draft")
    }
}

fn copy_id(account: &str, message: &str) -> String {
    let mut hasher = blake3::Hasher::new();
    hasher
        .update(account.as_bytes())
        .update(&[0])
        .update(message.as_bytes());
    format!("server-copy-{}", hasher.finalize().to_hex())
}

impl ReadyApp {
    pub(crate) fn is_draft_row(&self, index: usize) -> bool {
        self.thread_list.threads.get(index).is_some_and(|row| {
            !row.is_held_send()
                && (row.is_local_draft
                    || (self.thread_list.mode == crate::ui::thread_list::ThreadListMode::Scope
                        && self
                            .sidebar
                            .selection
                            .folder_id_for_thread_query()
                            .as_deref()
                            == Some("DRAFT")))
        })
    }

    pub(crate) fn edit_draft_row(&mut self, index: usize) -> Task<Message> {
        let row = &self.thread_list.threads[index];
        let row_id = row.id.clone();
        let account_id = row.account_id.clone();
        let local = row.is_local_draft;
        // A second click must never replace unsaved edits with a database read.
        if let Some(id) = self.pop_out_windows.iter().find_map(|(&id, window)| {
            matches!(window, PopOutWindow::Compose(current) if current.inline &&
                current.edits_draft_row(&account_id, &row_id))
            .then_some(id)
        }) {
            return self.select_draft_tab(id);
        }
        if !self.release_inline_compose() {
            return Task::none();
        }
        let gen_id = self.thread_generation.next();
        self.reading_pane.set_thread(None);
        let legacy = self.legacy_draft_files.clone();
        let db = Arc::clone(&self.db);
        let bodies = self.body_store.clone();
        let client = self.service_client.clone();
        Task::perform(
            async move {
                use rtsk::db::queries_extra::{db_draft_in_thread, db_get_local_draft};
                let read = db.read_db_state();
                let (mut draft, mut remote) = if local {
                    (
                        db_get_local_draft(&read, row_id.clone())
                            .await?
                            .ok_or("missing local draft")?,
                        None,
                    )
                } else {
                    db_draft_in_thread(&read, account_id.clone(), row_id.clone())
                        .await?
                        .ok_or("missing server draft")?
                };
                // Repeated visits to an unlinked server draft reuse the same
                // local copy. Its key is scoped to the account and message.
                if let Some(id) = &remote {
                    let key = copy_id(&account_id, id);
                    if let Some(saved) = db_get_local_draft(&read, key.clone()).await? {
                        draft = saved;
                        remote = None;
                    } else {
                        draft.id = key;
                    }
                }
                if draft.account_id != account_id
                    || matches!(draft.sync_status.as_str(), "queued" | "sending")
                {
                    return Err("unavailable draft".to_owned());
                }
                let mut files = Vec::new();
                let mut missing_files = false;
                let unlinked = draft.id.starts_with("server-copy-");
                if let Some(message_id) = remote {
                    // A snippet is not editable content. Do not truncate a message
                    // whose full body has not arrived yet.
                    let bodies = bodies.ok_or("body store is not ready")?;
                    let body = bodies
                        .get(message_id.clone())
                        .await?
                        .ok_or("draft body not cached")?;
                    draft.body_html = body
                        .body_html
                        .filter(|s| !s.is_empty())
                        .or_else(|| body.body_text.as_deref().map(text_to_html));
                    for addresses in [
                        &mut draft.to_addresses,
                        &mut draft.cc_addresses,
                        &mut draft.bcc_addresses,
                    ] {
                        if let Some(raw) = addresses
                            && !raw.trim().is_empty()
                        {
                            let mut recipients = import::parse_recipient_list(raw);
                            import::dedup_recipients(&mut recipients);
                            if recipients.is_empty() {
                                return Err("invalid recipients".into());
                            }
                            *raw = recipients
                                .into_iter()
                                .map(|r| r.email)
                                .collect::<Vec<_>>()
                                .join(",");
                        }
                    }
                    let attachments = db
                        .load_message_visible_attachments(account_id.clone(), message_id.clone())
                        .await?;
                    for item in attachments {
                        let ack = client
                            .as_ref()
                            .ok_or("service is not ready")?
                            .fetch_attachment(account_id.clone(), message_id.clone(), item.id)
                            .await
                            .map_err(|e| e.to_string())?;
                        let path = crate::APP_DATA_DIR
                            .get()
                            .ok_or("missing data dir")?
                            .join(ack.relative_path);
                        let size = tokio::fs::metadata(&path)
                            .await
                            .map_err(|e| e.to_string())?
                            .len();
                        if size > crate::pop_out::compose::ATTACHED_BYTES_LIMIT as u64 {
                            return Err("oversized draft attachment".into());
                        }
                        let data = tokio::fs::read(path).await.map_err(|e| e.to_string())?;
                        files.push(ComposeAttachment {
                            name: crate::handlers::attachments::sanitize_attachment_filename(
                                item.filename
                                    .as_deref()
                                    .unwrap_or(&t!("compose.unnamed_attachment")),
                            ),
                            mime_type: item
                                .mime_type
                                .unwrap_or_else(|| "application/octet-stream".into()),
                            data: AttachmentData::Memory(Arc::new(data)),
                            delivery: service_api::AttachmentDelivery::Attached,
                            cloud_host: service_api::CloudAttachmentHost::Auto,
                        });
                    }
                } else if let Some(data) = &draft.attachments
                    && !data.is_empty()
                    && data != "[]"
                {
                    let base = crate::APP_DATA_DIR.get().ok_or("missing data dir")?;
                    (files, missing_files) = crate::draft_files::restore(base, &draft.id, data);
                } else if let Some(entry) = legacy.iter().find(|entry| entry.draft_id == draft.id) {
                    let base = crate::APP_DATA_DIR.get().ok_or("missing data dir")?;
                    files = crate::draft_files::resume_files(
                        base,
                        &draft.id,
                        &entry.detail.attachments,
                    );
                    missing_files = entry.detail.missing_draft_files
                        || files.len() != entry.detail.attachments.len();
                }
                Ok(LoadedDraft {
                    row_id,
                    draft,
                    files,
                    missing_files,
                    unlinked,
                })
            },
            move |result| Message::LocalDraftLoaded(gen_id, result),
        )
    }

    pub(crate) fn draft_ready(&mut self, result: Result<LoadedDraft, String>) -> Task<Message> {
        let Ok(loaded) = result else {
            self.status = t!("compose.draft_open_failed").into_owned();
            return Task::none();
        };
        let Some(index) = self.thread_list.selected_thread else {
            return Task::none();
        };
        if !self.is_draft_row(index)
            || self.inline_compose.is_some()
            || self.is_sending_draft(&loaded.draft.id)
            || self.draft_row_in_transit(&loaded.draft.account_id, &loaded.row_id)
        {
            return Task::none();
        }
        let row = &self.thread_list.threads[index];
        if row.account_id != loaded.draft.account_id || row.id != loaded.row_id {
            return Task::none();
        }
        let mut state = ComposeState::from_local_draft(
            &self.sidebar.accounts,
            &self.sidebar.shared_mailboxes,
            &loaded.draft,
        );
        if !row.is_local_draft {
            state.source_draft_thread = Some((row.account_id.clone(), row.id.clone()));
        }
        state.attachments = loaded.files;
        state.missing_draft_files = loaded.missing_files;
        if loaded.unlinked {
            state.status = Some(t!("compose.draft_local_copy").into_owned());
        }
        self.open_local_draft(state)
    }
}
