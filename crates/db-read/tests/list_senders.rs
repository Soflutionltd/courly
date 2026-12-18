use db_read::ReadConn;
use db_read::db::queries_extra::get_list_senders_sync;

fn mail_db() -> rusqlite::Connection {
    let conn = rusqlite::Connection::open_in_memory().expect("in-memory db");
    conn.execute_batch(
        "
        CREATE TABLE accounts (id TEXT PRIMARY KEY, email TEXT);
        CREATE TABLE messages (
            id TEXT PRIMARY KEY, account_id TEXT, from_address TEXT, from_name TEXT,
            subject TEXT, date INTEGER, list_unsubscribe TEXT, list_unsubscribe_post TEXT,
            auth_results TEXT);
        INSERT INTO accounts VALUES ('acct', 'lea@example.org');
        INSERT INTO messages VALUES
            ('n1', 'acct', 'news@example.com', 'News', 'Week 1', 100, '<https://example.com/u/1>',
             NULL, NULL),
            ('n2', 'acct', 'News@example.com', 'News', 'Week 2', 300, '<https://example.com/u/2>',
             'List-Unsubscribe=One-Click', 'mx; dkim=pass'),
            ('n3', 'acct', 'news@example.com', 'News', 'Week 0', 10, '<https://example.com/u/0>',
             NULL, NULL),
            ('s1', 'acct', 'shop@example.net', 'Shop', 'Sale', 200, '<mailto:out@example.net>',
             NULL, NULL),
            ('p1', 'acct', 'marc@example.org', 'Marc', 'Lunch', 250, NULL, NULL, NULL);
        ALTER TABLE messages ADD COLUMN is_read INTEGER DEFAULT 0;
        UPDATE messages SET is_read = 1 WHERE id IN ('n1','n3');
        ",
    )
    .expect("fixtures");
    conn
}

#[test]
fn list_senders_are_counted_since_the_bound_with_their_latest_message() {
    let conn = mail_db();
    let senders = get_list_senders_sync(&ReadConn::from_raw(&conn), 50, 10).expect("senders");

    let seen: Vec<(&str, i64, &str)> = senders
        .iter()
        .map(|sender| {
            (
                sender.from_address.as_str(),
                sender.message_count,
                sender.latest_message_id.as_str(),
            )
        })
        .collect();
    // The message before the bound is not counted, a person without list
    // headers is not listed, and the two spellings of one address are one
    // sender whose latest message carries the headers to act on.
    assert_eq!(
        seen,
        [("news@example.com", 2, "n2"), ("shop@example.net", 1, "s1")]
    );
    assert_eq!(
        senders[0].list_unsubscribe_post.as_deref(),
        Some("List-Unsubscribe=One-Click")
    );
    assert_eq!(senders[0].read_count, 1);
    assert_eq!(senders[1].read_count, 0);
    assert_eq!(senders[0].account_email, "lea@example.org");
}

#[test]
fn the_limit_keeps_the_busiest_senders() {
    let conn = mail_db();
    let senders = get_list_senders_sync(&ReadConn::from_raw(&conn), 0, 1).expect("senders");
    assert_eq!(senders.len(), 1);
    assert_eq!(senders[0].message_count, 3);
    assert_eq!(senders[0].read_count, 2);
}
