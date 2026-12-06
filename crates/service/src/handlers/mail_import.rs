//! `mail_import.archive` RPC handler: extracts RFC 822 messages from a local
//! `.eml`, `.emlx`, `mbox`, Apple Mail `.mbox` bundle, Thunderbird folder, or
//! Maildir tree and files them into the chosen account folder via
//! `MessageImporter`, skipping messages whose `Message-ID` already exists in
//! the account.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;

use bytes::Bytes;
use serde_json::Value;
use service_api::{MailArchiveImportAck, MailArchiveImportParams, ServiceError};

use crate::boot::BootSharedState;
use crate::conduit::import::Imported;
use crate::mail_import::{extract_messages_from_path, normalize_message_id};

pub(crate) async fn handle_import_archive(
    boot_state: &Arc<BootSharedState>,
    params: MailArchiveImportParams,
) -> Result<Value, ServiceError> {
    let source = PathBuf::from(params.source_path.trim());
    if params.source_path.trim().is_empty() {
        return Err(ServiceError::InvalidParams {
            method: "mail_import.archive".into(),
            message: "source path is empty".into(),
        });
    }
    if params.account_id.trim().is_empty() {
        return Err(ServiceError::InvalidParams {
            method: "mail_import.archive".into(),
            message: "account_id is empty".into(),
        });
    }
    let folder_id = if params.folder_id.trim().is_empty() {
        "INBOX".to_string()
    } else {
        params.folder_id.trim().to_string()
    };

    let sync_runtime = boot_state.sync_runtime().ok_or_else(|| {
        ServiceError::Internal("sync runtime not installed; mail_import.archive unavailable".into())
    })?;

    // Load existing Message-IDs for the target account so re-importing an
    // archive skips duplicates instead of uploading them twice.
    let write_db = boot_state.write_db_state()?;
    let account_id_for_query = params.account_id.clone();
    let mut known_ids: HashSet<String> = write_db
        .with_read(move |conn| {
            let mut stmt = conn
                .prepare(
                    "SELECT message_id_header FROM messages
                     WHERE account_id = ?1 AND message_id_header IS NOT NULL",
                )
                .map_err(|e| format!("prepare dedup query: {e}"))?;
            let rows = stmt
                .query_map([&account_id_for_query], |row| row.get::<_, String>(0))
                .map_err(|e| format!("query existing message ids: {e}"))?;
            let mut set = HashSet::new();
            for row in rows.flatten() {
                let norm = normalize_message_id(&row);
                if !norm.is_empty() {
                    set.insert(norm);
                }
            }
            Ok(set)
        })
        .await
        .map_err(ServiceError::Internal)?;

    let extracted = tokio::task::spawn_blocking(move || extract_messages_from_path(&source))
        .await
        .map_err(|e| ServiceError::Internal(format!("archive parser task failed: {e}")))?
        .map_err(|e| ServiceError::InvalidParams {
            method: "mail_import.archive".into(),
            message: e,
        })?;

    let importer = sync_runtime.message_importer();
    let mut ack = MailArchiveImportAck {
        scanned: extracted.len() as u64,
        imported: 0,
        skipped_duplicates: 0,
        failed: 0,
        needs_mailbox_access: false,
        first_error: None,
    };

    for msg in extracted {
        if let Some(ref mid) = msg.message_id
            && !known_ids.insert(mid.clone())
        {
            ack.skipped_duplicates += 1;
            continue;
        }
        match importer
            .import(
                &params.account_id,
                &folder_id,
                Bytes::from(msg.raw),
                msg.received_at,
                msg.seen,
            )
            .await
        {
            Ok(Imported::Filed) => {
                ack.imported += 1;
            }
            Ok(Imported::NeedsMailboxAccess) => {
                ack.needs_mailbox_access = true;
                break;
            }
            Err(err) => {
                ack.failed += 1;
                if ack.first_error.is_none() {
                    ack.first_error = Some(err.to_string());
                }
            }
        }
    }

    if ack.imported > 0 {
        let _ = sync_runtime.start_account(params.account_id).await;
    }

    serde_json::to_value(ack).map_err(|e| ServiceError::Internal(e.to_string()))
}
