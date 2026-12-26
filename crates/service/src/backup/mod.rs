//! Recurring mailbox backup into encrypted zip archives on this computer.
//!
//! Each chosen account gets a full backup (every message of every folder)
//! once a calendar month, then once a day an incremental one holding what
//! arrived since. Each run writes one archive per account into
//! `<destination>/<account>/`, encrypted with AES-256 under a password kept
//! in the keychain. Retention keeps the last few full backups and the
//! incremental ones that follow them, and deletes older archives.
//!
//! Messages are read from the server through the same IMAP session the
//! mailbox migration uses, or the Gmail API ([`gmail`]), not from the local
//! cache, so a backup holds every message whatever the cache keeps. JMAP
//! accounts are reached by neither and fail with a clear error.
//!
//! Archives are restored by the migration engine (`migration.import`); this
//! module lists the restore points of a folder and checks their archives.
//!
//! The schedule runs only while the service does: the Service checks every
//! few minutes, so a run missed while the computer was off happens shortly
//! after the next launch.

mod archive;
mod gmail;
mod journal;
mod password;

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use conduit_imap::{FetchedRaw, TransferInventory, TransferMailbox, TransferRole, TransferSession};
use conduit_types::AccountError;
use jiff::Timestamp;
use jiff::tz::TimeZone;
use mail_files::Role;
use mail_files::archive::{self as archives, Manifest, ManifestFolder, ManifestMessage, OpenError};
use service_api::{
    BackupCheck, BackupConfig, BackupInspectAck, BackupKind, BackupPasswordAck, BackupPoint,
    BackupStatusAck, ImportRefusal, RedactedString, ServiceError,
};
use tokio::task::JoinHandle;

use crate::conduit::ResidentEngine;
use crate::conduit::factory::MailboxTransferAccess;

use archive::{ArchiveWriter, FolderNames, safe_name};
use journal::{AccountHistory, FolderPosition, Journal, Reached};
use password::PasswordStore;

/// After a failed run, the schedule waits this long before trying again.
const RETRY_AFTER_SECONDS: i64 = 3600;
/// Full backups kept per account, at most.
const MAX_KEEP_FULL: u32 = 24;

fn invalid(method: &str, message: impl Into<String>) -> ServiceError {
    ServiceError::InvalidParams {
        method: method.to_owned(),
        message: message.into(),
    }
}

/// What a backup reads, so the run is the same over a real IMAP session and
/// over the in-memory server of the tests.
pub(crate) trait BackupSource: Send {
    fn mailboxes(
        &mut self,
    ) -> impl Future<Output = Result<Vec<TransferMailbox>, AccountError>> + Send;
    fn inventory_after(
        &mut self,
        mailbox: &str,
        after_uid: u32,
    ) -> impl Future<Output = Result<TransferInventory, AccountError>> + Send;
    fn fetch_raw(
        &mut self,
        mailbox: &str,
        uid_validity: u32,
        uid: u32,
    ) -> impl Future<Output = Result<FetchedRaw, AccountError>> + Send;
}

impl BackupSource for TransferSession {
    fn mailboxes(
        &mut self,
    ) -> impl Future<Output = Result<Vec<TransferMailbox>, AccountError>> + Send {
        TransferSession::mailboxes(self)
    }

    fn inventory_after(
        &mut self,
        mailbox: &str,
        after_uid: u32,
    ) -> impl Future<Output = Result<TransferInventory, AccountError>> + Send {
        TransferSession::inventory_after(self, mailbox, after_uid)
    }

    fn fetch_raw(
        &mut self,
        mailbox: &str,
        uid_validity: u32,
        uid: u32,
    ) -> impl Future<Output = Result<FetchedRaw, AccountError>> + Send {
        TransferSession::fetch_raw(self, mailbox, uid_validity, uid)
    }
}

/// What the schedule owes an account now: a full backup when this calendar
/// month has none yet, an incremental one when today has no backup yet.
/// Nothing within an hour of a failed run. `forced` (Back up now) always
/// runs, incremental when nothing is due.
fn due(history: AccountHistory, now: i64, tz: &TimeZone, forced: bool) -> Option<BackupKind> {
    let date = |seconds: i64| {
        Timestamp::from_second(seconds)
            .ok()
            .map(|timestamp| timestamp.to_zoned(tz.clone()).date())
    };
    let today = date(now)?;
    let owed = match history.last_full.and_then(date) {
        Some(full) if full.year() == today.year() && full.month() == today.month() => {
            match history.last_success.and_then(date) {
                Some(last) if last == today => None,
                _ => Some(BackupKind::Incremental),
            }
        }
        _ => Some(BackupKind::Full),
    };
    if forced {
        return Some(owed.unwrap_or(BackupKind::Incremental));
    }
    let backing_off = history
        .last_failure
        .is_some_and(|failed_at| now - failed_at < RETRY_AFTER_SECONDS);
    if backing_off { None } else { owed }
}

