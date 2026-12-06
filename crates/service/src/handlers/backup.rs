//! `backup.*` requests: the recurring mailbox backup's settings, status,
//! run-now and password.

use serde_json::Value;
use service_api::{BackupAck, BackupSetConfigParams, ServiceError};

use crate::boot::BootSharedState;

fn to_value<T: serde::Serialize>(ack: &T) -> Result<Value, ServiceError> {
    serde_json::to_value(ack).map_err(|error| ServiceError::Internal(error.to_string()))
}

pub(crate) async fn handle_status(boot_state: &BootSharedState) -> Result<Value, ServiceError> {
    to_value(&boot_state.backup_service()?.status()?)
}

pub(crate) async fn handle_set_config(
    boot_state: &BootSharedState,
    params: BackupSetConfigParams,
) -> Result<Value, ServiceError> {
    boot_state.backup_service()?.set_config(&params.config)?;
    to_value(&BackupAck {})
}

pub(crate) async fn handle_run_now(boot_state: &BootSharedState) -> Result<Value, ServiceError> {
    boot_state.backup_service()?.run_now()?;
    to_value(&BackupAck {})
}

pub(crate) async fn handle_password(boot_state: &BootSharedState) -> Result<Value, ServiceError> {
    to_value(&boot_state.backup_service()?.password().await?)
}
