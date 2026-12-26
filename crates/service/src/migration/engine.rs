//! The migration steps, written against two small mailbox traits so they run
//! the same over a real IMAP session and over the in-memory servers of the
//! tests.
//!
//! Backup: list the old mailbox's folders, inventory each (no bodies), check
//! the disk can hold what is left, then read every message into the backup.
//! Restore: map each folder to the new mailbox (by role first, then by path,
//! creating what is missing), count the folder, file every backed-up message
//! with its arrival date and read state, then count again.
//!
//! Import: mail in files on this computer goes straight from them to the new
//! mailbox. Its folders are inventoried the same way, compared once with
//! what the new mailbox holds, then filed like a backup.
//!
//! Every step is resumable: the journal says what is done, and a message
//! whose upload outcome is unknown is looked up in the new mailbox before
//! it is filed again.

use std::future::Future;

use conduit_imap::{FetchedRaw, TransferMailbox, TransferProbe, TransferRole, TransferSession};
use conduit_types::{AccountError, AccountErrorKind, ServerErrorKind};

use super::journal::{FolderRecord, InventoriedMessage, Journal, MessageRecord, MessageState};
use super::store::BackupStore;

/// Room kept free on the disk beyond what the backup needs, as a share of
/// the backup's size: the journal grows too, and a full disk breaks the rest
/// of the machine, not just the migration.
const DISK_MARGIN_PERCENT: u64 = 10;

/// A folder's messages, under the numbering its UIDs belong to.
pub(crate) struct SourceInventory {
    pub(crate) uid_validity: u32,
    pub(crate) messages: Vec<InventoriedMessage>,
}

/// What reading one message gave.
pub(crate) enum Fetched {
    Message(Vec<u8>),
    /// Deleted since it was listed.
    Gone,
    /// The folder's UIDs no longer mean the messages listed.
    Renumbered,
    /// There, but damaged: the others can still be read.
    Unreadable(String),
}

/// A message to look for in the new mailbox before anything is filed.
pub(crate) struct Candidate {
    pub(crate) probe: TransferProbe,
    /// It comes from a Trash or Spam folder, so a copy in one counts.
    pub(crate) discarded: bool,
}

pub(crate) trait SourceMailbox: Send {
    fn mailboxes(&mut self)
    -> impl Future<Output = Result<Vec<TransferMailbox>, StepError>> + Send;
    fn inventory(
        &mut self,
        mailbox: &str,
    ) -> impl Future<Output = Result<SourceInventory, StepError>> + Send;
    fn fetch_raw(
        &mut self,
        mailbox: &str,
        uid_validity: u32,
        uid: u32,
    ) -> impl Future<Output = Result<Fetched, StepError>> + Send;
}

pub(crate) trait TargetMailbox: Send {
    fn mailboxes(
        &mut self,
    ) -> impl Future<Output = Result<Vec<TransferMailbox>, AccountError>> + Send;
    fn ensure_mailbox(
        &mut self,
        path: &[String],
    ) -> impl Future<Output = Result<String, AccountError>> + Send;
    /// File `raw` as `message` says: when it arrived, whether it was read,
    /// its labels.
    fn append(
        &mut self,
        mailbox: &str,
        raw: &[u8],
        message: &MessageRecord,
    ) -> impl Future<Output = Result<(), AccountError>> + Send;
    fn contains(
        &mut self,
        mailbox: &str,
        probe: &TransferProbe,
    ) -> impl Future<Output = Result<bool, AccountError>> + Send;
    fn message_count(
        &mut self,
        mailbox: &str,
    ) -> impl Future<Output = Result<u32, AccountError>> + Send;
    /// For each of `candidates`, whether the mailbox holds it in any folder.
    fn already_there(
        &mut self,
        candidates: &[Candidate],
    ) -> impl Future<Output = Result<Vec<bool>, AccountError>> + Send;
}

impl SourceMailbox for TransferSession {
    async fn mailboxes(&mut self) -> Result<Vec<TransferMailbox>, StepError> {
        Ok(TransferSession::mailboxes(self).await?)
    }

    async fn inventory(&mut self, mailbox: &str) -> Result<SourceInventory, StepError> {
        let inventory = TransferSession::inventory(self, mailbox).await?;
        Ok(SourceInventory {
            uid_validity: inventory.uid_validity,
            messages: inventory
                .entries
                .into_iter()
                .map(|entry| InventoriedMessage {
                    uid: entry.uid,
                    internal_date: entry.internal_date,
                    seen: entry.seen,
                    size: entry.size,
                    message_id: entry.message_id,
                    labels: Vec::new(),
                })
                .collect(),
        })
    }

    async fn fetch_raw(
        &mut self,
        mailbox: &str,
        uid_validity: u32,
        uid: u32,
    ) -> Result<Fetched, StepError> {
        let fetched = TransferSession::fetch_raw(self, mailbox, uid_validity, uid).await?;
        Ok(match fetched {
            FetchedRaw::Message(raw) => Fetched::Message(raw),
            FetchedRaw::Gone => Fetched::Gone,
            FetchedRaw::UidValidityChanged => Fetched::Renumbered,
        })
    }
}