fn archived_role(role: TransferRole) -> Role {
    match role {
        TransferRole::Inbox => Role::Inbox,
        TransferRole::Sent => Role::Sent,
        TransferRole::Drafts => Role::Drafts,
        TransferRole::Trash => Role::Trash,
        TransferRole::Junk => Role::Junk,
        TransferRole::Archive => Role::Archive,
    }
}

/// Read what `kind` asks of every folder into `writer`, and return the
/// folder positions to record once the archive is complete, with the list
/// of what went in.
async fn archive_account<S: BackupSource>(
    source: &mut S,
    kind: BackupKind,
    positions: &HashMap<String, FolderPosition>,
    writer: &ArchiveWriter,
) -> Result<(HashMap<String, FolderPosition>, Manifest), String> {
    let mut manifest = Manifest::default();
    let mut names = FolderNames::default();
    let mut next = HashMap::new();
    let listed = source
        .mailboxes()
        .await
        .map_err(|error| error.to_string())?;
    for mailbox in listed
        .iter()
        .filter(|mailbox| mailbox.selectable && !mailbox.virtual_view)
    {
        let stored = match kind {
            BackupKind::Full => None,
            BackupKind::Incremental => positions.get(&mailbox.name).copied(),
        };
        let mut found = source
            .inventory_after(&mailbox.name, stored.map_or(0, |p| p.last_uid))
            .await
            .map_err(|error| error.to_string())?;
        // A renumbered folder: its old UIDs mean nothing now, so all of it
        // goes into this archive.
        let previous = stored.filter(|p| p.uid_validity == found.uid_validity);
        if stored.is_some() && previous.is_none() {
            found = source
                .inventory_after(&mailbox.name, 0)
                .await
                .map_err(|error| error.to_string())?;
        }
        let folder = names.name(&mailbox.path);
        let last_uid = found
            .entries
            .last()
            .map(|entry| entry.uid)
            .unwrap_or_else(|| previous.map_or(0, |p| p.last_uid));
        let place = manifest.folders.len();
        manifest.folders.push(ManifestFolder {
            path: mailbox.path.clone(),
            role: mailbox.role.map(archived_role),
        });
        for message in found.entries {
            let uid = message.uid;
            match source
                .fetch_raw(&mailbox.name, found.uid_validity, uid)
                .await
                .map_err(|error| error.to_string())?
            {
                FetchedRaw::Message(raw) => {
                    let entry = format!("{folder}/{uid}.eml");
                    writer.add(entry.clone(), raw).await?;
                    manifest.messages.push(ManifestMessage {
                        entry,
                        folder: place,
                        received_at: message.internal_date,
                        seen: message.seen,
                        message_id: message.message_id,
                        labels: Vec::new(),
                    });
                }
                FetchedRaw::Gone => {}
                FetchedRaw::UidValidityChanged => {
                    return Err(format!(
                        "folder {} was renumbered during the backup",
                        mailbox.name
                    ));
                }
            }
        }
        next.insert(
            mailbox.name.clone(),
            FolderPosition {
                uid_validity: found.uid_validity,
                last_uid,
            },
        );
    }
    Ok((next, manifest))
}

/// Delete the `.part` files a run cut short left behind.
fn remove_unfinished(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path
            .extension()
            .is_some_and(|extension| extension == "part")
            && let Err(error) = std::fs::remove_file(&path)
        {
            tracing::warn!(path = %path.display(), %error, "remove unfinished backup archive");
        }
    }
}

fn zip_time(now: &jiff::Zoned) -> zip::DateTime {
    let part = |value: i8| u8::try_from(value).unwrap_or_default();
    u16::try_from(now.year())
        .ok()
        .and_then(|year| {
            zip::DateTime::from_date_and_time(
                year,
                part(now.month()),
                part(now.day()),
                part(now.hour()),
                part(now.minute()),
                part(now.second()),
            )
            .ok()
        })
        .unwrap_or_default()
}

