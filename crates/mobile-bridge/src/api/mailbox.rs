//! The accounts, their folders and the conversations in them, read straight from the device's Courly
//! database with the desktop's own queries. The engine writes the
//! database; these reads open their own connection, which SQLite's WAL
//! mode lets run alongside the engine's writes.

use std::path::Path;

use db_read::db::ReadConn;
use db_read::db::queries_extra::{
    get_all_accounts_sync, get_outbox_message_count, get_snoozed_threads, get_starred_threads,
    get_threads_scoped, get_unread_counts_by_folder, get_unread_counts_by_folder_and_account,
};
use db_read::db::types::{AccountScope, DbThread};

/// One account as the phone lists it.
pub struct AccountSummary {
    pub can_send: bool,
    pub id: String,
    pub email: String,
    /// The name the user gave the account, else its domain.
    pub name: String,
    /// The account's colour, as `#rrggbb`, when it has one.
    pub color: Option<String>,
}

/// A system folder the phone can open.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MailFolder {
    Inbox,
    Outbox,
    Sent,
    Drafts,
    Archive,
    Starred,
    Snoozed,
    Trash,
    Spam,
    AllMail,
}

impl MailFolder {
    const ALL: [Self; 10] = [
        Self::Inbox,
        Self::Outbox,
        Self::Sent,
        Self::Drafts,
        Self::Archive,
        Self::Starred,
        Self::Snoozed,
        Self::Trash,
        Self::Spam,
        Self::AllMail,
    ];

    /// The folder's id in the database, the same on every provider.
    fn id(self) -> &'static str {
        match self {
            Self::Inbox => "INBOX",
            Self::Outbox => "OUTBOX",
            Self::Sent => "SENT",
            Self::Drafts => "DRAFT",
            Self::Archive => "archive",
            Self::Starred => "STARRED",
            Self::Snoozed => "SNOOZED",
            Self::Trash => "TRASH",
            Self::Spam => "SPAM",
            Self::AllMail => "all-mail",
        }
    }
}

/// A server folder id is unique only within its account.
pub struct AccountFolder {
    pub account_id: String,
    pub id: String,
    pub parent_id: Option<String>,
    pub name: String,
    pub unread: u32,
}

pub fn account_folders(data_dir: String) -> Result<Vec<AccountFolder>, String> {
    let conn = open(&data_dir)?;
    let mut statement = conn
        .prepare(
            "SELECT f.account_id, f.id, f.parent_id, f.name,
            (SELECT COUNT(*) FROM thread_folders tf JOIN threads t
                ON t.account_id = tf.account_id AND t.id = tf.thread_id
             WHERE tf.account_id=f.account_id AND tf.folder_id=f.id
                AND t.is_read=0 AND t.namespace_kind IS NULL AND t.is_chat_thread=0)
         FROM folders f WHERE f.visible=1 AND COALESCE(f.right_read,1)=1
         ORDER BY f.account_id, f.sort_order, f.name COLLATE NOCASE",
        )
        .map_err(|error| error.to_string())?;
    let rows = statement
        .query_map([], |row| {
            Ok(AccountFolder {
                account_id: row.get(0)?,
                id: row.get(1)?,
                parent_id: row.get(2)?,
                name: row.get(3)?,
                unread: row.get(4)?,
            })
        })
        .map_err(|error| error.to_string())?;
    let mut folders = Vec::new();
    for row in rows {
        let folder = row.map_err(|error| error.to_string())?;
        if !MailFolder::ALL
            .iter()
            .any(|system| system.id() == folder.id)
            && !types::outbox::is_outbox_name(&folder.name)
            && !db_read::db::folder_roles::is_message_state_label_id(&folder.id)
        {
            folders.push(folder);
        }
    }
    Ok(folders)
}

/// Counts for the sidebar, including the total number of pending messages.
pub struct FolderUnread {
    /// The account the folder belongs to, or `None` for the inbox of every
    /// account together.
    pub account_id: Option<String>,
    pub folder: MailFolder,
    pub unread: u32,
}

/// One conversation as a folder's list shows it.
pub struct ThreadSummary {
    pub is_replied: bool,
    pub matched_message_id: Option<String>,
    pub id: String,
    pub account_id: String,
    pub subject: String,
    pub snippet: String,
    /// The latest sender's name, else their address.
    pub sender: String,
    pub sender_address: Option<String>,
    /// When the latest message arrived, in milliseconds since the epoch.
    pub date_ms: Option<i64>,
    pub is_read: bool,
    pub has_attachments: bool,
    pub is_pinned: bool,
}

