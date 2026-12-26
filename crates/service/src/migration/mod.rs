//! Mailbox migration: copy a whole mailbox from one account to another
//! without any server-side migration tool.
//!
//! Two-step by default, so the old mailbox may disappear in between (the
//! user moves the domain's MX records once the backup is complete):
//!
//! 1. `start` backs every folder of the old account up into an encrypted
//!    local store (`<app_data>/migrations/`), one file per message, with a
//!    journal saying what is done.
//! 2. `restore` files that backup into the new account with each message's
//!    arrival date, read state and folder, then counts every folder.
//!
//! With both accounts reachable, `start` with a target is direct: each
//! folder is backed up then filed at once, and each local copy is dropped
//! as soon as it is filed.
//!
//! Mail in files goes the same way ([`local`]): a backup's archives to
//! restore, or another program's mail to import, filed straight from the
//! files and compared first with what the account holds.
//!
//! Each migration runs as one task. A dropped connection or a server asking
//! to slow down pauses the task and starts it again; anything else stops it
//! with an error the status screen shows. Every step is resumable from the
//! journal, so `resume` (or a pause then a resume) never files a message
//! twice.

mod engine;
mod journal;
mod local;
mod store;
mod target;

use std::collections::HashMap;
use std::path::Path;
use std::sync::Mutex;
use std::time::Duration;

use conduit_imap::TransferSession;
use service_api::{
    ImportRefusal, MigrationErrorKind, MigrationImportAck, MigrationPhase, MigrationSummary,
    ServiceError,
};
use tokio::task::JoinHandle;

use crate::conduit::ResidentEngine;
use crate::conduit::factory::{MailboxTransferAccess, MailboxTransferAccessError};

use engine::{FromBackup, FromSource, SourceMailbox, Step, StepError, TargetMailbox};
use journal::{Journal, MigrationRecord};
use local::LocalMailbox;
pub(crate) use local::{ImportFiles, ImportSpec};
use store::BackupStore;
use target::{GmailTarget, Target};

/// Pauses between two attempts after a transient failure. Past the last
/// one the task keeps waiting that long while it still makes progress, and
/// stops after [`MAX_IDLE_RETRIES`] attempts in a row that moved nothing.
const RETRY_DELAYS: [Duration; 3] = [
    Duration::from_secs(5),
    Duration::from_secs(20),
    Duration::from_secs(60),
];
const MAX_IDLE_RETRIES: usize = 8;

/// Which mailbox an operation talks to, to tell the user which side failed.
#[derive(Clone, Copy)]
enum Side {
    Source,
    Target,
}

/// Why a run stopped, as the journal records it.
struct RunError {
    kind: MigrationErrorKind,
    detail: String,
    transient: bool,
}

impl RunError {
    fn local(detail: impl Into<String>) -> Self {
        Self {
            kind: MigrationErrorKind::Local,
            detail: detail.into(),
            transient: false,
        }
    }

    fn from_step(side: Side, error: &StepError) -> Self {
        let transient = error.is_transient();
        let kind = match (error, side) {
            (StepError::DiskFull { .. }, _) => MigrationErrorKind::DiskFull,
            (StepError::Local(_), _) => MigrationErrorKind::Local,
            (StepError::Files(_), _) => MigrationErrorKind::Files,
            (StepError::Account(_), Side::Source) => MigrationErrorKind::Source,
            (StepError::Account(_), Side::Target) => MigrationErrorKind::Target,
        };
        Self {
            kind,
            detail: error.to_string(),
            transient,
        }
    }

    fn from_access(side: Side, error: &MailboxTransferAccessError) -> Self {
        let detail = error.to_string();
        match (error, side) {
            (MailboxTransferAccessError::NotGranted(_), Side::Source) => Self {
                kind: MigrationErrorKind::SourceNeedsAccess,
                detail,
                transient: false,
            },
            (MailboxTransferAccessError::NotGranted(_), Side::Target) => Self {
                kind: MigrationErrorKind::TargetNeedsAccess,
                detail,
                transient: false,
            },
            (MailboxTransferAccessError::Unreachable(_), side) => Self {
                kind: side_kind(side),
                detail,
                transient: true,
            },
            (
                MailboxTransferAccessError::Account(_) | MailboxTransferAccessError::Unsupported(_),
                side,
            ) => Self {
                kind: side_kind(side),
                detail,
                transient: false,
            },
        }
    }
}