struct Inner {
    journal: Journal,
    passwords: PasswordStore,
    resident: ResidentEngine,
    task: Mutex<Option<JoinHandle<()>>>,
    /// The archives being checked, or the last ones that were.
    check: Mutex<Option<BackupCheck>>,
    /// The service is closing: a check stops at its next message.
    stopping: AtomicBool,
}

#[derive(Clone)]
pub(crate) struct BackupService {
    inner: Arc<Inner>,
}

impl BackupService {
    /// Open the journal under `dir`. The password lives in the keychain,
    /// keyed by `app_data_dir`.
    pub(crate) fn open(
        dir: &Path,
        app_data_dir: &Path,
        password_in_memory: bool,
        resident: ResidentEngine,
    ) -> Result<Self, String> {
        std::fs::create_dir_all(dir)
            .map_err(|error| format!("create {}: {error}", dir.display()))?;
        Ok(Self {
            inner: Arc::new(Inner {
                journal: Journal::open(&dir.join("backup.db"))?,
                passwords: PasswordStore::new(app_data_dir, password_in_memory),
                resident,
                task: Mutex::new(None),
                check: Mutex::new(None),
                stopping: AtomicBool::new(false),
            }),
        })
    }

    fn running(&self) -> Result<bool, String> {
        Ok(self
            .inner
            .task
            .lock()
            .map_err(|_| "backup task slot poisoned".to_owned())?
            .as_ref()
            .is_some_and(|handle| !handle.is_finished()))
    }

    pub(crate) fn status(&self) -> Result<BackupStatusAck, ServiceError> {
        Ok(BackupStatusAck {
            config: self
                .inner
                .journal
                .config()
                .map_err(ServiceError::Internal)?,
            running: self.running().map_err(ServiceError::Internal)?,
            runs: self
                .inner
                .journal
                .last_runs()
                .map_err(ServiceError::Internal)?,
            check: self.inner.check().clone(),
        })
    }

    pub(crate) fn set_config(&self, config: &BackupConfig) -> Result<(), ServiceError> {
        const METHOD: &str = "backup.set_config";
        if !Path::new(&config.destination).is_absolute() {
            return Err(invalid(METHOD, "the destination must be an absolute path"));
        }
        if !(1..=MAX_KEEP_FULL).contains(&config.keep_full) {
            return Err(invalid(
                METHOD,
                format!("keep between 1 and {MAX_KEEP_FULL} full backups"),
            ));
        }
        let mut seen = HashSet::new();
        for account in &config.accounts {
            if account.account_id.is_empty() || account.label.trim().is_empty() {
                return Err(invalid(METHOD, "every account needs an id and a name"));
            }
            if !seen.insert(account.account_id.as_str()) {
                return Err(invalid(METHOD, "an account is listed twice"));
            }
        }
        self.inner
            .journal
            .set_config(config)
            .map_err(ServiceError::Internal)
    }

    /// The archives' password, created on the first call.
    pub(crate) async fn password(&self) -> Result<BackupPasswordAck, ServiceError> {
        let inner = Arc::clone(&self.inner);
        let password = tokio::task::spawn_blocking(move || inner.passwords.get_or_create())
            .await
            .map_err(|error| ServiceError::Internal(format!("backup password: {error}")))?
            .map_err(ServiceError::Internal)?;
        Ok(BackupPasswordAck {
            password: RedactedString::new(password),
        })
    }

    /// `typed`, or the password this computer's own backups use; `None` when
    /// there is neither.
    pub(crate) async fn password_for(
        &self,
        typed: Option<RedactedString>,
    ) -> Result<Option<String>, ServiceError> {
        if let Some(typed) = typed {
            return Ok(Some(typed.into_inner()));
        }
        let inner = Arc::clone(&self.inner);
        tokio::task::spawn_blocking(move || inner.passwords.existing())
            .await
            .map_err(|error| ServiceError::Internal(format!("backup password: {error}")))?
            .map_err(ServiceError::Internal)
    }