fn open(data_dir: &str) -> Result<rusqlite::Connection, String> {
    rusqlite::Connection::open_with_flags(
        Path::new(data_dir).join(db::db::DB_FILE_NAME),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|e| format!("open database: {e}"))
}

/// Every account on the device, in the order the user set.
pub fn list_accounts(data_dir: String) -> Result<Vec<AccountSummary>, String> {
    let conn = open(&data_dir)?;
    let accounts = get_all_accounts_sync(&ReadConn::from_raw(&conn))?;
    Ok(accounts
        .into_iter()
        .map(|account| AccountSummary {
            can_send: account.is_active == 1 && account.is_deleting == 0,
            name: account
                .account_name
                .filter(|name| !name.trim().is_empty())
                .unwrap_or_else(|| {
                    account
                        .email
                        .split('@')
                        .nth(1)
                        .unwrap_or(&account.email)
                        .to_owned()
                }),
            id: account.id,
            email: account.email,
            color: account.account_color,
        })
        .collect())
}

/// The unread count of every folder that has unread mail: each account's
/// folders, and the inbox of every account together, which is wider than
/// the sum of the inboxes (it also takes mail filed in custom folders).
pub fn unread_counts(data_dir: String) -> Result<Vec<FolderUnread>, String> {
    let conn = open(&data_dir)?;
    let conn = ReadConn::from_raw(&conn);
    let folder_of = |id: &str| MailFolder::ALL.into_iter().find(|folder| folder.id() == id);
    let unread_of = |count: i64| u32::try_from(count).unwrap_or(u32::MAX);
    let mut counts: Vec<FolderUnread> =
        get_unread_counts_by_folder_and_account(&conn, &AccountScope::All)?
            .into_iter()
            .filter_map(|count| {
                Some(FolderUnread {
                    folder: folder_of(&count.folder_id)?,
                    account_id: Some(count.account_id),
                    unread: unread_of(count.unread_count.as_i64()),
                })
            })
            .collect();
    for count in get_unread_counts_by_folder(&conn, &AccountScope::All)? {
        if let Some(folder) = folder_of(&count.folder_id) {
            counts.push(FolderUnread {
                folder,
                account_id: None,
                unread: unread_of(count.unread_count.as_i64()),
            });
        }
    }
    for account_id in std::iter::once(None).chain(
        get_all_accounts_sync(&conn)?
            .into_iter()
            .map(|account| Some(account.id)),
    ) {
        let scope = account_id
            .clone()
            .map_or(AccountScope::All, AccountScope::Single);
        if let Some(total) = get_outbox_message_count(&conn, &scope)? {
            counts.push(FolderUnread {
                folder: MailFolder::Outbox,
                account_id,
                unread: unread_of(total),
            });
        }
    }
    counts.retain(|count| count.unread > 0);
    Ok(counts)
}

/// Only identities that actually sent mail in the selected scope.
pub fn sender_suggestions(
    data_dir: String,
    account_id: Option<String>,
    query: String,
) -> Result<Vec<String>, String> {
    let prefix = query.trim().to_ascii_lowercase();
    if prefix.is_empty() || prefix.len() > 320 || prefix.contains(char::is_whitespace) {
        return Ok(Vec::new());
    }
    let conn = open(&data_dir)?;
    let mut statement = conn
        .prepare(
            "SELECT lower(trim(m.from_address)) AS address FROM messages m
         JOIN threads t ON t.account_id=m.account_id AND t.id=m.thread_id
         WHERE (?1 IS NULL OR m.account_id=?1) AND t.namespace_kind IS NULL AND t.is_chat_thread=0
           AND instr(lower(trim(m.from_address)),?2)=1 AND instr(m.from_address,'@')>1
         GROUP BY lower(trim(m.from_address)) ORDER BY max(m.date) DESC, address LIMIT 5",
        )
        .map_err(|error| error.to_string())?;
    let rows = statement
        .query_map(rusqlite::params![account_id, prefix], |row| {
            row.get::<_, String>(0)
        })
        .map_err(|error| error.to_string())?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())
}