/// Where the messages to file are read from.
pub(crate) trait Octets: Send {
    /// The state of a message that can be read here.
    const READY: MessageState;
    fn read(
        &mut self,
        step: &Step<'_>,
        folder: &FolderRecord,
        uid: u32,
    ) -> impl Future<Output = Result<Fetched, StepError>> + Send;
    /// The message is in the new mailbox now.
    fn filed(&mut self, step: &Step<'_>, folder: &FolderRecord, uid: u32) -> Result<(), StepError>;
}

/// The local backup the messages were saved into.
pub(crate) struct FromBackup {
    /// Drop each message's copy once it is filed.
    pub(crate) drop_filed: bool,
}

impl Octets for FromBackup {
    const READY: MessageState = MessageState::Saved;

    async fn read(
        &mut self,
        step: &Step<'_>,
        folder: &FolderRecord,
        uid: u32,
    ) -> Result<Fetched, StepError> {
        let raw = step.store.read(step.migration_id, folder.index, uid)?;
        Ok(Fetched::Message(raw))
    }

    fn filed(&mut self, step: &Step<'_>, folder: &FolderRecord, uid: u32) -> Result<(), StepError> {
        if self.drop_filed {
            step.store.remove(step.migration_id, folder.index, uid)?;
        }
        Ok(())
    }
}

/// The source itself, for files on this computer: a copy in the backup
/// would only take their room a second time.
pub(crate) struct FromSource<'a, S>(pub(crate) &'a mut S);

impl<S: SourceMailbox> Octets for FromSource<'_, S> {
    const READY: MessageState = MessageState::Pending;

    async fn read(
        &mut self,
        _step: &Step<'_>,
        folder: &FolderRecord,
        uid: u32,
    ) -> Result<Fetched, StepError> {
        let uid_validity = folder.uid_validity.unwrap_or_default();
        self.0
            .fetch_raw(&folder.source_name, uid_validity, uid)
            .await
    }

    fn filed(
        &mut self,
        _step: &Step<'_>,
        _folder: &FolderRecord,
        _uid: u32,
    ) -> Result<(), StepError> {
        Ok(())
    }
}

/// Why a step stopped before the end.
#[derive(Debug)]
pub(crate) enum StepError {
    /// The server failed or refused the session; [`StepError::is_transient`]
    /// says whether retrying later may work.
    Account(AccountError),
    /// The backup needs more room than the disk has.
    DiskFull { needed: u64, free: u64 },
    /// The journal or the backup files failed.
    Local(String),
    /// The files the mail is imported from cannot be read, or changed.
    Files(String),
}

impl From<AccountError> for StepError {
    fn from(error: AccountError) -> Self {
        Self::Account(error)
    }
}

impl From<String> for StepError {
    fn from(error: String) -> Self {
        Self::Local(error)
    }
}

impl StepError {
    /// A dropped connection or a server asking to slow down: the step can
    /// be run again after a pause.
    pub(crate) fn is_transient(&self) -> bool {
        match self {
            Self::Account(error) => is_transient(error),
            Self::DiskFull { .. } | Self::Local(_) | Self::Files(_) => false,
        }
    }
}

impl std::fmt::Display for StepError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Account(error) => write!(f, "{error}"),
            Self::DiskFull { needed, free } => write!(
                f,
                "not enough disk space for the backup: {needed} bytes needed, {free} free"
            ),
            Self::Local(error) | Self::Files(error) => write!(f, "{error}"),
        }
    }
}

pub(crate) fn is_transient(error: &AccountError) -> bool {
    matches!(
        error.kind(),
        AccountErrorKind::Transport(_)
            | AccountErrorKind::Server(ServerErrorKind::Unavailable | ServerErrorKind::RateLimited)
    )
}

/// The new mailbox refused this one message (too large, malformed): record
/// it and go on with the next one. Anything else stops the step.
fn refused_message(error: &AccountError) -> bool {
    matches!(
        error.kind(),
        AccountErrorKind::Request(_)
            | AccountErrorKind::Unsupported(_)
            | AccountErrorKind::Server(ServerErrorKind::Error { .. })
    )
}

fn role_name(role: TransferRole) -> &'static str {
    match role {
        TransferRole::Inbox => "inbox",
        TransferRole::Sent => "sent",
        TransferRole::Drafts => "drafts",
        TransferRole::Trash => "trash",
        TransferRole::Junk => "junk",
        TransferRole::Archive => "archive",
    }
}

/// Where a migration's steps read and write.
pub(crate) struct Step<'a> {
    pub(crate) journal: &'a Journal,
    pub(crate) store: &'a BackupStore,
    pub(crate) migration_id: &'a str,
}

