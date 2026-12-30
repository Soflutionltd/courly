use crate::db::FromRow;
use crate::db::ReadConn;
use crate::db::sql_fragments::LATEST_MESSAGE_SUBQUERY;
use crate::db::types::{
    AccountScope, DbThread, DraftTotalCount, FolderAccountUnreadCount, FolderUnreadCount,
    UniversalUnreadCount,
};
use types::NamespaceKind;

/// Build the WHERE clause fragment and collect parameter values for an `AccountScope`.
///
/// Returns `(sql_fragment, params)` where `sql_fragment` is either:
/// - `"t.account_id = ?N"` for `Single`
/// - `"t.account_id IN (?N, ?N+1, ...)"` for `Multiple`
/// - `"1=1"` for `All`
///
/// `base_idx` is the starting `?N` placeholder index (1-based).
fn account_scope_clause(
    scope: &AccountScope,
    base_idx: usize,
) -> (String, Vec<Box<dyn rusqlite::types::ToSql>>) {
    match scope {
        AccountScope::Single(id) => {
            let clause = format!("t.account_id = ?{base_idx}");
            let params: Vec<Box<dyn rusqlite::types::ToSql>> = vec![Box::new(id.clone())];
            (clause, params)
        }
        AccountScope::Multiple(ids) => {
            if ids.is_empty() {
                return ("0=1".to_owned(), Vec::new());
            }
            let placeholders: Vec<String> = ids
                .iter()
                .enumerate()
                .map(|(i, _)| format!("?{}", base_idx + i))
                .collect();
            let clause = format!("t.account_id IN ({})", placeholders.join(", "));
            let params: Vec<Box<dyn rusqlite::types::ToSql>> =
                ids.iter().map(|id| Box::new(id.clone()) as _).collect();
            (clause, params)
        }
        AccountScope::All => ("1=1".to_owned(), Vec::new()),
    }
}

/// Folder IDs that keep a pinned thread out of the All-Accounts Inbox view.
const PINNED_INBOX_EXCLUSIONS: &[&str] = &["DRAFT", "TRASH", "SENT", "archive", "SPAM"];

/// In All-Accounts scope, "Inbox" is every account's Inbox, as in Outlook,
/// plus the pinned threads filed elsewhere. Single- and multi-account scopes
/// keep the strict folder match.
fn is_all_accounts_inbox(scope: &AccountScope, label_id: Option<&str>) -> bool {
    matches!(scope, AccountScope::All) && label_id == Some("INBOX")
}

/// SQL clause selecting the All-Accounts Inbox threads: those in an
/// `INBOX`, and the pinned ones outside drafts, trash, sent, archive and
/// spam. Placeholders start at `base_idx`. Returns `(clause, params)`.
fn all_accounts_inbox_clause(base_idx: usize) -> (String, Vec<Box<dyn rusqlite::types::ToSql>>) {
    let placeholders: Vec<String> = PINNED_INBOX_EXCLUSIONS
        .iter()
        .enumerate()
        .map(|(i, _)| format!("?{}", base_idx + i))
        .collect();
    let clause = format!(
        "(EXISTS (SELECT 1 FROM thread_folders tf_inbox
                  WHERE tf_inbox.account_id = t.account_id
                    AND tf_inbox.thread_id = t.id
                    AND tf_inbox.folder_id = 'INBOX')
          OR (t.is_pinned = 1
              AND NOT EXISTS (SELECT 1 FROM thread_folders tf_excl
                              WHERE tf_excl.account_id = t.account_id
                                AND tf_excl.thread_id = t.id
                                AND tf_excl.folder_id IN ({}))))",
        placeholders.join(", ")
    );
    let params: Vec<Box<dyn rusqlite::types::ToSql>> = PINNED_INBOX_EXCLUSIONS
        .iter()
        .map(|id| Box::new((*id).to_owned()) as _)
        .collect();
    (clause, params)
}

/// Columns of a thread row in a folder view. Sender, date and snippet come
/// from the thread's latest message in the folder (`fm`), like Outlook, so
/// the user's own reply sitting in Sent does not stand for an inbox thread.
/// Threads with no message in the folder yet (a local move the server has
/// not applied) fall back to the thread-wide latest message (`m`).
const FOLDER_THREAD_COLUMNS: &str = "\
t.id, t.account_id, t.subject,
COALESCE(fm.snippet, t.snippet) AS snippet,
COALESCE(fm.date, t.last_message_at) AS last_message_at,
t.message_count, t.is_read, t.is_starred, t.is_important, t.has_attachments,
t.is_snoozed, t.snooze_until, t.is_pinned, t.is_muted, t.is_flag_complete,
CASE WHEN fm.id IS NULL THEN m.from_name ELSE fm.from_name END AS from_name,
CASE WHEN fm.id IS NULL THEN m.from_address ELSE fm.from_address END AS from_address,
fm.to_addresses AS to_addresses";

/// Latest message per thread among those the server files in the folder
/// bound to `?{folder_idx}`.
fn folder_latest_message_subquery(folder_idx: usize) -> String {
    latest_message_in_folders_subquery(&format!("mf.folder_id = ?{folder_idx}"))
}

/// Latest message per thread among those whose `message_folders` row `mf`
/// passes `filter`.
fn latest_message_in_folders_subquery(filter: &str) -> String {
    format!(
        "SELECT id, account_id, thread_id, from_name, from_address, to_addresses, snippet, date
         FROM (
           SELECT msg.id, msg.account_id, msg.thread_id, msg.from_name, msg.from_address,
                  msg.to_addresses, msg.snippet, msg.date,
                  ROW_NUMBER() OVER (
                    PARTITION BY msg.account_id, msg.thread_id
                    ORDER BY msg.date DESC, msg.id DESC
                  ) AS rn
           FROM messages msg
           JOIN message_folders mf
             ON mf.account_id = msg.account_id AND mf.message_id = msg.id
           WHERE {filter}
         ) WHERE rn = 1"
    )
}

/// The outbox folders of the accounts in `scope`, as `(account_id,
/// folder_id)`. An outbox is told by its display name: see
/// [`types::outbox`].
fn outbox_folders(
    conn: &ReadConn<'_>,
    scope: &AccountScope,
) -> Result<Vec<(String, String)>, String> {
    let (scope_clause, scope_params) = account_scope_clause(scope, 1);
    let sql = format!("SELECT t.account_id, t.id, t.name FROM folders t WHERE {scope_clause}");
    let param_refs: Vec<&dyn rusqlite::types::ToSql> =
        scope_params.iter().map(AsRef::as_ref).collect();
    let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
    let folders = stmt
        .query_map(param_refs.as_slice(), |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    Ok(folders
        .into_iter()
        .filter(|(_, _, name)| types::outbox::is_outbox_name(name))
        .map(|(account_id, folder_id, _)| (account_id, folder_id))
        .collect())
}

/// SQL clause true when the membership row `alias` names one of `count`
/// folders, each bound as an account id then a folder id from `base_idx`.
fn folder_pairs_clause(alias: &str, count: usize, base_idx: usize) -> String {
    let pairs: Vec<String> = (0..count)
        .map(|i| {
            format!(
                "({alias}.account_id = ?{} AND {alias}.folder_id = ?{})",
                base_idx + 2 * i,
                base_idx + 2 * i + 1
            )
        })
        .collect();
    format!("({})", pairs.join(" OR "))
}

fn folder_pair_params(folders: Vec<(String, String)>) -> Vec<Box<dyn rusqlite::types::ToSql>> {
    folders
        .into_iter()
        .flat_map(|(account_id, folder_id)| {
            [
                Box::new(account_id) as Box<dyn rusqlite::types::ToSql>,
                Box::new(folder_id) as Box<dyn rusqlite::types::ToSql>,
            ]
        })
        .collect()
}

/// The threads waiting in the outbox of every account in `scope`, newest
/// first.
fn get_outbox_threads(
    conn: &ReadConn<'_>,
    scope: &AccountScope,
    limit: i64,
    offset: i64,
) -> Result<Vec<DbThread>, String> {
    let folders = outbox_folders(conn, scope)?;
    if folders.is_empty() {
        return Ok(Vec::new());
    }
    let (scope_clause, scope_params) = account_scope_clause(scope, 1);
    let pairs_idx = scope_params.len() + 1;
    let limit_idx = pairs_idx + 2 * folders.len();
    let sql = format!(
        "SELECT {FOLDER_THREAD_COLUMNS} FROM threads t
         LEFT JOIN ({folder_latest}
         ) fm ON fm.account_id = t.account_id AND fm.thread_id = t.id
         LEFT JOIN ({LATEST_MESSAGE_SUBQUERY}
         ) m ON m.account_id = t.account_id AND m.thread_id = t.id
         WHERE {scope_clause} AND t.namespace_kind IS NULL AND t.is_chat_thread = 0
           AND EXISTS (SELECT 1 FROM thread_folders tf
                       WHERE tf.account_id = t.account_id AND tf.thread_id = t.id
                         AND {in_outbox})
         ORDER BY last_message_at DESC
         LIMIT ?{limit_idx} OFFSET ?{offset_idx}",
        folder_latest = latest_message_in_folders_subquery(&folder_pairs_clause(
            "mf",
            folders.len(),
            pairs_idx
        )),
        in_outbox = folder_pairs_clause("tf", folders.len(), pairs_idx),
        offset_idx = limit_idx + 1,
    );
    let mut all_params: Vec<Box<dyn rusqlite::types::ToSql>> = scope_params;
    all_params.extend(folder_pair_params(folders));
    all_params.push(Box::new(limit));
    all_params.push(Box::new(offset));
    let param_refs: Vec<&dyn rusqlite::types::ToSql> =
        all_params.iter().map(AsRef::as_ref).collect();
    let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
    stmt.query_map(param_refs.as_slice(), DbThread::from_row)
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())
}