fn side_kind(side: Side) -> MigrationErrorKind {
    match side {
        Side::Source => MigrationErrorKind::Source,
        Side::Target => MigrationErrorKind::Target,
    }
}

fn invalid(method: &str, message: impl Into<String>) -> ServiceError {
    ServiceError::InvalidParams {
        method: method.to_owned(),
        message: message.into(),
    }
}

fn now_seconds() -> i64 {
    jiff::Timestamp::now().as_second()
}

/// What a migration task needs, cloned into it.
#[derive(Clone)]
struct Runner {
    journal: Journal,
    store: BackupStore,
    resident: ResidentEngine,
    key: [u8; 32],
}

pub(crate) struct MigrationService {
    runner: Runner,
    tasks: Mutex<HashMap<String, JoinHandle<()>>>,
}

impl MigrationService {
    /// Open the journal and backup under `dir`, and start again every
    /// migration a previous run of the service left half done.
    pub(crate) fn open(
        dir: &Path,
        key: [u8; 32],
        resident: ResidentEngine,
    ) -> Result<Self, String> {
        std::fs::create_dir_all(dir)
            .map_err(|error| format!("create {}: {error}", dir.display()))?;
        let journal = Journal::open(&dir.join("journal.db"))?;
        let store = BackupStore::new(dir.join("backup"), key);
        let service = Self {
            runner: Runner {
                journal,
                store,
                resident,
                key,
            },
            tasks: Mutex::new(HashMap::new()),
        };
        for record in service.runner.journal.migrations()? {
            let unfinished = matches!(
                record.phase,
                MigrationPhase::BackingUp | MigrationPhase::Restoring
            );
            let stopped_for_good = record
                .error_kind
                .is_some_and(|kind| kind != MigrationErrorKind::Retrying);
            if unfinished && !stopped_for_good {
                service.spawn(&record.id)?;
            }
        }
        Ok(service)
    }

    /// Stop the migrations running, for the service shutdown. Each one
    /// starts again where its journal left it at the next launch.
    pub(crate) async fn shutdown(&self) {
        let handles: Vec<JoinHandle<()>> = match self.tasks() {
            Ok(mut tasks) => tasks.drain().map(|(_, handle)| handle).collect(),
            Err(error) => {
                log::warn!("migration shutdown: {error}");
                return;
            }
        };
        for handle in handles {
            handle.abort();
            if let Err(error) = handle.await
                && !error.is_cancelled()
            {
                log::warn!("migration task join error during shutdown: {error}");
            }
        }
    }

