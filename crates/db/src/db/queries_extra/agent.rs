//! Queries behind the local MCP server (AI agents working with the mail).
//!
//! Two halves: the `agent_actions` log, the only table an agent call writes
//! here, and read-only projections of mail tables shaped for an agent rather
//! than for a view. Every read goes through [`ReadConn`], which refuses a
//! statement that is not read-only, so no read tool can turn into a write.
//! Mail mutations never live in this file: they go through the action
//! service like a click in the app.

use rusqlite::params;
use serde::Serialize;

use crate::db::{ReadConn, ReadError, WriteConn};

/// `query_row` on a query that may match nothing.
fn optional<T>(result: Result<T, ReadError>) -> Result<Option<T>, String> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(ReadError::Sql(rusqlite::Error::QueryReturnedNoRows)) => Ok(None),
        Err(error) => Err(error.to_string()),
    }
}

// ── Agent action log ────────────────────────────────────────

/// One tool call to record. `summary` carries identifiers and counts only;
/// mail content, search text and file paths stay out of it.
#[derive(Debug, Clone)]
pub struct AgentActionInsert {
    pub created_at_ms: i64,
    pub client: String,
    pub tool: String,
    /// `read`, `write` or `sensitive`.
    pub risk: &'static str,
    pub account_id: Option<String>,
    pub summary: String,
    /// `ok`, `error`, `rate_limited` or `rejected`.
    pub outcome: &'static str,
    pub error: Option<String>,
    pub duration_ms: i64,
}

/// A recorded tool call, newest first in [`list_agent_actions`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AgentActionRow {
    pub id: i64,
    pub created_at: i64,
    pub client: String,
    pub tool: String,
    pub risk: String,
    pub account_id: Option<String>,
    pub summary: String,
    pub outcome: String,
    pub error: Option<String>,
    pub duration_ms: i64,
}

pub fn insert_agent_action(conn: &WriteConn<'_>, row: &AgentActionInsert) -> Result<(), String> {
    conn.execute(
        "INSERT INTO agent_actions
           (created_at, client, tool, risk, account_id, summary, outcome, error, duration_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        params![
            row.created_at_ms,
            row.client,
            row.tool,
            row.risk,
            row.account_id,
            row.summary,
            row.outcome,
            row.error,
            row.duration_ms,
        ],
    )
    .map_err(|e| format!("insert agent action: {e}"))?;
    Ok(())
}

/// Drop log rows older than `cutoff_ms`. Returns how many went.
pub fn prune_agent_actions(conn: &WriteConn<'_>, cutoff_ms: i64) -> Result<usize, String> {
    conn.execute(
        "DELETE FROM agent_actions WHERE created_at < ?1",
        params![cutoff_ms],
    )
    .map_err(|e| format!("prune agent actions: {e}"))
}

pub fn list_agent_actions(conn: &ReadConn<'_>, limit: u32) -> Result<Vec<AgentActionRow>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT id, created_at, client, tool, risk, account_id, summary, outcome, error,
                    duration_ms
             FROM agent_actions ORDER BY id DESC LIMIT ?1",
        )
        .map_err(|e| e.to_string())?;
    stmt.query_map(params![limit], |row| {
        Ok(AgentActionRow {
            id: row.get("id")?,
            created_at: row.get("created_at")?,
            client: row.get("client")?,
            tool: row.get("tool")?,
            risk: row.get("risk")?,
            account_id: row.get("account_id")?,
            summary: row.get("summary")?,
            outcome: row.get("outcome")?,
            error: row.get("error")?,
            duration_ms: row.get("duration_ms")?,
        })
    })
    .map_err(|e| e.to_string())?
    .collect::<Result<Vec<_>, _>>()
    .map_err(|e| e.to_string())
}

// ── Read projections ────────────────────────────────────────

#[derive(Debug, Clone, Serialize)]
pub struct AgentAccount {
    pub id: String,
    pub email: String,
    pub display_name: Option<String>,
    pub account_name: Option<String>,
    pub provider: Option<String>,
    pub is_active: bool,
    pub initial_sync_completed: bool,
    pub last_sync_at: Option<i64>,
}

