//! JSON-RPC handlers for `cloud_storage.*`.

use std::sync::Arc;

use serde_json::Value;
use service_api::{
    CloudStorageConnectParams, CloudStorageDisconnectParams, CloudStorageSetDefaultParams,
    ServiceError,
};

use crate::boot::BootSharedState;

pub(crate) async fn handle_get_config(
    boot_state: &Arc<BootSharedState>,
) -> Result<Value, ServiceError> {
    let write_db = boot_state.write_db_state()?;
    let summary = crate::cloud_storage::get_config_summary(&write_db)
        .await
        .map_err(ServiceError::Internal)?;
    serde_json::to_value(summary).map_err(|e| ServiceError::Internal(e.to_string()))
}

pub(crate) async fn handle_connect(
    boot_state: &Arc<BootSharedState>,
    params: Box<CloudStorageConnectParams>,
) -> Result<Value, ServiceError> {
    let write_db = boot_state.write_db_state()?;
    let encryption_key = boot_state
        .encryption_key()
        .ok_or_else(|| ServiceError::Internal("encryption key unavailable".into()))?;
    let summary =
        crate::cloud_storage::connect_storage_account(&write_db, &encryption_key, *params)
            .await
            .map_err(ServiceError::Internal)?;
    serde_json::to_value(summary).map_err(|e| ServiceError::Internal(e.to_string()))
}

pub(crate) async fn handle_disconnect(
    boot_state: &Arc<BootSharedState>,
    params: CloudStorageDisconnectParams,
) -> Result<Value, ServiceError> {
    let write_db = boot_state.write_db_state()?;
    let summary = crate::cloud_storage::disconnect_storage_account(&write_db, &params.storage_id)
        .await
        .map_err(ServiceError::Internal)?;
    serde_json::to_value(summary).map_err(|e| ServiceError::Internal(e.to_string()))
}

pub(crate) async fn handle_set_default(
    boot_state: &Arc<BootSharedState>,
    params: CloudStorageSetDefaultParams,
) -> Result<Value, ServiceError> {
    let write_db = boot_state.write_db_state()?;
    crate::cloud_storage::save_default_host(&write_db, &params.default_host)
        .await
        .map_err(ServiceError::Internal)?;
    let summary = crate::cloud_storage::get_config_summary(&write_db)
        .await
        .map_err(ServiceError::Internal)?;
    serde_json::to_value(summary).map_err(|e| ServiceError::Internal(e.to_string()))
}