    fn tasks(&self) -> Result<std::sync::MutexGuard<'_, HashMap<String, JoinHandle<()>>>, String> {
        self.tasks
            .lock()
            .map_err(|error| format!("migration tasks poisoned: {error}"))
    }

    fn is_running(&self, id: &str) -> Result<bool, String> {
        Ok(self
            .tasks()?
            .get(id)
            .is_some_and(|handle| !handle.is_finished()))
    }

    fn spawn(&self, id: &str) -> Result<(), String> {
        let mut tasks = self.tasks()?;
        if tasks.get(id).is_some_and(|handle| !handle.is_finished()) {
            return Ok(());
        }
        let runner = self.runner.clone();
        let task_id = id.to_owned();
        tasks.insert(
            id.to_owned(),
            tokio::spawn(async move { runner.run(&task_id).await }),
        );
        Ok(())
    }

    fn record(&self, method: &str, id: &str) -> Result<MigrationRecord, ServiceError> {
        self.runner
            .journal
            .migration(id)
            .map_err(ServiceError::Internal)?
            .ok_or_else(|| invalid(method, format!("no migration {id}")))
    }

    /// Back `source_account_id` up; with a target, file each message there
    /// as soon as it is backed up.
    pub(crate) fn start(
        &self,
        source_account_id: &str,
        target_account_id: Option<&str>,
    ) -> Result<String, ServiceError> {
        const METHOD: &str = "migration.start";
        if target_account_id == Some(source_account_id) {
            return Err(invalid(
                METHOD,
                "the source and the target are the same account",
            ));
        }
        let busy = self
            .runner
            .journal
            .migrations()
            .map_err(ServiceError::Internal)?
            .into_iter()
            .any(|record| {
                record.source_account_id == source_account_id
                    && record.phase != MigrationPhase::Restored
            });
        if busy {
            return Err(invalid(
                METHOD,
                "this account already has a migration in progress; finish or discard it first",
            ));
        }
        let id = uuid::Uuid::new_v4().to_string();
        self.runner
            .journal
            .create_migration(&MigrationRecord {
                id: id.clone(),
                source_account_id: source_account_id.to_owned(),
                target_account_id: target_account_id.map(str::to_owned),
                direct: target_account_id.is_some(),
                phase: MigrationPhase::BackingUp,
                error_kind: None,
                error: None,
                created_at: now_seconds(),
                source: None,
            })
            .map_err(ServiceError::Internal)?;
        self.spawn(&id).map_err(ServiceError::Internal)?;
        Ok(id)
    }

    /// File the mail `spec` names into `target_account_id`. The files are
    /// opened first, so a wrong password or an unreadable file is said at
    /// once and leaves nothing behind.
    pub(crate) async fn import(
        &self,
        spec: &ImportSpec,
        target_account_id: &str,
    ) -> Result<MigrationImportAck, ServiceError> {
        if let Err(refused) = LocalMailbox::open(spec).await {
            return Ok(MigrationImportAck {
                migration_id: None,
                refused: Some(refused),
            });
        }
        let id = uuid::Uuid::new_v4().to_string();
        let source = self.runner.seal(spec).map_err(ServiceError::Internal)?;
        self.runner
            .journal
            .create_migration(&MigrationRecord {
                id: id.clone(),
                source_account_id: String::new(),
                target_account_id: Some(target_account_id.to_owned()),
                direct: true,
                phase: MigrationPhase::Restoring,
                error_kind: None,
                error: None,
                created_at: now_seconds(),
                source: Some(source),
            })
            .map_err(ServiceError::Internal)?;
        self.spawn(&id).map_err(ServiceError::Internal)?;
        Ok(MigrationImportAck {
            migration_id: Some(id),
            refused: None,
        })
    }

    /// File a finished backup into `target_account_id`.
    pub(crate) fn restore(&self, id: &str, target_account_id: &str) -> Result<(), ServiceError> {
        const METHOD: &str = "migration.restore";
        let record = self.record(METHOD, id)?;
        if record.source_account_id == target_account_id {
            return Err(invalid(
                METHOD,
                "the target is the account the mail came from",
            ));
        }
        match record.phase {
            MigrationPhase::BackedUp => {}
            MigrationPhase::Restoring
                if record.target_account_id.as_deref() == Some(target_account_id) => {}
            MigrationPhase::BackingUp => {
                return Err(invalid(METHOD, "the backup is not complete yet"));
            }
            MigrationPhase::Restoring | MigrationPhase::Restored => {
                return Err(invalid(
                    METHOD,
                    "this backup was already filed into another account",
                ));
            }
        }
        if self.is_running(id).map_err(ServiceError::Internal)? {
            return Err(invalid(METHOD, "the migration is running"));
        }
        let journal = &self.runner.journal;
        journal
            .set_target(id, target_account_id)
            .map_err(ServiceError::Internal)?;
        journal
            .set_phase(id, MigrationPhase::Restoring)
            .map_err(ServiceError::Internal)?;
        journal
            .set_error(id, None)
            .map_err(ServiceError::Internal)?;
        self.spawn(id).map_err(ServiceError::Internal)
    }

    /// Stop the task; the journal keeps everything done so far.
    pub(crate) fn pause(&self, id: &str) -> Result<(), ServiceError> {
        self.record("migration.pause", id)?;
        if let Some(handle) = self.tasks().map_err(ServiceError::Internal)?.remove(id) {
            handle.abort();
        }
        Ok(())
    }

    /// Start the task again where it stopped.
    pub(crate) fn resume(&self, id: &str) -> Result<(), ServiceError> {
        let record = self.record("migration.resume", id)?;
        if matches!(
            record.phase,
            MigrationPhase::BackingUp | MigrationPhase::Restoring
        ) {
            self.runner
                .journal
                .set_error(id, None)
                .map_err(ServiceError::Internal)?;
            self.spawn(id).map_err(ServiceError::Internal)?;
        }
        Ok(())
    }

    /// Stop the task, then delete the backup and the journal's record. A
    /// migration already gone is not an error, so a replayed discard lands.
    pub(crate) async fn discard(&self, id: &str) -> Result<(), ServiceError> {
        let handle = self.tasks().map_err(ServiceError::Internal)?.remove(id);
        if let Some(handle) = handle {
            handle.abort();
            // Wait for the abort to land so no write races the removal.
            let _ = handle.await;
        }
        let store = self.runner.store.clone();
        let migration_id = id.to_owned();
        tokio::task::spawn_blocking(move || store.remove_migration(&migration_id))
            .await
            .map_err(|error| ServiceError::Internal(format!("remove backup: {error}")))?
            .map_err(ServiceError::Internal)?;
        self.runner
            .journal
            .delete_migration(id)
            .map_err(ServiceError::Internal)
    }

    /// Every migration on this device, newest first.
    pub(crate) fn status(&self) -> Result<Vec<MigrationSummary>, ServiceError> {
        let journal = &self.runner.journal;
        let disk_free_bytes = self.runner.store.free_bytes().ok();
        let mut summaries = Vec::new();
        for record in journal.migrations().map_err(ServiceError::Internal)? {
            let (total_bytes, saved_bytes) = journal
                .byte_totals(&record.id)
                .map_err(ServiceError::Internal)?;
            let folders = journal
                .folder_summaries(&record.id)
                .map_err(ServiceError::Internal)?;
            let running = self
                .is_running(&record.id)
                .map_err(ServiceError::Internal)?;
            let imported_from = match record.source.as_deref() {
                Some(sealed) => Some(
                    self.runner
                        .unseal(sealed)
                        .map_err(ServiceError::Internal)?
                        .label,
                ),
                None => None,
            };
            summaries.push(MigrationSummary {
                imported_from,
                migration_id: record.id,
                source_account_id: record.source_account_id,
                target_account_id: record.target_account_id,
                direct: record.direct,
                phase: record.phase,
                running,
                error_kind: record.error_kind,
                error: record.error,
                created_at: record.created_at,
                total_bytes,
                saved_bytes,
                disk_free_bytes,
                folders,
            });
        }
        Ok(summaries)
    }
}