/// Accounts an agent may see: every account not being deleted. Credentials
/// are never selected.
pub fn list_agent_accounts(conn: &ReadConn<'_>) -> Result<Vec<AgentAccount>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT id, email, display_name, account_name, provider,
                    COALESCE(is_active, 1) AS is_active, initial_sync_completed, last_sync_at
             FROM accounts WHERE COALESCE(is_deleting, 0) = 0
             ORDER BY sort_order, email",
        )
        .map_err(|e| e.to_string())?;
    stmt.query_map([], |row| {
        Ok(AgentAccount {
            id: row.get("id")?,
            email: row.get("email")?,
            display_name: row.get("display_name")?,
            account_name: row.get("account_name")?,
            provider: row.get("provider")?,
            is_active: row.get::<_, i64>("is_active")? != 0,
            initial_sync_completed: row.get::<_, i64>("initial_sync_completed")? != 0,
            last_sync_at: row.get("last_sync_at")?,
        })
    })
    .map_err(|e| e.to_string())?
    .collect::<Result<Vec<_>, _>>()
    .map_err(|e| e.to_string())
}

#[derive(Debug, Clone, Serialize)]
pub struct AgentFolder {
    pub account_id: String,
    pub id: String,
    pub name: String,
    pub parent_id: Option<String>,
    pub special_use: Option<String>,
    pub thread_count: i64,
    pub unread_count: i64,
}

/// Visible folders with their conversation counts, one account or all.
pub fn list_agent_folders(
    conn: &ReadConn<'_>,
    account_id: Option<&str>,
) -> Result<Vec<AgentFolder>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT f.account_id, f.id, f.name, f.parent_id, f.imap_special_use,
                    COUNT(t.id) AS thread_count,
                    COALESCE(SUM(CASE WHEN t.is_read = 0 THEN 1 ELSE 0 END), 0) AS unread_count
             FROM folders f
             LEFT JOIN thread_folders tf
               ON tf.account_id = f.account_id AND tf.folder_id = f.id
             LEFT JOIN threads t
               ON t.account_id = tf.account_id AND t.id = tf.thread_id
             WHERE f.visible = 1 AND (?1 IS NULL OR f.account_id = ?1)
             GROUP BY f.account_id, f.id
             ORDER BY f.account_id, f.sort_order, f.name",
        )
        .map_err(|e| e.to_string())?;
    stmt.query_map(params![account_id], |row| {
        Ok(AgentFolder {
            account_id: row.get("account_id")?,
            id: row.get("id")?,
            name: row.get("name")?,
            parent_id: row.get("parent_id")?,
            special_use: row.get("imap_special_use")?,
            thread_count: row.get("thread_count")?,
            unread_count: row.get("unread_count")?,
        })
    })
    .map_err(|e| e.to_string())?
    .collect::<Result<Vec<_>, _>>()
    .map_err(|e| e.to_string())
}

#[derive(Debug, Clone, Serialize)]
pub struct AgentLabel {
    pub account_id: String,
    pub id: String,
    pub name: String,
}

/// Provider labels (Gmail labels, Outlook categories, keywords), one
/// account or all.
pub fn list_agent_labels(
    conn: &ReadConn<'_>,
    account_id: Option<&str>,
) -> Result<Vec<AgentLabel>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT account_id, id, name FROM labels
             WHERE visible = 1 AND (?1 IS NULL OR account_id = ?1)
             ORDER BY account_id, sort_order, name",
        )
        .map_err(|e| e.to_string())?;
    stmt.query_map(params![account_id], |row| {
        Ok(AgentLabel {
            account_id: row.get("account_id")?,
            id: row.get("id")?,
            name: row.get("name")?,
        })
    })
    .map_err(|e| e.to_string())?
    .collect::<Result<Vec<_>, _>>()
    .map_err(|e| e.to_string())
}

/// Whether `(account_id, id)` names an existing folder.
pub fn agent_folder_exists(
    conn: &ReadConn<'_>,
    account_id: &str,
    folder_id: &str,
) -> Result<bool, String> {
    conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM folders WHERE account_id = ?1 AND id = ?2)",
        params![account_id, folder_id],
        |row| row.get::<_, i64>(0),
    )
    .map(|found| found != 0)
    .map_err(|e| e.to_string())
}

/// Of `thread_ids`, those that do not exist on the account.
pub fn agent_missing_threads(
    conn: &ReadConn<'_>,
    account_id: &str,
    thread_ids: &[String],
) -> Result<Vec<String>, String> {
    let mut missing = Vec::new();
    for thread_id in thread_ids {
        let found = conn
            .query_row(
                "SELECT EXISTS (SELECT 1 FROM threads WHERE account_id = ?1 AND id = ?2)",
                params![account_id, thread_id],
                |row| row.get::<_, i64>(0),
            )
            .map_err(|e| e.to_string())?;
        if found == 0 {
            missing.push(thread_id.clone());
        }
    }
    Ok(missing)
}

