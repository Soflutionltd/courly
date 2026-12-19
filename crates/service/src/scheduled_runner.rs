//! Local scheduled-send runner.
//!
//! For providers without server-side delayed send (IMAP, Gmail), scheduled
//! outgoing emails live in `scheduled_emails` with `delegation = 'local'` and
//! `status = 'pending'`. Their staged attachments are stored in the Service
//! send vault (`send_vault`) and referenced by JSON metadata in
//! `scheduled_emails.attachment_paths`.
//!
//! On each action-worker wakeup (every 60 s via `SnoozeTick` and at boot),
//! `drain_due_scheduled` atomically claims overdue local rows (`pending` ->
//! `sending`), reads their vault attachments, submits them via
//! `actions::send_email`, and marks them `sent` (cleaning up the vault dir)
//! or `failed`.

use serde::{Deserialize, Serialize};
use service_api::PlanId;
use service_api::actions::{SendAttachment, SendIntent, SendRequest};

use crate::actions::{ActionContext, ActionOutcome, send_email};
use crate::handlers::action_send::JournaledAttachment;
use crate::send_vault;
use crate::sync::SyncRuntime;

/// Metadata stored in `scheduled_emails.attachment_paths` for locally
/// scheduled messages so the runner can reconstruct the full `SendRequest`
/// (including vault attachments and plain-text body) without changing the
/// table schema.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct LocalScheduledMeta {
    pub send_id: PlanId,
    pub draft_id: String,
    pub body_text: String,
    pub references: Option<String>,
    pub source_message_id: Option<String>,
    #[serde(default)]
    pub intent: SendIntent,
    #[serde(default)]
    pub request_read_receipt: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub importance: Option<types::ImportanceLevel>,
    pub attachments: Vec<JournaledAttachment>,
}

