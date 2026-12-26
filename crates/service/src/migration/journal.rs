//! The migration journal: where every migration, folder and message stands.
//!
//! A migration copies tens of thousands of messages over hours, through
//! crashes, sleeps and lost connections. Each message moves through
//! `pending -> saved -> uploading -> uploaded` (or ends `present`, `missing`
//! or `failed`), and the state is written before and after every step that
//! touches a server. A message left `uploading` by a crash may or may not
//! have reached the new mailbox, so a resumed run looks it up there before
//! filing it again: that is what keeps a resume from duplicating mail.
//!
//! The journal lives in its own SQLite file next to the backup, not in the
//! main database: it is created and deleted with the migration and carries
//! nothing the rest of the app reads.

use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};

use rusqlite::{Connection, OptionalExtension, params};
use service_api::{MigrationErrorKind, MigrationFolderSummary, MigrationPhase};

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS migrations (
    id TEXT PRIMARY KEY,
    source_account_id TEXT NOT NULL,
    target_account_id TEXT,
    direct INTEGER NOT NULL,
    phase TEXT NOT NULL,
    error_kind TEXT,
    error TEXT,
    created_at INTEGER NOT NULL,
    source TEXT,
    compared INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS migration_folders (
    migration_id TEXT NOT NULL,
    folder_index INTEGER NOT NULL,
    source_name TEXT NOT NULL,
    path TEXT NOT NULL,
    role TEXT,
    uid_validity INTEGER,
    inventoried INTEGER NOT NULL DEFAULT 0,
    target_name TEXT,
    target_count_before INTEGER,
    target_count_after INTEGER,
    PRIMARY KEY (migration_id, folder_index),
    UNIQUE (migration_id, source_name)
);
CREATE TABLE IF NOT EXISTS migration_messages (
    migration_id TEXT NOT NULL,
    folder_index INTEGER NOT NULL,
    uid INTEGER NOT NULL,
    internal_date INTEGER,
    seen INTEGER NOT NULL,
    size INTEGER NOT NULL,
    message_id TEXT,
    state TEXT NOT NULL,
    error TEXT,
    labels TEXT,
    PRIMARY KEY (migration_id, folder_index, uid)
);
CREATE INDEX IF NOT EXISTS migration_messages_state
    ON migration_messages (migration_id, folder_index, state);
";

/// Columns a journal made by an earlier version lacks.
const ADDED: [(&str, &str, &str); 3] = [
    ("migrations", "source", "TEXT"),
    ("migrations", "compared", "INTEGER NOT NULL DEFAULT 0"),
    ("migration_messages", "labels", "TEXT"),
];

/// Where one message stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MessageState {
    /// Inventoried, not read yet.
    Pending,
    /// Its octets are in the local backup.
    Saved,
    /// An `APPEND` was sent and its outcome is not known yet.
    Uploading,
    /// Filed into the new mailbox.
    Uploaded,
    /// Found already in the new mailbox, not filed again.
    Present,
    /// In the new mailbox before anything was filed: left as it is there.
    Known,
    /// Removed from the old mailbox before it could be read.
    Missing,
    /// The new mailbox refused it; `error` says why.
    Failed,
}

impl MessageState {
    fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Saved => "saved",
            Self::Uploading => "uploading",
            Self::Uploaded => "uploaded",
            Self::Present => "present",
            Self::Known => "known",
            Self::Missing => "missing",
            Self::Failed => "failed",
        }
    }

    fn parse(value: &str) -> Result<Self, String> {
        Ok(match value {
            "pending" => Self::Pending,
            "saved" => Self::Saved,
            "uploading" => Self::Uploading,
            "uploaded" => Self::Uploaded,
            "present" => Self::Present,
            "known" => Self::Known,
            "missing" => Self::Missing,
            "failed" => Self::Failed,
            other => return Err(format!("unknown message state {other}")),
        })
    }
}

fn error_kind_str(kind: MigrationErrorKind) -> &'static str {
    match kind {
        MigrationErrorKind::Source => "source",
        MigrationErrorKind::SourceNeedsAccess => "source_needs_access",
        MigrationErrorKind::Target => "target",
        MigrationErrorKind::TargetNeedsAccess => "target_needs_access",
        MigrationErrorKind::DiskFull => "disk_full",
        MigrationErrorKind::Retrying => "retrying",
        MigrationErrorKind::Local => "local",
        MigrationErrorKind::Files => "files",
    }
}

