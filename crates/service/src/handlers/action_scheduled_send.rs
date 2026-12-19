use std::sync::Arc;

use serde_json::Value;
use service_api::{
    DeleteDraftAck, DeleteDraftParams, RescheduleSendParams, SaveDraftAck, SaveDraftParams,
    ScheduledSendAck, ScheduledSendHandleParams, SendWireRequest, ServiceError,
};

use crate::boot::BootSharedState;
use crate::scheduled_runner::LocalScheduledMeta;
use crate::send_vault;

/// `action.schedule_local_send`: persist a locally scheduled email in
/// `scheduled_emails` (`delegation = 'local'`, `status = 'pending'`) for
/// providers without native server-side delayed send (IMAP, Gmail).
pub(super) async fn handle_schedule_local(
    state: &Arc<BootSharedState>,
    request: SendWireRequest,
) -> Result<Value, ServiceError> {
    let scheduled_at = request
        .message
        .scheduled_at
        .or(request.scheduled_at)
        .ok_or_else(|| ServiceError::InvalidParams {
            method: "action.schedule_local_send".into(),
            message: "scheduled_at is required".into(),
        })?;
    let scheduled_unix = i64::try_from(
        scheduled_at
            .duration_since(std::time::SystemTime::UNIX_EPOCH)
            .map_err(|_| ServiceError::InvalidParams {
                method: "action.schedule_local_send".into(),
                message: "scheduled_at must be after epoch".into(),
            })?
            .as_secs(),
    )
    .map_err(|_| ServiceError::InvalidParams {
        method: "action.schedule_local_send".into(),
        message: "scheduled_at out of range".into(),
    })?;

    let app_data_dir = state.app_data_dir().to_path_buf();
    let app_data_for_blocking = app_data_dir.clone();
    let send_id = request.send_id;
    let payload = tokio::task::spawn_blocking(move || {
        super::action_send::transfer_attachments(&app_data_for_blocking, request)
    })
    .await
    .map_err(|error| ServiceError::Internal(format!("spawn_blocking: {error}")))??;

    let meta = LocalScheduledMeta {
        send_id: payload.send_id,
        draft_id: payload.message.draft_id.clone(),
        body_text: payload.message.body_text.clone(),
        references: payload.message.references.clone(),
        source_message_id: payload.message.source_message_id.clone(),
        intent: payload.message.intent,
        request_read_receipt: payload.message.request_read_receipt,
        importance: payload.message.importance,
        attachments: payload.attachments,
    };
    let meta_json = serde_json::to_string(&meta)
        .map_err(|e| ServiceError::Internal(format!("serialize local scheduled meta: {e}")))?;

    let row_id = payload.send_id.to_string();
    let account_id = payload.account_id.clone();
    let account_id_notify = account_id.clone();
    let to_csv = payload.message.to.join(", ");
    let cc_csv = (!payload.message.cc.is_empty()).then(|| payload.message.cc.join(", "));
    let bcc_csv = (!payload.message.bcc.is_empty()).then(|| payload.message.bcc.join(", "));
    let subject = payload.message.subject;
    let body_html = payload.message.body_html;
    let in_reply_to = payload.message.in_reply_to;
    let thread_id = payload.message.thread_id;
    let from_email = payload.message.from;
    let draft_id = payload.message.draft_id;

    let write_res = state
        .write_db_state()?
        .with_write(move |conn| {
            conn.execute(
                "INSERT INTO scheduled_emails \
                 (id, account_id, to_addresses, cc_addresses, bcc_addresses, subject, \
                  body_html, reply_to_message_id, thread_id, scheduled_at, attachment_paths, \
                  status, delegation, remote_message_id, from_email) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, \
                         'pending', 'local', ?1, ?12)",
                rusqlite::params![
                    row_id,
                    account_id,
                    to_csv,
                    cc_csv,
                    bcc_csv,
                    subject,
                    body_html,
                    in_reply_to,
                    thread_id,
                    scheduled_unix,
                    meta_json,
                    from_email,
                ],
            )
            .map_err(|e| format!("insert local scheduled email: {e}"))?;
            let _ = db::db::queries_extra::draft_lifecycle::delete_draft_sync(conn, &draft_id);
            Ok(())
        })
        .await;

    if let Err(error) = write_res {
        send_vault::cleanup_vault_dir(&app_data_dir, &send_id);
        return Err(ServiceError::Internal(error));
    }

    state.notify_action_worker();
    crate::mcp::notify_mailbox_changed(state, &account_id_notify).await;
    serde_json::to_value(ScheduledSendAck { ok: true })
        .map_err(|error| ServiceError::Internal(error.to_string()))
}

