//! The backup journal: the settings, every run, and per account and folder
//! the highest UID already archived, which is where the next incremental
//! run starts. An account read over the Gmail API has no UIDs: the journal
//! keeps the id of every message archived instead.
//!
//! A run's folder positions are written in the same transaction that marks
//! it finished, and only after its archive is complete on disk: a run cut
//! short leaves the positions where the last complete archive put them, so
//! the next run reads those messages again.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};

use rusqlite::{Connection, OptionalExtension, params};
use service_api::{BackupConfig, BackupKind, BackupRun};

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS backup_config (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    config TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS backup_folders (
    account_id TEXT NOT NULL,
    folder TEXT NOT NULL,
    uid_validity INTEGER NOT NULL,
    last_uid INTEGER NOT NULL,
    PRIMARY KEY (account_id, folder)
);
CREATE TABLE IF NOT EXISTS backup_messages (
    account_id TEXT NOT NULL,
    message_id TEXT NOT NULL,
    PRIMARY KEY (account_id, message_id)
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS backup_runs (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    account_id TEXT NOT NULL,
    kind TEXT NOT NULL,
    started_at INTEGER NOT NULL,
    finished_at INTEGER,
    messages INTEGER NOT NULL DEFAULT 0,
    bytes INTEGER NOT NULL DEFAULT 0,
    archive TEXT,
    error TEXT,
    pruned INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS backup_runs_account ON backup_runs (account_id, started_at);
";

/// Recorded for a run the service was stopped in the middle of.
const INTERRUPTED: &str = "interrupted: Courly was closed before the backup ended";

/// Where a folder's archived messages stop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct FolderPosition {
    pub(crate) uid_validity: u32,
    pub(crate) last_uid: u32,
}

/// What the archives hold once a run is complete: where the next one starts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Reached {
    Folders(HashMap<String, FolderPosition>),
    /// Every message id of a Gmail account.
    Messages(HashSet<String>),
}

/// The successful runs of one account the schedule looks at.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct AccountHistory {
    /// When the last complete full backup started.
    pub(crate) last_full: Option<i64>,
    /// When the last complete backup of either kind started.
    pub(crate) last_success: Option<i64>,
    /// When the last run ended, when that run failed.
    pub(crate) last_failure: Option<i64>,
}

#[derive(Clone)]
pub(crate) struct Journal {
    conn: Arc<Mutex<Connection>>,
}

fn sql(error: &rusqlite::Error) -> String {
    format!("backup journal: {error}")
}

fn to_i64(value: u64) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

fn to_u64(value: i64) -> u64 {
    u64::try_from(value).unwrap_or_default()
}

fn to_u32(value: i64) -> u32 {
    u32::try_from(value).unwrap_or_default()
}

fn kind_str(kind: BackupKind) -> &'static str {
    match kind {
        BackupKind::Full => "full",
        BackupKind::Incremental => "incremental",
    }
}

fn parse_kind(value: &str) -> Result<BackupKind, String> {
    match value {
        "full" => Ok(BackupKind::Full),
        "incremental" => Ok(BackupKind::Incremental),
        other => Err(format!("unknown backup kind {other}")),
    }
}

impl Journal {
    /// Open (or create) the journal at `path`. A run left unfinished by a
    /// stopped service is marked failed.
    pub(crate) fn open(path: &Path) -> Result<Self, String> {
        Self::with_connection(Connection::open(path).map_err(|error| sql(&error))?)
    }

    #[cfg(test)]
    pub(crate) fn in_memory() -> Result<Self, String> {
        Self::with_connection(Connection::open_in_memory().map_err(|error| sql(&error))?)
    }