fn parse_error_kind(value: &str) -> Result<MigrationErrorKind, String> {
    Ok(match value {
        "source" => MigrationErrorKind::Source,
        "source_needs_access" => MigrationErrorKind::SourceNeedsAccess,
        "target" => MigrationErrorKind::Target,
        "target_needs_access" => MigrationErrorKind::TargetNeedsAccess,
        "disk_full" => MigrationErrorKind::DiskFull,
        "retrying" => MigrationErrorKind::Retrying,
        "local" => MigrationErrorKind::Local,
        "files" => MigrationErrorKind::Files,
        other => return Err(format!("unknown migration error kind {other}")),
    })
}

fn phase_str(phase: MigrationPhase) -> &'static str {
    match phase {
        MigrationPhase::BackingUp => "backing_up",
        MigrationPhase::BackedUp => "backed_up",
        MigrationPhase::Restoring => "restoring",
        MigrationPhase::Restored => "restored",
    }
}

fn parse_phase(value: &str) -> Result<MigrationPhase, String> {
    Ok(match value {
        "backing_up" => MigrationPhase::BackingUp,
        "backed_up" => MigrationPhase::BackedUp,
        "restoring" => MigrationPhase::Restoring,
        "restored" => MigrationPhase::Restored,
        other => return Err(format!("unknown migration phase {other}")),
    })
}

/// One migration's row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MigrationRecord {
    pub(crate) id: String,
    pub(crate) source_account_id: String,
    pub(crate) target_account_id: Option<String>,
    pub(crate) direct: bool,
    pub(crate) phase: MigrationPhase,
    pub(crate) error_kind: Option<MigrationErrorKind>,
    pub(crate) error: Option<String>,
    pub(crate) created_at: i64,
    /// For mail read from files and not from an account: which ones, as
    /// the service sealed them.
    pub(crate) source: Option<String>,
}

/// One folder of the old mailbox.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FolderRecord {
    pub(crate) index: i64,
    pub(crate) source_name: String,
    pub(crate) path: Vec<String>,
    pub(crate) role: Option<String>,
    pub(crate) uid_validity: Option<u32>,
    pub(crate) inventoried: bool,
    pub(crate) target_name: Option<String>,
    pub(crate) target_count_before: Option<u64>,
    pub(crate) target_count_after: Option<u64>,
}

/// One message of a folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MessageRecord {
    pub(crate) uid: u32,
    pub(crate) internal_date: Option<i64>,
    pub(crate) seen: bool,
    pub(crate) size: u64,
    pub(crate) message_id: Option<String>,
    pub(crate) labels: Vec<String>,
    pub(crate) state: MessageState,
}

/// A message as the old mailbox's inventory listed it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct InventoriedMessage {
    pub(crate) uid: u32,
    pub(crate) internal_date: Option<i64>,
    pub(crate) seen: bool,
    pub(crate) size: u64,
    pub(crate) message_id: Option<String>,
    /// The Gmail labels it had, for a message backed up from Gmail.
    pub(crate) labels: Vec<String>,
}

#[derive(Clone)]
pub(crate) struct Journal {
    conn: Arc<Mutex<Connection>>,
}

fn sql(error: &rusqlite::Error) -> String {
    format!("migration journal: {error}")
}

fn to_i64(value: u64) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

fn to_u64(value: i64) -> u64 {
    u64::try_from(value).unwrap_or_default()
}

