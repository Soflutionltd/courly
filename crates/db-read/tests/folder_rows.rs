use db_read::ReadConn;
use db_read::db::queries_extra::{
    ListOrder, get_folder_messages_scoped, get_folder_messages_sorted, get_threads_scoped,
    get_threads_scoped_sorted,
};
use db_read::db::types::AccountScope;

fn folder_view_db() -> rusqlite::Connection {
    let conn = rusqlite::Connection::open_in_memory().expect("in-memory db");
    conn.execute_batch(
        "
        CREATE TABLE threads (
            id TEXT, account_id TEXT, subject TEXT, snippet TEXT, last_message_at INTEGER,
            message_count INTEGER, is_read INTEGER, is_starred INTEGER, is_important INTEGER,
            has_attachments INTEGER, is_snoozed INTEGER, snooze_until INTEGER,
            is_pinned INTEGER, is_muted INTEGER, is_flag_complete INTEGER,
            namespace_kind TEXT, is_chat_thread INTEGER);
        CREATE TABLE thread_folders (account_id TEXT, thread_id TEXT, folder_id TEXT);
        CREATE TABLE messages (
            id TEXT, account_id TEXT, thread_id TEXT, from_name TEXT, from_address TEXT,
            snippet TEXT, date INTEGER);
        CREATE TABLE message_folders (account_id TEXT, message_id TEXT, folder_id TEXT);
        INSERT INTO threads VALUES
            ('replied', 'a', 'Re: order', 'my reply', 300, 2, 1, 0, 0, 0, 0, NULL, 0, 0, 0,
             NULL, 0),
            ('fresh', 'a', 'News', 'news', 200, 1, 1, 0, 0, 0, 0, NULL, 0, 0, 0, NULL, 0),
            ('moved', 'a', 'Moved', 'moved', 50, 1, 1, 0, 0, 0, 0, NULL, 0, 0, 0, NULL, 0);
        INSERT INTO thread_folders VALUES
            ('a', 'replied', 'INBOX'), ('a', 'fresh', 'INBOX'), ('a', 'moved', 'INBOX');
        INSERT INTO messages VALUES
            ('in', 'a', 'replied', 'Shop', 'shop@example.com', 'your order', 100),
            ('out', 'a', 'replied', 'Me', 'me@example.com', 'my reply', 300),
            ('news', 'a', 'fresh', 'News', 'news@example.com', 'news', 200),
            ('moved', 'a', 'moved', 'Old', 'old@example.com', 'moved', 50);
        INSERT INTO message_folders VALUES
            ('a', 'in', 'INBOX'), ('a', 'out', 'SENT'), ('a', 'news', 'INBOX'),
            ('a', 'moved', 'archive');
        ALTER TABLE messages ADD COLUMN to_addresses TEXT;
        UPDATE messages SET to_addresses = 'Shop <shop@example.com>' WHERE id = 'out';
        INSERT INTO thread_folders VALUES ('a', 'replied', 'SENT');
        ",
    )
    .expect("fixtures");
    conn
}

#[test]
fn folder_rows_show_the_latest_message_filed_in_that_folder() {
    let conn = folder_view_db();
    let read = ReadConn::from_raw(&conn);
    let threads = get_threads_scoped(
        &read,
        &AccountScope::Single("a".to_owned()),
        Some("INBOX"),
        None,
        None,
    )
    .expect("inbox threads");

    let order: Vec<&str> = threads.iter().map(|thread| thread.id.as_str()).collect();
    assert_eq!(order, ["fresh", "replied", "moved"]);
    let replied = &threads[1];
    assert_eq!(replied.from_address.as_deref(), Some("shop@example.com"));
    assert_eq!(replied.snippet.as_deref(), Some("your order"));
    assert_eq!(replied.last_message_at, Some(100));
    let moved = &threads[2];
    assert_eq!(moved.from_address.as_deref(), Some("old@example.com"));
    assert_eq!(moved.last_message_at, Some(50));
}

#[test]
fn sent_rows_carry_the_recipients_of_the_sent_message() {
    let conn = folder_view_db();
    let read = ReadConn::from_raw(&conn);
    let threads = get_threads_scoped(
        &read,
        &AccountScope::Single("a".to_owned()),
        Some("SENT"),
        None,
        None,
    )
    .expect("sent threads");

    assert_eq!(threads.len(), 1);
    assert_eq!(
        threads[0].to_addresses.as_deref(),
        Some("Shop <shop@example.com>")
    );
    assert_eq!(threads[0].last_message_at, Some(300));
}