    fn with_connection(conn: Connection) -> Result<Self, String> {
        conn.pragma_update(None, "journal_mode", "WAL")
            .map_err(|error| sql(&error))?;
        conn.pragma_update(None, "synchronous", "FULL")
            .map_err(|error| sql(&error))?;
        conn.execute_batch(SCHEMA).map_err(|error| sql(&error))?;
        conn.execute(
            "UPDATE backup_runs SET finished_at = started_at, error = ?1 \
             WHERE finished_at IS NULL",
            params![INTERRUPTED],
        )
        .map_err(|error| sql(&error))?;
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
        })
    }

    fn lock(&self) -> Result<MutexGuard<'_, Connection>, String> {
        self.conn
            .lock()
            .map_err(|_| "backup journal lock poisoned".to_string())
    }

    pub(crate) fn config(&self) -> Result<Option<BackupConfig>, String> {
        let text: Option<String> = self
            .lock()?
            .query_row("SELECT config FROM backup_config WHERE id = 1", [], |row| {
                row.get(0)
            })
            .optional()
            .map_err(|error| sql(&error))?;
        text.map(|text| {
            serde_json::from_str(&text).map_err(|error| format!("backup config: {error}"))
        })
        .transpose()
    }

    pub(crate) fn set_config(&self, config: &BackupConfig) -> Result<(), String> {
        let text =
            serde_json::to_string(config).map_err(|error| format!("backup config: {error}"))?;
        self.lock()?
            .execute(
                "INSERT INTO backup_config (id, config) VALUES (1, ?1) \
                 ON CONFLICT (id) DO UPDATE SET config = excluded.config",
                params![text],
            )
            .map_err(|error| sql(&error))?;
        Ok(())
    }

    pub(crate) fn positions(
        &self,
        account_id: &str,
    ) -> Result<HashMap<String, FolderPosition>, String> {
        let conn = self.lock()?;
        let mut stmt = conn
            .prepare(
                "SELECT folder, uid_validity, last_uid FROM backup_folders WHERE account_id = ?1",
            )
            .map_err(|error| sql(&error))?;
        let rows = stmt
            .query_map(params![account_id], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    FolderPosition {
                        uid_validity: to_u32(row.get(1)?),
                        last_uid: to_u32(row.get(2)?),
                    },
                ))
            })
            .map_err(|error| sql(&error))?;
        rows.collect::<Result<HashMap<_, _>, _>>()
            .map_err(|error| sql(&error))
    }

    /// The ids of the Gmail messages archived already.
    pub(crate) fn archived_ids(&self, account_id: &str) -> Result<HashSet<String>, String> {
        let conn = self.lock()?;
        let mut stmt = conn
            .prepare("SELECT message_id FROM backup_messages WHERE account_id = ?1")
            .map_err(|error| sql(&error))?;
        let rows = stmt
            .query_map(params![account_id], |row| row.get(0))
            .map_err(|error| sql(&error))?;
        rows.collect::<Result<_, _>>().map_err(|error| sql(&error))
    }

    pub(crate) fn start_run(
        &self,
        account_id: &str,
        kind: BackupKind,
        started_at: i64,
    ) -> Result<i64, String> {
        let conn = self.lock()?;
        conn.execute(
            "INSERT INTO backup_runs (account_id, kind, started_at) VALUES (?1, ?2, ?3)",
            params![account_id, kind_str(kind), started_at],
        )
        .map_err(|error| sql(&error))?;
        Ok(conn.last_insert_rowid())
    }

    /// Mark the run finished and record what it `reached`, in one
    /// transaction.
    pub(crate) fn finish_run(
        &self,
        run_id: i64,
        finished_at: i64,
        written: (u64, u64),
        archive: Option<&str>,
        reached: &Reached,
    ) -> Result<(), String> {
        let mut conn = self.lock()?;
        let tx = conn.transaction().map_err(|error| sql(&error))?;
        let account_id: String = tx
            .query_row(
                "SELECT account_id FROM backup_runs WHERE id = ?1",
                params![run_id],
                |row| row.get(0),
            )
            .map_err(|error| sql(&error))?;
        tx.execute(
            "UPDATE backup_runs SET finished_at = ?2, messages = ?3, bytes = ?4, archive = ?5 \
             WHERE id = ?1",
            params![
                run_id,
                finished_at,
                to_i64(written.0),
                to_i64(written.1),
                archive
            ],
        )
        .map_err(|error| sql(&error))?;
        match reached {
            Reached::Folders(positions) => {
                tx.execute(
                    "DELETE FROM backup_folders WHERE account_id = ?1",
                    params![account_id],
                )
                .map_err(|error| sql(&error))?;
                for (folder, position) in positions {
                    tx.execute(
                        "INSERT INTO backup_folders (account_id, folder, uid_validity, last_uid) \
                         VALUES (?1, ?2, ?3, ?4)",
                        params![account_id, folder, position.uid_validity, position.last_uid],
                    )
                    .map_err(|error| sql(&error))?;
                }
            }
            Reached::Messages(ids) => {
                tx.execute(
                    "DELETE FROM backup_messages WHERE account_id = ?1",
                    params![account_id],
                )
                .map_err(|error| sql(&error))?;
                let mut insert = tx
                    .prepare("INSERT INTO backup_messages (account_id, message_id) VALUES (?1, ?2)")
                    .map_err(|error| sql(&error))?;
                for id in ids {
                    insert
                        .execute(params![account_id, id])
                        .map_err(|error| sql(&error))?;
                }
            }
        }
        tx.commit().map_err(|error| sql(&error))
    }

    pub(crate) fn fail_run(
        &self,
        run_id: i64,
        finished_at: i64,
        error: &str,
    ) -> Result<(), String> {
        self.lock()?
            .execute(
                "UPDATE backup_runs SET finished_at = ?2, error = ?3 WHERE id = ?1",
                params![run_id, finished_at, error],
            )
            .map_err(|error| sql(&error))?;
        Ok(())
    }

    pub(crate) fn history(&self, account_id: &str) -> Result<AccountHistory, String> {
        let conn = self.lock()?;
        let success = |kind: Option<&str>| -> Result<Option<i64>, String> {
            conn.query_row(
                "SELECT MAX(started_at) FROM backup_runs WHERE account_id = ?1 \
                 AND finished_at IS NOT NULL AND error IS NULL AND (?2 IS NULL OR kind = ?2)",
                params![account_id, kind],
                |row| row.get(0),
            )
            .map_err(|error| sql(&error))
        };
        let last_full = success(Some(kind_str(BackupKind::Full)))?;
        let last_success = success(None)?;
        let last_failure = conn
            .query_row(
                "SELECT finished_at, error FROM backup_runs WHERE account_id = ?1 \
                 ORDER BY id DESC LIMIT 1",
                params![account_id],
                |row| {
                    Ok((
                        row.get::<_, Option<i64>>(0)?,
                        row.get::<_, Option<String>>(1)?,
                    ))
                },
            )
            .optional()
            .map_err(|error| sql(&error))?
            .and_then(|(finished_at, error)| error.and(finished_at));
        Ok(AccountHistory {
            last_full,
            last_success,
            last_failure,
        })
    }

    /// The last run of each account, newest first.
    pub(crate) fn last_runs(&self) -> Result<Vec<BackupRun>, String> {
        let conn = self.lock()?;
        let mut stmt = conn
            .prepare(
                "SELECT account_id, kind, started_at, finished_at, messages, bytes, archive, error \
                 FROM backup_runs r \
                 WHERE id = (SELECT MAX(id) FROM backup_runs WHERE account_id = r.account_id) \
                 ORDER BY started_at DESC",
            )
            .map_err(|error| sql(&error))?;
        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, Option<i64>>(3)?,
                    row.get::<_, i64>(4)?,
                    row.get::<_, i64>(5)?,
                    row.get::<_, Option<String>>(6)?,
                    row.get::<_, Option<String>>(7)?,
                ))
            })
            .map_err(|error| sql(&error))?;
        let mut runs = Vec::new();
        for row in rows {
            let (account_id, kind, started_at, finished_at, messages, bytes, archive, error) =
                row.map_err(|error| sql(&error))?;
            runs.push(BackupRun {
                account_id,
                kind: parse_kind(&kind)?,
                started_at,
                finished_at,
                messages: to_u64(messages),
                bytes: to_u64(bytes),
                archive,
                error,
            });
        }
        Ok(runs)
    }

    /// The archives older than the `keep_full`-th most recent complete full
    /// backup of the account: what retention deletes.
    pub(crate) fn expired_archives(
        &self,
        account_id: &str,
        keep_full: u32,
    ) -> Result<Vec<(i64, String)>, String> {
        let conn = self.lock()?;
        let cutoff: Option<i64> = conn
            .query_row(
                "SELECT started_at FROM backup_runs WHERE account_id = ?1 AND kind = 'full' \
                 AND finished_at IS NOT NULL AND error IS NULL \
                 ORDER BY started_at DESC LIMIT 1 OFFSET ?2",
                params![account_id, keep_full.saturating_sub(1)],
                |row| row.get(0),
            )
            .optional()
            .map_err(|error| sql(&error))?;
        let Some(cutoff) = cutoff else {
            return Ok(Vec::new());
        };
        let mut stmt = conn
            .prepare(
                "SELECT id, archive FROM backup_runs WHERE account_id = ?1 AND started_at < ?2 \
                 AND archive IS NOT NULL AND pruned = 0",
            )
            .map_err(|error| sql(&error))?;
        let rows = stmt
            .query_map(params![account_id, cutoff], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(|error| sql(&error))?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|error| sql(&error))
    }

    pub(crate) fn mark_pruned(&self, run_id: i64) -> Result<(), String> {
        self.lock()?
            .execute(
                "UPDATE backup_runs SET pruned = 1 WHERE id = ?1",
                params![run_id],
            )
            .map_err(|error| sql(&error))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn position(uid_validity: u32, last_uid: u32) -> FolderPosition {
        FolderPosition {
            uid_validity,
            last_uid,
        }
    }

    #[test]
    fn a_finished_run_moves_the_positions_and_a_failed_one_does_not() {
        let journal = Journal::in_memory().expect("journal");
        let first = journal
            .start_run("a", BackupKind::Full, 100)
            .expect("start");
        let positions = HashMap::from([("INBOX".to_owned(), position(7, 40))]);
        let reached = Reached::Folders(positions.clone());
        journal
            .finish_run(first, 110, (40, 1000), Some("/x/1.zip"), &reached)
            .expect("finish");
        let second = journal
            .start_run("a", BackupKind::Incremental, 200)
            .expect("start");
        journal.fail_run(second, 210, "dropped").expect("fail");
        assert_eq!(journal.positions("a").expect("positions"), positions);
        let history = journal.history("a").expect("history");
        assert_eq!(history.last_full, Some(100));
        assert_eq!(history.last_success, Some(100));
        assert_eq!(history.last_failure, Some(210));
        let runs = journal.last_runs().expect("runs");
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].error.as_deref(), Some("dropped"));
    }

    #[test]
    fn retention_keeps_the_last_full_backups_and_what_follows_them() {
        let journal = Journal::in_memory().expect("journal");
        let none = Reached::Folders(HashMap::new());
        for (at, kind) in [
            (100, BackupKind::Full),
            (150, BackupKind::Incremental),
            (200, BackupKind::Full),
            (250, BackupKind::Incremental),
            (300, BackupKind::Full),
        ] {
            let id = journal.start_run("a", kind, at).expect("start");
            journal
                .finish_run(id, at + 1, (1, 1), Some(&format!("/x/{at}.zip")), &none)
                .expect("finish");
        }
        let expired = journal.expired_archives("a", 2).expect("expired");
        let paths: Vec<&str> = expired.iter().map(|(_, path)| path.as_str()).collect();
        assert_eq!(paths, ["/x/100.zip", "/x/150.zip"]);
        for (id, _) in &expired {
            journal.mark_pruned(*id).expect("prune");
        }
        assert!(journal.expired_archives("a", 2).expect("again").is_empty());
        assert!(journal.expired_archives("a", 5).expect("few").is_empty());
    }

    #[test]
    fn a_run_left_unfinished_reads_as_interrupted_after_a_restart() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("backup.db");
        let journal = Journal::open(&path).expect("open");
        journal
            .start_run("a", BackupKind::Full, 100)
            .expect("start");
        drop(journal);
        let journal = Journal::open(&path).expect("reopen");
        let runs = journal.last_runs().expect("runs");
        assert_eq!(runs[0].error.as_deref(), Some(INTERRUPTED));
        assert_eq!(journal.history("a").expect("history").last_full, None);
    }

    #[test]
    fn gmail_ids_are_replaced_by_each_finished_run() {
        let journal = Journal::in_memory().expect("journal");
        for (at, ids) in [(100, vec!["1", "2"]), (200, vec!["2", "3"])] {
            let ids: HashSet<String> = ids.into_iter().map(str::to_owned).collect();
            let run = journal
                .start_run("g", BackupKind::Incremental, at)
                .expect("start");
            journal
                .finish_run(run, at + 1, (1, 1), None, &Reached::Messages(ids.clone()))
                .expect("finish");
            assert_eq!(journal.archived_ids("g").expect("ids"), ids);
        }
        assert!(journal.archived_ids("other").expect("ids").is_empty());
    }
}