impl Journal {
    /// Open (or create) the journal at `path`.
    pub(crate) fn open(path: &Path) -> Result<Self, String> {
        let conn = Connection::open(path).map_err(|error| sql(&error))?;
        Self::with_connection(conn)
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
        for (table, column, kind) in ADDED {
            if !conn
                .column_exists(None, table, column)
                .map_err(|error| sql(&error))?
            {
                conn.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {column} {kind}"))
                    .map_err(|error| sql(&error))?;
            }
        }
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
        })
    }

    fn lock(&self) -> Result<MutexGuard<'_, Connection>, String> {
        self.conn
            .lock()
            .map_err(|_| "migration journal lock poisoned".to_string())
    }

    pub(crate) fn create_migration(&self, record: &MigrationRecord) -> Result<(), String> {
        self.lock()?
            .execute(
                "INSERT INTO migrations (id, source_account_id, target_account_id, direct, \
                 phase, error_kind, error, created_at, source) \
                 VALUES (?1, ?2, ?3, ?4, ?5, NULL, NULL, ?6, ?7)",
                params![
                    record.id,
                    record.source_account_id,
                    record.target_account_id,
                    record.direct,
                    phase_str(record.phase),
                    record.created_at,
                    record.source,
                ],
            )
            .map_err(|error| sql(&error))?;
        Ok(())
    }

    pub(crate) fn migrations(&self) -> Result<Vec<MigrationRecord>, String> {
        let conn = self.lock()?;
        let mut statement = conn
            .prepare(
                "SELECT id, source_account_id, target_account_id, direct, phase, error_kind, \
                 error, created_at, source FROM migrations ORDER BY created_at DESC, id",
            )
            .map_err(|error| sql(&error))?;
        let rows = statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, bool>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, Option<String>>(5)?,
                    row.get::<_, Option<String>>(6)?,
                    row.get::<_, i64>(7)?,
                    row.get::<_, Option<String>>(8)?,
                ))
            })
            .map_err(|error| sql(&error))?;
        let mut migrations = Vec::new();
        for row in rows {
            let (id, account, target, direct, phase, error_kind, error, created_at, source) =
                row.map_err(|error| sql(&error))?;
            migrations.push(MigrationRecord {
                id,
                source_account_id: account,
                target_account_id: target,
                direct,
                phase: parse_phase(&phase)?,
                error_kind: error_kind.as_deref().map(parse_error_kind).transpose()?,
                error,
                created_at,
                source,
            });
        }
        Ok(migrations)
    }

    pub(crate) fn migration(&self, id: &str) -> Result<Option<MigrationRecord>, String> {
        Ok(self
            .migrations()?
            .into_iter()
            .find(|migration| migration.id == id))
    }

    pub(crate) fn set_phase(&self, id: &str, phase: MigrationPhase) -> Result<(), String> {
        self.lock()?
            .execute(
                "UPDATE migrations SET phase = ?2 WHERE id = ?1",
                params![id, phase_str(phase)],
            )
            .map_err(|error| sql(&error))?;
        Ok(())
    }

    pub(crate) fn set_target(&self, id: &str, target_account_id: &str) -> Result<(), String> {
        self.lock()?
            .execute(
                "UPDATE migrations SET target_account_id = ?2 WHERE id = ?1",
                params![id, target_account_id],
            )
            .map_err(|error| sql(&error))?;
        Ok(())
    }

    /// Record why the last run stopped; `None` clears it.
    pub(crate) fn set_error(
        &self,
        id: &str,
        error: Option<(MigrationErrorKind, &str)>,
    ) -> Result<(), String> {
        let (kind, detail) = match error {
            Some((kind, detail)) => (Some(error_kind_str(kind)), Some(detail)),
            None => (None, None),
        };
        self.lock()?
            .execute(
                "UPDATE migrations SET error_kind = ?2, error = ?3 WHERE id = ?1",
                params![id, kind, detail],
            )
            .map_err(|error| sql(&error))?;
        Ok(())
    }

    /// Forget a migration: its row, its folders and its messages.
    pub(crate) fn delete_migration(&self, id: &str) -> Result<(), String> {
        let mut conn = self.lock()?;
        let transaction = conn.transaction().map_err(|error| sql(&error))?;
        transaction
            .execute(
                "DELETE FROM migration_messages WHERE migration_id = ?1",
                [id],
            )
            .map_err(|error| sql(&error))?;
        transaction
            .execute(
                "DELETE FROM migration_folders WHERE migration_id = ?1",
                [id],
            )
            .map_err(|error| sql(&error))?;
        transaction
            .execute("DELETE FROM migrations WHERE id = ?1", [id])
            .map_err(|error| sql(&error))?;
        transaction.commit().map_err(|error| sql(&error))
    }

    /// The folder row for `source_name`, created with the next index when
    /// the folder is new to this migration.
    pub(crate) fn upsert_folder(
        &self,
        migration_id: &str,
        source_name: &str,
        path: &[String],
        role: Option<&str>,
    ) -> Result<FolderRecord, String> {
        let path_json = serde_json::to_string(path).map_err(|error| error.to_string())?;
        {
            let conn = self.lock()?;
            conn.execute(
                "INSERT OR IGNORE INTO migration_folders \
                 (migration_id, folder_index, source_name, path, role) \
                 VALUES (?1, (SELECT COALESCE(MAX(folder_index), -1) + 1 FROM migration_folders \
                 WHERE migration_id = ?1), ?2, ?3, ?4)",
                params![migration_id, source_name, path_json, role],
            )
            .map_err(|error| sql(&error))?;
        }
        self.folders(migration_id)?
            .into_iter()
            .find(|folder| folder.source_name == source_name)
            .ok_or_else(|| format!("migration journal: folder {source_name} not recorded"))
    }

    pub(crate) fn folders(&self, migration_id: &str) -> Result<Vec<FolderRecord>, String> {
        let conn = self.lock()?;
        let mut statement = conn
            .prepare(
                "SELECT folder_index, source_name, path, role, uid_validity, inventoried, \
                 target_name, target_count_before, target_count_after \
                 FROM migration_folders WHERE migration_id = ?1 ORDER BY folder_index",
            )
            .map_err(|error| sql(&error))?;
        let rows = statement
            .query_map([migration_id], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, Option<String>>(3)?,
                    row.get::<_, Option<i64>>(4)?,
                    row.get::<_, bool>(5)?,
                    row.get::<_, Option<String>>(6)?,
                    row.get::<_, Option<i64>>(7)?,
                    row.get::<_, Option<i64>>(8)?,
                ))
            })
            .map_err(|error| sql(&error))?;
        let mut folders = Vec::new();
        for row in rows {
            let (index, source_name, path, role, uid_validity, inventoried, target, before, after) =
                row.map_err(|error| sql(&error))?;
            folders.push(FolderRecord {
                index,
                source_name,
                path: serde_json::from_str(&path).map_err(|error| error.to_string())?,
                role,
                uid_validity: uid_validity.and_then(|value| u32::try_from(value).ok()),
                inventoried,
                target_name: target,
                target_count_before: before.map(to_u64),
                target_count_after: after.map(to_u64),
            });
        }
        Ok(folders)
    }

    /// Record a folder's inventory in one transaction: its `UIDVALIDITY`
    /// and every message not recorded yet. A message already backed up under
    /// an earlier `UIDVALIDITY` (same `Message-ID` and size) is not listed
    /// twice when the server renumbered the folder.
    pub(crate) fn record_inventory(
        &self,
        migration_id: &str,
        folder_index: i64,
        uid_validity: u32,
        messages: &[InventoriedMessage],
    ) -> Result<(), String> {
        let mut conn = self.lock()?;
        let transaction = conn.transaction().map_err(|error| sql(&error))?;
        {
            let mut known = transaction
                .prepare(
                    "SELECT 1 FROM migration_messages WHERE migration_id = ?1 \
                     AND folder_index = ?2 AND message_id = ?3 AND size = ?4 LIMIT 1",
                )
                .map_err(|error| sql(&error))?;
            let mut insert = transaction
                .prepare(
                    "INSERT OR IGNORE INTO migration_messages (migration_id, folder_index, uid, \
                     internal_date, seen, size, message_id, labels, state) \
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'pending')",
                )
                .map_err(|error| sql(&error))?;
            for message in messages {
                if let Some(message_id) = message.message_id.as_deref() {
                    let already = known
                        .query_row(
                            params![migration_id, folder_index, message_id, to_i64(message.size)],
                            |_| Ok(()),
                        )
                        .optional()
                        .map_err(|error| sql(&error))?;
                    if already.is_some() {
                        continue;
                    }
                }
                let labels = if message.labels.is_empty() {
                    None
                } else {
                    Some(serde_json::to_string(&message.labels).map_err(|e| e.to_string())?)
                };
                insert
                    .execute(params![
                        migration_id,
                        folder_index,
                        message.uid,
                        message.internal_date,
                        message.seen,
                        to_i64(message.size),
                        message.message_id,
                        labels,
                    ])
                    .map_err(|error| sql(&error))?;
            }
        }
        transaction
            .execute(
                "UPDATE migration_folders SET uid_validity = ?3, inventoried = 1 \
                 WHERE migration_id = ?1 AND folder_index = ?2",
                params![migration_id, folder_index, uid_validity],
            )
            .map_err(|error| sql(&error))?;
        transaction.commit().map_err(|error| sql(&error))
    }

    /// The server renumbered the folder: drop the messages not read yet
    /// (their UIDs mean nothing now) and inventory it again.
    pub(crate) fn reset_folder_inventory(
        &self,
        migration_id: &str,
        folder_index: i64,
    ) -> Result<(), String> {
        let mut conn = self.lock()?;
        let transaction = conn.transaction().map_err(|error| sql(&error))?;
        transaction
            .execute(
                "DELETE FROM migration_messages WHERE migration_id = ?1 AND folder_index = ?2 \
                 AND state = 'pending'",
                params![migration_id, folder_index],
            )
            .map_err(|error| sql(&error))?;
        transaction
            .execute(
                "UPDATE migration_folders SET inventoried = 0, uid_validity = NULL \
                 WHERE migration_id = ?1 AND folder_index = ?2",
                params![migration_id, folder_index],
            )
            .map_err(|error| sql(&error))?;
        transaction.commit().map_err(|error| sql(&error))
    }

    /// Forget the folders found empty: files name many that hold no mail,
    /// and none of those is made in the new mailbox.
    pub(crate) fn drop_empty_folders(&self, migration_id: &str) -> Result<(), String> {
        self.lock()?
            .execute(
                "DELETE FROM migration_folders WHERE migration_id = ?1 AND inventoried = 1 \
                 AND NOT EXISTS (SELECT 1 FROM migration_messages m \
                 WHERE m.migration_id = ?1 AND m.folder_index = migration_folders.folder_index)",
                [migration_id],
            )
            .map_err(|error| sql(&error))?;
        Ok(())
    }

    /// Whether the messages were compared with the new mailbox already.
    pub(crate) fn compared(&self, migration_id: &str) -> Result<bool, String> {
        self.lock()?
            .query_row(
                "SELECT compared FROM migrations WHERE id = ?1",
                [migration_id],
                |row| row.get(0),
            )
            .map_err(|error| sql(&error))
    }

    /// Record the comparison, with the messages it found in the new
    /// mailbox, each by its folder and UID.
    pub(crate) fn set_compared(
        &self,
        migration_id: &str,
        known: &[(i64, u32)],
    ) -> Result<(), String> {
        let mut conn = self.lock()?;
        let transaction = conn.transaction().map_err(|error| sql(&error))?;
        for (folder_index, uid) in known {
            transaction
                .execute(
                    "UPDATE migration_messages SET state = 'known' \
                     WHERE migration_id = ?1 AND folder_index = ?2 AND uid = ?3",
                    params![migration_id, folder_index, uid],
                )
                .map_err(|error| sql(&error))?;
        }
        transaction
            .execute(
                "UPDATE migrations SET compared = 1 WHERE id = ?1",
                [migration_id],
            )
            .map_err(|error| sql(&error))?;
        transaction.commit().map_err(|error| sql(&error))
    }

    pub(crate) fn messages_in_state(
        &self,
        migration_id: &str,
        folder_index: i64,
        states: &[MessageState],
    ) -> Result<Vec<MessageRecord>, String> {
        let conn = self.lock()?;
        let mut statement = conn
            .prepare(
                "SELECT uid, internal_date, seen, size, message_id, state, labels \
                 FROM migration_messages WHERE migration_id = ?1 AND folder_index = ?2 \
                 ORDER BY uid",
            )
            .map_err(|error| sql(&error))?;
        let rows = statement
            .query_map(params![migration_id, folder_index], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, Option<i64>>(1)?,
                    row.get::<_, bool>(2)?,
                    row.get::<_, i64>(3)?,
                    row.get::<_, Option<String>>(4)?,
                    row.get::<_, String>(5)?,
                    row.get::<_, Option<String>>(6)?,
                ))
            })
            .map_err(|error| sql(&error))?;
        let mut messages = Vec::new();
        for row in rows {
            let (uid, internal_date, seen, size, message_id, state, labels) =
                row.map_err(|error| sql(&error))?;
            let state = MessageState::parse(&state)?;
            if !states.contains(&state) {
                continue;
            }
            messages.push(MessageRecord {
                uid: u32::try_from(uid).map_err(|error| error.to_string())?,
                internal_date,
                seen,
                size: to_u64(size),
                message_id,
                labels: labels
                    .map(|labels| serde_json::from_str(&labels))
                    .transpose()
                    .map_err(|error| error.to_string())?
                    .unwrap_or_default(),
                state,
            });
        }
        Ok(messages)
    }

    pub(crate) fn set_message_state(
        &self,
        migration_id: &str,
        folder_index: i64,
        uid: u32,
        state: MessageState,
        error: Option<&str>,
    ) -> Result<(), String> {
        self.lock()?
            .execute(
                "UPDATE migration_messages SET state = ?4, error = ?5 \
                 WHERE migration_id = ?1 AND folder_index = ?2 AND uid = ?3",
                params![migration_id, folder_index, uid, state.as_str(), error],
            )
            .map_err(|error| sql(&error))?;
        Ok(())
    }

    /// The size the backup actually holds, which may differ from the
    /// server's `RFC822.SIZE` estimate.
    pub(crate) fn set_message_size(
        &self,
        migration_id: &str,
        folder_index: i64,
        uid: u32,
        size: u64,
    ) -> Result<(), String> {
        self.lock()?
            .execute(
                "UPDATE migration_messages SET size = ?4 \
                 WHERE migration_id = ?1 AND folder_index = ?2 AND uid = ?3",
                params![migration_id, folder_index, uid, to_i64(size)],
            )
            .map_err(|error| sql(&error))?;
        Ok(())
    }

    pub(crate) fn set_folder_target(
        &self,
        migration_id: &str,
        folder_index: i64,
        target_name: &str,
        count_before: u64,
    ) -> Result<(), String> {
        self.lock()?
            .execute(
                "UPDATE migration_folders SET target_name = ?3, \
                 target_count_before = COALESCE(target_count_before, ?4) \
                 WHERE migration_id = ?1 AND folder_index = ?2",
                params![
                    migration_id,
                    folder_index,
                    target_name,
                    to_i64(count_before)
                ],
            )
            .map_err(|error| sql(&error))?;
        Ok(())
    }

    pub(crate) fn set_folder_count_after(
        &self,
        migration_id: &str,
        folder_index: i64,
        count: u64,
    ) -> Result<(), String> {
        self.lock()?
            .execute(
                "UPDATE migration_folders SET target_count_after = ?3 \
                 WHERE migration_id = ?1 AND folder_index = ?2",
                params![migration_id, folder_index, to_i64(count)],
            )
            .map_err(|error| sql(&error))?;
        Ok(())
    }

    /// Total and backed-up bytes of a migration.
    pub(crate) fn byte_totals(&self, migration_id: &str) -> Result<(u64, u64), String> {
        let conn = self.lock()?;
        conn.query_row(
            "SELECT COALESCE(SUM(size), 0), \
             COALESCE(SUM(CASE WHEN state IN ('saved', 'uploading', 'uploaded', 'present', \
             'failed') THEN size ELSE 0 END), 0) \
             FROM migration_messages WHERE migration_id = ?1",
            [migration_id],
            |row| Ok((to_u64(row.get(0)?), to_u64(row.get(1)?))),
        )
        .map_err(|error| sql(&error))
    }

    /// Bytes still to download.
    pub(crate) fn pending_bytes(&self, migration_id: &str) -> Result<u64, String> {
        let conn = self.lock()?;
        conn.query_row(
            "SELECT COALESCE(SUM(size), 0) FROM migration_messages \
             WHERE migration_id = ?1 AND state = 'pending'",
            [migration_id],
            |row| Ok(to_u64(row.get(0)?)),
        )
        .map_err(|error| sql(&error))
    }

    /// Per-folder counts for the status screen.
    pub(crate) fn folder_summaries(
        &self,
        migration_id: &str,
    ) -> Result<Vec<MigrationFolderSummary>, String> {
        let folders = self.folders(migration_id)?;
        let conn = self.lock()?;
        let mut statement = conn
            .prepare(
                "SELECT COUNT(*), \
                 SUM(state IN ('saved', 'uploading', 'uploaded', 'present', 'failed')), \
                 SUM(state IN ('uploaded', 'present')), \
                 SUM(state IN ('missing', 'failed')), \
                 SUM(state = 'known') \
                 FROM migration_messages WHERE migration_id = ?1 AND folder_index = ?2",
            )
            .map_err(|error| sql(&error))?;
        let mut summaries = Vec::with_capacity(folders.len());
        for folder in folders {
            let (messages, saved, filed, skipped, known) = statement
                .query_row(params![migration_id, folder.index], |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, Option<i64>>(1)?.unwrap_or_default(),
                        row.get::<_, Option<i64>>(2)?.unwrap_or_default(),
                        row.get::<_, Option<i64>>(3)?.unwrap_or_default(),
                        row.get::<_, Option<i64>>(4)?.unwrap_or_default(),
                    ))
                })
                .map_err(|error| sql(&error))?;
            summaries.push(MigrationFolderSummary {
                name: folder.path.join("/"),
                messages: to_u64(messages),
                saved: to_u64(saved),
                filed: to_u64(filed),
                skipped: to_u64(skipped),
                already_there: to_u64(known),
                target_count_before: folder.target_count_before,
                target_count_after: folder.target_count_after,
            });
        }
        Ok(summaries)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(id: &str) -> MigrationRecord {
        MigrationRecord {
            id: id.into(),
            source_account_id: "old".into(),
            target_account_id: None,
            direct: false,
            phase: MigrationPhase::BackingUp,
            error_kind: None,
            error: None,
            created_at: 1,
            source: None,
        }
    }

    fn message(uid: u32, message_id: Option<&str>, size: u64) -> InventoriedMessage {
        InventoriedMessage {
            uid,
            internal_date: Some(1_700_000_000),
            seen: uid.is_multiple_of(2),
            size,
            message_id: message_id.map(str::to_owned),
            labels: Vec::new(),
        }
    }

    #[test]
    fn folders_get_stable_indexes_and_inventories_record_once() {
        let journal = Journal::in_memory().expect("journal");
        journal.create_migration(&record("m")).expect("create");
        let inbox = journal
            .upsert_folder("m", "INBOX", &["INBOX".into()], Some("inbox"))
            .expect("inbox");
        let sent = journal
            .upsert_folder("m", "Sent", &["Sent".into()], Some("sent"))
            .expect("sent");
        let again = journal
            .upsert_folder("m", "INBOX", &["INBOX".into()], Some("inbox"))
            .expect("inbox again");
        assert_eq!((inbox.index, sent.index, again.index), (0, 1, 0));

        let messages = [message(1, Some("<a@x>"), 10), message(2, None, 20)];
        journal
            .record_inventory("m", inbox.index, 7, &messages)
            .expect("inventory");
        journal
            .record_inventory("m", inbox.index, 7, &messages)
            .expect("inventory replay");
        let pending = journal
            .messages_in_state("m", inbox.index, &[MessageState::Pending])
            .expect("pending");
        assert_eq!(pending.len(), 2);
        assert_eq!(journal.pending_bytes("m").expect("bytes"), 30);
        let folders = journal.folders("m").expect("folders");
        assert_eq!(folders[0].uid_validity, Some(7));
        assert!(folders[0].inventoried);
    }

    #[test]
    fn a_renumbered_folder_keeps_what_was_saved_and_lists_it_once() {
        let journal = Journal::in_memory().expect("journal");
        journal.create_migration(&record("m")).expect("create");
        let inbox = journal
            .upsert_folder("m", "INBOX", &["INBOX".into()], None)
            .expect("inbox");
        journal
            .record_inventory(
                "m",
                inbox.index,
                7,
                &[message(1, Some("<a@x>"), 10), message(2, Some("<b@x>"), 20)],
            )
            .expect("inventory");
        journal
            .set_message_state("m", inbox.index, 1, MessageState::Saved, None)
            .expect("saved");
        journal
            .reset_folder_inventory("m", inbox.index)
            .expect("reset");
        journal
            .record_inventory(
                "m",
                inbox.index,
                9,
                &[
                    message(101, Some("<a@x>"), 10),
                    message(102, Some("<b@x>"), 20),
                ],
            )
            .expect("new inventory");
        let all = journal
            .messages_in_state(
                "m",
                inbox.index,
                &[MessageState::Pending, MessageState::Saved],
            )
            .expect("messages");
        let uids: Vec<u32> = all.iter().map(|message| message.uid).collect();
        assert_eq!(uids, vec![1, 102]);
    }

    #[test]
    fn summaries_count_each_state_and_the_target_counts() {
        let journal = Journal::in_memory().expect("journal");
        journal.create_migration(&record("m")).expect("create");
        let inbox = journal
            .upsert_folder("m", "INBOX", &["INBOX".into()], None)
            .expect("inbox");
        journal
            .record_inventory(
                "m",
                inbox.index,
                7,
                &[
                    message(1, Some("<a@x>"), 10),
                    message(2, Some("<b@x>"), 20),
                    message(3, Some("<c@x>"), 30),
                    message(4, None, 40),
                ],
            )
            .expect("inventory");
        journal
            .set_message_state("m", inbox.index, 1, MessageState::Uploaded, None)
            .expect("1");
        journal
            .set_message_state("m", inbox.index, 2, MessageState::Present, None)
            .expect("2");
        journal
            .set_message_state("m", inbox.index, 3, MessageState::Failed, Some("too big"))
            .expect("3");
        journal
            .set_folder_target("m", inbox.index, "INBOX", 5)
            .expect("target");
        journal
            .set_folder_target("m", inbox.index, "INBOX", 99)
            .expect("target keeps the first count");
        journal
            .set_folder_count_after("m", inbox.index, 7)
            .expect("after");
        let summary = &journal.folder_summaries("m").expect("summaries")[0];
        assert_eq!(
            (
                summary.messages,
                summary.saved,
                summary.filed,
                summary.skipped
            ),
            (4, 3, 2, 1)
        );
        assert_eq!(summary.target_count_before, Some(5));
        assert_eq!(summary.verified(), Some(true));
        assert_eq!(journal.byte_totals("m").expect("bytes"), (100, 60));

        journal.delete_migration("m").expect("delete");
        assert!(journal.migrations().expect("migrations").is_empty());
        assert!(journal.folders("m").expect("folders").is_empty());
    }

    #[test]
    fn a_journal_of_an_earlier_version_gains_what_it_lacks() {
        let conn = Connection::open_in_memory().expect("open");
        conn.execute_batch(
            "CREATE TABLE migrations (id TEXT PRIMARY KEY, source_account_id TEXT NOT NULL, \
             target_account_id TEXT, direct INTEGER NOT NULL, phase TEXT NOT NULL, \
             error_kind TEXT, error TEXT, created_at INTEGER NOT NULL); \
             INSERT INTO migrations VALUES ('old', 'a', NULL, 0, 'backed_up', NULL, NULL, 1); \
             CREATE TABLE migration_messages (migration_id TEXT NOT NULL, \
             folder_index INTEGER NOT NULL, uid INTEGER NOT NULL, internal_date INTEGER, \
             seen INTEGER NOT NULL, size INTEGER NOT NULL, message_id TEXT, \
             state TEXT NOT NULL, error TEXT, PRIMARY KEY (migration_id, folder_index, uid)); \
             INSERT INTO migration_messages VALUES ('old', 0, 1, 5, 1, 9, NULL, 'saved', NULL);",
        )
        .expect("earlier schema");
        let journal = Journal::with_connection(conn).expect("journal");
        assert!(!journal.compared("old").expect("compared"));
        assert_eq!(journal.migrations().expect("migrations")[0].source, None);
        let saved = journal
            .messages_in_state("old", 0, &[MessageState::Saved])
            .expect("messages");
        assert!(saved[0].labels.is_empty());
    }

    #[test]
    fn messages_found_in_the_new_mailbox_are_set_apart_and_labels_kept() {
        let journal = Journal::in_memory().expect("journal");
        journal.create_migration(&record("m")).expect("create");
        let inbox = journal
            .upsert_folder("m", "INBOX", &["INBOX".into()], None)
            .expect("inbox");
        let empty = journal
            .upsert_folder("m", "Empty", &["Empty".into()], None)
            .expect("empty");
        let mut labelled = message(2, Some("<b@x>"), 20);
        labelled.labels = vec!["STARRED".into(), "Clients/2026".into()];
        journal
            .record_inventory(
                "m",
                inbox.index,
                1,
                &[message(1, Some("<a@x>"), 10), labelled],
            )
            .expect("inventory");
        journal
            .record_inventory("m", empty.index, 1, &[])
            .expect("inventory");
        journal.drop_empty_folders("m").expect("drop");
        journal
            .set_compared("m", &[(inbox.index, 1)])
            .expect("compared");
        assert!(journal.compared("m").expect("flag"));
        let left = journal
            .messages_in_state("m", inbox.index, &[MessageState::Pending])
            .expect("pending");
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].labels, ["STARRED", "Clients/2026"]);
        let summaries = journal.folder_summaries("m").expect("summaries");
        assert_eq!(summaries.len(), 1, "the empty folder is forgotten");
        assert_eq!(summaries[0].already_there, 1);
    }
}