/// How many messages wait in the outbox of the accounts in `scope`, read or
/// not, as Outlook counts them. `None` when no account has an outbox.
pub fn get_outbox_message_count(
    conn: &ReadConn<'_>,
    scope: &AccountScope,
) -> Result<Option<i64>, String> {
    let folders = outbox_folders(conn, scope)?;
    if folders.is_empty() {
        return Ok(None);
    }
    let (scope_clause, scope_params) = account_scope_clause(scope, 1);
    let sql = format!(
        "SELECT COUNT(*) AS cnt FROM messages m
         INNER JOIN message_folders mf ON mf.account_id = m.account_id AND mf.message_id = m.id
         INNER JOIN threads t ON t.account_id = m.account_id AND t.id = m.thread_id
         WHERE {scope_clause} AND t.namespace_kind IS NULL AND t.is_chat_thread = 0
           AND {in_outbox}",
        in_outbox = folder_pairs_clause("mf", folders.len(), scope_params.len() + 1),
    );
    let mut all_params: Vec<Box<dyn rusqlite::types::ToSql>> = scope_params;
    all_params.extend(folder_pair_params(folders));
    let param_refs: Vec<&dyn rusqlite::types::ToSql> =
        all_params.iter().map(AsRef::as_ref).collect();
    conn.query_row(&sql, param_refs.as_slice(), |row| row.get::<_, i64>("cnt"))
        .map(Some)
        .map_err(|e| e.to_string())
}

/// Count active scheduled emails (`status IN ('pending', 'delegated')`) in `scope`.
pub fn get_scheduled_email_count(conn: &ReadConn<'_>, scope: &AccountScope) -> Result<i64, String> {
    let (scope_clause, scope_params) = account_scope_clause(scope, 1);
    let clause = scope_clause.replace("t.account_id", "account_id");
    let sql = format!(
        "SELECT COUNT(*) AS cnt FROM scheduled_emails \
         WHERE {clause} AND status IN ('pending', 'delegated')"
    );
    let param_refs: Vec<&dyn rusqlite::types::ToSql> =
        scope_params.iter().map(AsRef::as_ref).collect();
    conn.query_row(&sql, param_refs.as_slice(), |row| row.get::<_, i64>("cnt"))
        .map_err(|e| e.to_string())
}

/// Return active scheduled emails in `scope` as synthetic `DbThread` rows so
/// the Scheduled view displays them in the standard thread list.
fn get_scheduled_threads(
    conn: &ReadConn<'_>,
    scope: &AccountScope,
    limit: i64,
    offset: i64,
) -> Result<Vec<DbThread>, String> {
    let (scope_clause, scope_params) = account_scope_clause(scope, 1);
    let clause = scope_clause.replace("t.account_id", "account_id");
    let lim_idx = scope_params.len() + 1;
    let off_idx = lim_idx + 1;
    let sql = format!(
        "SELECT id, account_id, subject, body_html, scheduled_at, to_addresses, from_email, \
                remote_message_id, delegation, attachment_paths \
         FROM scheduled_emails \
         WHERE {clause} AND status IN ('pending', 'delegated') \
         ORDER BY scheduled_at ASC \
         LIMIT ?{lim_idx} OFFSET ?{off_idx}"
    );
    let mut all_params: Vec<Box<dyn rusqlite::types::ToSql>> = scope_params;
    all_params.push(Box::new(limit));
    all_params.push(Box::new(offset));
    let param_refs: Vec<&dyn rusqlite::types::ToSql> =
        all_params.iter().map(AsRef::as_ref).collect();
    let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
    stmt.query_map(param_refs.as_slice(), |row| {
        let id: String = row.get("id")?;
        let remote_id: Option<String> = row.get("remote_message_id")?;
        let handle_id = remote_id.unwrap_or(id);
        let account_id: String = row.get("account_id")?;
        let subject: Option<String> = row.get("subject")?;
        let body_html: String = row.get("body_html")?;
        let scheduled_at: i64 = row.get("scheduled_at")?;
        let to_addresses: String = row.get("to_addresses")?;
        let from_email: Option<String> = row.get("from_email")?;
        let attachment_paths: Option<String> = row.get("attachment_paths")?;
        let has_attachments = attachment_paths
            .as_deref()
            .is_some_and(|s| s.contains("\"filename\""));
        // Strip tags for a brief snippet.
        let mut snippet = String::new();
        let mut in_tag = false;
        for ch in body_html.chars() {
            match ch {
                '<' => in_tag = true,
                '>' => in_tag = false,
                _ if !in_tag => snippet.push(ch),
                _ => {}
            }
        }
        let snippet_clean: String = snippet.split_whitespace().collect::<Vec<_>>().join(" ");
        let snippet_opt =
            (!snippet_clean.is_empty()).then(|| snippet_clean.chars().take(120).collect());
        Ok(DbThread {
            id: format!("{}{handle_id}", types::outbox::SCHEDULED_ROW_PREFIX),
            account_id,
            subject,
            snippet: snippet_opt,
            last_message_at: Some(scheduled_at.saturating_mul(1000)),
            message_count: 1,
            is_read: true,
            is_starred: false,
            is_important: false,
            has_attachments,
            is_snoozed: false,
            snooze_until: None,
            is_pinned: false,
            is_muted: false,
            is_flag_complete: false,
            from_name: None,
            from_address: from_email,
            to_addresses: Some(to_addresses).filter(|s| !s.is_empty()),
        })
    })
    .map_err(|e| e.to_string())?
    .collect::<Result<Vec<_>, _>>()
    .map_err(|e| e.to_string())
}

/// One message of a folder listed on its own row.
#[derive(Debug, Clone)]
pub struct FolderMessageRow {
    /// The row: the conversation with the message's own fields.
    pub thread: DbThread,
    pub message_id: String,
    pub is_replied: bool,
    pub is_forwarded: bool,
}

/// The order a mail list is read in. Pinned mail stays on top of an inbox
/// either way, and the limit keeps the rows at that end: oldest first shows
/// the very oldest mail, not the oldest of the newest.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ListOrder {
    #[default]
    NewestFirst,
    OldestFirst,
}

impl ListOrder {
    fn sql(self) -> &'static str {
        match self {
            ListOrder::NewestFirst => "DESC",
            ListOrder::OldestFirst => "ASC",
        }
    }
}

