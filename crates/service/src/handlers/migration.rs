//! `migration.*` requests: the mailbox migration's start, import, restore,
//! pause, resume, discard and status.

use serde_json::Value;
use service_api::{
    ImportRefusal, ImportSource, MigrationAck, MigrationIdParams, MigrationImportAck,
    MigrationImportParams, MigrationRestoreParams, MigrationStartAck, MigrationStartParams,
    MigrationStatusAck, ServiceError,
};

use crate::boot::BootSharedState;
use crate::migration::{ImportFiles, ImportSpec};

fn to_value<T: serde::Serialize>(ack: &T) -> Result<Value, ServiceError> {
    serde_json::to_value(ack).map_err(|error| ServiceError::Internal(error.to_string()))
}

pub(crate) async fn handle_start(
    boot_state: &BootSharedState,
    params: MigrationStartParams,
) -> Result<Value, ServiceError> {
    let migration_id = boot_state.migration_service()?.start(
        &params.source_account_id,
        params.target_account_id.as_deref(),
    )?;
    to_value(&MigrationStartAck { migration_id })
}

pub(crate) async fn handle_import(
    boot_state: &BootSharedState,
    params: MigrationImportParams,
) -> Result<Value, ServiceError> {
    let files = match params.source {
        ImportSource::Files { path } => ImportFiles::Mail(path.into()),
        ImportSource::Backup { archives, password } => {
            let password = boot_state.backup_service()?.password_for(password).await?;
            let Some(password) = password else {
                return to_value(&MigrationImportAck {
                    migration_id: None,
                    refused: Some(ImportRefusal::WrongPassword),
                });
            };
            ImportFiles::Backup {
                archives: archives.into_iter().map(Into::into).collect(),
                password,
            }
        }
    };
    let spec = ImportSpec {
        files,
        label: params.label,
        under: params.under,
    };
    let ack = boot_state
        .migration_service()?
        .import(&spec, &params.target_account_id)
        .await?;
    to_value(&ack)
}

pub(crate) async fn handle_restore(
    boot_state: &BootSharedState,
    params: MigrationRestoreParams,
) -> Result<Value, ServiceError> {
    boot_state
        .migration_service()?
        .restore(&params.migration_id, &params.target_account_id)?;
    to_value(&MigrationAck {})
}

pub(crate) async fn handle_pause(
    boot_state: &BootSharedState,
    params: MigrationIdParams,
) -> Result<Value, ServiceError> {
    boot_state
        .migration_service()?
        .pause(&params.migration_id)?;
    to_value(&MigrationAck {})
}

pub(crate) async fn handle_resume(
    boot_state: &BootSharedState,
    params: MigrationIdParams,
) -> Result<Value, ServiceError> {
    boot_state
        .migration_service()?
        .resume(&params.migration_id)?;
    to_value(&MigrationAck {})
}

pub(crate) async fn handle_discard(
    boot_state: &BootSharedState,
    params: MigrationIdParams,
) -> Result<Value, ServiceError> {
    boot_state
        .migration_service()?
        .discard(&params.migration_id)
        .await?;
    to_value(&MigrationAck {})
}

pub(crate) async fn handle_status(boot_state: &BootSharedState) -> Result<Value, ServiceError> {
    let migrations = boot_state.migration_service()?.status()?;
    to_value(&MigrationStatusAck { migrations })
}
