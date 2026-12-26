//! `backup.*` requests: the recurring mailbox backup's settings, status,
//! run-now and password, and the listing and check of its archives.

use serde_json::Value;
use service_api::{
    BackupAck, BackupInspectParams, BackupSetConfigParams, BackupVerifyParams, ServiceError,
};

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

pub(crate) async fn handle_inspect(
    boot_state: &BootSharedState,
    params: BackupInspectParams,
) -> Result<Value, ServiceError> {
    to_value(&boot_state.backup_service()?.inspect(params.dir).await?)
}

pub(crate) async fn handle_verify(
    boot_state: &BootSharedState,
    params: BackupVerifyParams,
) -> Result<Value, ServiceError> {
    boot_state
        .backup_service()?
        .verify(params.archives, params.password)
        .await?;
    to_value(&BackupAck {})
}

pub(crate) async fn handle_password(boot_state: &BootSharedState) -> Result<Value, ServiceError> {
    to_value(&boot_state.backup_service()?.password().await?)
}