/// Message headers as an agent sees them. Bodies live in the body store.
#[derive(Debug, Clone, Serialize)]
pub struct AgentMessage {
    pub id: String,
    pub account_id: String,
    pub thread_id: String,
    pub from_address: Option<String>,
    pub from_name: Option<String>,
    pub to_addresses: Option<String>,
    pub cc_addresses: Option<String>,
    pub reply_to: Option<String>,
    pub subject: Option<String>,
    pub snippet: Option<String>,
    /// Unix milliseconds.
    pub date: i64,
    pub is_read: bool,
    pub is_starred: bool,
    pub message_id_header: Option<String>,
}

const AGENT_MESSAGE_COLUMNS: &str = "m.id, m.account_id, m.thread_id, m.from_address, \
     m.from_name, m.to_addresses, m.cc_addresses, m.reply_to, m.subject, m.snippet, m.date, \
     m.is_read, m.is_starred, m.message_id_header";

fn agent_message_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<AgentMessage> {
    Ok(AgentMessage {
        id: row.get("id")?,
        account_id: row.get("account_id")?,
        thread_id: row.get("thread_id")?,
        from_address: row.get("from_address")?,
        from_name: row.get("from_name")?,
        to_addresses: row.get("to_addresses")?,
        cc_addresses: row.get("cc_addresses")?,
        reply_to: row.get("reply_to")?,
        subject: row.get("subject")?,
        snippet: row.get("snippet")?,
        date: row.get("date")?,
        is_read: row.get::<_, Option<i64>>("is_read")?.unwrap_or(0) != 0,
        is_starred: row.get::<_, Option<i64>>("is_starred")?.unwrap_or(0) != 0,
        message_id_header: row.get("message_id_header")?,
    })
}

pub fn get_agent_message(
    conn: &ReadConn<'_>,
    account_id: &str,
    message_id: &str,
) -> Result<Option<AgentMessage>, String> {
    let sql = format!(
        "SELECT {AGENT_MESSAGE_COLUMNS} FROM messages m WHERE m.account_id = ?1 AND m.id = ?2"
    );
    let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
    let mut rows = stmt
        .query_map(params![account_id, message_id], agent_message_from_row)
        .map_err(|e| e.to_string())?;
    rows.next().transpose().map_err(|e| e.to_string())
}

/// The newest message of a conversation, the one a reply answers.
pub fn latest_agent_message_in_thread(
    conn: &ReadConn<'_>,
    account_id: &str,
    thread_id: &str,
) -> Result<Option<AgentMessage>, String> {
    let sql = format!(
        "SELECT {AGENT_MESSAGE_COLUMNS} FROM messages m
         WHERE m.account_id = ?1 AND m.thread_id = ?2 AND m.is_reaction = 0
         ORDER BY m.date DESC, m.id DESC LIMIT 1"
    );
    let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
    let mut rows = stmt
        .query_map(params![account_id, thread_id], agent_message_from_row)
        .map_err(|e| e.to_string())?;
    rows.next().transpose().map_err(|e| e.to_string())
}

/// Position in the `(date, id)` order of messages: the mark an agent hands
/// back to read only what came after it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentMessageMark {
    pub date: i64,
    pub message_id: String,
}

/// Messages filed in `folder_id` that sort after `mark`, oldest first.
/// `account_id = None` spans every account.
pub fn list_agent_messages_after(
    conn: &ReadConn<'_>,
    account_id: Option<&str>,
    folder_id: &str,
    mark: &AgentMessageMark,
    limit: u32,
) -> Result<Vec<AgentMessage>, String> {
    let sql = format!(
        "SELECT {AGENT_MESSAGE_COLUMNS} FROM messages m
         WHERE (?1 IS NULL OR m.account_id = ?1)
           AND m.is_reaction = 0
           AND (m.date > ?2 OR (m.date = ?2 AND m.id > ?3))
           AND EXISTS (
             SELECT 1 FROM thread_folders tf
             WHERE tf.account_id = m.account_id AND tf.thread_id = m.thread_id
               AND tf.folder_id = ?4
           )
         ORDER BY m.date ASC, m.id ASC LIMIT ?5"
    );
    let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
    stmt.query_map(
        params![account_id, mark.date, mark.message_id, folder_id, limit],
        agent_message_from_row,
    )
    .map_err(|e| e.to_string())?
    .collect::<Result<Vec<_>, _>>()
    .map_err(|e| e.to_string())
}