pub fn mail_from_sender(
    data_dir: String,
    account_id: Option<String>,
    sender: String,
    limit: u32,
) -> Result<Vec<ThreadSummary>, String> {
    let conn = open(&data_dir)?;
    let mut statement = conn.prepare(
        "SELECT t.id,t.account_id,coalesce(m.subject,t.subject,''),coalesce(m.snippet,''),m.date,
           t.is_read,t.has_attachments,t.is_pinned,m.from_address,m.id, m.is_replied OR EXISTS(
                SELECT 1 FROM messages r JOIN message_folders f
                ON f.account_id=r.account_id AND f.message_id=r.id AND f.folder_id='SENT'
                WHERE r.account_id=m.account_id AND r.thread_id=m.thread_id
                AND r.date>=m.date AND r.id<>m.id
                AND trim(r.in_reply_to_header,' <>')=nullif(trim(m.message_id_header,' <>'),'')
            )
         FROM messages m JOIN threads t ON t.account_id=m.account_id AND t.id=m.thread_id
         WHERE (?1 IS NULL OR m.account_id=?1) AND t.namespace_kind IS NULL AND t.is_chat_thread=0
           AND trim(m.from_address)=?2 COLLATE NOCASE
         ORDER BY m.date DESC,m.account_id,m.id LIMIT ?3"
    ).map_err(|error| error.to_string())?;
    let rows = statement
        .query_map(rusqlite::params![account_id, sender.trim(), limit], |row| {
            Ok(ThreadSummary {
                id: row.get(0)?,
                account_id: row.get(1)?,
                subject: row.get(2)?,
                snippet: row.get(3)?,
                date_ms: row.get(4)?,
                is_read: row.get(5)?,
                has_attachments: row.get(6)?,
                is_pinned: row.get(7)?,
                sender: row.get(8)?,
                matched_message_id: row.get(9)?,
                sender_address: row.get(8)?,
                is_replied: row.get(10)?,
            })
        })
        .map_err(|error| error.to_string())?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())
}

/// Search all locally synchronized conversations, independently of inbox pagination.
pub fn search_mail(
    data_dir: String,
    account_id: Option<String>,
    query: String,
    limit: u32,
) -> Result<Vec<ThreadSummary>, String> {
    let conn = open(&data_dir)?;
    let term = query.trim();
    if term.is_empty() {
        return Ok(Vec::new());
    }
    // The service opens its index before boot.ready. Standalone database
    // readers (including imported, unindexed archives) have no service.
    let directory = Path::new(&data_dir);
    let index_dir = rtsk::search::active_search_index_dir(directory);
    if index_dir
        .join("meta.json")
        .try_exists()
        .map_err(|e| e.to_string())?
    {
        return indexed_search(&conn, directory, index_dir, account_id, term, limit);
    }
    // Short prefixes and incomplete email addresses must not match quoted
    // addresses, signatures or attachment extensions buried in previews.
    let address = term.contains('@');
    let short = term.chars().count() <= 2;
    let escaped = term
        .replace('!', "!!")
        .replace('%', "!%")
        .replace('_', "!_");
    let pattern = if short || address {
        format!("{escaped}%")
    } else {
        format!("%{escaped}%")
    };
    let word = format!("% {escaped}%");
    let mut statement = conn
        .prepare(
            "SELECT t.id, t.account_id,
                COALESCE(m.subject, t.subject),
                CASE WHEN m.rowid IS NULL THEN t.snippet ELSE m.snippet END,
                COALESCE(m.date, t.last_message_at), t.is_read, t.has_attachments, t.is_pinned,
                CASE WHEN m.from_address LIKE ?2 ESCAPE '!' THEN m.from_address
                     ELSE COALESCE(NULLIF(m.from_name, ''), m.from_address) END, m.id, m.from_address
             FROM threads t
             LEFT JOIN messages m ON m.rowid = (
                SELECT candidate.rowid FROM messages candidate
                WHERE candidate.account_id=t.account_id AND candidate.thread_id=t.id
                  AND (candidate.from_address LIKE ?2 ESCAPE '!'
                    OR (NOT ?4 AND (candidate.from_name LIKE ?2 ESCAPE '!'
                        OR (NOT ?5 AND COALESCE(candidate.subject,t.subject) LIKE ?2 ESCAPE '!')
                        OR (?5 AND (candidate.from_name LIKE ?6 ESCAPE '!'
                            OR instr(' ' || lower(COALESCE(candidate.subject,t.subject)) || ' ', ' ' || lower(?7) || ' ') > 0))
                        OR (NOT ?5 AND candidate.snippet LIKE ?2 ESCAPE '!'))))
                ORDER BY candidate.date DESC LIMIT 1
             )
             WHERE (?1 IS NULL OR t.account_id=?1) AND t.namespace_kind IS NULL AND t.is_chat_thread=0
               AND (m.rowid IS NOT NULL OR (NOT ?4 AND NOT ?5
                   AND (t.subject LIKE ?2 ESCAPE '!' OR t.snippet LIKE ?2 ESCAPE '!')
                   AND NOT EXISTS (SELECT 1 FROM messages x WHERE x.account_id=t.account_id AND x.thread_id=t.id)))
             ORDER BY COALESCE(m.date, t.last_message_at) DESC, t.account_id, t.id LIMIT ?3",
        )
        .map_err(|error| error.to_string())?;
    let rows = statement
        .query_map(
            rusqlite::params![account_id, pattern, limit, address, short, word, term],
            |row| {
                Ok(ThreadSummary {
                    is_replied: false,
                    matched_message_id: row.get(9)?,
                    sender_address: row.get(10)?,
                    id: row.get(0)?,
                    account_id: row.get(1)?,
                    subject: row.get::<_, Option<String>>(2)?.unwrap_or_default(),
                    snippet: row.get::<_, Option<String>>(3)?.unwrap_or_default(),
                    date_ms: row.get(4)?,
                    is_read: row.get(5)?,
                    has_attachments: row.get(6)?,
                    is_pinned: row.get(7)?,
                    sender: row.get::<_, Option<String>>(8)?.unwrap_or_default(),
                })
            },
        )
        .map_err(|error| error.to_string())?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())
}

