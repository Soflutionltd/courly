//! Settings > Backup and migration, backup half: the recurring encrypted
//! zip backup of chosen accounts into a folder on this computer.

use service_api::{BackupAccount, BackupConfig, BackupStatusAck};

/// Full backups kept, as the screen offers them.
pub const BACKUP_KEEP_CHOICES: [u32; 4] = [1, 3, 6, 12];
/// Full backups kept until the user picks otherwise.
pub const BACKUP_KEEP_DEFAULT: u32 = 3;

/// Providers whose mailboxes are read or filled whole: an IMAP account's own
/// server, Exchange's IMAP endpoint for a Microsoft mailbox, the Gmail API.
pub const WHOLE_MAILBOX_PROVIDERS: [&str; 3] = ["imap", "graph", "gmail_api"];

/// Clicks on the backup section.
#[derive(Debug, Clone)]
pub enum BackupMsg {
    SetEnabled(bool),
    /// Add the account to the backup, or take it out: the id and the
    /// address its archives are filed under.
    ToggleAccount {
        account_id: String,
        label: String,
    },
    SetKeepFull(u32),
    /// Open the folder picker.
    ChooseDestination,
    /// The picker's answer; `None` when cancelled.
    DestinationChosen(Option<String>),
    RunNow,
    CopyPassword,
}

/// What the App asks the Service on the backup section's behalf.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BackupCall {
    SetConfig(BackupConfig),
    RunNow,
    CopyPassword,
    /// Read every message of these archives to its end.
    Check {
        archives: Vec<String>,
        password: Option<service_api::RedactedString>,
    },
}

#[derive(Debug, Clone, Default)]
pub struct BackupState {
    /// The Service's last answer.
    pub status: Option<BackupStatusAck>,
    /// The settings as shown: the Service's, or the defaults before the
    /// backup is set up. Each change is sent at once.
    pub config: Option<BackupConfig>,
    /// The last call's failure, shown in the section.
    pub error: Option<String>,
}

impl BackupState {
    /// A run is under way, so the tab keeps reading its state.
    #[must_use]
    pub fn running(&self) -> bool {
        self.status.as_ref().is_some_and(|status| status.running)
    }

    /// Archives are being checked, so the tab keeps reading the progress.
    #[must_use]
    pub fn checking(&self) -> bool {
        self.status
            .as_ref()
            .and_then(|status| status.check.as_ref())
            .is_some_and(|check| check.running)
    }

    /// The settings to change: the shown ones, or `default_destination`
    /// with nothing chosen yet.
    pub fn config_or_default(&self, default_destination: impl FnOnce() -> String) -> BackupConfig {
        self.config.clone().unwrap_or_else(|| BackupConfig {
            enabled: false,
            accounts: Vec::new(),
            destination: default_destination(),
            keep_full: BACKUP_KEEP_DEFAULT,
        })
    }

    /// Whether `account_id` is backed up.
    #[must_use]
    pub fn includes(&self, account_id: &str) -> bool {
        self.config.as_ref().is_some_and(|config| {
            config
                .accounts
                .iter()
                .any(|account| account.account_id == account_id)
        })
    }
}

/// `config` with `account_id` added, or taken out when it was there.
#[must_use]
pub fn toggle_account(mut config: BackupConfig, account_id: String, label: String) -> BackupConfig {
    let before = config.accounts.len();
    config
        .accounts
        .retain(|account| account.account_id != account_id);
    if config.accounts.len() == before {
        config.accounts.push(BackupAccount { account_id, label });
    }
    config
}
