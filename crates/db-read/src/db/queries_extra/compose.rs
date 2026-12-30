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
            "SELECT id, account_id, name, subject, body_html FROM templates \
             ORDER BY name COLLATE NOCASE",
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
            "SELECT MIN(account_id) AS account_id, sender_address
             FROM blocked_senders
             GROUP BY sender_address
             ORDER BY sender_address",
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
                COUNT(*) AS message_count, SUM(CASE WHEN m.is_read = 1 THEN 1 ELSE 0 END) AS read_count, MAX(m.date) AS latest_date,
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

pub async fn db_recipient_signature(
    db: &ReadDbState,
    account_id: String,
    address: String,
) -> Result<Option<DbSignature>, String> {
    let normalized = address.trim().to_ascii_lowercase();
    let Some((_, host)) = normalized.split_once('@') else {
        return Ok(None);
    };
    let marker = |key: &str| {
        format!(
            "<!--courly-rule:{}-->%",
            crate::blob_hash::BlobHash::hash(key.as_bytes())
        )
    };
    let direct = marker(&normalized);
    let domain = marker(&format!("@{host}"));
    db.with_read(move |conn| {
        let sql = format!(
            "SELECT {SIG_COLS} FROM signatures WHERE account_id=?1
            AND (body_html LIKE ?2 OR body_html LIKE ?3)
            ORDER BY CASE WHEN body_html LIKE ?2 THEN 0 ELSE 1 END,sort_order,id LIMIT 1"
        );
        query_one(conn, &sql, &[&account_id, &direct, &domain])
    })
    .await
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
        query_one::<DbLocalDraft>(
            conn,
            "SELECT * FROM local_drafts WHERE id = ?1 AND sync_status != 'trashed'",
            &[&id],
        )
    })
    .await
}

/// A synced draft can have an In-Reply-To header but no conversation id.
/// Do not guess if two local messages claim the same header.
pub fn original_for_reply(
    conn: &crate::db::ReadConn<'_>,
    account: &str,
    reply: &str,
) -> Result<Option<(String, String)>, String> {
    let mut statement = conn
        .prepare(
            "SELECT thread_id, id FROM messages WHERE account_id = ?1
             AND message_id_header = ?2 AND thread_id IS NOT NULL
             UNION ALL SELECT thread_id, id FROM messages WHERE account_id = ?1
             AND id = ?2 AND message_id_header IS NOT ?2 AND thread_id IS NOT NULL LIMIT 2",
        )
        .map_err(|error| error.to_string())?;
    let matches = statement
        .query_map(params![account, reply], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })
        .map_err(|error| error.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())?;
    Ok((matches.len() == 1).then(|| matches[0].clone()))
}

/// A draft row in a conversation may be older than a received message.
/// Select by account and actual message membership, never by subject, sender
/// or simply the newest message in the thread.
pub async fn db_draft_in_thread(
    db: &ReadDbState,
    account_id: String,
    thread_id: String,
) -> Result<Option<(DbLocalDraft, Option<String>)>, String> {
    db.with_read(move |conn| draft_in_thread(conn, &account_id, &thread_id))
        .await
}

fn draft_in_thread(
    conn: &crate::db::ReadConn<'_>,
    account_id: &str,
    thread_id: &str,
) -> Result<Option<(DbLocalDraft, Option<String>)>, String> {
    let row = conn.query_row(
        "SELECT m.id, m.to_addresses, m.cc_addresses, m.bcc_addresses,
                    m.subject, m.from_address, m.in_reply_to_header, m.date
               FROM messages m
               JOIN message_folders mf ON mf.account_id = m.account_id AND mf.message_id = m.id
              WHERE m.account_id = ?1 AND m.thread_id = ?2 AND mf.folder_id = 'DRAFT'
              ORDER BY m.date DESC, m.id DESC LIMIT 1",
        params![account_id, thread_id],
        |row| {
            Ok(DbLocalDraft {
                id: row.get(0)?,
                account_id: account_id.to_owned(),
                to_addresses: row.get(1)?,
                cc_addresses: row.get(2)?,
                bcc_addresses: row.get(3)?,
                subject: row.get(4)?,
                from_email: row.get(5)?,
                reply_to_message_id: row.get(6)?,
                created_at: row.get(7)?,
                updated_at: row.get(7)?,
                thread_id: Some(thread_id.to_owned()),
                body_html: None,
                signature_id: None,
                remote_draft_id: None,
                attachments: None,
                signature_separator_index: None,
                sync_status: "synced".into(),
            })
        },
    );
    let message = match row {
        Ok(row) => row,
        Err(crate::db::ReadError::Sql(rusqlite::Error::QueryReturnedNoRows)) => {
            return Ok(None);
        }
        Err(e) => return Err(e.to_string()),
    };
    // Reuse Courly's original identity, including its attachment manifest.
    // A provider message id alone is not necessarily a draft handle.
    if let Some(local) = query_one::<DbLocalDraft>(
        conn,
        "SELECT * FROM local_drafts WHERE account_id = ?1 AND remote_draft_id = ?2
             AND sync_status != 'trashed'
             ORDER BY updated_at DESC LIMIT 1",
        &[&account_id, &message.id],
    )? {
        return Ok(Some((local, None)));
    }
    let message_id = message.id.clone();
    Ok(Some((message, Some(message_id))))
}

