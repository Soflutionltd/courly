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

/// What a message offers to leave the list it came from, with what tells
/// a newsletter from a bill.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentListHeaders {
    pub subject: Option<String>,
    pub from_address: Option<String>,
    pub list_unsubscribe: Option<String>,
    pub list_unsubscribe_post: Option<String>,
    pub auth_results: Option<String>,
}

pub fn get_agent_list_headers(
    conn: &ReadConn<'_>,
    account_id: &str,
    message_id: &str,
) -> Result<Option<AgentListHeaders>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT subject, from_address, list_unsubscribe, list_unsubscribe_post, auth_results
             FROM messages WHERE account_id = ?1 AND id = ?2",
        )
        .map_err(|e| e.to_string())?;
    let mut rows = stmt
        .query_map(params![account_id, message_id], |row| {
            Ok(AgentListHeaders {
                subject: row.get(0)?,
                from_address: row.get(1)?,
                list_unsubscribe: row.get(2)?,
                list_unsubscribe_post: row.get(3)?,
                auth_results: row.get(4)?,
            })
        })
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

/// The accounts a query must skip, as the JSON array `json_each` reads.
fn hidden_json(hidden: &[String]) -> Result<String, String> {
    serde_json::to_string(hidden).map_err(|e| e.to_string())
}

/// Messages filed in `folder_id` that sort after `mark`, oldest first.
/// `account_id = None` spans every account but those in `hidden`, which
/// are skipped in SQL so neither the rows nor the returned positions can
/// reveal them.
pub fn list_agent_messages_after(
    conn: &ReadConn<'_>,
    account_id: Option<&str>,
    hidden: &[String],
    folder_id: &str,
    mark: &AgentMessageMark,
    limit: u32,
) -> Result<Vec<AgentMessage>, String> {
    let hidden = hidden_json(hidden)?;
    let sql = format!(
        "SELECT {AGENT_MESSAGE_COLUMNS} FROM messages m
         WHERE (?1 IS NULL OR m.account_id = ?1)
           AND m.account_id NOT IN (SELECT value FROM json_each(?6))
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
        params![
            account_id,
            mark.date,
            mark.message_id,
            folder_id,
            limit,
            hidden
        ],
        agent_message_from_row,
    )
    .map_err(|e| e.to_string())?
    .collect::<Result<Vec<_>, _>>()
    .map_err(|e| e.to_string())
}