fn indexed_search(
    conn: &rusqlite::Connection,
    directory: &Path,
    index_dir: std::path::PathBuf,
    account_id: Option<String>,
    term: &str,
    limit: u32,
) -> Result<Vec<ThreadSummary>, String> {
    use rtsk::search::{MatchKind, SearchReadState};
    use rtsk::search_match::{excerpt_at_match, free_text_words, holds_match};
    use rtsk::search_pipeline::{SearchResults, search};
    use std::sync::{Arc, Mutex};

    // Keep the live reader between keystrokes, replacing it after an index swap.
    type Reader = (std::path::PathBuf, Arc<SearchReadState>);
    static READER: Mutex<Option<Reader>> = Mutex::new(None);
    let index = {
        let mut cached = READER.lock().map_err(|_| "search reader unavailable")?;
        match cached.as_ref() {
            Some((path, reader)) if path == &index_dir => Arc::clone(reader),
            _ => {
                let reader = Arc::new(SearchReadState::init(directory)?);
                *cached = Some((index_dir, Arc::clone(&reader)));
                reader
            }
        }
    };
    let bodies = rtsk::body_store::BodyStoreReadState::init(directory)?;
    let scope = account_id
        .clone()
        .map_or(AccountScope::All, AccountScope::Single);
    let hits = match search(
        term,
        Some(&index),
        &ReadConn::from_raw(conn),
        &scope,
        None,
        Some(&bodies),
    )? {
        SearchResults::FullIndex(hits) | SearchResults::Degraded(hits) => hits,
    };
    let words = free_text_words(term);
    let mut details = conn
        .prepare(
            "SELECT t.is_pinned, m.from_name, m.from_address, m.subject, m.snippet, m.to_addresses
         FROM threads t LEFT JOIN messages m
         ON m.account_id=t.account_id AND m.thread_id=t.id AND m.id=?3
         WHERE t.account_id=?1 AND t.id=?2",
        )
        .map_err(|e| e.to_string())?;
    hits.into_iter()
        .filter(|hit| account_id.as_ref().is_none_or(|id| id == &hit.account_id))
        .take(limit as usize)
        .map(|hit| {
            let (pinned, name, address, subject, preview, recipients) = details
                .query_row(
                    rusqlite::params![hit.account_id, hit.thread_id, hit.match_message_id],
                    |row| {
                        let field = |i: usize| row.get::<_, Option<String>>(i);
                        Ok((
                            row.get::<_, bool>(0)?,
                            field(1)?,
                            field(2)?,
                            field(3)?,
                            field(4)?,
                            field(5)?,
                        ))
                    },
                )
                .map_err(|e| e.to_string())?;
            let address = address.or(hit.from_address).unwrap_or_default();
            let sender_address = Some(address.clone());
            let sender = if holds_match(&address, &words) {
                address
            } else {
                name.or(hit.from_name)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(address)
            };
            let subject = subject.or(hit.subject).unwrap_or_default();
            let snippet = match hit.match_kind {
                Some(MatchKind::Attachment {
                    filename, snippet, ..
                }) => format!("{filename} · {snippet}"),
                _ => [
                    hit.snippet.as_deref(),
                    preview.as_deref(),
                    recipients.as_deref(),
                ]
                .into_iter()
                .flatten()
                .find_map(|s| excerpt_at_match(s, &words))
                .or_else(|| preview.clone())
                .or_else(|| hit.snippet.clone())
                .unwrap_or_default(),
            };
            Ok(ThreadSummary {
                id: hit.thread_id,
                account_id: hit.account_id,
                is_replied: false,
                matched_message_id: hit.match_message_id,
                sender_address,
                sender,
                subject,
                snippet,
                date_ms: hit.date,
                is_read: hit.is_read,
                has_attachments: hit.has_attachments,
                is_pinned: pinned,
            })
        })
        .collect()
}

