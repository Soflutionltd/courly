//! Thread folder mutation helpers for the email action pipeline.
//!
//! Label-side equivalents have been retired: the action service writes
//! pending intent into `pending_thread_label_intents` and lets the
//! provider-truth path own `thread_labels` writes. See the doc comments
//! on `crates/db/src/db/queries_extra/label_intent.rs` for the overlay
//! lifecycle.

use crate::db::WriteTarget;
use rusqlite::params;

/// Remove a folder from a thread. Returns the number of rows affected.
pub fn remove_folder(
    conn: &impl WriteTarget,
    account_id: &str,
    thread_id: &str,
    folder_id: &str,
) -> Result<usize, String> {
    conn.execute(
        "DELETE FROM thread_folders WHERE account_id = ?1 AND thread_id = ?2 AND folder_id = ?3",
        params![account_id, thread_id, folder_id],
    )
    .map_err(|e| e.to_string())
}

/// Add a folder to a thread. Returns the number of rows affected.
pub fn insert_folder(
    conn: &impl WriteTarget,
    account_id: &str,
    thread_id: &str,
    folder_id: &str,
) -> Result<usize, String> {
    conn.execute(
        "INSERT OR IGNORE INTO thread_folders (account_id, thread_id, folder_id) VALUES (?1, ?2, ?3)",
        params![account_id, thread_id, folder_id],
    )
    .map_err(|e| e.to_string())
}

/// Remove the INBOX folder from a thread.
pub fn remove_inbox_folder(
    conn: &impl WriteTarget,
    account_id: &str,
    thread_id: &str,
) -> Result<usize, String> {
    remove_folder(conn, account_id, thread_id, "INBOX")
}

// A synchronized message can also have a local editor snapshot. Retain
// its contents for undo, but never upload it again on a startup sweep.
// Only match exact provider ids in this account and in the moved subset.
// A provider can change the message id on move. A synced snapshot would
// then look like a new local draft while the original is already in Trash.
fn move_draft_snapshots(
    conn: &impl WriteTarget,
    account_id: &str,
    thread_id: &str,
    message_ids: Option<&str>,
    source: &str,
) -> Result<(), String> {
    conn.execute(
        "UPDATE local_drafts SET sync_status = CASE WHEN ?4 = 'DRAFT' THEN 'trashed' ELSE 'synced' END
         WHERE account_id = ?1 AND ((?4 = 'DRAFT' AND sync_status IN ('pending', 'synced'))
                                OR (?4 = 'TRASH' AND sync_status = 'trashed'))
           AND remote_draft_id IN (
              SELECT m.id FROM messages m
              JOIN message_folders mf ON mf.account_id = m.account_id AND mf.message_id = m.id
              WHERE m.account_id = ?1 AND m.thread_id = ?2 AND mf.folder_id = ?4
                AND (?3 IS NULL OR m.id IN (SELECT value FROM json_each(?3))))",
        params![account_id, thread_id, message_ids, source],
    )
    .map_err(|error| format!("move draft snapshots: {error}"))?;
    Ok(())
}

/// Carry a thread-level folder move over to the thread's messages: every
/// message filed in `from` is filed in `to` instead, or in no folder when
/// `to` is `None` (archive). Sync recomputes a thread's folders from its
/// messages, so a move written on the thread alone is undone by the next
/// sync pass that touches the thread, until the provider's own delta lands.
pub fn move_thread_messages(
    conn: &impl WriteTarget,
    account_id: &str,
    thread_id: &str,
    from: &str,
    to: Option<&str>,
) -> Result<(), String> {
    if matches!(
        (from, to),
        ("DRAFT", Some("TRASH")) | ("TRASH", Some("DRAFT"))
    ) {
        move_draft_snapshots(conn, account_id, thread_id, None, from)?;
    }
    if let Some(to) = to {
        conn.execute(
            "INSERT OR IGNORE INTO message_folders (account_id, message_id, folder_id) \
             SELECT mf.account_id, mf.message_id, ?4 FROM message_folders mf \
             JOIN messages m ON m.account_id = mf.account_id AND m.id = mf.message_id \
             WHERE mf.account_id = ?1 AND m.thread_id = ?2 AND mf.folder_id = ?3",
            params![account_id, thread_id, from, to],
        )
        .map_err(|e| format!("file thread messages in destination folder: {e}"))?;
    }
    conn.execute(
        "DELETE FROM message_folders WHERE account_id = ?1 AND folder_id = ?3 \
           AND message_id IN (SELECT id FROM messages WHERE account_id = ?1 AND thread_id = ?2)",
        params![account_id, thread_id, from],
    )
    .map_err(|e| format!("take thread messages out of source folder: {e}"))?;
    Ok(())
}

