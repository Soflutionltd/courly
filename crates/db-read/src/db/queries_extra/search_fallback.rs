//! Free-text SQL fallback search for threads.
//!
//! Used when no Tantivy search index is available. Matches against
//! thread subject and snippet via LIKE.

use rusqlite::params_from_iter;

use super::super::types::AccountScope;
use crate::db::ReadConn;

/// A thread row from the free-text SQL fallback search.
#[derive(Debug, Clone)]
pub struct SearchFallbackRow {
    pub thread_id: String,
    pub account_id: String,
    pub subject: Option<String>,
    pub snippet: Option<String>,
    pub last_message_at: Option<i64>,
    pub message_count: i64,
    pub is_read: bool,
    pub is_starred: bool,
    pub has_attachments: bool,
    pub from_name: Option<String>,
    pub from_address: Option<String>,
}

/// Search threads by free-text LIKE on subject and snippet,
/// scoped to the given accounts.
pub fn search_threads_freetext_sync(
    conn: &ReadConn<'_>,
    pattern: &str,
    scope: &AccountScope,
    limit: i64,
) -> Result<Vec<SearchFallbackRow>, String> {
    let (scope_clause, scope_params): (String, Vec<String>) = match scope {
        AccountScope::All => (String::new(), vec![]),
        AccountScope::Single(id) => ("AND t.account_id = ?2".to_string(), vec![id.clone()]),
        AccountScope::Multiple(ids) => {
            let placeholders: Vec<String> = (0..ids.len()).map(|i| format!("?{}", i + 2)).collect();
            (
                format!("AND t.account_id IN ({})", placeholders.join(",")),
                ids.clone(),
            )
        }
    };

    let sql = format!(
        "SELECT t.id, t.account_id, t.subject, t.snippet,
                t.last_message_at, t.message_count,
                t.is_read, t.is_starred, t.has_attachments,
                m.from_name, m.from_address
         FROM threads t
         LEFT JOIN messages m ON m.rowid = (
             SELECT latest.rowid FROM messages latest
             WHERE latest.account_id = t.account_id AND latest.thread_id = t.id
             ORDER BY latest.date DESC, latest.rowid DESC LIMIT 1
         )
         WHERE (t.subject LIKE ?1 OR t.snippet LIKE ?1)
           AND t.namespace_kind IS NULL AND t.is_chat_thread = 0
         {scope_clause}
         ORDER BY t.last_message_at DESC
         LIMIT {limit}"
    );

    let mut stmt = conn
        .prepare(&sql)
        .map_err(|e| format!("prepare search: {e}"))?;

    let mut params: Vec<String> = Vec::with_capacity(1 + scope_params.len());
    params.push(pattern.to_string());
    params.extend(scope_params);

    let rows = stmt
        .query_map(params_from_iter(params.iter()), |row| {
            Ok(SearchFallbackRow {
                thread_id: row.get(0)?,
                account_id: row.get(1)?,
                subject: row.get(2)?,
                snippet: row.get(3)?,
                last_message_at: row.get(4)?,
                message_count: row.get(5)?,
                is_read: row.get(6)?,
                is_starred: row.get(7)?,
                has_attachments: row.get(8)?,
                from_name: row.get(9)?,
                from_address: row.get(10)?,
            })
        })
        .map_err(|e| format!("search query: {e}"))?;

    rows.collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("search row: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fallback_uses_each_accounts_latest_sender_and_keeps_empty_threads() {
        let conn = rusqlite::Connection::open_in_memory().expect("memory database");
        conn.execute_batch("PRAGMA foreign_keys = OFF;")
            .expect("isolated mail schema");
        conn.execute_batch(include_str!("../../../../db/src/db/schema/02_mail.sql"))
            .expect("mail schema");
        conn.execute_batch(
            "
            INSERT INTO threads (account_id,id,subject,last_message_at) VALUES
                ('a','t','Example',3), ('b','t','Example',2), ('a','empty','Example',1);
            INSERT INTO threads (account_id,id,subject,namespace_kind,is_chat_thread) VALUES
                ('a','chat','Example',NULL,1), ('a','private','Example','shared',0),
                ('b','forum','Example','public',0);
            INSERT INTO messages (account_id,id,thread_id,date,from_name,from_address) VALUES
                ('a','1','t',1,'Earlier','old@example.invalid'),
                ('a','2','t',3,'Latest','last@example.invalid'),
                ('b','2','t',2,'Other','other@example.invalid');
        ",
        )
        .expect("mail fixtures");
        let read = ReadConn::from_raw(&conn);
        let rows = search_threads_freetext_sync(&read, "%Example%", &AccountScope::All, 10)
            .expect("search all");
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].from_name.as_deref(), Some("Latest"));
        assert_eq!(
            rows[1].from_address.as_deref(),
            Some("other@example.invalid")
        );
        assert!(rows[2].from_name.is_none());
        let rows =
            search_threads_freetext_sync(&read, "%Example%", &AccountScope::Single("b".into()), 10)
                .expect("search single");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].account_id, "b");
    }
}