/// The mark of the newest message in `folder_id`, or `None` when it is
/// empty. Accounts in `hidden` are skipped.
pub fn newest_agent_message_mark(
    conn: &ReadConn<'_>,
    account_id: Option<&str>,
    hidden: &[String],
    folder_id: &str,
) -> Result<Option<AgentMessageMark>, String> {
    let hidden = hidden_json(hidden)?;
    optional(conn.query_row(
        "SELECT m.date, m.id FROM messages m
         WHERE (?1 IS NULL OR m.account_id = ?1)
           AND m.account_id NOT IN (SELECT value FROM json_each(?3))
           AND m.is_reaction = 0
           AND EXISTS (
             SELECT 1 FROM thread_folders tf
             WHERE tf.account_id = m.account_id AND tf.thread_id = m.thread_id
               AND tf.folder_id = ?2
           )
         ORDER BY m.date DESC, m.id DESC LIMIT 1",
        params![account_id, folder_id, hidden],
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
    pub account_id: Option<String>,
    pub id: String,
    pub name: String,
    pub subject: Option<String>,
    pub body_html: String,
}

pub fn list_agent_templates(conn: &ReadConn<'_>) -> Result<Vec<AgentTemplate>, String> {
    let mut stmt = conn
        .prepare("SELECT id, account_id, name, subject, body_html FROM templates ORDER BY name COLLATE NOCASE")
        .map_err(|e| e.to_string())?;
    stmt.query_map([], |row| {
        Ok(AgentTemplate {
            account_id: row.get("account_id")?,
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

/// A saved draft as an agent sends it.
#[derive(Debug, Clone)]
pub struct AgentDraft {
    pub id: String,
    pub account_id: String,
    pub to_addresses: Option<String>,
    pub cc_addresses: Option<String>,
    pub bcc_addresses: Option<String>,
    pub subject: Option<String>,
    pub body_html: Option<String>,
    /// Internal id of the message the draft answers.
    pub reply_to_message_id: Option<String>,
    pub thread_id: Option<String>,
    /// Attachment list as the composer stores it; agents send none.
    pub attachments: Option<String>,
}

/// One saved draft of an account. A draft of another account, or a
/// removed one, reads as missing.
pub fn get_agent_draft(
    conn: &ReadConn<'_>,
    account_id: &str,
    draft_id: &str,
) -> Result<Option<AgentDraft>, String> {
    optional(conn.query_row(
        "SELECT id, account_id, to_addresses, cc_addresses, bcc_addresses, subject, body_html,
                reply_to_message_id, thread_id, attachments
         FROM local_drafts WHERE account_id = ?1 AND id = ?2",
        params![account_id, draft_id],
        |row| {
            Ok(AgentDraft {
                id: row.get("id")?,
                account_id: row.get("account_id")?,
                to_addresses: row.get("to_addresses")?,
                cc_addresses: row.get("cc_addresses")?,
                bcc_addresses: row.get("bcc_addresses")?,
                subject: row.get("subject")?,
                body_html: row.get("body_html")?,
                reply_to_message_id: row.get("reply_to_message_id")?,
                thread_id: row.get("thread_id")?,
                attachments: row.get("attachments")?,
            })
        },
    ))
}

/// Sends agents carried out since `since_ms`, on every account and from
/// every agent: the burst check counts them all together.
pub fn count_agent_sends_since(conn: &ReadConn<'_>, since_ms: i64) -> Result<u32, String> {
    conn.query_row(
        "SELECT COUNT(*) FROM agent_actions
         WHERE created_at >= ?1 AND risk = 'sensitive' AND outcome = 'ok'
           AND tool IN ('send_draft', 'send_reply')",
        params![since_ms],
        |row| row.get::<_, u32>(0),
    )
    .map_err(|e| e.to_string())
}

/// The addresses among `addresses` the user never wrote to from this
/// account, that are not in the address book and are none of the user's
/// own accounts. Receiving mail from an address does not make it known: a
/// stranger who writes first is exactly who must not get a reply sent
/// without the user seeing it.
pub fn agent_unknown_recipients(
    conn: &ReadConn<'_>,
    account_id: &str,
    addresses: &[String],
) -> Result<Vec<String>, String> {
    let mut unknown = Vec::new();
    for address in addresses {
        let lower = address.to_lowercase();
        let known: bool = conn
            .query_row(
                "SELECT EXISTS (
                     SELECT 1 FROM accounts
                     WHERE lower(email) = ?2 AND COALESCE(is_deleting, 0) = 0)
                 OR EXISTS (
                     SELECT 1 FROM seen_addresses
                     WHERE account_id = ?1 AND email IN (?2, ?3)
                       AND times_sent_to + times_sent_cc > 0)
                 OR EXISTS (SELECT 1 FROM contacts WHERE email IN (?2, ?3))",
                params![account_id, lower, address],
                |row| row.get(0),
            )
            .map_err(|e| e.to_string())?;
        if !known {
            unknown.push(address.clone());
        }
    }
    Ok(unknown)
}

/// Subjects of some conversations, in the order asked, for the user to
/// recognize an action waiting for approval. Unknown ids are skipped.
pub fn agent_thread_subjects(
    conn: &ReadConn<'_>,
    account_id: &str,
    thread_ids: &[String],
) -> Result<Vec<String>, String> {
    let mut subjects = Vec::with_capacity(thread_ids.len());
    for thread_id in thread_ids {
        let subject = optional(conn.query_row(
            "SELECT COALESCE(subject, '') FROM threads WHERE account_id = ?1 AND id = ?2",
            params![account_id, thread_id],
            |row| row.get::<_, String>(0),
        ))?;
        if let Some(subject) = subject {
            subjects.push(subject);
        }
    }
    Ok(subjects)
}

// ── Policy and approvals ────────────────────────────────────

/// The stored grants of every account that has some, as the JSON document
/// `service_api::AgentRights` serializes to. Accounts without a row get the
/// default preset.
pub fn list_agent_policies(conn: &ReadConn<'_>) -> Result<Vec<(String, String)>, String> {
    let mut stmt = conn
        .prepare("SELECT account_id, rights FROM agent_policies")
        .map_err(|e| e.to_string())?;
    stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())
}

pub fn set_agent_policy(
    conn: &WriteConn<'_>,
    account_id: &str,
    rights_json: &str,
    now_ms: i64,
) -> Result<(), String> {
    conn.execute(
        "INSERT INTO agent_policies (account_id, rights, updated_at) VALUES (?1, ?2, ?3)
         ON CONFLICT(account_id) DO UPDATE SET rights = excluded.rights,
                                               updated_at = excluded.updated_at",
        params![account_id, rights_json, now_ms],
    )
    .map_err(|e| format!("set agent policy: {e}"))?;
    Ok(())
}

/// A call held for the user's approval.
#[derive(Debug, Clone)]
pub struct AgentApprovalInsert {
    pub created_at_ms: i64,
    pub client: String,
    pub tool: String,
    pub account_id: Option<String>,
    /// The agent's arguments, kept until the call is decided.
    pub args_json: String,
    /// What the user is shown, as JSON.
    pub detail_json: String,
}

/// A held call as stored. `args_json` is gone once it was decided.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentApprovalDbRow {
    pub id: i64,
    pub created_at: i64,
    pub client: String,
    pub tool: String,
    pub account_id: Option<String>,
    pub detail_json: String,
    /// `pending`, `running`, `done`, `failed`, `denied` or `expired`.
    pub status: String,
    pub decided_at: Option<i64>,
    pub error: Option<String>,
    /// The tool's answer once carried out, as JSON, for `get_approval`.
    pub result: Option<String>,
}

/// What it takes to carry an approved call out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentApprovalClaim {
    pub client: String,
    pub tool: String,
    pub args_json: String,
}

pub fn insert_agent_approval(
    conn: &WriteConn<'_>,
    row: &AgentApprovalInsert,
) -> Result<i64, String> {
    conn.execute(
        "INSERT INTO agent_approvals
           (created_at, client, tool, account_id, args, detail, status)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'pending')",
        params![
            row.created_at_ms,
            row.client,
            row.tool,
            row.account_id,
            row.args_json,
            row.detail_json,
        ],
    )
    .map_err(|e| format!("insert agent approval: {e}"))?;
    Ok(conn.last_insert_rowid())
}

/// Calls still waiting.
/// Calls still waiting that were held at or after `since_ms`; older ones
/// are about to expire and no longer count.
pub fn count_pending_agent_approvals(conn: &ReadConn<'_>, since_ms: i64) -> Result<u32, String> {
    conn.query_row(
        "SELECT COUNT(*) FROM agent_approvals WHERE status = 'pending' AND created_at >= ?1",
        params![since_ms],
        |row| row.get::<_, u32>(0),
    )
    .map_err(|e| e.to_string())
}

/// Mark calls nobody decided on since before `cutoff_ms` as expired and
/// drop their arguments. Returns how many expired.
pub fn expire_agent_approvals(conn: &WriteConn<'_>, cutoff_ms: i64) -> Result<usize, String> {
    conn.execute(
        "UPDATE agent_approvals SET status = 'expired', args = NULL, decided_at = ?2,
                detail = json_remove(detail, '$.body')
         WHERE status = 'pending' AND created_at < ?1",
        params![cutoff_ms, cutoff_ms],
    )
    .map_err(|e| format!("expire agent approvals: {e}"))
}

/// Drop decided calls older than `cutoff_ms`. Waiting ones stay.
pub fn prune_agent_approvals(conn: &WriteConn<'_>, cutoff_ms: i64) -> Result<usize, String> {
    conn.execute(
        "DELETE FROM agent_approvals WHERE status NOT IN ('pending', 'running')
           AND created_at < ?1",
        params![cutoff_ms],
    )
    .map_err(|e| format!("prune agent approvals: {e}"))
}

/// A waiting call, with the arguments it would run with and what the user
/// was shown, so both can be compared before it runs.
pub fn pending_agent_approval(
    conn: &ReadConn<'_>,
    id: i64,
) -> Result<Option<(AgentApprovalClaim, String)>, String> {
    optional(conn.query_row(
        "SELECT client, tool, args, detail FROM agent_approvals
         WHERE id = ?1 AND status = 'pending' AND args IS NOT NULL",
        params![id],
        |row| {
            Ok((
                AgentApprovalClaim {
                    client: row.get(0)?,
                    tool: row.get(1)?,
                    args_json: row.get(2)?,
                },
                row.get(3)?,
            ))
        },
    ))
}

/// Replace what the user is shown about a call that still waits. Returns
/// whether it was waiting.
pub fn redescribe_agent_approval(
    conn: &WriteConn<'_>,
    id: i64,
    detail_json: &str,
) -> Result<bool, String> {
    conn.execute(
        "UPDATE agent_approvals SET detail = ?2 WHERE id = ?1 AND status = 'pending'",
        params![id, detail_json],
    )
    .map(|changed| changed > 0)
    .map_err(|e| format!("redescribe agent approval: {e}"))
}

/// Move a waiting call to `running` and hand back what it needs. `None`
/// when it is not waiting any more, so a double click never runs it twice.
pub fn claim_agent_approval(
    conn: &WriteConn<'_>,
    id: i64,
    now_ms: i64,
) -> Result<Option<AgentApprovalClaim>, String> {
    let changed = conn
        .execute(
            "UPDATE agent_approvals SET status = 'running', decided_at = ?2
             WHERE id = ?1 AND status = 'pending' AND args IS NOT NULL",
            params![id, now_ms],
        )
        .map_err(|e| format!("claim agent approval: {e}"))?;
    if changed == 0 {
        return Ok(None);
    }
    conn.query_row(
        "SELECT client, tool, args FROM agent_approvals WHERE id = ?1",
        params![id],
        |row| {
            Ok(AgentApprovalClaim {
                client: row.get(0)?,
                tool: row.get(1)?,
                args_json: row.get(2)?,
            })
        },
    )
    .map(Some)
    .map_err(|e| format!("read claimed approval: {e}"))
}

/// Refuse a waiting call. Returns whether it was waiting.
pub fn deny_agent_approval(conn: &WriteConn<'_>, id: i64, now_ms: i64) -> Result<bool, String> {
    conn.execute(
        "UPDATE agent_approvals SET status = 'denied', args = NULL, decided_at = ?2,
                detail = json_remove(detail, '$.body')
         WHERE id = ?1 AND status = 'pending'",
        params![id, now_ms],
    )
    .map(|changed| changed > 0)
    .map_err(|e| format!("deny agent approval: {e}"))
}

/// Record how a claimed call ended and drop its arguments.
pub fn finish_agent_approval(
    conn: &WriteConn<'_>,
    id: i64,
    error: Option<&str>,
    result: Option<&str>,
) -> Result<(), String> {
    let status = if error.is_some() { "failed" } else { "done" };
    conn.execute(
        "UPDATE agent_approvals SET status = ?2, args = NULL, error = ?3, result = ?4,
                detail = json_remove(detail, '$.body')
         WHERE id = ?1",
        params![id, status, error, result],
    )
    .map_err(|e| format!("finish agent approval: {e}"))?;
    Ok(())
}

/// A call left `running` by a Service that stopped mid-way. Its outcome is
/// unknown, so it ends as failed rather than being run a second time.
pub fn fail_interrupted_agent_approvals(conn: &WriteConn<'_>) -> Result<usize, String> {
    conn.execute(
        "UPDATE agent_approvals SET status = 'failed', args = NULL, detail = json_remove(detail, '$.body'),
                error = 'Courly stopped while carrying it out.'
         WHERE status = 'running'",
        [],
    )
    .map_err(|e| format!("fail interrupted agent approvals: {e}"))
}

fn approval_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<AgentApprovalDbRow> {
    Ok(AgentApprovalDbRow {
        id: row.get("id")?,
        created_at: row.get("created_at")?,
        client: row.get("client")?,
        tool: row.get("tool")?,
        account_id: row.get("account_id")?,
        detail_json: row.get("detail")?,
        status: row.get("status")?,
        decided_at: row.get("decided_at")?,
        error: row.get("error")?,
        result: row.get("result")?,
    })
}

const APPROVAL_COLUMNS: &str =
    "id, created_at, client, tool, account_id, detail, status, decided_at, error, result";

/// Waiting calls oldest first, then up to `decided_limit` decided ones,
/// newest first.
pub fn list_agent_approvals(
    conn: &ReadConn<'_>,
    decided_limit: u32,
) -> Result<Vec<AgentApprovalDbRow>, String> {
    let sql = format!(
        "SELECT {APPROVAL_COLUMNS} FROM agent_approvals
         WHERE status IN ('pending', 'running')
            OR id IN (SELECT id FROM agent_approvals
                      WHERE status NOT IN ('pending', 'running')
                      ORDER BY id DESC LIMIT ?1)
         ORDER BY status IN ('pending', 'running') DESC,
                  CASE WHEN status IN ('pending', 'running') THEN id ELSE -id END"
    );
    let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
    stmt.query_map(params![decided_limit], approval_row)
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())
}

pub fn get_agent_approval(
    conn: &ReadConn<'_>,
    id: i64,
) -> Result<Option<AgentApprovalDbRow>, String> {
    optional(conn.query_row(
        &format!("SELECT {APPROVAL_COLUMNS} FROM agent_approvals WHERE id = ?1"),
        params![id],
        approval_row,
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
        let all = list_agent_messages_after(&read, None, &[], "INBOX", &start, 10).expect("all");
        assert_eq!(all.len(), 2);
        let mark = AgentMessageMark {
            date: 1000,
            message_id: "m1".into(),
        };
        let later =
            list_agent_messages_after(&read, Some("a1"), &[], "INBOX", &mark, 10).expect("later");
        assert_eq!(later.len(), 1);
        assert_eq!(later[0].id, "m2");
        let newest = newest_agent_message_mark(&read, None, &[], "INBOX").expect("newest");
        assert_eq!(
            newest,
            Some(AgentMessageMark {
                date: 2000,
                message_id: "m2".into()
            })
        );
    }

    #[test]
    fn hidden_accounts_leave_no_message_and_no_position() {
        let conn = seeded();
        let read = ReadConn::from_raw(&conn);
        let start = AgentMessageMark {
            date: 0,
            message_id: String::new(),
        };
        let hidden = ["a1".to_string()];
        let rows =
            list_agent_messages_after(&read, None, &hidden, "INBOX", &start, 10).expect("rows");
        assert!(rows.is_empty());
        let newest = newest_agent_message_mark(&read, None, &hidden, "INBOX").expect("newest");
        assert_eq!(newest, None);
    }

    #[test]
    fn only_people_the_user_wrote_to_or_keeps_as_contacts_are_known() {
        let conn = seeded();
        conn.execute_batch(
            "INSERT INTO accounts (id, email, provider) VALUES ('a2', 'Other@Example.com', 'imap');
             INSERT INTO seen_addresses
               (email, account_id, times_sent_to, times_received_from, first_seen_at, last_seen_at)
               VALUES ('friend@example.org', 'a1', 2, 0, 1, 1),
                      ('stranger@example.net', 'a1', 0, 5, 1, 1),
                      ('elsewhere@example.org', 'a2', 3, 0, 1, 1);
             INSERT INTO contacts (id, email) VALUES ('c1', 'book@example.org');",
        )
        .expect("seed");
        let read = ReadConn::from_raw(&conn);
        let asked: Vec<String> = [
            "Friend@example.org",
            "stranger@example.net",
            "elsewhere@example.org",
            "book@example.org",
            "other@example.com",
        ]
        .map(str::to_string)
        .to_vec();
        let unknown = agent_unknown_recipients(&read, "a1", &asked).expect("unknown");
        // Writing first is not enough, and a correspondent of another
        // account is not one of this account.
        assert_eq!(unknown, ["stranger@example.net", "elsewhere@example.org"]);
    }

    #[test]
    fn a_draft_reads_only_on_its_account_and_sends_are_counted() {
        let conn = seeded();
        conn.execute_batch(
            "INSERT INTO local_drafts (id, account_id, to_addresses, subject, created_at, updated_at)
               VALUES ('d1', 'a1', 'ann@example.org', 'Hi', 1, 1);
             INSERT INTO agent_actions
               (created_at, client, tool, risk, summary, outcome, duration_ms)
               VALUES (100, 'Cursor', 'send_draft', 'sensitive', '', 'ok', 1),
                      (200, 'Cursor', 'send_reply', 'sensitive', '', 'ok', 1),
                      (300, 'Cursor', 'send_reply', 'sensitive', '', 'pending', 1),
                      (400, 'Cursor', 'create_draft', 'write', '', 'ok', 1),
                      (50, 'Cursor', 'send_draft', 'sensitive', '', 'ok', 1);",
        )
        .expect("seed");
        let read = ReadConn::from_raw(&conn);
        let draft = get_agent_draft(&read, "a1", "d1")
            .expect("draft")
            .expect("found");
        assert_eq!(draft.to_addresses.as_deref(), Some("ann@example.org"));
        assert!(get_agent_draft(&read, "a2", "d1").expect("draft").is_none());
        assert_eq!(count_agent_sends_since(&read, 100).expect("count"), 2);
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

    fn hold(write: &WriteConn<'_>, created_at_ms: i64) -> i64 {
        insert_agent_approval(
            write,
            &AgentApprovalInsert {
                created_at_ms,
                client: "Cursor".into(),
                tool: "move_messages".into(),
                account_id: Some("a1".into()),
                args_json: r#"{"account_id":"a1"}"#.into(),
                detail_json: "{}".into(),
            },
        )
        .expect("insert")
    }

    #[test]
    fn an_approval_runs_once_and_its_arguments_go_when_decided() {
        let conn = seeded();
        let write = WriteConn::from_raw(&conn);
        let first = hold(&write, 100);
        let second = hold(&write, 200);
        let stale = hold(&write, 1);
        assert_eq!(expire_agent_approvals(&write, 50).expect("expire"), 1);

        let claim = claim_agent_approval(&write, first, 300)
            .expect("claim")
            .expect("was waiting");
        assert_eq!(claim.tool, "move_messages");
        assert!(
            claim_agent_approval(&write, first, 301)
                .expect("claim again")
                .is_none(),
            "a second click does not run it twice"
        );
        finish_agent_approval(&write, first, None, Some(r#"{"threads":1}"#)).expect("finish");
        assert!(deny_agent_approval(&write, second, 400).expect("deny"));
        assert!(!deny_agent_approval(&write, second, 401).expect("deny again"));

        let read = ReadConn::from_raw(&conn);
        assert_eq!(count_pending_agent_approvals(&read, 0).expect("count"), 0);
        let rows = list_agent_approvals(&read, 10).expect("list");
        let statuses: Vec<(i64, &str)> = rows.iter().map(|r| (r.id, r.status.as_str())).collect();
        assert_eq!(
            statuses,
            [(stale, "expired"), (second, "denied"), (first, "done")]
        );
        let done = get_agent_approval(&read, first)
            .expect("get")
            .expect("stored");
        assert_eq!(done.result.as_deref(), Some(r#"{"threads":1}"#));
        let args: Option<String> = conn
            .query_row(
                "SELECT args FROM agent_approvals WHERE id = ?1",
                params![first],
                |row| row.get(0),
            )
            .expect("args");
        assert_eq!(args, None);
    }

    #[test]
    fn waiting_approvals_come_first_and_policies_round_trip() {
        let conn = seeded();
        let write = WriteConn::from_raw(&conn);
        let decided = hold(&write, 100);
        assert!(deny_agent_approval(&write, decided, 150).expect("deny"));
        let waiting = hold(&write, 200);
        set_agent_policy(&write, "a1", r#"{"read":"allow"}"#, 1).expect("set");
        set_agent_policy(&write, "a1", r#"{"read":"deny"}"#, 2).expect("replace");

        let read = ReadConn::from_raw(&conn);
        let ids: Vec<i64> = list_agent_approvals(&read, 10)
            .expect("list")
            .iter()
            .map(|row| row.id)
            .collect();
        assert_eq!(ids, [waiting, decided]);
        assert_eq!(count_pending_agent_approvals(&read, 0).expect("count"), 1);
        assert_eq!(
            count_pending_agent_approvals(&read, 201).expect("count"),
            0,
            "a call held before the window no longer counts"
        );
        assert_eq!(
            list_agent_policies(&read).expect("policies"),
            [("a1".to_string(), r#"{"read":"deny"}"#.to_string())]
        );
        assert_eq!(
            agent_thread_subjects(&read, "a1", &["t2".into(), "nope".into()]).expect("subjects"),
            ["Later"]
        );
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