/// The newest conversations of a folder: of one account, or of every
/// account when `account_id` is `None`. The inbox lists pinned ones first.
pub fn folder_threads(
    data_dir: String,
    account_id: Option<String>,
    folder: MailFolder,
    limit: u32,
) -> Result<Vec<ThreadSummary>, String> {
    let conn = open(&data_dir)?;
    let scope = match account_id {
        Some(id) => AccountScope::Single(id),
        None => AccountScope::All,
    };
    let reader = ReadConn::from_raw(&conn);
    let limit = Some(i64::from(limit));
    let threads = match folder {
        MailFolder::Snoozed => get_snoozed_threads(&reader, &scope, limit, Some(0))?,
        MailFolder::Starred => get_starred_threads(&reader, &scope, limit, Some(0))?,
        MailFolder::AllMail => get_threads_scoped(&reader, &scope, None, limit, Some(0))?,
        _ => get_threads_scoped(&reader, &scope, Some(folder.id()), limit, Some(0))?,
    };
    let mut rows = summaries(threads);
    if folder == MailFolder::Inbox {
        // Only a reply to the displayed message counts, not one to an older card.
        let mut replied = conn
            .prepare(
                "SELECT m.is_replied OR EXISTS(
                SELECT 1 FROM messages r JOIN message_folders f
                ON f.account_id=r.account_id AND f.message_id=r.id AND f.folder_id='SENT'
                WHERE r.account_id=m.account_id AND r.thread_id=m.thread_id
                AND r.date>=m.date AND r.id<>m.id
                AND trim(r.in_reply_to_header,' <>')=nullif(trim(m.message_id_header,' <>'),'')
            ) FROM messages m WHERE m.account_id=?1 AND m.id=?2",
            )
            .map_err(|error| error.to_string())?;
        for row in &mut rows {
            if let Some(id) = &row.matched_message_id {
                row.is_replied = replied
                    .query_row((&row.account_id, id), |record| record.get(0))
                    .map_err(|error| error.to_string())?;
            }
        }
    }
    Ok(rows)
}

pub fn account_folder_threads(
    data_dir: String,
    account_id: String,
    folder_id: String,
    limit: u32,
) -> Result<Vec<ThreadSummary>, String> {
    let conn = open(&data_dir)?;
    let allowed: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM folders WHERE account_id=?1 AND id=?2 AND visible=1 AND COALESCE(right_read,1)=1)",
        (&account_id, &folder_id), |row| row.get(0),
    ).map_err(|error| error.to_string())?;
    if !allowed {
        return Err("folder_unavailable".into());
    }
    let threads = get_threads_scoped(
        &ReadConn::from_raw(&conn),
        &AccountScope::Single(account_id),
        Some(&folder_id),
        Some(i64::from(limit)),
        Some(0),
    )?;
    Ok(summaries(threads))
}