impl Step<'_> {
    /// List the old mailbox and inventory every folder not inventoried yet.
    /// A folder gone from the old mailbox keeps what was backed up; its
    /// messages not read yet are marked missing.
    pub(crate) async fn inventory<S: SourceMailbox>(
        &self,
        source: &mut S,
    ) -> Result<(), StepError> {
        let listed = source.mailboxes().await?;
        let mut present = Vec::new();
        for mailbox in listed
            .iter()
            .filter(|mailbox| mailbox.selectable && !mailbox.virtual_view)
        {
            let folder = self.journal.upsert_folder(
                self.migration_id,
                &mailbox.name,
                &mailbox.path,
                mailbox.role.map(role_name),
            )?;
            present.push(folder.index);
        }
        for folder in self.journal.folders(self.migration_id)? {
            if !present.contains(&folder.index) {
                self.mark_pending_missing(&folder)?;
                continue;
            }
            if !folder.inventoried {
                self.inventory_folder(source, &folder).await?;
            }
        }
        Ok(())
    }

    async fn inventory_folder<S: SourceMailbox>(
        &self,
        source: &mut S,
        folder: &FolderRecord,
    ) -> Result<(), StepError> {
        let inventory = source.inventory(&folder.source_name).await?;
        self.journal.record_inventory(
            self.migration_id,
            folder.index,
            inventory.uid_validity,
            &inventory.messages,
        )?;
        Ok(())
    }

    fn mark_pending_missing(&self, folder: &FolderRecord) -> Result<(), StepError> {
        for message in self.journal.messages_in_state(
            self.migration_id,
            folder.index,
            &[MessageState::Pending],
        )? {
            self.journal.set_message_state(
                self.migration_id,
                folder.index,
                message.uid,
                MessageState::Missing,
                Some("the folder is gone from the old mailbox"),
            )?;
        }
        Ok(())
    }

    /// Fail before downloading when the disk cannot hold what is left.
    pub(crate) fn check_disk(&self) -> Result<(), StepError> {
        let pending = self.journal.pending_bytes(self.migration_id)?;
        let needed = pending.saturating_add(pending / 100 * DISK_MARGIN_PERCENT);
        let free = self.store.free_bytes()?;
        if needed > free {
            return Err(StepError::DiskFull { needed, free });
        }
        Ok(())
    }

    /// Read every message of `folder` not backed up yet.
    pub(crate) async fn backup_folder<S: SourceMailbox>(
        &self,
        source: &mut S,
        folder_index: i64,
    ) -> Result<(), StepError> {
        // One renumbering is the server's business; a second one in the
        // same run means the folder is being rewritten under us.
        for _ in 0..2 {
            let folder = self.folder(folder_index)?;
            if !folder.inventoried {
                self.inventory_folder(source, &folder).await?;
            }
            let folder = self.folder(folder_index)?;
            let uid_validity = folder.uid_validity.ok_or_else(|| {
                StepError::Local(format!("folder {} has no UIDVALIDITY", folder.source_name))
            })?;
            let pending = self.journal.messages_in_state(
                self.migration_id,
                folder.index,
                &[MessageState::Pending],
            )?;
            let mut renumbered = false;
            for message in pending {
                match source
                    .fetch_raw(&folder.source_name, uid_validity, message.uid)
                    .await?
                {
                    Fetched::Message(raw) => {
                        self.store
                            .write(self.migration_id, folder.index, message.uid, &raw)?;
                        let size = u64::try_from(raw.len()).unwrap_or(u64::MAX);
                        self.journal.set_message_size(
                            self.migration_id,
                            folder.index,
                            message.uid,
                            size,
                        )?;
                        self.journal.set_message_state(
                            self.migration_id,
                            folder.index,
                            message.uid,
                            MessageState::Saved,
                            None,
                        )?;
                    }
                    Fetched::Gone => self.journal.set_message_state(
                        self.migration_id,
                        folder.index,
                        message.uid,
                        MessageState::Missing,
                        Some("deleted from the old mailbox before it was read"),
                    )?,
                    Fetched::Unreadable(detail) => self.journal.set_message_state(
                        self.migration_id,
                        folder.index,
                        message.uid,
                        MessageState::Missing,
                        Some(&detail),
                    )?,
                    Fetched::Renumbered => {
                        self.journal
                            .reset_folder_inventory(self.migration_id, folder.index)?;
                        renumbered = true;
                        break;
                    }
                }
            }
            if !renumbered {
                return Ok(());
            }
        }
        Err(StepError::Local(format!(
            "folder {folder_index} was renumbered twice while it was being backed up"
        )))
    }

    fn folder(&self, folder_index: i64) -> Result<FolderRecord, StepError> {
        self.journal
            .folders(self.migration_id)?
            .into_iter()
            .find(|folder| folder.index == folder_index)
            .ok_or_else(|| StepError::Local(format!("folder {folder_index} not in the journal")))
    }

    /// The new mailbox's folder for `folder`, created when missing; counted
    /// the first time so the end count can be compared with it.
    async fn target_folder<T: TargetMailbox>(
        &self,
        target: &mut T,
        folder: &FolderRecord,
        target_listing: &[TransferMailbox],
    ) -> Result<String, StepError> {
        if let Some(name) = folder.target_name.as_ref() {
            return Ok(name.clone());
        }
        let by_role = folder.role.as_deref().and_then(|role| {
            target_listing
                .iter()
                .find(|mailbox| mailbox.selectable && mailbox.role.map(role_name) == Some(role))
        });
        let name = match by_role {
            Some(mailbox) => mailbox.name.clone(),
            None => target.ensure_mailbox(&folder.path).await?,
        };
        let count = target.message_count(&name).await?;
        self.journal
            .set_folder_target(self.migration_id, folder.index, &name, u64::from(count))?;
        Ok(name)
    }

    /// Look every message to import up in the new mailbox, once, before
    /// anything is filed there: one it already holds is left alone, so
    /// restoring over a mailbox that lost only part of its mail, or
    /// importing the same file again, brings no duplicate.
    pub(crate) async fn compare<T: TargetMailbox>(&self, target: &mut T) -> Result<(), StepError> {
        if self.journal.compared(self.migration_id)? {
            return Ok(());
        }
        let mut places = Vec::new();
        let mut candidates = Vec::new();
        for folder in self.journal.folders(self.migration_id)? {
            let discarded = matches!(folder.role.as_deref(), Some("trash" | "junk"));
            let waiting = self.journal.messages_in_state(
                self.migration_id,
                folder.index,
                &[MessageState::Pending],
            )?;
            for message in waiting {
                if let Some(probe) = probe(&message) {
                    places.push((folder.index, message.uid));
                    candidates.push(Candidate { probe, discarded });
                }
            }
        }
        let found = if candidates.is_empty() {
            Vec::new()
        } else {
            target.already_there(&candidates).await?
        };
        let known: Vec<(i64, u32)> = places
            .into_iter()
            .zip(found)
            .filter_map(|(place, found)| found.then_some(place))
            .collect();
        self.journal.set_compared(self.migration_id, &known)?;
        Ok(())
    }

    fn set_state(
        &self,
        folder: &FolderRecord,
        message: &MessageRecord,
        state: MessageState,
        detail: Option<&str>,
    ) -> Result<(), StepError> {
        self.journal.set_message_state(
            self.migration_id,
            folder.index,
            message.uid,
            state,
            detail,
        )?;
        Ok(())
    }

    /// File every message of `folder_index` that `octets` holds into the
    /// new mailbox, then count the folder there.
    pub(crate) async fn restore_folder<T: TargetMailbox, O: Octets>(
        &self,
        target: &mut T,
        octets: &mut O,
        folder_index: i64,
        target_listing: &[TransferMailbox],
    ) -> Result<(), StepError> {
        let folder = self.folder(folder_index)?;
        let to_file = self.journal.messages_in_state(
            self.migration_id,
            folder.index,
            &[O::READY, MessageState::Uploading],
        )?;
        if to_file.is_empty() {
            let counted = folder.target_count_after.is_some();
            // Every message of it is in the new mailbox already, maybe in
            // another folder: this one is not needed there.
            let known = folder.target_name.is_none()
                && !self
                    .journal
                    .messages_in_state(self.migration_id, folder.index, &[MessageState::Known])?
                    .is_empty();
            if counted || known {
                return Ok(());
            }
        }
        let name = self.target_folder(target, &folder, target_listing).await?;
        for mut message in to_file {
            if message.state == MessageState::Uploading {
                let filed = match probe(&message) {
                    Some(probe) => target.contains(&name, &probe).await?,
                    None => false,
                };
                if filed {
                    self.set_state(&folder, &message, MessageState::Present, None)?;
                    octets.filed(self, &folder, message.uid)?;
                    continue;
                }
            }
            let raw = match octets.read(self, &folder, message.uid).await? {
                Fetched::Message(raw) => raw,
                Fetched::Gone => {
                    let detail = Some("deleted before it was read");
                    self.set_state(&folder, &message, MessageState::Missing, detail)?;
                    continue;
                }
                Fetched::Unreadable(detail) => {
                    self.set_state(&folder, &message, MessageState::Missing, Some(&detail))?;
                    continue;
                }
                Fetched::Renumbered => {
                    return Err(StepError::Files("the files changed".into()));
                }
            };
            // The size may have been an estimate until now, and it is what
            // finds a message without an id again.
            let size = u64::try_from(raw.len()).unwrap_or(u64::MAX);
            if size != message.size {
                self.journal.set_message_size(
                    self.migration_id,
                    folder.index,
                    message.uid,
                    size,
                )?;
                message.size = size;
            }
            self.set_state(&folder, &message, MessageState::Uploading, None)?;
            match target.append(&name, &raw, &message).await {
                Ok(()) => {
                    self.set_state(&folder, &message, MessageState::Uploaded, None)?;
                    octets.filed(self, &folder, message.uid)?;
                }
                Err(error) if refused_message(&error) => {
                    let detail = error.to_string();
                    self.set_state(&folder, &message, MessageState::Failed, Some(&detail))?;
                }
                Err(error) => return Err(StepError::Account(error)),
            }
        }
        let count = target.message_count(&name).await?;
        self.journal
            .set_folder_count_after(self.migration_id, folder.index, u64::from(count))?;
        Ok(())
    }
}