/// The messages filed in `folder_id` for the accounts in `scope`, one row
/// each, newest first. See `get_folder_messages_sorted`.
pub fn get_folder_messages_scoped(
    conn: &ReadConn<'_>,
    scope: &AccountScope,
    folder_id: &str,
    limit: i64,
) -> Result<Vec<FolderMessageRow>, String> {
    get_folder_messages_sorted(conn, scope, folder_id, limit, ListOrder::NewestFirst)
}

/// The messages filed in `folder_id` for the accounts in `scope`, one row
/// each, in `order`, with pinned conversations on top in the inbox as
/// `get_threads_scoped` orders them. A row carries its
/// conversation's id and state (pinned, muted, snoozed) with the message's
/// own subject, preview, date, sender, recipients, read and flag state and
/// attachments, and counts one message.
#[cfg_attr(feature = "hotpath", hotpath::measure)]
pub fn get_folder_messages_sorted(
    conn: &ReadConn<'_>,
    scope: &AccountScope,
    folder_id: &str,
    limit: i64,
    order: ListOrder,
) -> Result<Vec<FolderMessageRow>, String> {
    let dir = order.sql();
    let (scope_clause, scope_params) = account_scope_clause(scope, 1);
    let folder_idx = scope_params.len() + 1;
    let limit_idx = folder_idx + 1;
    let sql = format!(
        "SELECT t.id, t.account_id, m.subject, m.snippet, m.date AS last_message_at,
                1 AS message_count,
                COALESCE(m.is_read, 0) AS is_read, COALESCE(m.is_starred, 0) AS is_starred,
                t.is_important,
                EXISTS (SELECT 1 FROM attachments a
                        WHERE a.account_id = m.account_id AND a.message_id = m.id
                          AND COALESCE(a.is_inline, 0) = 0) AS has_attachments,
                t.is_snoozed, t.snooze_until, t.is_pinned, t.is_muted, t.is_flag_complete,
                m.from_name, m.from_address, m.to_addresses,
                m.id AS message_id, m.is_replied AS message_replied,
                m.is_forwarded AS message_forwarded
         FROM message_folders mf
         JOIN messages m ON m.account_id = mf.account_id AND m.id = mf.message_id
         JOIN threads t ON t.account_id = m.account_id AND t.id = m.thread_id
         WHERE {scope_clause} AND mf.folder_id = ?{folder_idx}
           AND t.namespace_kind IS NULL AND t.is_chat_thread = 0
         ORDER BY (t.is_pinned = 1 AND mf.folder_id = 'INBOX') DESC, m.date {dir}, m.id {dir}
         LIMIT ?{limit_idx}"
    );
    let mut all_params: Vec<Box<dyn rusqlite::types::ToSql>> = scope_params;
    all_params.push(Box::new(folder_id.to_owned()));
    all_params.push(Box::new(limit));
    let param_refs: Vec<&dyn rusqlite::types::ToSql> =
        all_params.iter().map(AsRef::as_ref).collect();
    let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
    stmt.query_map(param_refs.as_slice(), |row| {
        Ok(FolderMessageRow {
            thread: DbThread::from_row(row)?,
            message_id: row.get("message_id")?,
            is_replied: row.get::<_, i64>("message_replied")? != 0,
            is_forwarded: row.get::<_, i64>("message_forwarded")? != 0,
        })
    })
    .map_err(|e| e.to_string())?
    .collect::<Result<Vec<_>, _>>()
    .map_err(|e| e.to_string())
}

/// Like `get_threads` but accepts an `AccountScope` to query across accounts.
/// Newest first; see `get_threads_scoped_sorted`.
pub fn get_threads_scoped(
    conn: &ReadConn<'_>,
    scope: &AccountScope,
    label_id: Option<&str>,
    limit: Option<i64>,
    offset: Option<i64>,
) -> Result<Vec<DbThread>, String> {
    get_threads_scoped_sorted(conn, scope, label_id, limit, offset, ListOrder::NewestFirst)
}

/// The conversations of `label_id` (every one when `None`) for the
/// accounts in `scope`, in `order`, pinned ones on top in the inbox.
#[cfg_attr(feature = "hotpath", hotpath::measure)]
pub fn get_threads_scoped_sorted(
    conn: &ReadConn<'_>,
    scope: &AccountScope,
    label_id: Option<&str>,
    limit: Option<i64>,
    offset: Option<i64>,
    order: ListOrder,
) -> Result<Vec<DbThread>, String> {
    let dir = order.sql();
    log::debug!(
        "Scoped query: scope={scope:?}, label={label_id:?}, limit={limit:?}, offset={offset:?}"
    );
    let lim = limit.unwrap_or(50);
    let off = offset.unwrap_or(0);

    if label_id == Some(types::outbox::OUTBOX_VIEW_ID) {
        // The outbox holds a handful of messages at most: all of them fit.
        let mut threads = get_outbox_threads(conn, scope, lim, off)?;
        if order == ListOrder::OldestFirst {
            threads.reverse();
        }
        return Ok(threads);
    }

    if label_id == Some(types::outbox::SCHEDULED_VIEW_ID) {
        let mut threads = get_scheduled_threads(conn, scope, lim, off)?;
        if order == ListOrder::NewestFirst {
            // Scheduled items show soonest first by default.
        } else {
            threads.reverse();
        }
        return Ok(threads);
    }

    let (scope_clause, scope_params) = account_scope_clause(scope, 1);
    let next_idx = scope_params.len() + 1;

    if is_all_accounts_inbox(scope, label_id) {
        let (inbox_clause, inbox_params) = all_accounts_inbox_clause(next_idx);
        let folder_idx = next_idx + inbox_params.len();
        let limit_idx = folder_idx + 1;
        let sql = format!(
            "SELECT {FOLDER_THREAD_COLUMNS} FROM threads t
             LEFT JOIN ({folder_latest}
             ) fm ON fm.account_id = t.account_id AND fm.thread_id = t.id
             LEFT JOIN ({LATEST_MESSAGE_SUBQUERY}
             ) m ON m.account_id = t.account_id AND m.thread_id = t.id
             WHERE {scope_clause} AND t.namespace_kind IS NULL AND t.is_chat_thread = 0
               AND {inbox_clause}
             ORDER BY t.is_pinned DESC, last_message_at {dir}
             LIMIT ?{limit_idx} OFFSET ?{offset_idx}",
            folder_latest = folder_latest_message_subquery(folder_idx),
            offset_idx = limit_idx + 1,
        );
        let mut all_params: Vec<Box<dyn rusqlite::types::ToSql>> = scope_params;
        all_params.extend(inbox_params);
        all_params.push(Box::new("INBOX".to_owned()));
        all_params.push(Box::new(lim));
        all_params.push(Box::new(off));
        let param_refs: Vec<&dyn rusqlite::types::ToSql> =
            all_params.iter().map(AsRef::as_ref).collect();
        let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
        return stmt
            .query_map(param_refs.as_slice(), DbThread::from_row)
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string());
    }

    let result = if let Some(lid) = label_id {
        let sql = format!(
            "SELECT {FOLDER_THREAD_COLUMNS} FROM threads t
             INNER JOIN thread_folders tf ON tf.account_id = t.account_id AND tf.thread_id = t.id
             LEFT JOIN ({folder_latest}
             ) fm ON fm.account_id = t.account_id AND fm.thread_id = t.id
             LEFT JOIN ({LATEST_MESSAGE_SUBQUERY}
             ) m ON m.account_id = t.account_id AND m.thread_id = t.id
             WHERE {scope_clause} AND tf.folder_id = ?{next_idx}
               AND t.namespace_kind IS NULL AND t.is_chat_thread = 0
             GROUP BY t.account_id, t.id
             ORDER BY (t.is_pinned = 1 AND tf.folder_id = 'INBOX') DESC, last_message_at {dir}
             LIMIT ?{limit_idx} OFFSET ?{offset_idx}",
            folder_latest = folder_latest_message_subquery(next_idx),
            limit_idx = next_idx + 1,
            offset_idx = next_idx + 2,
        );
        execute_thread_query_with_folder(conn, &sql, scope_params, lid, lim, off)
    } else {
        let sql = format!(
            "SELECT t.*, m.from_name, m.from_address FROM threads t
             LEFT JOIN ({LATEST_MESSAGE_SUBQUERY}
             ) m ON m.account_id = t.account_id AND m.thread_id = t.id
             WHERE {scope_clause} AND t.namespace_kind IS NULL AND t.is_chat_thread = 0
             ORDER BY t.last_message_at {dir}
             LIMIT ?{limit_idx} OFFSET ?{offset_idx}",
            limit_idx = next_idx,
            offset_idx = next_idx + 1,
        );
        execute_thread_query_no_label(conn, &sql, scope_params, lim, off)
    };
    if let Err(ref e) = result {
        log::error!("Scoped query failed: scope={scope:?}, label={label_id:?}, error={e}");
    }
    result
}

