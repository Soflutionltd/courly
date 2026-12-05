//! Settings > Migration: move a whole mailbox from one account to another,
//! through an encrypted backup on this Mac.

use service_api::{MigrationPhase, MigrationSummary};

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