/// How the new mailbox would find `message`; `None` when nothing tells it
/// apart.
fn probe(message: &MessageRecord) -> Option<TransferProbe> {
    match (&message.message_id, message.internal_date) {
        (Some(id), _) => Some(TransferProbe::MessageId(id.clone())),
        (None, Some(internal_date)) => Some(TransferProbe::DateAndSize {
            internal_date,
            size: message.size,
        }),
        (None, None) => None,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use conduit_types::{
        AccountErrorBuilder, Cause, DiagnosticText, RequestCause, RequestErrorKind, TransportCause,
        TransportErrorKind, TransportKind,
    };

    use super::*;
    use crate::migration::journal::MigrationRecord;
    use service_api::MigrationPhase;

    fn refused() -> AccountError {
        AccountErrorBuilder::new(
            AccountErrorKind::Request(RequestErrorKind::Malformed),
            Cause::Request(RequestCause::Malformed {
                detail: DiagnosticText::support_only("TOOBIG".to_owned()),
            }),
        )
        .try_build()
        .expect("valid error")
    }

    fn dropped() -> AccountError {
        AccountErrorBuilder::new(
            AccountErrorKind::Transport(TransportErrorKind::Network),
            Cause::Transport(TransportCause::new(TransportKind::Network, None)),
        )
        .try_build()
        .expect("valid error")
    }

    #[derive(Clone)]
    struct Stored {
        raw: Vec<u8>,
        internal_date: Option<i64>,
        seen: bool,
    }

    fn message_id_of(raw: &[u8]) -> Option<String> {
        let text = String::from_utf8_lossy(raw);
        text.lines()
            .find_map(|line| line.strip_prefix("Message-ID: "))
            .map(str::to_owned)
    }

    /// A folder's role, UIDVALIDITY and messages by UID.
    type FakeFolder = (Option<TransferRole>, u32, BTreeMap<u32, Stored>);

    /// An in-memory server: folders by name, messages by UID.
    #[derive(Default)]
    struct FakeServer {
        folders: BTreeMap<String, FakeFolder>,
        renumber_once: Option<String>,
        refuse_larger_than: Option<usize>,
        drop_after_appends: Option<usize>,
        appends: usize,
        comparisons: usize,
        unreadable: Option<u32>,
    }

    impl FakeServer {
        fn folder(&mut self, name: &str, role: Option<TransferRole>) {
            self.folders
                .insert(name.to_owned(), (role, 1, BTreeMap::new()));
        }

        fn put(&mut self, folder: &str, uid: u32, raw: &str, seen: bool) {
            self.folders.get_mut(folder).expect("folder").2.insert(
                uid,
                Stored {
                    raw: raw.as_bytes().to_vec(),
                    internal_date: Some(1_700_000_000 + i64::from(uid)),
                    seen,
                },
            );
        }

        fn messages(&self, folder: &str) -> Vec<Stored> {
            self.folders
                .get(folder)
                .map(|(_, _, messages)| messages.values().cloned().collect())
                .unwrap_or_default()
        }

        fn listing(&self) -> Vec<TransferMailbox> {
            self.folders
                .iter()
                .map(|(name, (role, _, _))| TransferMailbox {
                    name: name.clone(),
                    path: name.split('/').map(str::to_owned).collect(),
                    role: *role,
                    selectable: true,
                    virtual_view: false,
                })
                .collect()
        }
    }

    impl SourceMailbox for FakeServer {
        async fn mailboxes(&mut self) -> Result<Vec<TransferMailbox>, StepError> {
            Ok(self.listing())
        }

        async fn inventory(&mut self, mailbox: &str) -> Result<SourceInventory, StepError> {
            let (_, uid_validity, messages) = self.folders.get(mailbox).expect("folder");
            Ok(SourceInventory {
                uid_validity: *uid_validity,
                messages: messages
                    .iter()
                    .map(|(uid, stored)| InventoriedMessage {
                        uid: *uid,
                        internal_date: stored.internal_date,
                        seen: stored.seen,
                        size: stored.raw.len() as u64,
                        message_id: message_id_of(&stored.raw),
                        labels: Vec::new(),
                    })
                    .collect(),
            })
        }

        async fn fetch_raw(
            &mut self,
            mailbox: &str,
            uid_validity: u32,
            uid: u32,
        ) -> Result<Fetched, StepError> {
            if self.renumber_once.as_deref() == Some(mailbox) {
                self.renumber_once = None;
                let (_, validity, messages) = self.folders.get_mut(mailbox).expect("folder");
                *validity += 1;
                let renumbered: BTreeMap<u32, Stored> = messages
                    .values()
                    .cloned()
                    .enumerate()
                    .map(|(index, stored)| (100 + u32::try_from(index).expect("index"), stored))
                    .collect();
                *messages = renumbered;
            }
            let (_, validity, messages) = self.folders.get(mailbox).expect("folder");
            if *validity != uid_validity {
                return Ok(Fetched::Renumbered);
            }
            if self.unreadable == Some(uid) {
                return Ok(Fetched::Unreadable("damaged".into()));
            }
            Ok(messages
                .get(&uid)
                .map_or(Fetched::Gone, |stored| Fetched::Message(stored.raw.clone())))
        }
    }

    impl TargetMailbox for FakeServer {
        async fn mailboxes(&mut self) -> Result<Vec<TransferMailbox>, AccountError> {
            Ok(self.listing())
        }

        async fn ensure_mailbox(&mut self, path: &[String]) -> Result<String, AccountError> {
            let name = path.join("/");
            self.folders
                .entry(name.clone())
                .or_insert((None, 1, BTreeMap::new()));
            Ok(name)
        }

        async fn append(
            &mut self,
            mailbox: &str,
            raw: &[u8],
            message: &MessageRecord,
        ) -> Result<(), AccountError> {
            if self
                .refuse_larger_than
                .is_some_and(|limit| raw.len() > limit)
            {
                return Err(refused());
            }
            let messages = &mut self.folders.get_mut(mailbox).expect("folder").2;
            let uid = messages.keys().last().copied().unwrap_or_default() + 1;
            messages.insert(
                uid,
                Stored {
                    raw: raw.to_vec(),
                    internal_date: message.internal_date,
                    seen: message.seen,
                },
            );
            self.appends += 1;
            // The APPEND landed, then the connection dropped before the
            // tagged OK: the caller cannot know it was filed.
            if self.drop_after_appends == Some(self.appends) {
                self.drop_after_appends = None;
                return Err(dropped());
            }
            Ok(())
        }

        async fn contains(
            &mut self,
            mailbox: &str,
            probe: &TransferProbe,
        ) -> Result<bool, AccountError> {
            Ok(self.messages(mailbox).iter().any(|stored| match probe {
                TransferProbe::MessageId(id) => message_id_of(&stored.raw).as_deref() == Some(id),
                TransferProbe::DateAndSize {
                    internal_date,
                    size,
                } => {
                    stored.internal_date == Some(*internal_date) && stored.raw.len() as u64 == *size
                }
            }))
        }

        async fn already_there(
            &mut self,
            candidates: &[Candidate],
        ) -> Result<Vec<bool>, AccountError> {
            self.comparisons += 1;
            let folders: Vec<String> = self.folders.keys().cloned().collect();
            let mut found = Vec::new();
            for candidate in candidates {
                let mut held = false;
                for folder in &folders {
                    held |= self.contains(folder, &candidate.probe).await?;
                }
                found.push(held);
            }
            Ok(found)
        }

        async fn message_count(&mut self, mailbox: &str) -> Result<u32, AccountError> {
            Ok(u32::try_from(self.messages(mailbox).len()).expect("count"))
        }
    }

    struct Fixture {
        journal: Journal,
        store: BackupStore,
        _directory: tempfile::TempDir,
    }

    fn fixture() -> Fixture {
        let directory = tempfile::tempdir().expect("tempdir");
        let journal = Journal::in_memory().expect("journal");
        journal
            .create_migration(&MigrationRecord {
                id: "m".into(),
                source_account_id: "old".into(),
                target_account_id: None,
                direct: false,
                phase: MigrationPhase::BackingUp,
                error_kind: None,
                error: None,
                created_at: 0,
                source: None,
            })
            .expect("migration");
        Fixture {
            store: BackupStore::new(directory.path().to_path_buf(), [9u8; 32]),
            journal,
            _directory: directory,
        }
    }

    fn old_mailbox() -> FakeServer {
        let mut old = FakeServer::default();
        old.folder("INBOX", Some(TransferRole::Inbox));
        old.folder("Sent", Some(TransferRole::Sent));
        old.folder("Clients/Factures", None);
        old.put("INBOX", 1, "Message-ID: <1@old>\n\nhello", true);
        old.put("INBOX", 2, "Message-ID: <2@old>\n\nunread", false);
        old.put("INBOX", 3, "no id\n\nbody", true);
        old.put("Sent", 1, "Message-ID: <s1@old>\n\nsent", true);
        old.put(
            "Clients/Factures",
            1,
            "Message-ID: <f1@old>\n\ninvoice",
            true,
        );
        old
    }

    fn new_mailbox() -> FakeServer {
        let mut new = FakeServer::default();
        new.folder("INBOX", Some(TransferRole::Inbox));
        new.folder("Sent Items", Some(TransferRole::Sent));
        new.put("INBOX", 1, "Message-ID: <already@new>\n\nwelcome", false);
        new
    }

    fn index_of(journal: &Journal, name: &str) -> i64 {
        journal
            .folders("m")
            .expect("folders")
            .into_iter()
            .find(|folder| folder.source_name == name)
            .expect("folder in the journal")
            .index
    }

    async fn backup(step: &Step<'_>, old: &mut FakeServer) {
        step.inventory(old).await.expect("inventory");
        step.check_disk().expect("disk");
        for folder in step.journal.folders("m").expect("folders") {
            step.backup_folder(old, folder.index).await.expect("backup");
        }
    }

    async fn restore(step: &Step<'_>, new: &mut FakeServer) -> Result<(), StepError> {
        let listing = TargetMailbox::mailboxes(new).await?;
        for folder in step.journal.folders("m")? {
            let mut octets = FromBackup { drop_filed: false };
            step.restore_folder(new, &mut octets, folder.index, &listing)
                .await?;
        }
        Ok(())
    }

    #[tokio::test]
    async fn a_mailbox_moves_with_its_folders_dates_and_read_state() {
        let fixture = fixture();
        let step = Step {
            journal: &fixture.journal,
            store: &fixture.store,
            migration_id: "m",
        };
        let mut old = old_mailbox();
        backup(&step, &mut old).await;
        // The old mailbox may now disappear.
        drop(old);

        let mut new = new_mailbox();
        restore(&step, &mut new).await.expect("restore");

        let inbox = new.messages("INBOX");
        assert_eq!(inbox.len(), 4, "the welcome mail plus three moved ones");
        let unread = inbox
            .iter()
            .find(|stored| stored.raw.ends_with(b"unread"))
            .expect("moved unread mail");
        assert!(!unread.seen);
        assert_eq!(unread.internal_date, Some(1_700_000_002));
        assert_eq!(new.messages("Sent Items").len(), 1, "Sent maps by role");
        assert_eq!(new.messages("Clients/Factures").len(), 1, "path is created");

        let summaries = fixture.journal.folder_summaries("m").expect("summaries");
        assert!(
            summaries
                .iter()
                .all(|folder| folder.verified() == Some(true))
        );
        let inbox_summary = summaries
            .iter()
            .find(|folder| folder.name == "INBOX")
            .expect("inbox");
        assert_eq!(inbox_summary.target_count_before, Some(1));
        assert_eq!(inbox_summary.target_count_after, Some(4));
    }

    #[tokio::test]
    async fn a_restore_cut_mid_append_does_not_file_the_message_twice() {
        let fixture = fixture();
        let step = Step {
            journal: &fixture.journal,
            store: &fixture.store,
            migration_id: "m",
        };
        let mut old = old_mailbox();
        backup(&step, &mut old).await;

        let mut new = new_mailbox();
        new.drop_after_appends = Some(2);
        let first = restore(&step, &mut new).await;
        assert!(matches!(&first, Err(error) if error.is_transient()));
        restore(&step, &mut new).await.expect("resumed restore");

        let inbox = new.messages("INBOX");
        assert_eq!(inbox.len(), 4, "no duplicate after the resume");
        let mut ids: Vec<String> = inbox
            .iter()
            .filter_map(|stored| message_id_of(&stored.raw))
            .collect();
        let with_id = ids.len();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), with_id, "every Message-ID is filed once");
        assert_eq!(new.messages("Clients/Factures").len(), 1);
        assert_eq!(new.messages("Sent Items").len(), 1);
        let summaries = fixture.journal.folder_summaries("m").expect("summaries");
        assert!(
            summaries
                .iter()
                .all(|folder| folder.verified() == Some(true))
        );
    }

    #[tokio::test]
    async fn a_message_the_new_mailbox_refuses_is_recorded_and_the_rest_moves() {
        let fixture = fixture();
        let step = Step {
            journal: &fixture.journal,
            store: &fixture.store,
            migration_id: "m",
        };
        let mut old = old_mailbox();
        old.put(
            "INBOX",
            4,
            &format!("Message-ID: <big@old>\n\n{}", "x".repeat(500)),
            true,
        );
        backup(&step, &mut old).await;

        let mut new = new_mailbox();
        new.refuse_larger_than = Some(200);
        restore(&step, &mut new).await.expect("restore");

        assert_eq!(new.messages("INBOX").len(), 4);
        let inbox = fixture
            .journal
            .folder_summaries("m")
            .expect("summaries")
            .into_iter()
            .find(|folder| folder.name == "INBOX")
            .expect("inbox");
        assert_eq!((inbox.filed, inbox.skipped), (3, 1));
        let inbox_index = index_of(&fixture.journal, "INBOX");
        let failed = fixture
            .journal
            .messages_in_state("m", inbox_index, &[MessageState::Failed])
            .expect("failed");
        assert_eq!(failed.len(), 1);
        assert!(
            fixture.store.read("m", inbox_index, 4).is_ok(),
            "a refused message stays in the backup"
        );
    }

    #[tokio::test]
    async fn a_folder_renumbered_during_the_backup_is_read_once() {
        let fixture = fixture();
        let step = Step {
            journal: &fixture.journal,
            store: &fixture.store,
            migration_id: "m",
        };
        let mut old = old_mailbox();
        old.renumber_once = Some("INBOX".into());
        backup(&step, &mut old).await;

        let saved = fixture
            .journal
            .messages_in_state(
                "m",
                index_of(&fixture.journal, "INBOX"),
                &[MessageState::Saved],
            )
            .expect("saved");
        assert_eq!(saved.len(), 3);
        assert!(saved.iter().all(|message| message.uid >= 100));
    }

    #[tokio::test]
    async fn a_backup_that_does_not_fit_stops_before_downloading() {
        let fixture = fixture();
        let step = Step {
            journal: &fixture.journal,
            store: &fixture.store,
            migration_id: "m",
        };
        let mut old = FakeServer::default();
        old.folder("INBOX", Some(TransferRole::Inbox));
        old.put("INBOX", 1, "Message-ID: <1@old>\n\nhello", true);
        step.inventory(&mut old).await.expect("inventory");
        fixture
            .journal
            .set_message_size("m", 0, 1, u64::MAX / 2)
            .expect("huge");
        assert!(matches!(step.check_disk(), Err(StepError::DiskFull { .. })));
    }

    #[tokio::test]
    async fn a_direct_migration_drops_each_local_copy_once_filed() {
        let fixture = fixture();
        let step = Step {
            journal: &fixture.journal,
            store: &fixture.store,
            migration_id: "m",
        };
        let mut old = old_mailbox();
        let mut new = new_mailbox();
        step.inventory(&mut old).await.expect("inventory");
        let listing = TargetMailbox::mailboxes(&mut new).await.expect("listing");
        for folder in fixture.journal.folders("m").expect("folders") {
            step.backup_folder(&mut old, folder.index)
                .await
                .expect("backup");
            let mut octets = FromBackup { drop_filed: true };
            step.restore_folder(&mut new, &mut octets, folder.index, &listing)
                .await
                .expect("restore");
        }
        assert_eq!(new.messages("INBOX").len(), 4);
        let inbox_index = index_of(&fixture.journal, "INBOX");
        assert!(
            fixture.store.read("m", inbox_index, 1).is_err(),
            "local copy dropped"
        );
    }

    async fn import(
        step: &Step<'_>,
        files: &mut FakeServer,
        new: &mut FakeServer,
    ) -> Result<(), StepError> {
        step.inventory(files).await?;
        step.journal.drop_empty_folders("m")?;
        step.compare(new).await?;
        let listing = TargetMailbox::mailboxes(new).await?;
        for folder in step.journal.folders("m")? {
            step.restore_folder(new, &mut FromSource(files), folder.index, &listing)
                .await?;
        }
        Ok(())
    }

    #[tokio::test]
    async fn an_import_leaves_alone_what_the_mailbox_already_holds() {
        let fixture = fixture();
        let step = Step {
            journal: &fixture.journal,
            store: &fixture.store,
            migration_id: "m",
        };
        let mut files = old_mailbox();
        files.folder("Empty", None);
        files.unreadable = Some(2);
        let mut new = new_mailbox();
        // One is still in the inbox, another was moved to a folder since.
        new.put("INBOX", 7, "Message-ID: <1@old>\n\nhello", true);
        new.folder("Paid", None);
        new.put("Paid", 1, "Message-ID: <f1@old>\n\ninvoice", true);
        // The connection drops right after the first message lands.
        new.drop_after_appends = Some(1);
        let first = import(&step, &mut files, &mut new).await;
        assert!(matches!(&first, Err(error) if error.is_transient()));
        import(&step, &mut files, &mut new).await.expect("resumed");

        assert_eq!(new.comparisons, 1, "a resume does not compare again");
        assert_eq!(
            new.messages("INBOX").len(),
            3,
            "only the one without an id came in"
        );
        assert_eq!(new.messages("Sent Items").len(), 1);
        assert!(
            !new.folders.contains_key("Clients/Factures"),
            "nothing left to file there"
        );
        assert!(!new.folders.contains_key("Empty"));
        let summaries = fixture.journal.folder_summaries("m").expect("summaries");
        assert!(
            summaries
                .iter()
                .all(service_api::MigrationFolderSummary::settled)
        );
        let total = |count: fn(&service_api::MigrationFolderSummary) -> u64| {
            summaries.iter().map(count).sum::<u64>()
        };
        assert_eq!(total(|folder| folder.already_there), 2);
        assert_eq!(total(|folder| folder.filed), 2);
        assert_eq!(total(|folder| folder.skipped), 1, "the damaged one");
        assert!(
            fixture.store.read("m", 0, 1).is_err(),
            "files on this computer are not copied into the backup"
        );
    }
}