fn execute_thread_query_with_folder(
    conn: &ReadConn<'_>,
    sql: &str,
    scope_params: Vec<Box<dyn rusqlite::types::ToSql>>,
    folder_id: &str,
    limit: i64,
    offset: i64,
) -> Result<Vec<DbThread>, String> {
    let mut all_params: Vec<Box<dyn rusqlite::types::ToSql>> = scope_params;
    all_params.push(Box::new(folder_id.to_owned()));
    all_params.push(Box::new(limit));
    all_params.push(Box::new(offset));

    let param_refs: Vec<&dyn rusqlite::types::ToSql> =
        all_params.iter().map(AsRef::as_ref).collect();

    let mut stmt = conn.prepare(sql).map_err(|e| e.to_string())?;
    stmt.query_map(param_refs.as_slice(), DbThread::from_row)
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())
}

fn execute_thread_query_no_label(
    conn: &ReadConn<'_>,
    sql: &str,
    scope_params: Vec<Box<dyn rusqlite::types::ToSql>>,
    limit: i64,
    offset: i64,
) -> Result<Vec<DbThread>, String> {
    let mut all_params: Vec<Box<dyn rusqlite::types::ToSql>> = scope_params;
    all_params.push(Box::new(limit));
    all_params.push(Box::new(offset));

    let param_refs: Vec<&dyn rusqlite::types::ToSql> =
        all_params.iter().map(AsRef::as_ref).collect();

    let mut stmt = conn.prepare(sql).map_err(|e| e.to_string())?;
    stmt.query_map(param_refs.as_slice(), DbThread::from_row)
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())
}

/// Threads that render a user-created label group in the given scope.
#[cfg_attr(feature = "hotpath", hotpath::measure)]
pub fn get_threads_for_label_group(
    conn: &ReadConn<'_>,
    scope: &AccountScope,
    group_id: i64,
    limit: Option<i64>,
    offset: Option<i64>,
) -> Result<Vec<DbThread>, String> {
    let lim = limit.unwrap_or(50);
    let off = offset.unwrap_or(0);
    let (scope_clause, scope_params) = account_scope_clause(scope, 1);
    let group_idx = scope_params.len() + 1;
    let group_fragment = super::user_visible_label_group_rendered_fragment(
        "t.account_id",
        "t.id",
        &format!("lg.id = ?{group_idx}"),
    );
    let sql = format!(
        "SELECT t.*, m.from_name, m.from_address FROM threads t
         LEFT JOIN ({LATEST_MESSAGE_SUBQUERY}
         ) m ON m.account_id = t.account_id AND m.thread_id = t.id
         WHERE {scope_clause}
           AND t.namespace_kind IS NULL
           AND t.is_chat_thread = 0
           AND {group_fragment}
         ORDER BY t.last_message_at DESC
         LIMIT ?{limit_idx} OFFSET ?{offset_idx}",
        limit_idx = group_idx + 1,
        offset_idx = group_idx + 2,
    );

    let mut all_params: Vec<Box<dyn rusqlite::types::ToSql>> = scope_params;
    all_params.push(Box::new(group_id));
    all_params.push(Box::new(lim));
    all_params.push(Box::new(off));
    let param_refs: Vec<&dyn rusqlite::types::ToSql> =
        all_params.iter().map(AsRef::as_ref).collect();

    let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
    stmt.query_map(param_refs.as_slice(), DbThread::from_row)
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())
}

/// Like `get_thread_count` but accepts an `AccountScope`.
#[cfg_attr(feature = "hotpath", hotpath::measure)]
pub fn get_thread_count_scoped(
    conn: &ReadConn<'_>,
    scope: &AccountScope,
    label_id: Option<&str>,
) -> Result<i64, String> {
    let (scope_clause, scope_params) = account_scope_clause(scope, 1);
    let next_idx = scope_params.len() + 1;

    if is_all_accounts_inbox(scope, label_id) {
        let (inbox_clause, inbox_params) = all_accounts_inbox_clause(next_idx);
        let sql = format!(
            "SELECT COUNT(*) AS cnt FROM threads t
             WHERE {scope_clause} AND t.namespace_kind IS NULL AND t.is_chat_thread = 0
               AND {inbox_clause}"
        );
        let mut all_params: Vec<Box<dyn rusqlite::types::ToSql>> = scope_params;
        all_params.extend(inbox_params);
        let param_refs: Vec<&dyn rusqlite::types::ToSql> =
            all_params.iter().map(AsRef::as_ref).collect();
        return conn
            .query_row(&sql, param_refs.as_slice(), |row| row.get::<_, i64>("cnt"))
            .map_err(|e| e.to_string());
    }

    if let Some(lid) = label_id {
        let sql = format!(
            "SELECT COUNT(DISTINCT t.account_id || '/' || t.id) AS cnt FROM threads t
             INNER JOIN thread_folders tf ON tf.account_id = t.account_id AND tf.thread_id = t.id
             WHERE {scope_clause} AND tf.folder_id = ?{next_idx}
               AND t.namespace_kind IS NULL AND t.is_chat_thread = 0"
        );
        execute_count_query(conn, &sql, scope_params, Some(lid))
    } else {
        let sql = format!(
            "SELECT COUNT(*) AS cnt FROM threads t WHERE {scope_clause}
               AND t.namespace_kind IS NULL AND t.is_chat_thread = 0"
        );
        execute_count_query(conn, &sql, scope_params, None)
    }
}

/// Like `get_unread_count` but accepts an `AccountScope`: the unread
/// messages in the scope's Inboxes, summed over its accounts as Outlook does.
#[cfg_attr(feature = "hotpath", hotpath::measure)]
pub fn get_unread_count_scoped(conn: &ReadConn<'_>, scope: &AccountScope) -> Result<i64, String> {
    let (scope_clause, scope_params) = account_scope_clause(scope, 1);

    let sql = format!(
        "SELECT COUNT(*) AS cnt FROM messages m
         INNER JOIN message_folders mf ON mf.account_id = m.account_id AND mf.message_id = m.id
         INNER JOIN threads t ON t.account_id = m.account_id AND t.id = m.thread_id
         WHERE {scope_clause} AND mf.folder_id = 'INBOX' AND m.is_read = 0
           AND t.namespace_kind IS NULL AND t.is_chat_thread = 0"
    );

    execute_count_query(conn, &sql, scope_params, None)
}

fn execute_count_query(
    conn: &ReadConn<'_>,
    sql: &str,
    scope_params: Vec<Box<dyn rusqlite::types::ToSql>>,
    extra_param: Option<&str>,
) -> Result<i64, String> {
    let mut all_params: Vec<Box<dyn rusqlite::types::ToSql>> = scope_params;
    if let Some(val) = extra_param {
        all_params.push(Box::new(val.to_owned()));
    }

    let param_refs: Vec<&dyn rusqlite::types::ToSql> =
        all_params.iter().map(AsRef::as_ref).collect();

    conn.query_row(sql, param_refs.as_slice(), |row| row.get::<_, i64>("cnt"))
        .map_err(|e| e.to_string())
}

/// System folder IDs whose count comes from `message_folders`.
const SYSTEM_FOLDER_IDS: &[&str] = &["INBOX", "SENT", "DRAFT", "TRASH", "SPAM", "archive"];