fn summaries(threads: Vec<DbThread>) -> Vec<ThreadSummary> {
    threads
        .into_iter()
        .map(|thread| ThreadSummary {
            sender_address: thread.from_address.clone(),
            sender: thread
                .from_name
                .filter(|name| !name.trim().is_empty())
                .or(thread.from_address)
                .unwrap_or_default(),
            is_replied: false,
            matched_message_id: thread.folder_message_id,
            id: thread.id,
            account_id: thread.account_id,
            subject: thread.subject.unwrap_or_default(),
            snippet: thread.snippet.unwrap_or_default(),
            date_ms: thread.last_message_at,
            is_read: thread.is_read,
            has_attachments: thread.has_attachments,
            is_pinned: thread.is_pinned,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phone_uses_the_desktop_index_and_opens_the_matching_message() {
        use rtsk::search::{Fields, SearchDocument, build_search_doc, open_or_create_search_index};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_string_lossy().into_owned();
        super::super::database::open_courly_database(path.clone()).unwrap();
        let conn = rusqlite::Connection::open(dir.path().join(db::db::DB_FILE_NAME)).unwrap();
        conn.execute_batch("INSERT INTO accounts(id,email) VALUES ('a','a@example.org'),('b','b@example.org');
            INSERT INTO threads(account_id,id,subject,is_pinned,last_message_at) VALUES ('a','one','Latest',1,200),('a','two','Contest',0,300);
            INSERT INTO messages(account_id,id,thread_id,subject,from_address,date) VALUES
            ('a','first','one','Test plan','Jp@example.org',100),('a','second','two','Contest','other@example.org',300);").unwrap();
        let (index, schema) = open_or_create_search_index(dir.path()).unwrap();
        let fields = Fields::from_schema(&schema);
        let mut writer = index.writer_with_num_threads(1, 20000000).unwrap();
        for (id, thread, subject, sender) in [
            ("first", "one", "Test plan", "Jp@example.org"),
            ("second", "two", "Contest", "other@example.org"),
        ] {
            let doc = SearchDocument {
                account_id: "a".into(),
                message_id: id.into(),
                thread_id: thread.into(),
                subject: Some(subject.into()),
                from_address: Some(sender.into()),
                from_name: None,
                to_addresses: (id == "first").then(|| "person@example.org".into()),
                body_text: None,
                snippet: None,
                date: 100,
                is_read: false,
                is_starred: false,
                has_attachment: false,
                attachments: vec![],
            };
            writer
                .add_document(build_search_doc(&fields, &doc))
                .unwrap();
        }
        writer.commit().unwrap();
        for term in ["test", "JP", "jp@ex", "person@ex"] {
            let hits = search_mail(path.clone(), None, term.into(), 100).unwrap();
            assert_eq!(hits.len(), 1, "{term}");
            assert_eq!(hits[0].matched_message_id.as_deref(), Some("first"));
            assert_eq!(hits[0].subject, "Test plan");
            assert!(hits[0].is_pinned);
            assert!(
                search_mail(path.clone(), Some("b".into()), term.into(), 100)
                    .unwrap()
                    .is_empty()
            );
        }
    }

    #[test]
    fn search_scopes_shared_thread_ids_and_matches_literal_wildcards() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().to_string_lossy().into_owned();
        let conn = rusqlite::Connection::open(dir.path().join(db::db::DB_FILE_NAME)).expect("open");
        conn.execute_batch(
            "CREATE TABLE threads(id, account_id, subject, snippet, last_message_at, is_read,
                has_attachments, is_pinned, namespace_kind, is_chat_thread);
             CREATE TABLE messages(account_id, thread_id, from_name, from_address, date, subject, snippet, id);
             INSERT INTO threads VALUES ('same','a','Budget',NULL,2,0,0,0,NULL,0),
                                        ('same','b','Budget',NULL,1,1,0,0,NULL,0);
             INSERT INTO messages(account_id,thread_id,from_name,from_address,date,subject,snippet,id) VALUES ('a','same',NULL,'alice@example.com',2,NULL,'100%_!','a1'),
                                         ('b','same',NULL,'bob@example.com',1,NULL,'10000!','b1');
             CREATE TABLE message_folders(account_id,message_id,folder_id);
             ALTER TABLE messages ADD COLUMN is_replied INTEGER DEFAULT 0;
             ALTER TABLE messages ADD COLUMN in_reply_to_header TEXT;
             ALTER TABLE messages ADD COLUMN message_id_header TEXT;"
        ).expect("fixture");
        let search = |account: Option<&str>, term: &str| {
            search_mail(path.clone(), account.map(str::to_owned), term.into(), 100).expect("search")
        };
        assert_eq!(
            sender_suggestions(path.clone(), None, "AL".into()).unwrap(),
            ["alice@example.com"]
        );
        assert!(
            sender_suggestions(path.clone(), Some("b".into()), "al".into())
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            mail_from_sender(path.clone(), None, "Alice@example.com".into(), 100).unwrap()[0]
                .matched_message_id
                .as_deref(),
            Some("a1")
        );
        assert!(
            mail_from_sender(path.clone(), None, "alice@example.co".into(), 100)
                .unwrap()
                .is_empty()
        );
        assert_eq!(search(None, "budget").len(), 2);
        assert_eq!(search(Some("a"), "budget")[0].sender, "alice@example.com");
        assert!(search(Some("b"), "alice").is_empty());
        assert_eq!(search(None, "100%_!").len(), 1);
        assert!(search(None, "  ").is_empty());
        conn.execute_batch(
            "INSERT INTO messages(account_id,thread_id,from_name,from_address,date,subject,snippet,id) VALUES ('a','same','Jean','jp@pine.example',0,'Earlier','Older','a0');",
        )
        .expect("older message");
        conn.execute_batch(
            "INSERT INTO threads VALUES ('forward','a','Forward','jp@pine.example',10,0,0,0,NULL,0);
             INSERT INTO messages(account_id,thread_id,from_name,from_address,date,subject,snippet,id) VALUES ('a','forward','Cam','cam@example.org',10,'Document JPG','Photo.jpg quoted jp@pine.example','f1'),
                                         ('a','same','Cam','cam@example.org',11,'Forward','Photo.jpg quoted jp@pine.example','f2');"
        ).expect("forwarded addresses");
        for prefix in ["JP", "jp@pi"] {
            let hits = search(None, prefix);
            assert_eq!(hits.len(), 1);
            assert_eq!(hits[0].matched_message_id.as_deref(), Some("a0"));
        }
        assert_eq!(search(None, "quoted").len(), 2);
        assert!(search(None, "jp@missing").is_empty());
        let matches = search(None, "JP@pi");
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].sender, "jp@pine.example");
        assert_eq!(matches[0].matched_message_id.as_deref(), Some("a0"));
        assert_eq!(matches[0].subject, "Earlier");
        assert_eq!(matches[0].snippet, "Older");
        assert!(search(None, "jp@pi.invalid").is_empty());
        assert!(search(Some("b"), "jp@pi").is_empty());
    }

    #[test]
    fn folders_keep_provider_ids_and_outbox_scoped_to_each_account() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_string_lossy().into_owned();
        super::super::database::open_courly_database(path.clone()).unwrap();
        let conn = rusqlite::Connection::open(dir.path().join(db::db::DB_FILE_NAME)).unwrap();
        conn.execute_batch("INSERT INTO accounts(id,email) VALUES ('a','a@example.org'),('b','b@example.org');
            INSERT INTO folders(account_id,id,name,parent_id) VALUES
            ('a','root','Work',NULL),('a','leaf','Invoices','root'),('b','leaf','Invoices',NULL),
            ('a','queue','Boîte d’envoi',NULL),('b','queue','Other',NULL),('a','DRAFT','Drafts',NULL);
            INSERT INTO threads(account_id,id,subject,is_snoozed,is_starred) VALUES ('a','same','First',1,0),('b','same','Second',0,1);
            INSERT INTO thread_folders(account_id,thread_id,folder_id) VALUES
            ('a','same','leaf'),('b','same','leaf'),('a','same','queue'),('b','same','queue'),('a','same','DRAFT');").unwrap();
        assert_eq!(list_accounts(path.clone()).unwrap().len(), 2);
        let folders = account_folders(path.clone()).unwrap();
        assert_eq!(folders.len(), 4);
        assert!(
            folders
                .iter()
                .any(|folder| folder.parent_id.as_deref() == Some("root") && folder.unread == 1)
        );
        for (account, subject) in [("a", "First"), ("b", "Second")] {
            let hits =
                account_folder_threads(path.clone(), account.into(), "leaf".into(), 10).unwrap();
            assert_eq!(hits.len(), 1);
            assert_eq!(hits[0].subject, subject);
        }
        for (folder, subject) in [
            (MailFolder::Outbox, "First"),
            (MailFolder::Drafts, "First"),
            (MailFolder::Snoozed, "First"),
            (MailFolder::Starred, "Second"),
        ] {
            let hits = folder_threads(path.clone(), None, folder, 10).unwrap();
            assert_eq!(hits.len(), 1);
            assert_eq!(hits[0].subject, subject);
        }
        assert!(
            folder_threads(path.clone(), Some("b".into()), MailFolder::Outbox, 10)
                .unwrap()
                .is_empty()
        );
        conn.execute("UPDATE folders SET right_read=0 WHERE account_id='a'", [])
            .unwrap();
        assert!(account_folder_threads(path.clone(), "a".into(), "leaf".into(), 10).is_err());
        assert!(
            folder_threads(path.clone(), None, MailFolder::Outbox, 10)
                .unwrap()
                .is_empty()
        );
        unread_counts(path).unwrap();
    }

    #[test]
    fn inbox_and_sent_select_their_own_message_in_a_mixed_thread() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_string_lossy().into_owned();
        super::super::database::open_courly_database(path.clone()).unwrap();
        let conn = rusqlite::Connection::open(dir.path().join(db::db::DB_FILE_NAME)).unwrap();
        conn.execute_batch("INSERT INTO accounts(id,email) VALUES ('a','me@example.org');
            INSERT INTO folders(account_id,id,name) VALUES ('a','INBOX','Inbox'),('a','SENT','Sent');
            INSERT INTO threads(account_id,id,subject,last_message_at) VALUES ('a','t','Meeting',3);
            INSERT INTO thread_folders(account_id,thread_id,folder_id) VALUES ('a','t','INBOX'),('a','t','SENT');
            INSERT INTO messages(account_id,id,thread_id,from_address,snippet,date) VALUES
            ('a','one','t','peer@example.org','First',1),
            ('a','two','t','peer@example.org','Received',2),
            ('a','three','t','me@example.org','Sent',3);
            INSERT INTO message_folders(account_id,message_id,folder_id) VALUES
            ('a','one','INBOX'),('a','two','INBOX'),('a','three','SENT');
            UPDATE messages SET message_id_header='<two@example.org>' WHERE id='two';
            UPDATE messages SET in_reply_to_header='two@example.org' WHERE id='three';").unwrap();
        for account in [Some("a".to_string()), None] {
            let inbox =
                folder_threads(path.clone(), account.clone(), MailFolder::Inbox, 10).unwrap();
            assert_eq!(inbox.len(), 1);
            assert_eq!(inbox[0].matched_message_id.as_deref(), Some("two"));
            assert!(inbox[0].is_replied);
            let matches = mail_from_sender(path.clone(), account.clone(), "peer@example.org".into(), 10).unwrap();
            assert!(matches[0].is_replied);
            assert!(!matches[1].is_replied);
            assert_eq!(inbox[0].snippet, "Received");
            assert_eq!(inbox[0].date_ms, Some(2));
            let sent = folder_threads(path.clone(), account, MailFolder::Sent, 10).unwrap();
            assert_eq!(sent[0].matched_message_id.as_deref(), Some("three"));
        }
        conn.execute_batch("INSERT INTO messages(account_id,id,thread_id,from_address,snippet,date) VALUES
            ('a','four','t','peer@example.org','Later',4);
            INSERT INTO message_folders(account_id,message_id,folder_id) VALUES ('a','four','INBOX');").unwrap();
        let inbox = folder_threads(path.clone(), None, MailFolder::Inbox, 10).unwrap();
        assert!(!inbox[0].is_replied);
        assert_eq!(inbox[0].matched_message_id.as_deref(), Some("four"));
        let sent = folder_threads(path, None, MailFolder::Sent, 10).unwrap();
        assert_eq!(sent[0].matched_message_id.as_deref(), Some("three"));
    }

    #[test]
    fn a_fresh_device_has_no_account_no_mail_and_no_count() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().to_string_lossy().into_owned();
        super::super::database::open_courly_database(path.clone()).expect("migrate");
        assert!(list_accounts(path.clone()).expect("accounts").is_empty());
        for folder in MailFolder::ALL {
            let threads = folder_threads(path.clone(), None, folder, 50).expect("threads");
            assert!(threads.is_empty(), "{folder:?}");
        }
        assert!(
            search_mail(path.clone(), None, "100%_!".into(), 50)
                .expect("search")
                .is_empty()
        );
        assert!(unread_counts(path).expect("counts").is_empty());
    }
}