impl Runner {
    fn seal(&self, spec: &ImportSpec) -> Result<String, String> {
        let text = serde_json::to_string(spec).map_err(|error| error.to_string())?;
        common::crypto::encrypt_value(&self.key, &text)
    }

    fn unseal(&self, sealed: &str) -> Result<ImportSpec, String> {
        let text = common::crypto::decrypt_value(&self.key, sealed)?;
        serde_json::from_str(&text).map_err(|error| error.to_string())
    }

    /// Run a migration to its next resting phase, retrying transient
    /// failures while they still let it progress.
    async fn run(&self, id: &str) {
        let mut attempt = 0usize;
        let mut idle = 0usize;
        loop {
            let before = self.progress(id);
            let outcome = self.run_once(id).await;
            let error = match outcome {
                Ok(()) => {
                    if let Err(error) = self.journal.set_error(id, None) {
                        tracing::warn!(migration = id, %error, "clear migration error");
                    }
                    return;
                }
                Err(error) => error,
            };
            let moved = self.progress(id) != before;
            if moved {
                idle = 0;
            } else {
                idle += 1;
            }
            if !error.transient || idle >= MAX_IDLE_RETRIES {
                tracing::warn!(migration = id, detail = %error.detail, "migration stopped");
                if let Err(journal_error) = self
                    .journal
                    .set_error(id, Some((error.kind, &error.detail)))
                {
                    tracing::warn!(migration = id, %journal_error, "record migration error");
                }
                return;
            }
            tracing::info!(migration = id, detail = %error.detail, "migration retrying");
            if let Err(journal_error) = self
                .journal
                .set_error(id, Some((MigrationErrorKind::Retrying, &error.detail)))
            {
                tracing::warn!(migration = id, %journal_error, "record migration retry");
            }
            let delay = RETRY_DELAYS[attempt.min(RETRY_DELAYS.len() - 1)];
            attempt += 1;
            tokio::time::sleep(delay).await;
        }
    }

    /// Messages read, filed or set aside so far: whether a failed attempt
    /// still moved the migration forward.
    fn progress(&self, id: &str) -> Option<(u64, u64, u64)> {
        let folders = self.journal.folder_summaries(id).ok()?;
        Some(
            folders
                .iter()
                .fold((0, 0, 0), |(saved, filed, skipped), folder| {
                    (
                        saved + folder.saved,
                        filed + folder.filed,
                        skipped + folder.skipped,
                    )
                }),
        )
    }