    /// The restore points in `dir`, newest first.
    pub(crate) async fn inspect(&self, dir: String) -> Result<BackupInspectAck, ServiceError> {
        let points = tokio::task::spawn_blocking(move || archives::restore_points(Path::new(&dir)))
            .await
            .map_err(|error| ServiceError::Internal(format!("list the backups: {error}")))?
            .map_err(|message| invalid("backup.inspect", message))?;
        Ok(BackupInspectAck {
            points: points
                .into_iter()
                .map(|point| BackupPoint {
                    label: point.label,
                    archives: point
                        .archives
                        .iter()
                        .map(|path| path.to_string_lossy().into_owned())
                        .collect(),
                    from: point.from,
                    to: point.to,
                    complete: point.complete,
                    bytes: point.bytes,
                })
                .collect(),
        })
    }

    /// Start reading every message of `archives`. Ignored while a check is
    /// under way.
    pub(crate) async fn verify(
        &self,
        archives: Vec<String>,
        typed: Option<RedactedString>,
    ) -> Result<(), ServiceError> {
        let password = self.password_for(typed).await?;
        {
            let mut check = self.inner.check();
            if check.as_ref().is_some_and(|check| check.running) {
                return Ok(());
            }
            *check = Some(BackupCheck {
                archives: archives.clone(),
                running: password.is_some(),
                refused: password.is_none().then_some(ImportRefusal::WrongPassword),
                ..BackupCheck::default()
            });
        }
        if let Some(password) = password {
            let inner = Arc::clone(&self.inner);
            tokio::task::spawn_blocking(move || inner.run_check(&archives, &password));
        }
        Ok(())
    }

    /// Back every chosen account up now. Ignored while a run is under way.
    pub(crate) fn run_now(&self) -> Result<(), ServiceError> {
        self.spawn(true).map_err(ServiceError::Internal)
    }

    /// The schedule's check: start a run when the backup is switched on and
    /// an account is owed one.
    pub(crate) fn tick(&self) -> Result<(), String> {
        let Some(config) = self.inner.journal.config()? else {
            return Ok(());
        };
        if !config.enabled {
            return Ok(());
        }
        let now = Timestamp::now().as_second();
        let tz = TimeZone::system();
        for account in &config.accounts {
            let history = self.inner.journal.history(&account.account_id)?;
            if due(history, now, &tz, false).is_some() {
                return self.spawn(false);
            }
        }
        Ok(())
    }

    /// Stop the run in progress, for the service shutdown. The accounts it
    /// had not finished stay owed a backup, which the schedule runs again
    /// after the next launch.
    pub(crate) async fn shutdown(&self) {
        self.inner.stopping.store(true, Ordering::Relaxed);
        let handle = match self.inner.task.lock() {
            Ok(mut slot) => slot.take(),
            Err(_) => {
                log::warn!("backup shutdown: task slot poisoned");
                return;
            }
        };
        let Some(handle) = handle else {
            return;
        };
        handle.abort();
        if let Err(error) = handle.await
            && !error.is_cancelled()
        {
            log::warn!("backup task join error during shutdown: {error}");
        }
    }

    fn spawn(&self, forced: bool) -> Result<(), String> {
        let mut slot = self
            .inner
            .task
            .lock()
            .map_err(|_| "backup task slot poisoned".to_owned())?;
        if slot.as_ref().is_some_and(|handle| !handle.is_finished()) {
            return Ok(());
        }
        let inner = Arc::clone(&self.inner);
        *slot = Some(tokio::spawn(async move { inner.run_all(forced).await }));
        Ok(())
    }
}

impl Inner {
    fn check(&self) -> MutexGuard<'_, Option<BackupCheck>> {
        // It only holds counts: what a panic left there is still readable.
        self.check.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn run_check(&self, paths: &[String], password: &str) {
        let paths: Vec<PathBuf> = paths.iter().map(PathBuf::from).collect();
        let outcome = archives::check(&paths, password, &mut |done, total| {
            if self.stopping.load(Ordering::Relaxed) {
                return false;
            }
            if let Some(check) = self.check().as_mut() {
                check.done = done;
                check.total = total;
            }
            true
        });
        if let Some(check) = self.check().as_mut() {
            check.running = false;
            match outcome {
                Ok(checked) => check.damaged = checked.damaged,
                Err(OpenError::WrongPassword) => check.refused = Some(ImportRefusal::WrongPassword),
                Err(OpenError::Unreadable(detail)) => {
                    check.refused = Some(ImportRefusal::Unreadable(detail));
                }
            }
        }
    }

