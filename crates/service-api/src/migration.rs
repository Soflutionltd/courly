//! Wire types of the mailbox migration: copy a whole mailbox from one account
//! to another, through an encrypted local backup so the old mailbox may
//! disappear between the two steps.

use serde::{Deserialize, Serialize};

use crate::redacted::RedactedString;

/// `migration.start`: back up every folder of `source_account_id`. With a
/// `target_account_id` the migration is direct: each message is filed into
/// the target as soon as it is backed up, and its local copy is dropped once
/// filed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MigrationStartParams {
    pub source_account_id: String,
    pub target_account_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MigrationStartAck {
    pub migration_id: String,
}

/// `migration.restore`: file a finished backup into `target_account_id`,
/// then count each folder there.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MigrationRestoreParams {
    pub migration_id: String,
    pub target_account_id: String,
}

/// The files `migration.import` reads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImportSource {
    /// A mail file, or a folder of them, of any kind Courly knows.
    Files { path: String },
    /// The archives of a restore point, oldest first. Without a password,
    /// the one this computer's own backups use.
    Backup {
        archives: Vec<String>,
        password: Option<RedactedString>,
    },
}

/// `migration.import`: file the mail of `source` into `target_account_id`,
/// leaving alone every message the account already holds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MigrationImportParams {
    pub source: ImportSource,
    /// What the status calls it.
    pub label: String,
    pub target_account_id: String,
    /// The folder everything goes under; `None` to use the folders the
    /// files name.
    pub under: Option<String>,
}

/// Why files are not read at all.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImportRefusal {
    WrongPassword,
    NoMail,
    /// With the technical detail.
    Unreadable(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MigrationImportAck {
    /// The migration doing the import; `None` when it was refused.
    pub migration_id: Option<String>,
    pub refused: Option<ImportRefusal>,
}

/// `migration.pause`, `migration.resume` and `migration.discard`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MigrationIdParams {
    pub migration_id: String,
}

/// `migration.status` request body: every migration this device holds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct MigrationStatusParams {}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct MigrationAck {}

/// Where a migration stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MigrationPhase {
    /// Reading the old mailbox into the local backup.
    BackingUp,
    /// Every message is in the local backup; the old mailbox may go.
    BackedUp,
    /// Filing the backup into the new mailbox.
    Restoring,
    /// Every message is filed and each folder was counted.
    Restored,
}

/// Why the last run of a migration stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MigrationErrorKind {
    /// The old mailbox could not be reached or refused the session.
    Source,
    /// The old mailbox is a Microsoft one whose IMAP access Courly has not
    /// been granted yet.
    SourceNeedsAccess,
    /// The new mailbox could not be reached or refused the session.
    Target,
    /// The new mailbox is a Microsoft one whose IMAP access Courly has not
    /// been granted yet.
    TargetNeedsAccess,
    /// The disk cannot hold the backup.
    DiskFull,
    /// The connection dropped or the server asked to slow down; the run
    /// starts again by itself after a pause.
    Retrying,
    /// The local journal or backup files failed.
    Local,
    /// The files imported cannot be read any more, or changed.
    Files,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MigrationFolderSummary {
    /// The folder's path in the old mailbox, segments joined by `/`.
    pub name: String,
    pub messages: u64,
    pub saved: u64,
    /// Filed into the new mailbox, or found already there.
    pub filed: u64,
    /// Refused by the new mailbox (too large, rejected), or gone from the
    /// old one before it could be read.
    pub skipped: u64,
    /// In the new mailbox before an import began, so left alone.
    pub already_there: u64,
    /// Messages the new folder held before the restore began.
    pub target_count_before: Option<u64>,
    /// Messages the new folder held once the restore ended.
    pub target_count_after: Option<u64>,
}

impl MigrationFolderSummary {
    /// Everything in it was in the new mailbox already.
    #[must_use]
    pub fn nothing_to_file(&self) -> bool {
        self.already_there > 0 && self.already_there == self.messages
    }

    /// Counted and not short, or with nothing to count.
    #[must_use]
    pub fn settled(&self) -> bool {
        self.nothing_to_file() || self.verified() == Some(true)
    }

    /// What a restore or an import has to file into the new folder.
    #[must_use]
    pub fn to_file(&self) -> u64 {
        if self.saved > 0 {
            self.saved
        } else {
            self.messages.saturating_sub(self.already_there)
        }
    }

    /// Whether the new folder holds at least what it held before plus what
    /// was filed into it. `None` until the folder is counted.
    #[must_use]
    pub fn verified(&self) -> Option<bool> {
        let before = self.target_count_before?;
        let after = self.target_count_after?;
        Some(after >= before.saturating_add(self.filed))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MigrationSummary {
    pub migration_id: String,
    /// Empty for an import.
    pub source_account_id: String,
    /// For an import, what its files are called.
    pub imported_from: Option<String>,
    pub target_account_id: Option<String>,
    pub direct: bool,
    pub phase: MigrationPhase,
    /// A task is working on it right now.
    pub running: bool,
    /// Why the last run stopped, when it did not finish.
    pub error_kind: Option<MigrationErrorKind>,
    /// The technical detail of that stop, for support.
    pub error: Option<String>,
    /// Unix seconds.
    pub created_at: i64,
    pub total_bytes: u64,
    pub saved_bytes: u64,
    /// Free space on the disk holding the backup.
    pub disk_free_bytes: Option<u64>,
    pub folders: Vec<MigrationFolderSummary>,
}

impl MigrationSummary {
    #[must_use]
    pub fn messages(&self) -> u64 {
        self.folders.iter().map(|folder| folder.messages).sum()
    }

    #[must_use]
    pub fn saved(&self) -> u64 {
        self.folders.iter().map(|folder| folder.saved).sum()
    }

    #[must_use]
    pub fn filed(&self) -> u64 {
        self.folders.iter().map(|folder| folder.filed).sum()
    }

    #[must_use]
    pub fn skipped(&self) -> u64 {
        self.folders.iter().map(|folder| folder.skipped).sum()
    }

    #[must_use]
    pub fn already_there(&self) -> u64 {
        self.folders.iter().map(|folder| folder.already_there).sum()
    }

    /// Every folder that took messages counted and none short.
    #[must_use]
    pub fn verified(&self) -> bool {
        self.phase == MigrationPhase::Restored
            && self.folders.iter().all(MigrationFolderSummary::settled)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct MigrationStatusAck {
    pub migrations: Vec<MigrationSummary>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(filed: u64, before: Option<u64>, after: Option<u64>) -> MigrationFolderSummary {
        MigrationFolderSummary {
            name: "INBOX".into(),
            messages: filed,
            saved: filed,
            filed,
            skipped: 0,
            already_there: 0,
            target_count_before: before,
            target_count_after: after,
        }
    }

    #[test]
    fn a_folder_is_verified_when_it_grew_by_what_was_filed() {
        assert_eq!(folder(10, Some(3), Some(13)).verified(), Some(true));
        assert_eq!(folder(10, Some(3), Some(15)).verified(), Some(true));
        assert_eq!(folder(10, Some(3), Some(12)).verified(), Some(false));
        assert_eq!(folder(10, None, Some(13)).verified(), None);
    }
}