    async fn access(
        &self,
        side: Side,
        account_id: &str,
    ) -> Result<MailboxTransferAccess, RunError> {
        self.resident
            .mailbox_transfer_access(account_id)
            .await
            .map_err(|error| RunError::from_access(side, &error))
    }

    async fn open_source(&self, account_id: &str) -> Result<TransferSession, RunError> {
        match self.access(Side::Source, account_id).await? {
            MailboxTransferAccess::Imap(access) => access
                .open()
                .await
                .map_err(|error| RunError::from_step(Side::Source, &StepError::Account(error))),
            MailboxTransferAccess::Gmail(_) => Err(RunError::from_access(
                Side::Source,
                &MailboxTransferAccessError::Unsupported("Gmail".into()),
            )),
        }
    }

    async fn open_target(&self, account_id: &str) -> Result<Target, RunError> {
        match self.access(Side::Target, account_id).await? {
            MailboxTransferAccess::Imap(access) => access
                .open()
                .await
                .map(Target::Imap)
                .map_err(|error| RunError::from_step(Side::Target, &StepError::Account(error))),
            MailboxTransferAccess::Gmail(factory) => Ok(Target::Gmail(GmailTarget::new(
                factory.transfer(account_id),
            ))),
        }
    }

    async fn run_once(&self, id: &str) -> Result<(), RunError> {
        let record = self
            .journal
            .migration(id)
            .map_err(RunError::local)?
            .ok_or_else(|| RunError::local(format!("no migration {id}")))?;
        let step = Step {
            journal: &self.journal,
            store: &self.store,
            migration_id: id,
        };
        match record.phase {
            MigrationPhase::BackedUp | MigrationPhase::Restored => Ok(()),
            MigrationPhase::BackingUp => {
                let mut source = self.open_source(&record.source_account_id).await?;
                let outcome = match (record.direct, record.target_account_id.as_deref()) {
                    (true, Some(target_id)) => match self.open_target(target_id).await {
                        Ok(mut target) => {
                            let outcome = direct(&step, &mut source, &mut target).await;
                            target.close().await;
                            outcome
                        }
                        Err(error) => Err(error),
                    },
                    (true, None) => Err(RunError::local("direct migration without a target")),
                    (false, _) => backup(&step, &mut source).await,
                };
                source.close().await;
                outcome?;
                let next = if record.direct {
                    MigrationPhase::Restored
                } else {
                    MigrationPhase::BackedUp
                };
                self.journal.set_phase(id, next).map_err(RunError::local)
            }
            MigrationPhase::Restoring => {
                let target_id = record
                    .target_account_id
                    .ok_or_else(|| RunError::local("restore without a target"))?;
                let mut files = match record.source.as_deref() {
                    Some(sealed) => {
                        let spec = self.unseal(sealed).map_err(RunError::local)?;
                        Some(LocalMailbox::open(&spec).await.map_err(files_error)?)
                    }
                    None => None,
                };
                let mut target = self.open_target(&target_id).await?;
                let outcome = match files.as_mut() {
                    Some(files) => import(&step, files, &mut target).await,
                    None => restore(&step, &mut target).await,
                };
                target.close().await;
                outcome?;
                self.journal
                    .set_phase(id, MigrationPhase::Restored)
                    .map_err(RunError::local)
            }
        }
    }
}

async fn backup<S: SourceMailbox>(step: &Step<'_>, source: &mut S) -> Result<(), RunError> {
    let source_error = |error| RunError::from_step(Side::Source, &error);
    step.inventory(source).await.map_err(source_error)?;
    step.check_disk().map_err(source_error)?;
    for folder in step
        .journal
        .folders(step.migration_id)
        .map_err(RunError::local)?
    {
        step.backup_folder(source, folder.index)
            .await
            .map_err(source_error)?;
    }
    Ok(())
}

async fn restore<T: TargetMailbox>(step: &Step<'_>, target: &mut T) -> Result<(), RunError> {
    let target_error = |error| RunError::from_step(Side::Target, &error);
    let listing = target
        .mailboxes()
        .await
        .map_err(|error| RunError::from_step(Side::Target, &StepError::Account(error)))?;
    for folder in step
        .journal
        .folders(step.migration_id)
        .map_err(RunError::local)?
    {
        let mut octets = FromBackup { drop_filed: false };
        step.restore_folder(target, &mut octets, folder.index, &listing)
            .await
            .map_err(target_error)?;
    }
    Ok(())
}