/// The mark of the newest message in `folder_id`, or `None` when it is empty.
pub fn newest_agent_message_mark(
    conn: &ReadConn<'_>,
    account_id: Option<&str>,
    folder_id: &str,
) -> Result<Option<AgentMessageMark>, String> {
    optional(conn.query_row(
        "SELECT m.date, m.id FROM messages m
         WHERE (?1 IS NULL OR m.account_id = ?1)
           AND m.is_reaction = 0
           AND EXISTS (
             SELECT 1 FROM thread_folders tf
             WHERE tf.account_id = m.account_id AND tf.thread_id = m.thread_id
               AND tf.folder_id = ?2
           )
         ORDER BY m.date DESC, m.id DESC LIMIT 1",
        params![account_id, folder_id],
        |row| {
            Ok(AgentMessageMark {
                date: row.get(0)?,
                message_id: row.get(1)?,
            })
        },
    ))
}

#[derive(Debug, Clone, Serialize)]
pub struct AgentAttachment {
    pub id: String,
    pub account_id: String,
    pub message_id: String,
    pub filename: Option<String>,
    pub mime_type: Option<String>,
    pub size: Option<i64>,
    pub is_inline: bool,
    /// The bytes are already on this machine.
    pub is_downloaded: bool,
    /// Text extraction status (`indexed`, `skipped:...`, `failed:...`), or
    /// `None` when the file was never read.
    pub text_status: Option<String>,
}

const AGENT_ATTACHMENT_SELECT: &str = "SELECT a.id, a.account_id, a.message_id, a.filename, \
     a.mime_type, a.size, COALESCE(a.is_inline, 0) AS is_inline, \
     (a.content_hash IS NOT NULL) AS is_downloaded, t.status AS text_status \
     FROM attachments a \
     LEFT JOIN attachment_extracted_text t ON t.content_hash = a.content_hash";

fn agent_attachment_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<AgentAttachment> {
    Ok(AgentAttachment {
        id: row.get("id")?,
        account_id: row.get("account_id")?,
        message_id: row.get("message_id")?,
        filename: row.get("filename")?,
        mime_type: row.get("mime_type")?,
        size: row.get("size")?,
        is_inline: row.get::<_, i64>("is_inline")? != 0,
        is_downloaded: row.get::<_, i64>("is_downloaded")? != 0,
        text_status: row.get("text_status")?,
    })
}

/// Attachments of one message, inline images left out.
pub fn list_agent_message_attachments(
    conn: &ReadConn<'_>,
    account_id: &str,
    message_id: &str,
) -> Result<Vec<AgentAttachment>, String> {
    let sql = format!(
        "{AGENT_ATTACHMENT_SELECT}
         WHERE a.account_id = ?1 AND a.message_id = ?2 AND COALESCE(a.is_inline, 0) = 0
         ORDER BY a.id"
    );
    let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
    stmt.query_map(params![account_id, message_id], agent_attachment_from_row)
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())
}

/// Attachments of every message of one conversation, inline images left out.
pub fn list_agent_thread_attachments(
    conn: &ReadConn<'_>,
    account_id: &str,
    thread_id: &str,
) -> Result<Vec<AgentAttachment>, String> {
    let sql = format!(
        "{AGENT_ATTACHMENT_SELECT}
         JOIN messages m ON m.account_id = a.account_id AND m.id = a.message_id
         WHERE a.account_id = ?1 AND m.thread_id = ?2 AND COALESCE(a.is_inline, 0) = 0
         ORDER BY m.date DESC, a.id"
    );
    let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
    stmt.query_map(params![account_id, thread_id], agent_attachment_from_row)
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())
}

pub fn get_agent_attachment(
    conn: &ReadConn<'_>,
    account_id: &str,
    attachment_id: &str,
) -> Result<Option<AgentAttachment>, String> {
    let sql = format!("{AGENT_ATTACHMENT_SELECT} WHERE a.account_id = ?1 AND a.id = ?2");
    let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
    let mut rows = stmt
        .query_map(
            params![account_id, attachment_id],
            agent_attachment_from_row,
        )
        .map_err(|e| e.to_string())?;
    rows.next().transpose().map_err(|e| e.to_string())
}

/// Extracted text of an attachment, when the extraction pipeline read it.
pub fn get_agent_attachment_text(
    conn: &ReadConn<'_>,
    account_id: &str,
    attachment_id: &str,
) -> Result<Option<String>, String> {
    optional(conn.query_row(
        "SELECT t.extracted_text FROM attachments a
         JOIN attachment_extracted_text t ON t.content_hash = a.content_hash
         WHERE a.account_id = ?1 AND a.id = ?2 AND t.status = 'indexed'",
        params![account_id, attachment_id],
        |row| row.get::<_, Option<String>>(0),
    ))
    .map(Option::flatten)
}

#[derive(Debug, Clone, Serialize)]
pub struct AgentTemplate {
    pub id: String,
    pub name: String,
    pub subject: Option<String>,
    pub body_html: String,
}