/// Move some messages of a thread, those named in `message_ids` (a JSON
/// array of ids), as a list showing one row per message asks: out of
/// `from` when it is given, into `to` when it is given. The thread's
/// folders are then rebuilt from its messages, so a thread keeps a folder
/// as long as one of its messages is still filed in it. Returns whether a
/// membership changed.
pub fn move_some_thread_messages(
    conn: &impl crate::db::WriteTransactionTarget,
    account_id: &str,
    thread_id: &str,
    message_ids: &str,
    from: Option<&str>,
    to: Option<&str>,
) -> Result<bool, String> {
    let tx = conn
        .transaction()
        .map_err(|e| format!("begin message move: {e}"))?;
    let mut changed = 0;
    if let (Some(source @ "DRAFT"), Some("TRASH")) | (Some(source @ "TRASH"), Some("DRAFT")) =
        (from, to)
    {
        move_draft_snapshots(&tx, account_id, thread_id, Some(message_ids), source)?;
    }
    if let Some(to) = to {
        changed += tx
            .execute(
                "INSERT OR IGNORE INTO message_folders (account_id, message_id, folder_id) \
                 SELECT m.account_id, m.id, ?4 FROM messages m \
                 WHERE m.account_id = ?1 AND m.thread_id = ?2 \
                   AND m.id IN (SELECT value FROM json_each(?3))",
                params![account_id, thread_id, message_ids, to],
            )
            .map_err(|e| format!("file messages in destination folder: {e}"))?;
    }
    if let Some(from) = from {
        changed += tx
            .execute(
                "DELETE FROM message_folders \
                 WHERE account_id = ?1 AND folder_id = ?4 \
                   AND message_id IN (SELECT value FROM json_each(?3)) \
                   AND message_id IN (SELECT id FROM messages \
                                      WHERE account_id = ?1 AND thread_id = ?2)",
                params![account_id, thread_id, message_ids, from],
            )
            .map_err(|e| format!("take messages out of source folder: {e}"))?;
    }
    super::recompute_thread_folders_from_messages(&tx, account_id, thread_id)?;
    tx.commit()
        .map_err(|e| format!("commit message move: {e}"))?;
    Ok(changed > 0)
}

/// Which flag of a message `set_some_thread_messages_flag` sets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MessageFlag {
    Read,
    Starred,
}

/// Set the read or starred flag of some messages of a thread, those named
/// in `message_ids` (a JSON array of ids), then the thread's own flags from
/// all of its messages: read when every message is, starred when one is.
/// Returns whether a message changed.
pub fn set_some_thread_messages_flag(
    conn: &impl crate::db::WriteTransactionTarget,
    account_id: &str,
    thread_id: &str,
    message_ids: &str,
    flag: MessageFlag,
    value: bool,
) -> Result<bool, String> {
    let column = match flag {
        MessageFlag::Read => "is_read",
        MessageFlag::Starred => "is_starred",
    };
    let tx = conn
        .transaction()
        .map_err(|e| format!("begin message flag: {e}"))?;
    let changed = tx
        .execute(
            &format!(
                "UPDATE messages SET {column} = ?4 \
                 WHERE account_id = ?1 AND thread_id = ?2 \
                   AND id IN (SELECT value FROM json_each(?3)) \
                   AND COALESCE({column}, 0) != ?4"
            ),
            params![account_id, thread_id, message_ids, value],
        )
        .map_err(|e| format!("set message {column}: {e}"))?;
    super::recompute_thread_read_starred(&tx, account_id, thread_id)?;
    tx.commit()
        .map_err(|e| format!("commit message flag: {e}"))?;
    Ok(changed > 0)
}