    async fn run_all(self: Arc<Self>, forced: bool) {
        let config = match self.journal.config() {
            Ok(Some(config)) => config,
            Ok(None) => return,
            Err(error) => {
                tracing::warn!(%error, "read backup config");
                return;
            }
        };
        let tz = TimeZone::system();
        let passwords = Arc::clone(&self);
        let password = tokio::task::spawn_blocking(move || passwords.passwords.get_or_create())
            .await
            .map_err(|error| format!("backup password: {error}"))
            .and_then(|password| password);
        for account in &config.accounts {
            let now = Timestamp::now().as_second();
            let kind = match self.journal.history(&account.account_id) {
                Ok(history) => due(history, now, &tz, forced),
                Err(error) => {
                    tracing::warn!(account = %account.account_id, %error, "read backup history");
                    continue;
                }
            };
            let Some(kind) = kind else {
                continue;
            };
            let run_id = match self.journal.start_run(&account.account_id, kind, now) {
                Ok(id) => id,
                Err(error) => {
                    tracing::warn!(account = %account.account_id, %error, "record backup run");
                    continue;
                }
            };
            let outcome = match &password {
                Ok(password) => self.archive(&config, account, kind, password.clone()).await,
                Err(error) => Err(error.clone()),
            };
            let finished_at = Timestamp::now().as_second();
            let recorded = match outcome {
                Ok((archive, written, reached)) => self
                    .journal
                    .finish_run(
                        run_id,
                        finished_at,
                        (written.messages, written.bytes),
                        archive.as_ref().and_then(|path| path.to_str()),
                        &reached,
                    )
                    .and_then(|()| self.prune(&account.account_id, config.keep_full)),
                Err(error) => {
                    tracing::warn!(account = %account.account_id, %error, "backup failed");
                    self.journal.fail_run(run_id, finished_at, &error)
                }
            };
            if let Err(error) = recorded {
                tracing::warn!(account = %account.account_id, %error, "record backup outcome");
            }
        }
    }

    async fn archive(
        &self,
        config: &BackupConfig,
        account: &service_api::BackupAccount,
        kind: BackupKind,
        password: String,
    ) -> Result<(Option<PathBuf>, archive::Written, Reached), String> {
        let dir = Path::new(&config.destination).join(safe_name(&account.label));
        std::fs::create_dir_all(&dir)
            .map_err(|error| format!("create {}: {error}", dir.display()))?;
        remove_unfinished(&dir);
        let access = self
            .resident
            .mailbox_transfer_access(&account.account_id)
            .await
            .map_err(|error| error.to_string())?;
        let now = jiff::Zoned::now();
        let label = match kind {
            BackupKind::Full => "full",
            BackupKind::Incremental => "incremental",
        };
        let path = dir.join(format!("{}-{label}.zip", now.strftime("%Y-%m-%d-%H%M%S")));
        let writer = ArchiveWriter::create(path, password, zip_time(&now));
        let (reached, manifest) = match self.read(&account.account_id, kind, access, &writer).await
        {
            Ok(read) => read,
            Err(error) => {
                writer.abandon().await;
                return Err(error);
            }
        };
        let kept = writer.finish(kind == BackupKind::Full, &manifest).await?;
        let (archive, written) = match kept {
            Some((path, written)) => (Some(path), written),
            None => (
                None,
                archive::Written {
                    messages: 0,
                    bytes: 0,
                },
            ),
        };
        Ok((archive, written, reached))
    }

    /// Read the account into `writer`.
    async fn read(
        &self,
        account_id: &str,
        kind: BackupKind,
        access: MailboxTransferAccess,
        writer: &ArchiveWriter,
    ) -> Result<(Reached, Manifest), String> {
        match access {
            MailboxTransferAccess::Imap(access) => {
                let positions = self.journal.positions(account_id)?;
                let mut session = access.open().await.map_err(|error| error.to_string())?;
                let outcome = archive_account(&mut session, kind, &positions, writer).await;
                session.close().await;
                outcome.map(|(next, manifest)| (Reached::Folders(next), manifest))
            }
            MailboxTransferAccess::Gmail(factory) => {
                let archived = match kind {
                    BackupKind::Full => HashSet::new(),
                    BackupKind::Incremental => self.journal.archived_ids(account_id)?,
                };
                let transfer = factory.transfer(account_id);
                let outcome = gmail::archive_account(&transfer, &archived, writer).await;
                transfer.close();
                outcome.map(|(ids, manifest)| (Reached::Messages(ids), manifest))
            }
        }
    }

