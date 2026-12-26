//! Settings > Migration: move a whole mailbox from one account to another,
//! through an encrypted backup on this Mac, import mail files, or restore a
//! backup.

use service_api::{
    BackupPoint, ImportRefusal, ImportSource, MigrationPhase, MigrationSummary, RedactedString,
};

/// What the user picks on this computer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportPick {
    /// One file of mail.
    File,
    /// A folder of mail files.
    Folder,
    /// A folder of Courly's own backups.
    Backups,
}

/// Clicks on the Migration tab.
#[derive(Debug, Clone)]
pub enum MigrationMsg {
    /// The account the mail leaves.
    SourceSelected(String),
    /// Where the mail goes: an account to file it into at once, or `None`
    /// to keep the backup and choose later.
    TargetSelected(Option<String>),
    Start,
    /// The account a finished backup will be filed into.
    RestoreTargetSelected(String),
    Restore(String),
    Pause(String),
    Resume(String),
    /// First click arms, second click deletes the backup.
    Discard(String),
    /// Read the Service's state again.
    Refresh,
    /// The account imported or restored mail goes into.
    ImportAccountSelected(String),
    /// Everything under one folder of its own, or the folders the files name.
    ImportApart(bool),
    Pick(ImportPick),
    /// The restore point, by its place in the list.
    PointSelected(usize),
    PasswordChanged(RedactedString),
    RestorePoint,
    CheckPoint,
}

/// What the App asks the Service on the Migration tab's behalf.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MigrationCall {
    Start {
        source_account_id: String,
        target_account_id: Option<String>,
    },
    Restore {
        migration_id: String,
        target_account_id: String,
    },
    Pause(String),
    Resume(String),
    Discard(String),
    Pick(ImportPick),
    Import(service_api::MigrationImportParams),
    Check {
        archives: Vec<String>,
        password: Option<RedactedString>,
    },
}

#[derive(Debug, Clone, Default)]
pub struct MigrationState {
    /// Every migration on this device, newest first, as the Service last
    /// reported them.
    pub migrations: Vec<MigrationSummary>,
    pub source: Option<String>,
    pub target: Option<String>,
    pub restore_target: Option<String>,
    /// The migration whose Discard was pressed once.
    pub discard_armed: Option<String>,
    /// A call is on its way: its buttons wait for the answer.
    pub busy: bool,
    /// The last call's failure, shown above the form.
    pub error: Option<String>,
    pub import: ImportState,
}

/// The import and restore form.
#[derive(Debug, Clone, Default)]
pub struct ImportState {
    pub target: Option<String>,
    pub apart: bool,
    /// The files are being opened, or a picker is.
    pub busy: bool,
    /// The restore points of the folder picked last; `None` before one is.
    pub points: Option<Vec<BackupPoint>>,
    pub point: Option<usize>,
    /// This computer's own password did not open the archives.
    pub ask_password: bool,
    pub password: Option<RedactedString>,
    pub refused: Option<ImportRefusal>,
}

impl ImportState {
    /// The account chosen, or the only one there is.
    #[must_use]
    pub fn target<'a>(&'a self, eligible: &[&'a str]) -> Option<&'a str> {
        match (self.target.as_deref(), eligible) {
            (Some(chosen), _) if eligible.contains(&chosen) => Some(chosen),
            (_, [only]) => Some(only),
            _ => None,
        }
    }

    #[must_use]
    pub fn chosen_point(&self) -> Option<&BackupPoint> {
        self.points.as_ref()?.get(self.point?)
    }

    /// The archives of the chosen point, with the password typed for them.
    #[must_use]
    pub fn point_source(&self) -> Option<ImportSource> {
        Some(ImportSource::Backup {
            archives: self.chosen_point()?.archives.clone(),
            password: self.password.clone(),
        })
    }
}

impl MigrationState {
    /// A migration is working right now, so the tab keeps reading its state.
    #[must_use]
    pub fn any_running(&self) -> bool {
        self.migrations.iter().any(|migration| migration.running)
    }

    /// The account already has a migration under way, so the form does not
    /// offer to start a second one.
    #[must_use]
    pub fn source_busy(&self, account_id: &str) -> bool {
        self.migrations.iter().any(|migration| {
            migration.source_account_id == account_id && migration.phase != MigrationPhase::Restored
        })
    }
}
