use super::super::ReadDbState;
use super::super::types::{
    DbBlockedSenderEntry, DbListSender, DbLocalDraft, DbSignature, DbTemplate,
};
use crate::db::{query_as, query_one};
use rusqlite::params;

const SIG_COLS: &str = "id, account_id, name, body_html, body_text, \
    is_default, is_reply_default, sort_order, source, server_id, \
    server_html_hash, last_synced_at, created_at";

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct SaveLocalDraftParams {
    pub id: String,
    pub account_id: String,
    pub to_addresses: Option<String>,
    pub cc_addresses: Option<String>,
    pub bcc_addresses: Option<String>,
    pub subject: Option<String>,
    pub body_html: Option<String>,
    pub reply_to_message_id: Option<String>,
    pub thread_id: Option<String>,
    pub from_email: Option<String>,
    pub signature_id: Option<String>,
    pub remote_draft_id: Option<String>,
    pub attachments: Option<String>,
    pub signature_separator_index: Option<i64>,
}

pub async fn db_get_all_signatures(db: &ReadDbState) -> Result<Vec<DbSignature>, String> {
    db.with_read(move |conn| {
        let sql = format!(
            "SELECT {SIG_COLS} FROM signatures
             ORDER BY account_id, sort_order, name"
        );
        query_as::<DbSignature>(conn, &sql, &[])
    })
    .await
}

/// Every template, by name.
pub async fn db_get_all_templates(db: &ReadDbState) -> Result<Vec<DbTemplate>, String> {
    db.with_read(move |conn| {
        query_as::<DbTemplate>(
            conn,
            "SELECT id, name, subject, body_html FROM templates ORDER BY name COLLATE NOCASE",
            &[],
        )
    })
    .await
}

/// Every blocked sender of every account, by account then address.
pub async fn db_get_all_blocked_senders(
    db: &ReadDbState,
) -> Result<Vec<DbBlockedSenderEntry>, String> {
    db.with_read(move |conn| {
        query_as::<DbBlockedSenderEntry>(
            conn,
            "SELECT b.account_id, a.email AS account_email, b.sender_address
             FROM blocked_senders b
             JOIN accounts a ON a.id = b.account_id
             ORDER BY a.email, b.sender_address",
            &[],
        )
    })
    .await
}

/// The senders whose mail carried a `List-Unsubscribe` header since
/// `since_ms`, busiest first, each with the headers of its latest message.
/// The date bound keeps the scan on the per-account date index.
pub async fn db_get_list_senders(
    db: &ReadDbState,
    since_ms: i64,
    limit: i64,
) -> Result<Vec<DbListSender>, String> {
    db.with_read(move |conn| get_list_senders_sync(conn, since_ms, limit))
        .await
}

/// See [`db_get_list_senders`].
pub fn get_list_senders_sync(
    conn: &crate::ReadConn<'_>,
    since_ms: i64,
    limit: i64,
) -> Result<Vec<DbListSender>, String> {
    // With a single MAX(), SQLite takes the bare columns from the row that
    // holds the maximum: the sender's latest message.
    query_as::<DbListSender>(
        conn,
        "SELECT m.account_id, a.email AS account_email,
                LOWER(m.from_address) AS from_address, m.from_name,
                COUNT(*) AS message_count, MAX(m.date) AS latest_date,
                m.id AS latest_message_id, m.subject AS latest_subject,
                m.list_unsubscribe, m.list_unsubscribe_post, m.auth_results
         FROM accounts a
         JOIN messages m ON m.account_id = a.id AND m.date >= ?1
         WHERE m.list_unsubscribe IS NOT NULL AND m.from_address IS NOT NULL
         GROUP BY m.account_id, LOWER(m.from_address)
         ORDER BY message_count DESC, from_address
         LIMIT ?2",
        &[&since_ms, &limit],
    )
}

pub async fn db_resolve_signature_for_compose(
    db: &ReadDbState,
    account_id: String,
    from_email: Option<String>,
    is_reply: bool,
) -> Result<Option<DbSignature>, String> {
    db.with_read(move |conn| {
        if let Some(ref email) = from_email {
            let alias_sig_id = match conn.query_row(
                "SELECT signature_id FROM send_as_aliases
                 WHERE account_id = ?1 AND email = ?2 AND signature_id IS NOT NULL",
                params![account_id, email],
                |row| row.get::<_, String>(0),
            ) {
                Ok(id) => Some(id),
                Err(crate::db::ReadError::Sql(rusqlite::Error::QueryReturnedNoRows)) => None,
                Err(e) => return Err(e.to_string()),
            };
            if let Some(sig_id) = alias_sig_id {
                let sql = format!(
                    "SELECT {SIG_COLS} FROM signatures WHERE id = ?1 AND account_id = ?2 LIMIT 1"
                );
                if let Some(sig) = query_one::<DbSignature>(conn, &sql, &[&sig_id, &account_id])? {
                    return Ok(Some(sig));
                }
            }
        }

        let sql = if is_reply {
            format!(
                "SELECT {SIG_COLS} FROM signatures
                 WHERE account_id = ?1 AND (is_reply_default = 1 OR is_default = 1)
                 ORDER BY is_reply_default DESC LIMIT 1"
            )
        } else {
            format!(
                "SELECT {SIG_COLS} FROM signatures
                 WHERE account_id = ?1 AND is_default = 1 LIMIT 1"
            )
        };
        query_one::<DbSignature>(conn, &sql, &[&account_id])
    })
    .await
}

pub async fn db_get_local_draft(
    db: &ReadDbState,
    id: String,
) -> Result<Option<DbLocalDraft>, String> {
    db.with_read(move |conn| {
        query_one::<DbLocalDraft>(conn, "SELECT * FROM local_drafts WHERE id = ?1", &[&id])
    })
    .await
}