    /// Delete the archives retention no longer keeps.
    fn prune(&self, account_id: &str, keep_full: u32) -> Result<(), String> {
        for (run_id, path) in self.journal.expired_archives(account_id, keep_full)? {
            match std::fs::remove_file(&path) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => {
                    tracing::warn!(%path, %error, "delete expired backup archive");
                    continue;
                }
            }
            self.journal.mark_pruned(run_id)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::io::Read as _;

    use conduit_imap::TransferEntry;
    use mail_files::archive::{BackupArchives, MANIFEST};
    use mail_files::{MailSource as _, Octets};

    use super::*;

    /// UIDVALIDITY and messages by UID, per folder.
    type FakeFolder = (u32, BTreeMap<u32, Vec<u8>>);

    #[derive(Default)]
    struct FakeServer {
        folders: BTreeMap<String, FakeFolder>,
    }

    impl FakeServer {
        fn put(&mut self, folder: &str, uid: u32, body: &str) {
            self.folders
                .entry(folder.to_owned())
                .or_insert_with(|| (1, BTreeMap::new()))
                .1
                .insert(uid, body.as_bytes().to_vec());
        }
    }

    impl BackupSource for FakeServer {
        async fn mailboxes(&mut self) -> Result<Vec<TransferMailbox>, AccountError> {
            let mut listed: Vec<TransferMailbox> = self
                .folders
                .keys()
                .map(|name| TransferMailbox {
                    name: name.clone(),
                    path: name.split('/').map(str::to_owned).collect(),
                    role: (name == "INBOX").then_some(TransferRole::Inbox),
                    selectable: true,
                    virtual_view: false,
                })
                .collect();
            listed.push(TransferMailbox {
                name: "[Gmail]/All Mail".into(),
                path: vec!["[Gmail]".into(), "All Mail".into()],
                role: None,
                selectable: true,
                virtual_view: true,
            });
            Ok(listed)
        }

        async fn inventory_after(
            &mut self,
            mailbox: &str,
            after_uid: u32,
        ) -> Result<TransferInventory, AccountError> {
            let (uid_validity, messages) = &self.folders[mailbox];
            Ok(TransferInventory {
                uid_validity: *uid_validity,
                entries: messages
                    .iter()
                    .filter(|(uid, _)| **uid > after_uid)
                    .map(|(uid, raw)| TransferEntry {
                        uid: *uid,
                        internal_date: Some(i64::from(*uid) * 1000),
                        seen: *uid != 2,
                        size: raw.len() as u64,
                        message_id: Some(format!("<{uid}@{mailbox}>")),
                    })
                    .collect(),
            })
        }

        async fn fetch_raw(
            &mut self,
            mailbox: &str,
            uid_validity: u32,
            uid: u32,
        ) -> Result<FetchedRaw, AccountError> {
            let (current, messages) = &self.folders[mailbox];
            if *current != uid_validity {
                return Ok(FetchedRaw::UidValidityChanged);
            }
            Ok(messages
                .get(&uid)
                .map_or(FetchedRaw::Gone, |raw| FetchedRaw::Message(raw.clone())))
        }
    }

    fn entries(path: &Path, password: &str) -> Vec<(String, String)> {
        let mut archive =
            zip::ZipArchive::new(std::fs::File::open(path).expect("open")).expect("zip");
        let names: Vec<String> = archive
            .file_names()
            .map(|name| name.map(std::borrow::Cow::into_owned))
            .collect::<Result<Vec<_>, _>>()
            .expect("names")
            .into_iter()
            .filter(|name| name != MANIFEST)
            .collect();
        let mut out: Vec<(String, String)> = names
            .into_iter()
            .map(|name| {
                let mut entry = archive
                    .by_name_decrypt(&name, password.as_bytes())
                    .expect("decrypt");
                let mut body = String::new();
                entry.read_to_string(&mut body).expect("read");
                (name, body)
            })
            .collect();
        out.sort();
        out
    }

    async fn run(
        server: &mut FakeServer,
        kind: BackupKind,
        positions: &HashMap<String, FolderPosition>,
        path: PathBuf,
    ) -> (Option<PathBuf>, HashMap<String, FolderPosition>) {
        let writer = ArchiveWriter::create(path, "pw".into(), zip::DateTime::default());
        let (next, manifest) = archive_account(server, kind, positions, &writer)
            .await
            .expect("archive");
        let kept = writer
            .finish(kind == BackupKind::Full, &manifest)
            .await
            .expect("finish")
            .map(|(path, _)| path);
        (kept, next)
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_full_backup_then_an_incremental_one_holds_each_message_once() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut server = FakeServer::default();
        server.put("INBOX", 1, "one");
        server.put("INBOX", 2, "two");
        server.put("Work/2026", 5, "five");

        let (full, positions) = run(
            &mut server,
            BackupKind::Full,
            &HashMap::new(),
            dir.path().join("full.zip"),
        )
        .await;
        assert_eq!(
            entries(&full.expect("full kept"), "pw"),
            [
                ("INBOX/1.eml".to_owned(), "one".to_owned()),
                ("INBOX/2.eml".to_owned(), "two".to_owned()),
                ("Work/2026/5.eml".to_owned(), "five".to_owned()),
            ]
        );

        let (nothing, same) = run(
            &mut server,
            BackupKind::Incremental,
            &positions,
            dir.path().join("empty.zip"),
        )
        .await;
        assert_eq!(
            nothing, None,
            "an incremental run with nothing new writes no archive"
        );
        assert_eq!(same, positions);

        server.put("INBOX", 3, "three");
        let (incremental, _) = run(
            &mut server,
            BackupKind::Incremental,
            &positions,
            dir.path().join("incr.zip"),
        )
        .await;
        let incremental = incremental.expect("kept");
        assert_eq!(
            entries(&incremental, "pw"),
            [("INBOX/3.eml".to_owned(), "three".to_owned())]
        );

        let archives = [dir.path().join("full.zip"), incremental];
        let mut restored = BackupArchives::open(&archives, "pw").expect("open");
        let folders = restored.folders().expect("folders");
        assert_eq!(folders[0].role, Some(Role::Inbox));
        assert_eq!(folders[1].path, ["Work", "2026"]);
        let inbox = restored.scan(&folders[0].key).expect("scan");
        let seen: Vec<bool> = inbox.iter().map(|message| message.seen).collect();
        assert_eq!(seen, [true, false, true]);
        assert_eq!(inbox[2].received_at, Some(3000));
        assert_eq!(
            restored.read(&folders[0].key, inbox[2].id).expect("read"),
            Octets::Message(b"three".to_vec())
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_renumbered_folder_goes_whole_into_the_next_incremental() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut server = FakeServer::default();
        server.put("INBOX", 1, "one");
        server.put("INBOX", 2, "two");
        let (_, positions) = run(
            &mut server,
            BackupKind::Full,
            &HashMap::new(),
            dir.path().join("full.zip"),
        )
        .await;
        let inbox = server.folders.get_mut("INBOX").expect("inbox");
        inbox.0 = 2;
        inbox.1 = BTreeMap::from([(1, b"one".to_vec()), (2, b"two".to_vec())]);
        let (incremental, next) = run(
            &mut server,
            BackupKind::Incremental,
            &positions,
            dir.path().join("incr.zip"),
        )
        .await;
        assert_eq!(entries(&incremental.expect("kept"), "pw").len(), 2);
        assert_eq!(next["INBOX"].uid_validity, 2);
    }

    fn at(date: &str) -> i64 {
        date.parse::<jiff::civil::DateTime>()
            .expect("date")
            .to_zoned(TimeZone::UTC)
            .expect("zoned")
            .timestamp()
            .as_second()
    }

    #[test]
    fn the_schedule_owes_a_full_backup_each_month_and_an_incremental_each_day() {
        let tz = TimeZone::UTC;
        let now = at("2026-12-05T10:00");
        let history =
            |full: Option<&str>, success: Option<&str>, failure: Option<&str>| AccountHistory {
                last_full: full.map(at),
                last_success: success.map(at),
                last_failure: failure.map(at),
            };
        assert_eq!(
            due(history(None, None, None), now, &tz, false),
            Some(BackupKind::Full)
        );
        assert_eq!(
            due(
                history(Some("2026-11-30T23:00"), Some("2026-12-04T09:00"), None),
                now,
                &tz,
                false
            ),
            Some(BackupKind::Full),
            "a new month owes a full backup"
        );
        assert_eq!(
            due(
                history(Some("2026-12-01T09:00"), Some("2026-12-04T09:00"), None),
                now,
                &tz,
                false
            ),
            Some(BackupKind::Incremental)
        );
        assert_eq!(
            due(
                history(Some("2026-12-01T09:00"), Some("2026-12-05T08:00"), None),
                now,
                &tz,
                false
            ),
            None,
            "today is done"
        );
        assert_eq!(
            due(
                history(Some("2026-12-01T09:00"), Some("2026-12-05T08:00"), None),
                now,
                &tz,
                true
            ),
            Some(BackupKind::Incremental),
            "Back up now always runs"
        );
        assert_eq!(
            due(
                history(
                    Some("2026-12-01T09:00"),
                    Some("2026-12-04T09:00"),
                    Some("2026-12-05T09:30")
                ),
                now,
                &tz,
                false
            ),
            None,
            "a run that just failed waits an hour"
        );
    }

    /// See `migration::real_server` for the server it needs.
    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "needs a real IMAP server, named by COURLY_REAL_IMAP"]
    async fn a_backup_of_a_real_mailbox_restores_into_another_without_duplicates() {
        use crate::migration::real_server::{import_into, log_in};
        use crate::migration::{ImportFiles, ImportSpec};

        let run_id = uuid::Uuid::new_v4().simple().to_string();
        let from = format!("from-{run_id}@example.test");
        let to = format!("to-{run_id}@example.test");
        let mut old = log_in(&from).await;
        let inbox = old.ensure_mailbox(&["INBOX".into()]).await.expect("inbox");
        let nested = old
            .ensure_mailbox(&["Clients".into(), "Été 2026".into()])
            .await
            .expect("nested");
        for (folder, id, date, seen) in [
            (&inbox, "1", 1_700_000_000, true),
            (&inbox, "2", 1_700_100_000, false),
            (&nested, "3", 1_600_000_000, true),
        ] {
            let raw = format!("Message-ID: <{id}@old>\r\nSubject: {id}\r\n\r\nbody {id}\r\n");
            old.append(folder, raw.as_bytes(), Some(date), seen)
                .await
                .expect("append");
        }
        let plain = b"Subject: no id\r\n\r\nbody\r\n";
        old.append(&inbox, plain, Some(1_700_200_000), true)
            .await
            .expect("append");

        let dir = tempfile::tempdir().expect("tempdir");
        let full = dir.path().join("2026-12-01-090000-full.zip");
        let writer = ArchiveWriter::create(full.clone(), "pw".into(), zip::DateTime::default());
        let (_, manifest) = archive_account(&mut old, BackupKind::Full, &HashMap::new(), &writer)
            .await
            .expect("back up");
        writer.finish(true, &manifest).await.expect("finish");
        old.close().await;

        let spec = |under: Option<&str>| ImportSpec {
            files: ImportFiles::Backup {
                archives: vec![full.clone()],
                password: "pw".into(),
            },
            label: "backup".into(),
            under: under.map(str::to_owned),
        };
        let first = import_into(&to, &spec(None)).await;
        assert_eq!(first.iter().map(|folder| folder.filed).sum::<u64>(), 4);
        assert!(
            first
                .iter()
                .all(service_api::MigrationFolderSummary::settled)
        );

        let mut new = log_in(&to).await;
        let found = new.inventory(&inbox).await.expect("inventory").entries;
        let shown: Vec<(Option<&str>, Option<i64>, bool)> = found
            .iter()
            .map(|entry| (entry.message_id.as_deref(), entry.internal_date, entry.seen))
            .collect();
        assert_eq!(
            shown,
            [
                (Some("<1@old>"), Some(1_700_000_000), true),
                (Some("<2@old>"), Some(1_700_100_000), false),
                (None, Some(1_700_200_000), true),
            ]
        );
        assert_eq!(new.message_count(&nested).await.expect("count"), 1);
        new.close().await;

        for under in [None, Some("Imported")] {
            let again = import_into(&to, &spec(under)).await;
            assert_eq!(again.iter().map(|folder| folder.filed).sum::<u64>(), 0);
            let known: u64 = again.iter().map(|folder| folder.already_there).sum();
            assert_eq!(known, 4, "everything was there already");
        }
        let new = log_in(&to).await;
        let folders = new.mailboxes().await.expect("folders");
        assert!(folders.iter().all(|folder| folder.path[0] != "Imported"));
        new.close().await;

        let apart = import_into(&from.replace("from", "apart"), &spec(Some("Q1/Q2"))).await;
        assert_eq!(apart.iter().map(|folder| folder.filed).sum::<u64>(), 4);
        assert!(
            apart
                .iter()
                .all(service_api::MigrationFolderSummary::settled)
        );
    }
}