pub(super) async fn handle_cancel(
    state: &Arc<BootSharedState>,
    params: ScheduledSendHandleParams,
) -> Result<Value, ServiceError> {
    let ctx = action_context(state)?;
    let sync_runtime = state.sync_runtime();
    match crate::actions::cancel_scheduled_send(
        &ctx,
        sync_runtime.as_deref(),
        &params.account_id,
        &params.remote_message_id,
    )
    .await
    {
        crate::actions::ActionOutcome::Success | crate::actions::ActionOutcome::NoOp => {
            serde_json::to_value(ScheduledSendAck { ok: true })
                .map_err(|error| ServiceError::Internal(error.to_string()))
        }
        crate::actions::ActionOutcome::Failed { error }
        | crate::actions::ActionOutcome::LocalOnly { reason: error, .. } => {
            Err(ServiceError::Internal(error.user_message()))
        }
    }
}

pub(super) async fn handle_reschedule(
    state: &Arc<BootSharedState>,
    params: RescheduleSendParams,
) -> Result<Value, ServiceError> {
    let ctx = action_context(state)?;
    let sync_runtime = state.sync_runtime();
    match crate::actions::reschedule_send(
        &ctx,
        sync_runtime.as_deref(),
        &params.account_id,
        &params.remote_message_id,
        params.scheduled_at,
    )
    .await
    {
        crate::actions::ActionOutcome::Success | crate::actions::ActionOutcome::NoOp => {
            serde_json::to_value(ScheduledSendAck { ok: true })
                .map_err(|error| ServiceError::Internal(error.to_string()))
        }
        crate::actions::ActionOutcome::Failed { error }
        | crate::actions::ActionOutcome::LocalOnly { reason: error, .. } => {
            Err(ServiceError::Internal(error.user_message()))
        }
    }
}

/// `action.delete_draft`: wait for a push to record the provider handle.
/// A later background push will find no local row after a successful delete.
pub(super) async fn handle_delete_draft(
    state: &Arc<BootSharedState>,
    params: DeleteDraftParams,
) -> Result<Value, ServiceError> {
    let ctx = action_context(state)?;
    let sync_runtime = state.sync_runtime();
    let lock = state.draft_sync().lock_for(&params.draft_id);
    let _guard = lock.lock().await;
    match crate::actions::delete_draft(
        &ctx,
        sync_runtime.as_deref(),
        &params.account_id,
        &params.draft_id,
    )
    .await
    {
        crate::actions::ActionOutcome::Success | crate::actions::ActionOutcome::NoOp => {
            serde_json::to_value(DeleteDraftAck)
                .map_err(|error| ServiceError::Internal(error.to_string()))
        }
        crate::actions::ActionOutcome::Failed { error }
        | crate::actions::ActionOutcome::LocalOnly { reason: error, .. } => {
            Err(ServiceError::Internal(error.user_message()))
        }
    }
}

/// `action.save_draft`: upsert the compose draft the UI just wrote to its
/// WAL into `local_drafts`, then announce the mailbox change so the Drafts
/// folder lists it. The WAL stays the durability point: a save that fails
/// here is replayed by the next boot's drain.
pub(super) async fn handle_save_draft(
    state: &Arc<BootSharedState>,
    params: SaveDraftParams,
) -> Result<Value, ServiceError> {
    let draft: db::db::queries_extra::SaveLocalDraftParams =
        serde_json::from_str(&params.draft_json)
            .map_err(|error| ServiceError::Internal(format!("draft params: {error}")))?;
    let account_id = draft.account_id.clone();
    let draft_id = draft.id.clone();
    state
        .write_db_state()?
        .with_write(move |conn| crate::draft_wal::persist(conn, &draft))
        .await
        .map_err(ServiceError::Internal)?;
    crate::mcp::notify_mailbox_changed(state, &account_id).await;
    crate::draft_sync::spawn_sync(Arc::clone(state), account_id, draft_id);
    serde_json::to_value(SaveDraftAck).map_err(|error| ServiceError::Internal(error.to_string()))
}

fn action_context(
    state: &Arc<BootSharedState>,
) -> Result<crate::actions::ActionContext, ServiceError> {
    crate::actions::worker::build_action_context(
        state.write_db_state()?,
        state
            .read_db_state()
            .ok_or_else(|| ServiceError::Internal("read DB is not initialized".into()))?,
        state
            .encryption_key()
            .ok_or_else(|| ServiceError::Internal("encryption key is not loaded".into()))?,
        state.app_data_dir(),
    )
    .map_err(ServiceError::Internal)
}
