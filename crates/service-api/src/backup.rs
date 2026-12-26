//! Wire types of the recurring mailbox backup: one encrypted zip per account
//! and run, written into a folder of the user's choosing. A full backup of
//! every folder once a month, then each day an incremental one with what
//! arrived since; the last few months are kept.

use serde::{Deserialize, Serialize};

use crate::migration::ImportRefusal;
use crate::redacted::RedactedString;

/// An account the backup reads, with the name its archives are filed under.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupAccount {
    pub account_id: String,
    /// The account's address as the user knows it: the name of the
    /// sub-folder its archives go into.
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupConfig {
    /// The schedule runs. `backup.run_now` works either way.
    pub enabled: bool,
    pub accounts: Vec<BackupAccount>,
    /// An absolute folder path.
    pub destination: String,
    /// How many monthly full backups to keep per account, with the
    /// incremental ones that follow each.
    pub keep_full: u32,
}

/// Whether a run read every message or only those that arrived since.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackupKind {
    Full,
    Incremental,
}

/// The last run of one account.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupRun {
    pub account_id: String,
    pub kind: BackupKind,
    /// Unix seconds.
    pub started_at: i64,
    /// Unix seconds; `None` while it runs.
    pub finished_at: Option<i64>,
    pub messages: u64,
    /// Size of the archive written.
    pub bytes: u64,
    /// The archive's path; `None` when the run failed or found nothing new.
    pub archive: Option<String>,
    /// Why the run failed.
    pub error: Option<String>,
}

/// `backup.status` request body.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct BackupStatusParams {}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct BackupStatusAck {
    /// `None` until the backup is set up.
    pub config: Option<BackupConfig>,
    /// A run is under way.
    pub running: bool,
    /// The last run of each account, newest first.
    pub runs: Vec<BackupRun>,
    /// The check under way, or the last one since the service started.
    pub check: Option<BackupCheck>,
}

/// `backup.inspect`: the restore points in `dir`, a folder of archives or
/// one holding such folders.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupInspectParams {
    pub dir: String,
}

/// A full backup with the incremental ones that follow it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupPoint {
    /// The address the archives are filed under.
    pub label: String,
    /// Paths, oldest first.
    pub archives: Vec<String>,
    /// When the first and the last were made, local time, `YYYY-MM-DD HH:MM`.
    pub from: String,
    pub to: String,
    /// `false` when the full backup these ones follow is missing.
    pub complete: bool,
    pub bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct BackupInspectAck {
    /// Newest first.
    pub points: Vec<BackupPoint>,
}

/// `backup.verify`: read every message of a restore point to its end. The
/// progress and the outcome are in `backup.status`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupVerifyParams {
    pub archives: Vec<String>,
    /// Without one, the password of this computer's own backups.
    pub password: Option<RedactedString>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct BackupCheck {
    /// The archives it reads.
    pub archives: Vec<String>,
    pub running: bool,
    /// Messages read so far, of `total`.
    pub done: u64,
    pub total: u64,
    pub damaged: u64,
    /// Why it could not be done.
    pub refused: Option<ImportRefusal>,
}

/// `backup.set_config`: replace the backup's settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupSetConfigParams {
    pub config: BackupConfig,
}

/// `backup.run_now` request body: back every chosen account up now, a full
/// backup where this month has none yet, else an incremental one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct BackupRunNowParams {}

/// `backup.password` request body: the archives' password, created on the
/// first call and kept in the system keychain.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct BackupPasswordParams {}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct BackupAck {}

/// The password is redacted in `Debug` and `Display`, so a logged response
/// cannot leak it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupPasswordAck {
    pub password: RedactedString,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_password_never_shows_in_debug_output() {
        let ack = BackupPasswordAck {
            password: RedactedString::new("secret-value"),
        };
        assert!(!format!("{ack:?}").contains("secret-value"));
        let wire = serde_json::to_string(&ack).expect("serialize");
        assert_eq!(wire, r#"{"password":"secret-value"}"#);
    }
}