pub(crate) async fn drain_due_scheduled(
    ctx: &ActionContext,
    sync_runtime: Option<&SyncRuntime>,
    app_data_dir: &std::path::Path,
) {
    let now = jiff::Timestamp::now().as_second();
    let due = match ctx
        .write_db
        .with_write(move |conn| {
            let mut stmt = conn
                .prepare(
                    "SELECT * FROM scheduled_emails \
                     WHERE status = 'pending' AND delegation = 'local' AND scheduled_at <= ?1 \
                     ORDER BY scheduled_at ASC",
                )
                .map_err(|e| format!("prepare due scheduled: {e}"))?;
            stmt.query_map(rusqlite::params![now], |row| {
                <db::db::types::DbScheduledEmail as db::db::from_row::FromRow>::from_row(row)
            })
            .map_err(|e| format!("query due scheduled: {e}"))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("collect due scheduled: {e}"))
        })
        .await
    {
        Ok(rows) => rows,
        Err(e) => {
            log::warn!("scheduled_runner: query failed: {e}");
            return;
        }
    };

    if due.is_empty() {
        return;
    }

    for row in due {
        // Atomically claim the row so concurrent wakeups never double-send.
        let id_claim = row.id.clone();
        let claimed = match ctx
            .write_db
            .with_write(move |conn| {
                let updated = conn
                    .execute(
                        "UPDATE scheduled_emails SET status = 'sending' \
                         WHERE id = ?1 AND status = 'pending'",
                        rusqlite::params![id_claim],
                    )
                    .map_err(|e| format!("claim scheduled: {e}"))?;
                Ok(updated > 0)
            })
            .await
        {
            Ok(true) => true,
            Ok(false) => false,
            Err(e) => {
                log::warn!("scheduled_runner: claim {} failed: {e}", row.id);
                false
            }
        };
        if !claimed {
            continue;
        }

        let meta: Option<LocalScheduledMeta> = row
            .attachment_paths
            .as_deref()
            .and_then(|json| serde_json::from_str(json).ok());

        let mut attachments = Vec::new();
        let mut vault_error = None;
        if let Some(ref m) = meta {
            for att in &m.attachments {
                if att.delivery == service_api::AttachmentDelivery::CloudLink {
                    match std::fs::metadata(&att.vault_path) {
                        Ok(fs_meta) => attachments.push(SendAttachment {
                            filename: att.filename.clone(),
                            mime_type: att.mime.clone(),
                            data: bytes::Bytes::new(),
                            file_path: Some(att.vault_path.clone()),
                            size: fs_meta.len(),
                            content_id: att.content_id.clone(),
                            delivery: att.delivery,
                            cloud_host: att.cloud_host.clone(),
                        }),
                        Err(e) => {
                            vault_error = Some(format!(
                                "failed to access scheduled attachment {}: {e}",
                                att.filename
                            ));
                            break;
                        }
                    }
                } else {
                    match std::fs::read(&att.vault_path) {
                        Ok(bytes) => {
                            let size = bytes.len() as u64;
                            attachments.push(SendAttachment {
                                filename: att.filename.clone(),
                                mime_type: att.mime.clone(),
                                data: bytes.into(),
                                file_path: None,
                                size,
                                content_id: att.content_id.clone(),
                                delivery: att.delivery,
                                cloud_host: att.cloud_host.clone(),
                            });
                        }
                        Err(e) => {
                            vault_error = Some(format!(
                                "failed to read scheduled attachment {}: {e}",
                                att.filename
                            ));
                            break;
                        }
                    }
                }
            }
        }

        if let Some(err_msg) = vault_error {
            mark_local_scheduled_failed(ctx, &row.id, &err_msg).await;
            continue;
        }

        let split_csv = |s: &str| -> Vec<String> {
            s.split(',')
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(ToOwned::to_owned)
                .collect()
        };

        let request = SendRequest {
            draft_id: meta
                .as_ref()
                .map_or_else(|| row.id.clone(), |m| m.draft_id.clone()),
            account_id: row.account_id.clone(),
            from: row.from_email.clone().unwrap_or_default(),
            to: split_csv(&row.to_addresses),
            cc: row
                .cc_addresses
                .as_deref()
                .map(split_csv)
                .unwrap_or_default(),
            bcc: row
                .bcc_addresses
                .as_deref()
                .map(split_csv)
                .unwrap_or_default(),
            subject: row.subject.clone(),
            body_html: row.body_html.clone(),
            body_text: meta
                .as_ref()
                .map_or_else(String::new, |m| m.body_text.clone()),
            attachments,
            in_reply_to: row.reply_to_message_id.clone(),
            references: meta.as_ref().and_then(|m| m.references.clone()),
            thread_id: row.thread_id.clone(),
            source_message_id: meta.as_ref().and_then(|m| m.source_message_id.clone()),
            intent: meta.as_ref().map_or(SendIntent::New, |m| m.intent),
            request_read_receipt: meta.as_ref().is_some_and(|m| m.request_read_receipt),
            importance: meta.as_ref().and_then(|m| m.importance),
        };

        match send_email(ctx, sync_runtime, request).await {
            ActionOutcome::Success => {
                if let Some(ref m) = meta {
                    send_vault::cleanup_vault_dir(app_data_dir, &m.send_id);
                }
                let id_done = row.id.clone();
                if let Err(e) = ctx
                    .write_db
                    .with_write(move |conn| {
                        conn.execute(
                            "UPDATE scheduled_emails SET status = 'sent', error_message = NULL \
                             WHERE id = ?1",
                            rusqlite::params![id_done],
                        )
                        .map_err(|e| format!("mark scheduled sent: {e}"))?;
                        Ok(())
                    })
                    .await
                {
                    log::warn!("scheduled_runner: mark sent {} failed: {e}", row.id);
                } else {
                    log::info!("scheduled_runner: sent scheduled email {}", row.id);
                }
            }
            ActionOutcome::Failed { error } | ActionOutcome::LocalOnly { reason: error, .. } => {
                let msg = error.user_message();
                log::warn!("scheduled_runner: send {} failed: {msg}", row.id);
                mark_local_scheduled_failed(ctx, &row.id, &msg).await;
            }
            ActionOutcome::NoOp => {}
        }
    }
}

async fn mark_local_scheduled_failed(ctx: &ActionContext, id: &str, err: &str) {
    let id = id.to_string();
    let err = err.to_string();
    if let Err(e) = ctx
        .write_db
        .with_write(move |conn| {
            conn.execute(
                "UPDATE scheduled_emails \
                 SET status = 'failed', error_message = ?1, retry_count = retry_count + 1 \
                 WHERE id = ?2",
                rusqlite::params![err, id],
            )
            .map_err(|e| format!("mark scheduled failed: {e}"))?;
            Ok(())
        })
        .await
    {
        log::warn!("scheduled_runner: failed to persist error: {e}");
    }
}