pub fn list_agent_templates(conn: &ReadConn<'_>) -> Result<Vec<AgentTemplate>, String> {
    let mut stmt = conn
        .prepare("SELECT id, name, subject, body_html FROM templates ORDER BY name COLLATE NOCASE")
        .map_err(|e| e.to_string())?;
    stmt.query_map([], |row| {
        Ok(AgentTemplate {
            id: row.get("id")?,
            name: row.get("name")?,
            subject: row.get("subject")?,
            body_html: row.get("body_html")?,
        })
    })
    .map_err(|e| e.to_string())?
    .collect::<Result<Vec<_>, _>>()
    .map_err(|e| e.to_string())
}

/// Address an account sends from, for the `from` of a draft.
pub fn get_agent_account_email(
    conn: &ReadConn<'_>,
    account_id: &str,
) -> Result<Option<String>, String> {
    optional(conn.query_row(
        "SELECT email FROM accounts WHERE id = ?1 AND COALESCE(is_deleting, 0) = 0",
        params![account_id],
        |row| row.get::<_, String>(0),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;

    fn seeded() -> Connection {
        let conn = Connection::open_in_memory().expect("open");
        crate::db::migrations::run_all(&conn).expect("migrate");
        conn.execute_batch(
            "INSERT INTO accounts (id, email, provider) VALUES ('a1', 'me@example.com', 'imap');
             INSERT INTO folders (account_id, id, name) VALUES ('a1', 'INBOX', 'Inbox');
             INSERT INTO threads (id, account_id, subject, is_read)
               VALUES ('t1', 'a1', 'Hello', 0), ('t2', 'a1', 'Later', 1);
             INSERT INTO thread_folders (thread_id, account_id, folder_id)
               VALUES ('t1', 'a1', 'INBOX'), ('t2', 'a1', 'INBOX');
             INSERT INTO messages (id, account_id, thread_id, subject, date)
               VALUES ('m1', 'a1', 't1', 'Hello', 1000), ('m2', 'a1', 't2', 'Later', 2000);",
        )
        .expect("seed");
        conn
    }

    #[test]
    fn folders_carry_thread_and_unread_counts() {
        let conn = seeded();
        let read = ReadConn::from_raw(&conn);
        let folders = list_agent_folders(&read, Some("a1")).expect("folders");
        assert_eq!(folders.len(), 1);
        assert_eq!((folders[0].thread_count, folders[0].unread_count), (2, 1));
    }

    #[test]
    fn messages_after_a_mark_exclude_the_mark_itself() {
        let conn = seeded();
        let read = ReadConn::from_raw(&conn);
        let start = AgentMessageMark {
            date: 0,
            message_id: String::new(),
        };
        let all = list_agent_messages_after(&read, None, "INBOX", &start, 10).expect("all");
        assert_eq!(all.len(), 2);
        let mark = AgentMessageMark {
            date: 1000,
            message_id: "m1".into(),
        };
        let later =
            list_agent_messages_after(&read, Some("a1"), "INBOX", &mark, 10).expect("later");
        assert_eq!(later.len(), 1);
        assert_eq!(later[0].id, "m2");
        let newest = newest_agent_message_mark(&read, None, "INBOX").expect("newest");
        assert_eq!(
            newest,
            Some(AgentMessageMark {
                date: 2000,
                message_id: "m2".into()
            })
        );
    }

    #[test]
    fn the_action_log_round_trips_and_prunes() {
        let conn = seeded();
        let write = WriteConn::from_raw(&conn);
        for (created_at_ms, outcome) in [(10, "ok"), (20, "rate_limited")] {
            insert_agent_action(
                &write,
                &AgentActionInsert {
                    created_at_ms,
                    client: "Cursor".into(),
                    tool: "set_flags".into(),
                    risk: "write",
                    account_id: Some("a1".into()),
                    summary: "threads=2".into(),
                    outcome,
                    error: None,
                    duration_ms: 3,
                },
            )
            .expect("insert");
        }
        assert_eq!(prune_agent_actions(&write, 15).expect("prune"), 1);
        let read = ReadConn::from_raw(&conn);
        let rows = list_agent_actions(&read, 10).expect("list");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].outcome, "rate_limited");
        assert_eq!(rows[0].client, "Cursor");
    }

    #[test]
    fn a_missing_thread_is_reported() {
        let conn = seeded();
        let read = ReadConn::from_raw(&conn);
        let missing = agent_missing_threads(&read, "a1", &["t1".to_string(), "nope".to_string()])
            .expect("missing");
        assert_eq!(missing, vec!["nope".to_string()]);
    }
}