/// System folders whose pill counts every message, read or not, as Outlook
/// does for Drafts and Junk. The others count unread messages.
const TOTAL_COUNT_FOLDER_IDS: &str = "'DRAFT', 'SPAM'";

/// Return unread counts for each universal folder, aggregated across `scope`.
///
/// Starred uses `threads.is_starred`, Snoozed uses `threads.is_snoozed`,
/// and all other folders use the `thread_folders` join.
#[cfg_attr(feature = "hotpath", hotpath::measure)]
pub fn get_unread_counts_by_folder(
    conn: &ReadConn<'_>,
    scope: &AccountScope,
) -> Result<Vec<FolderUnreadCount>, String> {
    let mut results = get_system_folder_unread_counts(conn, scope)?;
    results.push(get_flag_folder_unread_count(conn, scope, "STARRED")?);
    results.push(get_flag_folder_unread_count(conn, scope, "SNOOZED")?);
    results.push(get_all_mail_unread_count(conn, scope)?);
    Ok(results)
}

/// Return unread counts for each universal folder, grouped by account.
#[cfg_attr(feature = "hotpath", hotpath::measure)]
pub fn get_unread_counts_by_folder_and_account(
    conn: &ReadConn<'_>,
    scope: &AccountScope,
) -> Result<Vec<FolderAccountUnreadCount>, String> {
    let mut results = get_system_folder_unread_counts_by_account(conn, scope)?;
    let starred = get_flag_folder_unread_by_account(conn, scope, "STARRED")?;
    let snoozed = get_flag_folder_unread_by_account(conn, scope, "SNOOZED")?;
    let all_mail = get_all_mail_unread_by_account(conn, scope)?;
    results.extend(starred);
    results.extend(snoozed);
    results.extend(all_mail);
    Ok(results)
}

/// Per-message counts for the system folders (INBOX, SENT, DRAFT, TRASH,
/// SPAM, archive), as Outlook shows them: a conversation with one unread
/// reply counts once in the Inbox, not in Sent because the user wrote in it.
fn get_system_folder_unread_counts(
    conn: &ReadConn<'_>,
    scope: &AccountScope,
) -> Result<Vec<FolderUnreadCount>, String> {
    let (scope_clause, scope_params) = account_scope_clause(scope, 1);
    let placeholders: Vec<String> = SYSTEM_FOLDER_IDS
        .iter()
        .enumerate()
        .map(|(i, _)| format!("?{}", scope_params.len() + 1 + i))
        .collect();

    let sql = format!(
        "SELECT mf.folder_id AS folder_id, COUNT(*) AS unread_count FROM messages m
         INNER JOIN message_folders mf ON mf.account_id = m.account_id AND mf.message_id = m.id
         INNER JOIN threads t ON t.account_id = m.account_id AND t.id = m.thread_id
         WHERE {scope_clause}
           AND (m.is_read = 0 OR mf.folder_id IN ({TOTAL_COUNT_FOLDER_IDS}))
           AND t.namespace_kind IS NULL AND t.is_chat_thread = 0
           AND mf.folder_id IN ({})
         GROUP BY mf.folder_id",
        placeholders.join(", ")
    );

    let mut all_params: Vec<Box<dyn rusqlite::types::ToSql>> = scope_params;
    for id in SYSTEM_FOLDER_IDS {
        all_params.push(Box::new((*id).to_owned()));
    }
    let param_refs: Vec<&dyn rusqlite::types::ToSql> =
        all_params.iter().map(AsRef::as_ref).collect();

    let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
    stmt.query_map(param_refs.as_slice(), FolderUnreadCount::from_row)
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())
}

/// Unread count for a flag-based virtual folder (STARRED or SNOOZED).
fn get_flag_folder_unread_count(
    conn: &ReadConn<'_>,
    scope: &AccountScope,
    folder_id: &str,
) -> Result<FolderUnreadCount, String> {
    let (scope_clause, scope_params) = account_scope_clause(scope, 1);
    let flag_col = flag_column(folder_id);

    let sql = format!(
        "SELECT COUNT(*) AS cnt FROM threads t
         WHERE {scope_clause} AND t.is_read = 0 AND t.{flag_col} = 1
           AND t.namespace_kind IS NULL AND t.is_chat_thread = 0"
    );

    let param_refs: Vec<&dyn rusqlite::types::ToSql> =
        scope_params.iter().map(AsRef::as_ref).collect();

    let count = conn
        .query_row(&sql, param_refs.as_slice(), |row| row.get::<_, i64>("cnt"))
        .map_err(|e| e.to_string())?;

    Ok(FolderUnreadCount {
        folder_id: folder_id.to_owned(),
        unread_count: UniversalUnreadCount::from_synced_folder_count(count),
    })
}

/// Unread count for the virtual All Mail view.
fn get_all_mail_unread_count(
    conn: &ReadConn<'_>,
    scope: &AccountScope,
) -> Result<FolderUnreadCount, String> {
    let (scope_clause, scope_params) = account_scope_clause(scope, 1);
    let sql = format!(
        "SELECT COUNT(*) AS cnt FROM threads t
         WHERE {scope_clause} AND t.is_read = 0
           AND t.namespace_kind IS NULL AND t.is_chat_thread = 0"
    );
    let param_refs: Vec<&dyn rusqlite::types::ToSql> =
        scope_params.iter().map(AsRef::as_ref).collect();
    let count = conn
        .query_row(&sql, param_refs.as_slice(), |row| row.get::<_, i64>("cnt"))
        .map_err(|e| e.to_string())?;
    Ok(FolderUnreadCount {
        folder_id: "all-mail".to_owned(),
        unread_count: UniversalUnreadCount::from_synced_folder_count(count),
    })
}

/// `get_system_folder_unread_counts`, grouped by account.
fn get_system_folder_unread_counts_by_account(
    conn: &ReadConn<'_>,
    scope: &AccountScope,
) -> Result<Vec<FolderAccountUnreadCount>, String> {
    let (scope_clause, scope_params) = account_scope_clause(scope, 1);
    let placeholders: Vec<String> = SYSTEM_FOLDER_IDS
        .iter()
        .enumerate()
        .map(|(i, _)| format!("?{}", scope_params.len() + 1 + i))
        .collect();

    let sql = format!(
        "SELECT mf.folder_id AS folder_id, t.account_id, COUNT(*) AS unread_count FROM messages m
         INNER JOIN message_folders mf ON mf.account_id = m.account_id AND mf.message_id = m.id
         INNER JOIN threads t ON t.account_id = m.account_id AND t.id = m.thread_id
         WHERE {scope_clause}
           AND (m.is_read = 0 OR mf.folder_id IN ({TOTAL_COUNT_FOLDER_IDS}))
           AND t.namespace_kind IS NULL AND t.is_chat_thread = 0
           AND mf.folder_id IN ({})
         GROUP BY mf.folder_id, t.account_id",
        placeholders.join(", ")
    );

    let mut all_params: Vec<Box<dyn rusqlite::types::ToSql>> = scope_params;
    for id in SYSTEM_FOLDER_IDS {
        all_params.push(Box::new((*id).to_owned()));
    }
    let param_refs: Vec<&dyn rusqlite::types::ToSql> =
        all_params.iter().map(AsRef::as_ref).collect();

    let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
    stmt.query_map(param_refs.as_slice(), FolderAccountUnreadCount::from_row)
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())
}

/// Flag-based virtual folder unread counts grouped by account.
fn get_flag_folder_unread_by_account(
    conn: &ReadConn<'_>,
    scope: &AccountScope,
    folder_id: &str,
) -> Result<Vec<FolderAccountUnreadCount>, String> {
    let (scope_clause, scope_params) = account_scope_clause(scope, 1);
    let flag_col = flag_column(folder_id);

    let sql = format!(
        "SELECT t.account_id, COUNT(*) AS unread_count FROM threads t
         WHERE {scope_clause} AND t.is_read = 0 AND t.{flag_col} = 1
           AND t.namespace_kind IS NULL AND t.is_chat_thread = 0
         GROUP BY t.account_id"
    );

    let param_refs: Vec<&dyn rusqlite::types::ToSql> =
        scope_params.iter().map(AsRef::as_ref).collect();

    let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
    stmt.query_map(param_refs.as_slice(), |row| {
        Ok(FolderAccountUnreadCount {
            folder_id: folder_id.to_owned(),
            account_id: row.get("account_id")?,
            unread_count: UniversalUnreadCount::from_synced_folder_count(row.get("unread_count")?),
        })
    })
    .map_err(|e| e.to_string())?
    .collect::<Result<Vec<_>, _>>()
    .map_err(|e| e.to_string())
}

