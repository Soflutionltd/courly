//! Per-account attachment and conversation card preferences.

use std::sync::Arc;

use serde_json::Value;
use service_api::{ServiceError, ThreadUiStateSetAck, ThreadUiStateSetParams};

use crate::boot::BootSharedState;

pub(crate) async fn handle_set(
    boot_state: &Arc<BootSharedState>,
    params: ThreadUiStateSetParams,
) -> Result<Value, ServiceError> {
    let write_db = boot_state.write_db_state()?;
    if let Some((id, open)) = params.card {
        use service_api::thread_ui_state::{CardStates, card_store};
        let account = params.account_id.clone();
        let thread = params.thread_id.clone();
        write_db.with_write(move |conn| {
            let header: Option<String> = conn.query_row(
                "SELECT message_id_header FROM messages WHERE account_id=?1 AND thread_id=?2 AND id=?3",
                [&account,&thread,&id], |row| row.get(0),
            ).map_err(|error| error.to_string())?;
            let key = card_store(&account);
            let raw = db::db::queries::get_setting(&conn.as_read(),&key)?;
            let mut cards = CardStates::parse(raw.as_deref())?;
            let now = u64::try_from(jiff::Timestamp::now().as_millisecond()).map_err(|error| error.to_string())?;
            cards.set(&id,header.as_deref(),open,now);
            db::db::queries::set_setting(conn,&key,&serde_json::to_string(&cards).map_err(|error|error.to_string())?)
        }).await.map_err(ServiceError::Internal)?;
    }
    if let Some(collapsed) = params.attachments_collapsed {
        write_db
            .with_write(move |conn| {
                db::db::queries_extra::set_attachments_collapsed(
                    conn,
                    &params.account_id,
                    &params.thread_id,
                    collapsed,
                )
            })
            .await
            .map_err(ServiceError::Internal)?;
    }
    serde_json::to_value(ThreadUiStateSetAck).map_err(|e| ServiceError::Internal(e.to_string()))
}