fn files_error(refusal: ImportRefusal) -> RunError {
    let detail = match refusal {
        ImportRefusal::WrongPassword => "the password no longer opens the archives".to_owned(),
        ImportRefusal::NoMail => "there is no mail in the files any more".to_owned(),
        ImportRefusal::Unreadable(detail) => detail,
    };
    RunError::from_step(Side::Source, &StepError::Files(detail))
}

/// File the mail of `files` straight into `target`, leaving alone what it
/// already holds.
async fn import<S: SourceMailbox, T: TargetMailbox>(
    step: &Step<'_>,
    files: &mut S,
    target: &mut T,
) -> Result<(), RunError> {
    let source_error = |error| RunError::from_step(Side::Source, &error);
    let target_error = |error| RunError::from_step(Side::Target, &error);
    step.inventory(files).await.map_err(source_error)?;
    step.journal
        .drop_empty_folders(step.migration_id)
        .map_err(RunError::local)?;
    step.compare(target).await.map_err(target_error)?;
    let listing = target
        .mailboxes()
        .await
        .map_err(|error| RunError::from_step(Side::Target, &StepError::Account(error)))?;
    for folder in step
        .journal
        .folders(step.migration_id)
        .map_err(RunError::local)?
    {
        step.restore_folder(target, &mut FromSource(files), folder.index, &listing)
            .await
            .map_err(target_error)?;
    }
    Ok(())
}

/// Back up then file one folder at a time, dropping each local copy once
/// filed: the disk only ever holds the messages in flight.
async fn direct<S: SourceMailbox, T: TargetMailbox>(
    step: &Step<'_>,
    source: &mut S,
    target: &mut T,
) -> Result<(), RunError> {
    let source_error = |error| RunError::from_step(Side::Source, &error);
    let target_error = |error| RunError::from_step(Side::Target, &error);
    step.inventory(source).await.map_err(source_error)?;
    let listing = target
        .mailboxes()
        .await
        .map_err(|error| RunError::from_step(Side::Target, &StepError::Account(error)))?;
    for folder in step
        .journal
        .folders(step.migration_id)
        .map_err(RunError::local)?
    {
        step.backup_folder(source, folder.index)
            .await
            .map_err(source_error)?;
        let mut octets = FromBackup { drop_filed: true };
        step.restore_folder(target, &mut octets, folder.index, &listing)
            .await
            .map_err(target_error)?;
    }
    Ok(())
}

/// What the tests against a real server share. They run only when asked for,
/// with `COURLY_REAL_IMAP=host:port` naming a throwaway server that lets
/// anyone in with the password `pw`.
#[cfg(test)]
pub(crate) mod real_server {
    use conduit_imap::{AuthPolicy, Credentials, ImapConfig};
    use service_api::MigrationFolderSummary;

    use super::*;

    pub(crate) async fn log_in(user: &str) -> TransferSession {
        let server = std::env::var("COURLY_REAL_IMAP").expect("COURLY_REAL_IMAP");
        let (host, port) = server.split_once(':').expect("host:port");
        let config = ImapConfig::plaintext(host).with_port(port.parse().expect("port"));
        let credentials = Credentials::password(user, "pw");
        TransferSession::open(
            &config,
            &credentials,
            &AuthPolicy::default().allow_cleartext_without_tls(),
        )
        .await
        .expect("log in")
    }

    /// Import the files of `spec` as the service does, into `user`'s
    /// mailbox.
    pub(crate) async fn import_into(user: &str, spec: &ImportSpec) -> Vec<MigrationFolderSummary> {
        let dir = tempfile::tempdir().expect("tempdir");
        let journal = Journal::in_memory().expect("journal");
        let store = BackupStore::new(dir.path().to_owned(), [7; 32]);
        journal
            .create_migration(&MigrationRecord {
                id: "m".into(),
                source_account_id: String::new(),
                target_account_id: Some(user.into()),
                direct: true,
                phase: MigrationPhase::Restoring,
                error_kind: None,
                error: None,
                created_at: 0,
                source: None,
            })
            .expect("create");
        let step = Step {
            journal: &journal,
            store: &store,
            migration_id: "m",
        };
        let mut files = LocalMailbox::open(spec).await.expect("open");
        let mut target = Target::Imap(log_in(user).await);
        if let Err(error) = import(&step, &mut files, &mut target).await {
            panic!("import: {}", error.detail);
        }
        target.close().await;
        journal.folder_summaries("m").expect("summaries")
    }
}