/// Virtual All Mail unread counts grouped by account.
fn get_all_mail_unread_by_account(
    conn: &ReadConn<'_>,
    scope: &AccountScope,
) -> Result<Vec<FolderAccountUnreadCount>, String> {
    let (scope_clause, scope_params) = account_scope_clause(scope, 1);
    let sql = format!(
        "SELECT t.account_id, COUNT(*) AS unread_count FROM threads t
         WHERE {scope_clause} AND t.is_read = 0
           AND t.namespace_kind IS NULL AND t.is_chat_thread = 0
         GROUP BY t.account_id"
    );
    let param_refs: Vec<&dyn rusqlite::types::ToSql> =
        scope_params.iter().map(AsRef::as_ref).collect();
    let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
    stmt.query_map(param_refs.as_slice(), |row| {
        Ok(FolderAccountUnreadCount {
            folder_id: "all-mail".to_owned(),
            account_id: row.get("account_id")?,
            unread_count: UniversalUnreadCount::from_synced_folder_count(row.get("unread_count")?),
        })
    })
    .map_err(|e| e.to_string())?
    .collect::<Result<Vec<_>, _>>()
    .map_err(|e| e.to_string())
}

/// Threads where `is_starred = 1`, scoped by `AccountScope`.
#[cfg_attr(feature = "hotpath", hotpath::measure)]
pub fn get_starred_threads(
    conn: &ReadConn<'_>,
    scope: &AccountScope,
    limit: Option<i64>,
    offset: Option<i64>,
) -> Result<Vec<DbThread>, String> {
    get_flag_threads(conn, scope, "is_starred", limit, offset)
}

/// Threads where `is_snoozed = 1`, scoped by `AccountScope`.
#[cfg_attr(feature = "hotpath", hotpath::measure)]
pub fn get_snoozed_threads(
    conn: &ReadConn<'_>,
    scope: &AccountScope,
    limit: Option<i64>,
    offset: Option<i64>,
) -> Result<Vec<DbThread>, String> {
    get_flag_threads(conn, scope, "is_snoozed", limit, offset)
}

/// Complete Drafts view membership for the sidebar list.
///
/// Server-synced drafts have real thread rows. Local-only drafts live in
/// `local_drafts` until sync/send promotes them. This public entry point is the
/// only external Drafts-list query, so the list and sidebar count answer the
/// same membership question.
///
/// `limit` and `offset` apply to each subset before merging. Callers that pass
/// small page sizes must merge and re-sort the returned parts before display.
#[derive(Debug, Clone)]
pub struct DraftsView {
    synced_threads: Vec<DbThread>,
    local_drafts: Vec<LocalDraftSummary>,
}

impl DraftsView {
    pub fn into_parts(self) -> (Vec<DbThread>, Vec<LocalDraftSummary>) {
        (self.synced_threads, self.local_drafts)
    }
}

#[cfg_attr(feature = "hotpath", hotpath::measure)]
pub fn get_drafts_view(
    conn: &ReadConn<'_>,
    scope: &AccountScope,
    limit: Option<i64>,
    offset: Option<i64>,
) -> Result<DraftsView, String> {
    Ok(DraftsView {
        synced_threads: get_draft_threads_synced(conn, scope, limit, offset)?,
        local_drafts: get_local_draft_summaries(conn, scope, limit, offset)?,
    })
}

/// Server-synced draft threads only. Kept crate-private so external callers
/// cannot silently undercount Drafts by skipping local-only rows.
#[cfg_attr(feature = "hotpath", hotpath::measure)]
pub(crate) fn get_draft_threads_synced(
    conn: &ReadConn<'_>,
    scope: &AccountScope,
    limit: Option<i64>,
    offset: Option<i64>,
) -> Result<Vec<DbThread>, String> {
    let lim = limit.unwrap_or(50);
    let off = offset.unwrap_or(0);

    let (scope_clause, scope_params) = account_scope_clause(scope, 1);
    let next_idx = scope_params.len() + 1;

    let sql = format!(
        "SELECT {FOLDER_THREAD_COLUMNS} FROM threads t
         INNER JOIN thread_folders tf ON tf.account_id = t.account_id AND tf.thread_id = t.id
         LEFT JOIN ({folder_latest}
         ) fm ON fm.account_id = t.account_id AND fm.thread_id = t.id
         LEFT JOIN ({LATEST_MESSAGE_SUBQUERY}
         ) m ON m.account_id = t.account_id AND m.thread_id = t.id
         WHERE {scope_clause} AND tf.folder_id = ?{next_idx}
           AND t.namespace_kind IS NULL AND t.is_chat_thread = 0
         GROUP BY t.account_id, t.id
         ORDER BY last_message_at DESC
         LIMIT ?{limit_idx} OFFSET ?{offset_idx}",
        folder_latest = folder_latest_message_subquery(next_idx),
        limit_idx = next_idx + 1,
        offset_idx = next_idx + 2,
    );
    execute_thread_query_with_folder(conn, &sql, scope_params, "DRAFT", lim, off)
}

/// Shared implementation for flag-based thread queries (`is_starred`, `is_snoozed`).
fn get_flag_threads(
    conn: &ReadConn<'_>,
    scope: &AccountScope,
    flag_col: &str,
    limit: Option<i64>,
    offset: Option<i64>,
) -> Result<Vec<DbThread>, String> {
    let lim = limit.unwrap_or(50);
    let off = offset.unwrap_or(0);

    let (scope_clause, scope_params) = account_scope_clause(scope, 1);
    let next_idx = scope_params.len() + 1;

    let sql = format!(
        "SELECT t.*, m.from_name, m.from_address FROM threads t
         LEFT JOIN ({LATEST_MESSAGE_SUBQUERY}
         ) m ON m.account_id = t.account_id AND m.thread_id = t.id
         WHERE {scope_clause} AND t.{flag_col} = 1
           AND t.namespace_kind IS NULL AND t.is_chat_thread = 0
         ORDER BY t.last_message_at DESC
         LIMIT ?{next_idx} OFFSET ?{offset_idx}",
        offset_idx = next_idx + 1,
    );
    execute_thread_query_no_label(conn, &sql, scope_params, lim, off)
}

/// Map a virtual folder ID to the corresponding boolean column on `threads`.
fn flag_column(folder_id: &str) -> &'static str {
    match folder_id {
        "STARRED" => "is_starred",
        "SNOOZED" => "is_snoozed",
        _ => "is_starred", // fallback, shouldn't be reached
    }
}

/// Total count of all drafts (server-synced thread drafts + local-only
/// drafts), scoped by `AccountScope`.
///
/// Not used by the sidebar pill, which counts synced drafts only. This
/// helper exists for callers that want the total (pane headers,
/// compose-pane indicators). Rationale: `reference/glossary/drafts.md`
/// § "Count semantics."
pub fn get_draft_count_with_local(
    conn: &ReadConn<'_>,
    scope: &AccountScope,
) -> Result<DraftTotalCount, String> {
    // Count server-synced drafts (threads with DRAFT label)
    let synced = get_thread_count_scoped(conn, scope, Some("DRAFT"))?;

    // Count local-only drafts (pending or new, not yet synced to a thread)
    let local = count_local_drafts(conn, scope)?;

    Ok(DraftTotalCount::from_synced_and_local_count(synced + local))
}

