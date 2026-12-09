//! Synchronized extension data handlers: `extension_data.list`,
//! `extension_data.set`, `extension_data.delete`.

use std::sync::Arc;

use serde_json::Value;
use service_api::{
    ExtensionDataDeleteAck, ExtensionDataDeleteParams, ExtensionDataEntry, ExtensionDataListAck,
    ExtensionDataListParams, ExtensionDataSetAck, ExtensionDataSetParams, ServiceError,
};

use crate::boot::BootSharedState;

pub(crate) async fn handle_list(
    boot_state: &Arc<BootSharedState>,
    params: ExtensionDataListParams,
) -> Result<Value, ServiceError> {
    let read_db = boot_state
        .read_db_state()
        .ok_or_else(|| ServiceError::Internal("read DB is not initialized".into()))?;
    let rows = read_db
        .with_read(move |conn| {
            db::db::queries_extra::db_extension_data_list_sync(
                conn,
                params.namespace.as_deref(),
                params.scope_id.as_deref(),
            )
        })
        .await
        .map_err(ServiceError::Internal)?;
    let entries = rows
        .into_iter()
        .map(|row| ExtensionDataEntry {
            namespace: row.namespace,
            account_id: (!row.scope_id.is_empty()).then_some(row.scope_id),
            entry_id: row.entry_id,
            payload_json: row.payload_json,
            updated_at: row.updated_at,
        })
        .collect();
    serde_json::to_value(ExtensionDataListAck { entries })
        .map_err(|e| ServiceError::Internal(e.to_string()))
}

pub(crate) async fn handle_set(
    boot_state: &Arc<BootSharedState>,
    params: ExtensionDataSetParams,
) -> Result<Value, ServiceError> {
    let write_db = boot_state.write_db_state()?;
    write_db
        .with_write(move |conn| {
            db::db::queries_extra::db_extension_data_set_sync(
                conn,
                &params.namespace,
                params.account_id.as_deref(),
                &params.entry_id,
                &params.payload_json,
            )
        })
        .await
        .map_err(|message| ServiceError::InvalidParams {
            method: "extension_data.set".into(),
            message,
        })?;
    serde_json::to_value(ExtensionDataSetAck).map_err(|e| ServiceError::Internal(e.to_string()))
}

pub(crate) async fn handle_delete(
    boot_state: &Arc<BootSharedState>,
    params: ExtensionDataDeleteParams,
) -> Result<Value, ServiceError> {
    let write_db = boot_state.write_db_state()?;
    write_db
        .with_write(move |conn| {
            db::db::queries_extra::db_extension_data_delete_sync(
                conn,
                &params.namespace,
                params.account_id.as_deref(),
                &params.entry_id,
            )
        })
        .await
        .map_err(|message| ServiceError::InvalidParams {
            method: "extension_data.delete".into(),
            message,
        })?;
    serde_json::to_value(ExtensionDataDeleteAck).map_err(|e| ServiceError::Internal(e.to_string()))
}
