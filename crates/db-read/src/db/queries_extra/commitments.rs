//! Commitments as the app lists them. They are written by the service,
//! through the `db` crate.

use super::super::types::DbCommitment;
use crate::db::{ReadConn, query_as};

const COLUMNS: &str = "id, account_id, direction, text, person_name, person_address, \
     due_date, thread_id, message_id, done_at, created_at, updated_at";

/// Every open commitment, and those closed since `closed_since` (unix
/// seconds), soonest due first; one without a due date comes after those
/// that have one.
pub fn list_commitments(
    conn: &ReadConn<'_>,
    closed_since: i64,
) -> Result<Vec<DbCommitment>, String> {
    query_as::<DbCommitment>(
        conn,
        &format!(
            "SELECT {COLUMNS} FROM commitments \
             WHERE done_at IS NULL OR done_at >= ?1 \
             ORDER BY done_at IS NOT NULL, due_date IS NULL, due_date, created_at"
        ),
        &[&closed_since],
    )
}

/// For each open awaited commitment that got an answer: its id and the
/// date (unix milliseconds) of the first message that came into its
/// conversation after it was written down. The message counts when it is
/// from the person awaited, or, when no address was kept, from anyone but
/// the account itself.
pub fn commitment_replies(conn: &ReadConn<'_>) -> Result<Vec<(String, i64)>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT c.id, MIN(m.date)
             FROM commitments c
             JOIN accounts a ON a.id = c.account_id
             JOIN messages m
               ON m.account_id = c.account_id AND m.thread_id = c.thread_id
             WHERE c.done_at IS NULL
               AND c.direction = 'awaited'
               AND m.date > c.created_at * 1000
               AND m.is_reaction = 0
               AND CASE
                     WHEN c.person_address IS NULL
                       THEN lower(COALESCE(m.from_address, '')) <> lower(a.email)
                     ELSE lower(COALESCE(m.from_address, '')) = lower(c.person_address)
                   END
             GROUP BY c.id",
        )
        .map_err(|e| e.to_string())?;
    stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())
}

/// A mail the reader has not answered, as the commitments list shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplyNeededRow {
    pub account_id: String,
    pub thread_id: String,
    pub message_id: String,
    pub from_name: Option<String>,
    pub from_address: String,
    pub subject: Option<String>,
    /// Unix milliseconds.
    pub date: i64,
}

/// Inbox conversations waiting for the reader's answer, newest first: the
/// last message is dated at or after `since_ms`, was written to the reader
/// by someone else, and has not been answered. Mailing lists, automatic
/// senders, invitations, muted conversations, and conversations the reader
/// noted something owed on since that message are left out.
pub fn threads_awaiting_reply(
    conn: &ReadConn<'_>,
    since_ms: i64,
    limit: i64,
) -> Result<Vec<ReplyNeededRow>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT m.account_id, m.thread_id, m.id, m.from_name, m.from_address,
                    m.subject, m.date
             FROM messages m
             JOIN accounts a ON a.id = m.account_id
             JOIN threads t ON t.account_id = m.account_id AND t.id = m.thread_id
             WHERE m.date >= ?1
               AND m.from_address IS NOT NULL
               AND lower(m.from_address) <> lower(a.email)
               AND instr(lower(COALESCE(m.to_addresses, '')), lower(a.email)) > 0
               AND m.list_unsubscribe IS NULL
               AND m.is_replied = 0
               AND m.is_reaction = 0
               AND m.has_meeting_invite = 0
               AND COALESCE(t.is_muted, 0) = 0
               AND t.is_chat_thread = 0
               AND t.namespace_kind IS NULL
               AND lower(m.from_address) NOT LIKE '%noreply%'
               AND lower(m.from_address) NOT LIKE '%no-reply%'
               AND lower(m.from_address) NOT LIKE '%no\\_reply%' ESCAPE '\\'
               AND lower(m.from_address) NOT LIKE '%donotreply%'
               AND lower(m.from_address) NOT LIKE '%do-not-reply%'
               AND lower(m.from_address) NOT LIKE 'mailer-daemon@%'
               AND lower(m.from_address) NOT LIKE 'postmaster@%'
               AND EXISTS (
                     SELECT 1 FROM thread_folders tf
                     WHERE tf.account_id = m.account_id AND tf.thread_id = m.thread_id
                       AND tf.folder_id = 'INBOX')
               AND NOT EXISTS (
                     SELECT 1 FROM messages later
                     WHERE later.account_id = m.account_id
                       AND later.thread_id = m.thread_id
                       AND (later.date > m.date
                            OR (later.date = m.date AND later.id > m.id)))
               AND NOT EXISTS (
                     SELECT 1 FROM commitments c
                     WHERE c.account_id = m.account_id AND c.thread_id = m.thread_id
                       AND c.direction = 'owed'
                       AND (c.done_at IS NULL OR c.created_at * 1000 >= m.date))
             ORDER BY m.date DESC
             LIMIT ?2",
        )
        .map_err(|e| e.to_string())?;
    stmt.query_map(rusqlite::params![since_ms, limit], |row| {
        Ok(ReplyNeededRow {
            account_id: row.get(0)?,
            thread_id: row.get(1)?,
            message_id: row.get(2)?,
            from_name: row.get(3)?,
            from_address: row.get(4)?,
            subject: row.get(5)?,
            date: row.get(6)?,
        })
    })
    .map_err(|e| e.to_string())?
    .collect::<Result<Vec<_>, _>>()
    .map_err(|e| e.to_string())
}
