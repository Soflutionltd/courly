//! Single-message queries for pop-out windows and Save As.
//!
//! These provide per-message body, attachment, and raw source data.
//! Thread-level queries live in `thread_detail.rs`; these are for
//! individual messages in pop-out windows.

use rusqlite::params;

use crate::db::ReadConn;

/// Attachment metadata for a single message (pop-out view).
#[derive(Debug, Clone)]
pub struct MessageAttachment {
    pub id: String,
    pub filename: Option<String>,
    pub mime_type: Option<String>,
    pub size: Option<i64>,
}

/// Load body text for a single message.
///
/// NOTE: Message bodies live in the body store (bodies.db), NOT in the
/// messages table. This function returns the `snippet` as a fallback
/// for pop-out windows. For full body content, use `BodyStoreReadState::get()`
/// from `crates/stores/`.
///
/// Returns `(body_text, body_html)`. body_html is always None here.
pub fn get_message_body(
    conn: &ReadConn<'_>,
    account_id: &str,
    message_id: &str,
) -> Result<(Option<String>, Option<String>), String> {
    let result = conn.query_row(
        "SELECT snippet FROM messages
         WHERE account_id = ?1 AND id = ?2",
        params![account_id, message_id],
        |row| row.get::<_, Option<String>>(0),
    );
    match result {
        Ok(snippet) => Ok((snippet, None)),
        Err(crate::db::ReadError::Sql(rusqlite::Error::QueryReturnedNoRows)) => Ok((None, None)),
        Err(e) => Err(e.to_string()),
    }
}

/// A stored message that may be the one a mail quotes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuotedCandidate {
    pub account_id: String,
    pub thread_id: String,
    pub id: String,
    /// Unix milliseconds.
    pub date: i64,
}

/// How many messages of one sender are looked through for a quote: the
/// quoted message is almost always among the sender's latest ones before
/// the mail quoting it.
const QUOTED_CANDIDATES: i64 = 500;

/// How far back a sender known by name alone is looked for: a year before
/// the mail quoting it. Without an address the search walks the date index,
/// so it is kept to a window.
const NAME_WINDOW_MS: i64 = 365 * 24 * 60 * 60 * 1000;

/// The stored messages, in every folder of every account, that may be the
/// message a mail sent at `before` quotes: written by `address`, or by
/// `name` when the quote leaves the address out, before that mail. The
/// messages of `account_id` come first, newest first within each account.
/// The caller tells them apart by the date the quote header writes, which
/// SQL cannot read.
pub fn quoted_message_candidates(
    conn: &ReadConn<'_>,
    account_id: &str,
    address: Option<&str>,
    name: Option<&str>,
    before: i64,
) -> Result<Vec<QuotedCandidate>, String> {
    let row = |row: &rusqlite::Row<'_>| {
        Ok(QuotedCandidate {
            account_id: row.get("account_id")?,
            thread_id: row.get("thread_id")?,
            id: row.get("id")?,
            date: row.get("date")?,
        })
    };
    if let Some(address) = address.map(str::trim).filter(|a| !a.is_empty()) {
        // Addresses are stored as the provider gave them: the exact form
        // and the lowercase one both use the sender index.
        let lower = address.to_lowercase();
        let mut stmt = conn
            .prepare(
                "SELECT account_id, thread_id, id, date FROM messages
                 WHERE from_address IN (?1, ?2) AND date < ?3
                 ORDER BY account_id = ?4 DESC, date DESC
                 LIMIT ?5",
            )
            .map_err(|e| e.to_string())?;
        return stmt
            .query_map(
                params![address, lower, before, account_id, QUOTED_CANDIDATES],
                row,
            )
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string());
    }
    let Some(name) = name.map(str::trim).filter(|n| !n.is_empty()) else {
        return Ok(Vec::new());
    };
    let mut stmt = conn
        .prepare(
            "SELECT account_id, thread_id, id, date FROM messages
             WHERE account_id = ?1 AND date < ?2 AND date >= ?3
               AND from_name = ?4 COLLATE NOCASE
             ORDER BY date DESC
             LIMIT ?5",
        )
        .map_err(|e| e.to_string())?;
    stmt.query_map(
        params![
            account_id,
            before,
            before - NAME_WINDOW_MS,
            name,
            QUOTED_CANDIDATES
        ],
        row,
    )
    .map_err(|e| e.to_string())?
    .collect::<Result<Vec<_>, _>>()
    .map_err(|e| e.to_string())
}

/// Load attachments for a single message (pop-out view).
pub fn get_message_attachments(
    conn: &ReadConn<'_>,
    account_id: &str,
    message_id: &str,
) -> Result<Vec<MessageAttachment>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT id, filename, mime_type, size
             FROM attachments
             WHERE account_id = ?1 AND message_id = ?2
             ORDER BY id ASC",
        )
        .map_err(|e| e.to_string())?;

    stmt.query_map(params![account_id, message_id], |row| {
        Ok(MessageAttachment {
            id: row.get("id")?,
            filename: row.get("filename")?,
            mime_type: row.get("mime_type")?,
            size: row.get("size")?,
        })
    })
    .map_err(|e| e.to_string())?
    .collect::<Result<Vec<_>, _>>()
    .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use rusqlite::Connection;

    use super::quoted_message_candidates;
    use crate::db::ReadConn;

    const DAY: i64 = 24 * 60 * 60 * 1000;

    fn mailbox() -> Connection {
        let conn = Connection::open_in_memory().expect("open in-memory db");
        conn.execute_batch(
            "CREATE TABLE messages (
                id TEXT, account_id TEXT, thread_id TEXT,
                from_address TEXT, from_name TEXT, date INTEGER NOT NULL
             );
             INSERT INTO messages VALUES
                ('inbox', 'work', 't1', 'agent@example.com', 'Agent Smith', 10 * 86400000),
                ('trash', 'work', 't2', 'Agent@Example.com', 'Agent Smith', 20 * 86400000),
                ('other', 'home', 't3', 'agent@example.com', 'Agent Smith', 30 * 86400000),
                ('later', 'work', 't4', 'agent@example.com', 'Agent Smith', 90 * 86400000),
                ('stranger', 'work', 't5', 'someone@example.com', 'Someone', 15 * 86400000);",
        )
        .expect("fill the mailbox");
        conn
    }

    fn ids(found: &[super::QuotedCandidate]) -> Vec<&str> {
        found
            .iter()
            .map(|candidate| candidate.id.as_str())
            .collect()
    }

    #[test]
    fn a_quoted_sender_is_found_in_every_folder_and_account_before_the_quote() {
        let conn = mailbox();
        let read = ReadConn::from_raw(&conn);
        let found =
            quoted_message_candidates(&read, "work", Some("agent@example.com"), None, 60 * DAY)
                .expect("query");
        // The account of the quoting mail first, newest first; the message
        // written after the quote cannot be it.
        assert_eq!(ids(&found), ["inbox", "other"]);

        let found =
            quoted_message_candidates(&read, "work", Some("Agent@Example.com"), None, 60 * DAY)
                .expect("query");
        assert_eq!(ids(&found), ["trash", "inbox", "other"]);
    }

    #[test]
    fn a_sender_known_by_name_alone_is_looked_for_in_the_account() {
        let conn = mailbox();
        let read = ReadConn::from_raw(&conn);
        let found = quoted_message_candidates(&read, "work", None, Some("agent smith"), 60 * DAY)
            .expect("query");
        assert_eq!(ids(&found), ["trash", "inbox"]);

        let found = quoted_message_candidates(&read, "work", None, None, 60 * DAY).expect("query");
        assert!(found.is_empty());
    }
}