/// Fingerprint of the persisted fields, including the mailbox, as seen by the editor.
pub fn template_version(
    account: Option<&str>,
    name: &str,
    subject: Option<&str>,
    body: &str,
) -> String {
    let mut hasher = blake3::Hasher::new();
    for field in [
        account.unwrap_or_default(),
        name.trim(),
        subject.unwrap_or_default().trim(),
        body,
    ] {
        hasher.update(&field.len().to_le_bytes());
        hasher.update(field.as_bytes());
    }
    hasher.finalize().to_hex().to_string()
}

#[cfg(test)]
mod draft_tests {
    use super::*;

    #[test]
    fn original_requires_a_unique_match_in_the_sending_account() {
        let db = rusqlite::Connection::open_in_memory().expect("db");
        db.execute_batch("CREATE TABLE messages(account_id TEXT, thread_id TEXT, id TEXT, message_id_header TEXT);
            INSERT INTO messages VALUES ('a','t','first','<source>'), ('b','u','second','<source>');").expect("fixture");
        let read = crate::db::ReadConn::from_raw(&db);
        assert_eq!(
            super::original_for_reply(&read, "a", "<source>").expect("lookup"),
            Some(("t".into(), "first".into()))
        );
        db.execute(
            "INSERT INTO messages VALUES ('a','v','duplicate','<source>')",
            [],
        )
        .expect("duplicate");
        assert_eq!(
            super::original_for_reply(&read, "a", "<source>").expect("lookup"),
            None
        );
    }

    #[test]
    fn editor_uses_the_draft_in_this_account_not_the_latest_reply() {
        let db = rusqlite::Connection::open_in_memory().expect("memory db");
        db.execute_batch("
            CREATE TABLE messages (account_id TEXT, thread_id TEXT, id TEXT, subject TEXT, date INTEGER,
               from_address TEXT, to_addresses TEXT, cc_addresses TEXT, bcc_addresses TEXT, in_reply_to_header TEXT);
            CREATE TABLE message_folders (account_id TEXT, message_id TEXT, folder_id TEXT);
            CREATE TABLE local_drafts (id TEXT, account_id TEXT, remote_draft_id TEXT, updated_at INTEGER,
               to_addresses TEXT, cc_addresses TEXT, bcc_addresses TEXT, subject TEXT, body_html TEXT,
               reply_to_message_id TEXT, thread_id TEXT, from_email TEXT, signature_id TEXT,
               attachments TEXT, signature_separator_index INTEGER, created_at INTEGER, sync_status TEXT);
            INSERT INTO messages(account_id, thread_id, id, subject, date, bcc_addresses) VALUES
                ('a','t','draft','Edit me',1,'private@example.invalid'),
                ('a','t','received','Never edit this',2,NULL),
                ('b','t','draft','Wrong account',3,NULL);
            INSERT INTO message_folders VALUES ('a','draft','DRAFT'),('a','received','INBOX'),('b','draft','DRAFT');
        ").expect("fixtures");
        let read = crate::db::ReadConn::from_raw(&db);
        let (draft, source) = draft_in_thread(&read, "a", "t")
            .expect("read")
            .expect("draft");
        assert_eq!(source.as_deref(), Some("draft"));
        assert_eq!(draft.subject.as_deref(), Some("Edit me"));
        assert_eq!(
            draft.bcc_addresses.as_deref(),
            Some("private@example.invalid")
        );
        assert!(
            draft_in_thread(&read, "c", "t")
                .expect("other account")
                .is_none()
        );
        db.execute_batch("
            INSERT INTO local_drafts(id,account_id,remote_draft_id,updated_at,created_at,sync_status,body_html)
            VALUES('saved','a','draft',4,4,'synced','<p>Complete</p>');
        ").expect("linked draft");
        let (draft, source) = draft_in_thread(&read, "a", "t")
            .expect("read")
            .expect("local");
        assert_eq!(draft.id, "saved");
        assert!(source.is_none());
        assert_eq!(draft.body_html.as_deref(), Some("<p>Complete</p>"));
    }
}