/// Local draft summary for display in the thread list.
///
/// These fields mirror the subset of `DbThread` that the app layer uses
/// to build a unified drafts list. Local-only drafts don't have real threads,
/// so most fields default to sensible values.
#[derive(Debug, Clone)]
pub struct LocalDraftSummary {
    pub id: String,
    pub account_id: String,
    pub subject: Option<String>,
    pub snippet: Option<String>,
    pub updated_at: i64,
    pub from_email: Option<String>,
    pub to_addresses: Option<String>,
}

/// Fetch local-only drafts (not yet synced) as summaries, scoped by `AccountScope`.
///
/// Returns drafts from `local_drafts` where `sync_status != 'synced'`,
/// ordered by `updated_at DESC`. These are combined with server-synced
/// draft threads by the app layer to produce a unified drafts view.
pub(crate) fn get_local_draft_summaries(
    conn: &ReadConn<'_>,
    scope: &AccountScope,
    limit: Option<i64>,
    offset: Option<i64>,
) -> Result<Vec<LocalDraftSummary>, String> {
    let lim = limit.unwrap_or(50);
    let off = offset.unwrap_or(0);

    let (scope_clause, scope_params) = account_scope_clause(scope, 1);
    let clause = scope_clause.replace("t.account_id", "account_id");
    let next_idx = scope_params.len() + 1;

    let sql = format!(
        "SELECT id, account_id, subject, body_html, updated_at, from_email, to_addresses
         FROM local_drafts
         WHERE {clause}
           AND sync_status != 'trashed'
           AND (
               sync_status != 'synced'
               OR remote_draft_id IS NULL
               OR NOT EXISTS (
                   SELECT 1 FROM messages m
                   WHERE m.account_id = local_drafts.account_id
                     AND m.id = local_drafts.remote_draft_id
               )
           )
         ORDER BY updated_at DESC
         LIMIT ?{next_idx} OFFSET ?{offset_idx}",
        offset_idx = next_idx + 1,
    );

    let mut all_params: Vec<Box<dyn rusqlite::types::ToSql>> = scope_params;
    all_params.push(Box::new(lim));
    all_params.push(Box::new(off));

    let param_refs: Vec<&dyn rusqlite::types::ToSql> =
        all_params.iter().map(AsRef::as_ref).collect();

    let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
    stmt.query_map(param_refs.as_slice(), |row| {
        let body_html: Option<String> = row.get("body_html")?;
        let snippet = body_html.map(|html| {
            // Strip HTML tags for a simple snippet
            let text = html
                .replace("<br>", " ")
                .replace("<br/>", " ")
                .replace("<br />", " ")
                .replace("&nbsp;", " ");
            let mut result = String::new();
            let mut in_tag = false;
            for ch in text.chars() {
                if ch == '<' {
                    in_tag = true;
                } else if ch == '>' {
                    in_tag = false;
                } else if !in_tag {
                    result.push(ch);
                }
            }
            let trimmed: String = result.split_whitespace().collect::<Vec<_>>().join(" ");
            if trimmed.chars().count() > 200 {
                format!("{}...", trimmed.chars().take(197).collect::<String>())
            } else {
                trimmed
            }
        });
        Ok(LocalDraftSummary {
            id: row.get("id")?,
            account_id: row.get("account_id")?,
            subject: row.get("subject")?,
            snippet,
            updated_at: row.get("updated_at")?,
            from_email: row.get("from_email")?,
            to_addresses: row.get("to_addresses")?,
        })
    })
    .map_err(|e| e.to_string())?
    .collect::<Result<Vec<_>, _>>()
    .map_err(|e| e.to_string())
}

/// Threads belonging to a specific shared mailbox.
///
/// Uses a CTE to pre-filter thread IDs by `shared_mailbox_id`, then scopes
/// the latest-message subquery to only those threads (avoiding a full scan
/// of the messages table).
/// Shared-mailbox threads filtered by a real `folders.id` value.
///
/// Virtual destinations (Starred / Snoozed / All Mail) must NOT pass
/// through here - their backing is a boolean column on `threads`, not a
/// `thread_folders` row. Use [`get_threads_for_shared_mailbox_starred`],
/// [`get_threads_for_shared_mailbox_snoozed`], or
/// [`get_threads_for_shared_mailbox_all`] respectively. The caller-side
/// dispatch lives in `crates/app/src/helpers.rs` and is type-routed
/// from `SidebarSelection` so a virtual id cannot land here by mistake.
#[cfg_attr(feature = "hotpath", hotpath::measure)]
pub fn get_threads_for_shared_mailbox(
    conn: &ReadConn<'_>,
    account_id: &str,
    mailbox_id: &str,
    label_id: Option<&str>,
    limit: Option<i64>,
) -> Result<Vec<DbThread>, String> {
    let lim = limit.unwrap_or(200);

    let sql = if label_id.is_some() {
        "WITH mb_threads AS (
               SELECT id FROM threads
               WHERE account_id = ?1 AND namespace_kind = 'shared' AND namespace_id = ?2
             )
             SELECT t.*, m.from_name, m.from_address FROM threads t
             INNER JOIN thread_folders tf
               ON tf.account_id = t.account_id AND tf.thread_id = t.id
             LEFT JOIN (
               SELECT id, account_id, thread_id, from_name, from_address FROM (
                 SELECT id, account_id, thread_id, from_name, from_address,
                        ROW_NUMBER() OVER (
                          PARTITION BY account_id, thread_id
                          ORDER BY date DESC, id DESC
                        ) AS rn
                 FROM messages
                 WHERE account_id = ?1 AND thread_id IN (SELECT id FROM mb_threads)
               ) WHERE rn = 1
             ) m ON m.account_id = t.account_id AND m.thread_id = t.id
             WHERE t.account_id = ?1 AND t.namespace_kind = 'shared' AND t.namespace_id = ?2
               AND t.is_chat_thread = 0
               AND tf.folder_id = ?3
             GROUP BY t.account_id, t.id
             ORDER BY (t.is_pinned = 1 AND tf.folder_id = 'INBOX') DESC, t.last_message_at DESC
             LIMIT ?4"
    } else {
        "WITH mb_threads AS (
               SELECT id FROM threads
               WHERE account_id = ?1 AND namespace_kind = 'shared' AND namespace_id = ?2
             )
             SELECT t.*, m.from_name, m.from_address FROM threads t
             LEFT JOIN (
               SELECT id, account_id, thread_id, from_name, from_address FROM (
                 SELECT id, account_id, thread_id, from_name, from_address,
                        ROW_NUMBER() OVER (
                          PARTITION BY account_id, thread_id
                          ORDER BY date DESC, id DESC
                        ) AS rn
                 FROM messages
                 WHERE account_id = ?1 AND thread_id IN (SELECT id FROM mb_threads)
               ) WHERE rn = 1
             ) m ON m.account_id = t.account_id AND m.thread_id = t.id
             WHERE t.account_id = ?1 AND t.namespace_kind = 'shared' AND t.namespace_id = ?2
               AND t.is_chat_thread = 0
             ORDER BY t.last_message_at DESC
             LIMIT ?3"
    };

    let mut stmt = conn.prepare(sql).map_err(|e| e.to_string())?;

    if label_id.is_some() {
        stmt.query_map(
            rusqlite::params![account_id, mailbox_id, label_id, lim],
            DbThread::from_row,
        )
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())
    } else {
        stmt.query_map(
            rusqlite::params![account_id, mailbox_id, lim],
            DbThread::from_row,
        )
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())
    }
}

/// Shared-mailbox starred threads. Backed by `threads.is_starred`,
/// not a `thread_folders` row - same virtual-folder semantics as
/// personal-account starred.
#[cfg_attr(feature = "hotpath", hotpath::measure)]
pub fn get_threads_for_shared_mailbox_starred(
    conn: &ReadConn<'_>,
    account_id: &str,
    mailbox_id: &str,
    limit: Option<i64>,
) -> Result<Vec<DbThread>, String> {
    shared_mailbox_threads_by_flag(conn, account_id, mailbox_id, "is_starred", limit)
}

