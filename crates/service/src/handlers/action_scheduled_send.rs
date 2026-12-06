use std::sync::Arc;

use serde_json::Value;
use service_api::{
    DeleteDraftAck, DeleteDraftParams, RescheduleSendParams, SaveDraftAck, SaveDraftParams,
    ScheduledSendAck, ScheduledSendHandleParams, ServiceError,
};

use crate::boot::BootSharedState;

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

/// `action.delete_draft`: drop the saved draft, then its server copy when it
/// was synced (best effort, the next sync cleans up a leftover).
pub(super) async fn handle_delete_draft(
    state: &Arc<BootSharedState>,
    params: DeleteDraftParams,
) -> Result<Value, ServiceError> {
    let ctx = action_context(state)?;
    let sync_runtime = state.sync_runtime();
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