/// One row per message keeps a pinned conversation on top of the inbox,
/// as the conversation list does: the list's date headers need pinned rows
/// first, and only the inbox pins to the top.
#[test]
fn message_rows_put_pinned_mail_first_in_the_inbox_only() {
    let conn = rusqlite::Connection::open_in_memory().expect("in-memory db");
    conn.execute_batch(
        "
        CREATE TABLE threads (
            id TEXT, account_id TEXT, is_important INTEGER, is_snoozed INTEGER,
            snooze_until INTEGER, is_pinned INTEGER, is_muted INTEGER,
            is_flag_complete INTEGER, namespace_kind TEXT, is_chat_thread INTEGER);
        CREATE TABLE messages (
            id TEXT, account_id TEXT, thread_id TEXT, subject TEXT, snippet TEXT,
            date INTEGER, is_read INTEGER, is_starred INTEGER, from_name TEXT,
            from_address TEXT, to_addresses TEXT, is_replied INTEGER, is_forwarded INTEGER);
        CREATE TABLE message_folders (account_id TEXT, message_id TEXT, folder_id TEXT);
        CREATE TABLE attachments (account_id TEXT, message_id TEXT, is_inline INTEGER);
        INSERT INTO threads VALUES
            ('new', 'a', 0, 0, NULL, 0, 0, 0, NULL, 0),
            ('old', 'a', 0, 0, NULL, 1, 0, 0, NULL, 0);
        INSERT INTO messages VALUES
            ('m-new', 'a', 'new', 'New', 'new', 300, 1, 0, 'N', 'n@example.com', NULL, 0, 0),
            ('m-old', 'a', 'old', 'Old', 'old', 100, 1, 0, 'O', 'o@example.com', NULL, 0, 0);
        INSERT INTO message_folders VALUES
            ('a', 'm-new', 'INBOX'), ('a', 'm-old', 'INBOX'),
            ('a', 'm-new', 'archive'), ('a', 'm-old', 'archive');
        ",
    )
    .expect("fixtures");
    let read = ReadConn::from_raw(&conn);
    let scope = AccountScope::Single("a".to_owned());
    let order = |folder: &str| -> Vec<String> {
        get_folder_messages_scoped(&read, &scope, folder, 10)
            .expect("message rows")
            .into_iter()
            .map(|row| row.message_id)
            .collect()
    };

    assert_eq!(order("INBOX"), ["m-old", "m-new"]);
    assert_eq!(order("archive"), ["m-new", "m-old"]);

    let oldest_first = |folder: &str| -> Vec<String> {
        get_folder_messages_sorted(&read, &scope, folder, 10, ListOrder::OldestFirst)
            .expect("message rows")
            .into_iter()
            .map(|row| row.message_id)
            .collect()
    };
    assert_eq!(oldest_first("archive"), ["m-old", "m-new"]);
    // m-old is the pinned one: on top of the inbox either way.
    assert_eq!(oldest_first("INBOX"), ["m-old", "m-new"]);
}

/// Oldest first takes the oldest rows from the database, so a limit keeps
/// the very oldest mail, and a pinned conversation stays on top of the inbox.
#[test]
fn oldest_first_lists_start_from_the_oldest_mail() {
    let conn = folder_view_db();
    let read = ReadConn::from_raw(&conn);
    let scope = AccountScope::Single("a".to_owned());
    let ids = |order: ListOrder, limit: i64| -> Vec<String> {
        get_threads_scoped_sorted(&read, &scope, Some("INBOX"), Some(limit), None, order)
            .expect("inbox threads")
            .into_iter()
            .map(|thread| thread.id)
            .collect()
    };
    assert_eq!(
        ids(ListOrder::OldestFirst, 10),
        ["moved", "replied", "fresh"]
    );
    assert_eq!(ids(ListOrder::OldestFirst, 1), ["moved"]);
    assert_eq!(ids(ListOrder::NewestFirst, 1), ["fresh"]);

    conn.execute("UPDATE threads SET is_pinned = 1 WHERE id = 'fresh'", [])
        .expect("pin");
    assert_eq!(
        ids(ListOrder::OldestFirst, 10),
        ["fresh", "moved", "replied"]
    );
}