/// Shared-mailbox snoozed threads. Backed by `threads.is_snoozed`.
#[cfg_attr(feature = "hotpath", hotpath::measure)]
pub fn get_threads_for_shared_mailbox_snoozed(
    conn: &ReadConn<'_>,
    account_id: &str,
    mailbox_id: &str,
    limit: Option<i64>,
) -> Result<Vec<DbThread>, String> {
    shared_mailbox_threads_by_flag(conn, account_id, mailbox_id, "is_snoozed", limit)
}

/// Shared internal for the boolean-column virtuals above. `flag_col`
/// is statically chosen by the public entry points, so SQL injection
/// is structurally impossible.
fn shared_mailbox_threads_by_flag(
    conn: &ReadConn<'_>,
    account_id: &str,
    mailbox_id: &str,
    flag_col: &'static str,
    limit: Option<i64>,
) -> Result<Vec<DbThread>, String> {
    let lim = limit.unwrap_or(200);
    let sql = format!(
        "WITH mb_threads AS (
           SELECT id FROM threads
           WHERE account_id = ?1 AND namespace_kind = 'shared' AND namespace_id = ?2
         )
         SELECT t.*, m.from_name, m.from_address FROM threads t
         LEFT JOIN (
           SELECT id, account_id, thread_id, from_name, from_address FROM (
             SELECT id, account_id, thread_id, from_name, from_address,
                    ROW_NUMBER() OVER (
                      PARTITION BY account_id, thread_id
                      ORDER BY date DESC, id DESC
                    ) AS rn
             FROM messages
             WHERE account_id = ?1 AND thread_id IN (SELECT id FROM mb_threads)
           ) WHERE rn = 1
         ) m ON m.account_id = t.account_id AND m.thread_id = t.id
         WHERE t.account_id = ?1 AND t.namespace_kind = 'shared' AND t.namespace_id = ?2
           AND t.is_chat_thread = 0
           AND t.{flag_col} = 1
         ORDER BY t.last_message_at DESC
         LIMIT ?3"
    );
    let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
    stmt.query_map(
        rusqlite::params![account_id, mailbox_id, lim],
        DbThread::from_row,
    )
    .map_err(|e| e.to_string())?
    .collect::<Result<Vec<_>, _>>()
    .map_err(|e| e.to_string())
}

/// Shared-mailbox threads that render a user-created label group.
#[cfg_attr(feature = "hotpath", hotpath::measure)]
pub fn get_threads_for_shared_mailbox_label_group(
    conn: &ReadConn<'_>,
    account_id: &str,
    mailbox_id: &str,
    group_id: i64,
    limit: Option<i64>,
) -> Result<Vec<DbThread>, String> {
    let lim = limit.unwrap_or(200);
    let group_fragment =
        super::user_visible_label_group_rendered_fragment("t.account_id", "t.id", "lg.id = ?3");
    let sql = format!(
        "WITH mb_threads AS (
           SELECT id FROM threads
           WHERE account_id = ?1 AND namespace_kind = 'shared' AND namespace_id = ?2
         )
         SELECT t.*, m.from_name, m.from_address FROM threads t
         LEFT JOIN (
           SELECT id, account_id, thread_id, from_name, from_address FROM (
             SELECT id, account_id, thread_id, from_name, from_address,
                    ROW_NUMBER() OVER (
                      PARTITION BY account_id, thread_id
                      ORDER BY date DESC, id DESC
                    ) AS rn
             FROM messages
             WHERE account_id = ?1 AND thread_id IN (SELECT id FROM mb_threads)
           ) WHERE rn = 1
         ) m ON m.account_id = t.account_id AND m.thread_id = t.id
         WHERE t.account_id = ?1
           AND t.namespace_kind = 'shared' AND t.namespace_id = ?2
           AND t.is_chat_thread = 0
           AND {group_fragment}
         ORDER BY t.last_message_at DESC
         LIMIT ?4"
    );
    let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
    stmt.query_map(
        rusqlite::params![account_id, mailbox_id, group_id, lim],
        DbThread::from_row,
    )
    .map_err(|e| e.to_string())?
    .collect::<Result<Vec<_>, _>>()
    .map_err(|e| e.to_string())
}

/// Count local drafts that don't yet have a server-synced thread.
fn count_local_drafts(conn: &ReadConn<'_>, scope: &AccountScope) -> Result<i64, String> {
    let (scope_clause, scope_params) = account_scope_clause(scope, 1);
    // Rewrite "t.account_id" references to just "account_id" for local_drafts table
    let clause = scope_clause.replace("t.account_id", "account_id");

    let sql = format!(
        "SELECT COUNT(*) AS cnt FROM local_drafts \
         WHERE {clause} \
           AND sync_status != 'trashed' \
           AND ( \
               sync_status != 'synced' \
               OR remote_draft_id IS NULL \
               OR NOT EXISTS ( \
                   SELECT 1 FROM messages m \
                   WHERE m.account_id = local_drafts.account_id \
                     AND m.id = local_drafts.remote_draft_id \
               ) \
           )"
    );

    let param_refs: Vec<&dyn rusqlite::types::ToSql> =
        scope_params.iter().map(AsRef::as_ref).collect();

    conn.query_row(&sql, param_refs.as_slice(), |row| row.get::<_, i64>("cnt"))
        .map_err(|e| e.to_string())
}

/// Threads belonging to one non-personal namespace (a shared mailbox or a
/// public folder).
///
/// Public-folder items are ordinary threads after B12 - there is no
/// pseudo-thread table - so the same family serves both namespaces.
#[cfg_attr(feature = "hotpath", hotpath::measure)]
pub fn get_threads_for_namespace(
    conn: &ReadConn<'_>,
    account_id: &str,
    kind: NamespaceKind,
    namespace_id: &str,
    limit: Option<i64>,
) -> Result<Vec<DbThread>, String> {
    let namespace_kind = match kind {
        NamespaceKind::Personal => return Ok(Vec::new()),
        NamespaceKind::Shared => "shared",
        NamespaceKind::Public => "public",
    };
    let lim = limit.unwrap_or(200);
    let mut stmt = conn
        .prepare(&format!(
            "SELECT t.*, m.from_name, m.from_address FROM threads t
             LEFT JOIN ({LATEST_MESSAGE_SUBQUERY}) m
               ON m.account_id = t.account_id AND m.thread_id = t.id
             WHERE t.account_id = ?1 AND t.namespace_kind = ?2 AND t.namespace_id = ?3
               AND t.is_chat_thread = 0
             ORDER BY t.last_message_at DESC
             LIMIT ?4",
        ))
        .map_err(|e| e.to_string())?;
    stmt.query_map(
        rusqlite::params![account_id, namespace_kind, namespace_id, lim],
        DbThread::from_row,
    )
    .map_err(|e| e.to_string())?
    .collect::<Result<Vec<_>, _>>()
    .map_err(|e| e.to_string())
}

#[cfg(test)]
mod draft_visibility_tests {
    use super::{AccountScope, count_local_drafts, get_local_draft_summaries};

    #[test]
    fn trashed_draft_does_not_return_when_graph_replaces_the_message_id() {
        let db = rusqlite::Connection::open_in_memory().expect("db");
        db.execute_batch("CREATE TABLE messages(account_id TEXT, id TEXT);
            CREATE TABLE local_drafts(id TEXT, account_id TEXT, subject TEXT, body_html TEXT,
                updated_at INTEGER, from_email TEXT, to_addresses TEXT, remote_draft_id TEXT, sync_status TEXT);
            INSERT INTO messages VALUES ('a','new-id');
            INSERT INTO local_drafts(id,account_id,updated_at,remote_draft_id,sync_status) VALUES
                ('deleted','a',5,'old-id','trashed'), ('waiting','b',4,'old-id','synced'),
                ('local','a',3,NULL,'pending');").expect("fixture");
        let read = crate::db::ReadConn::from_raw(&db);
        let rows = get_local_draft_summaries(&read, &AccountScope::All, None, None).expect("list");
        assert_eq!(
            rows.iter().map(|row| row.id.as_str()).collect::<Vec<_>>(),
            ["waiting", "local"]
        );
        assert_eq!(
            count_local_drafts(&read, &AccountScope::All).expect("count"),
            2
        );
    }
}
