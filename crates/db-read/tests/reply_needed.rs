use db_read::ReadConn;
use db_read::db::queries_extra::{commitment_replies, threads_awaiting_reply};

fn mailbox_db() -> rusqlite::Connection {
    let conn = rusqlite::Connection::open_in_memory().expect("in-memory db");
    conn.execute_batch(
        "
        CREATE TABLE accounts (id TEXT, email TEXT);
        CREATE TABLE threads (
            id TEXT, account_id TEXT, is_muted INTEGER, is_chat_thread INTEGER,
            namespace_kind TEXT);
        CREATE TABLE thread_folders (account_id TEXT, thread_id TEXT, folder_id TEXT);
        CREATE TABLE messages (
            id TEXT, account_id TEXT, thread_id TEXT, from_name TEXT, from_address TEXT,
            to_addresses TEXT, subject TEXT, date INTEGER, list_unsubscribe TEXT,
            is_replied INTEGER DEFAULT 0, is_reaction INTEGER DEFAULT 0,
            has_meeting_invite INTEGER DEFAULT 0);
        CREATE TABLE commitments (
            id TEXT, account_id TEXT, direction TEXT, person_address TEXT, thread_id TEXT,
            done_at INTEGER, created_at INTEGER);
        INSERT INTO accounts VALUES ('a', 'me@example.com');
        ",
    )
    .expect("schema");
    conn
}

/// A one-message inbox conversation `id`, written to the reader at `date`.
fn thread(conn: &rusqlite::Connection, id: &str, from: &str, date: i64) {
    conn.execute("INSERT INTO threads VALUES (?1, 'a', 0, 0, NULL)", [id])
        .expect("thread");
    conn.execute("INSERT INTO thread_folders VALUES ('a', ?1, 'INBOX')", [id])
        .expect("folder");
    message(conn, id, &format!("{id}-1"), from, date);
}

fn message(conn: &rusqlite::Connection, thread_id: &str, id: &str, from: &str, date: i64) {
    conn.execute(
        "INSERT INTO messages (id, account_id, thread_id, from_name, from_address,
                               to_addresses, subject, date)
         VALUES (?1, 'a', ?2, 'Someone', ?3, 'Me <ME@example.com>', 'Subject', ?4)",
        rusqlite::params![id, thread_id, from, date],
    )
    .expect("message");
}

fn waiting(conn: &rusqlite::Connection) -> Vec<String> {
    threads_awaiting_reply(&ReadConn::from_raw(conn), 1_000, 50)
        .expect("query")
        .into_iter()
        .map(|row| row.thread_id)
        .collect()
}

#[test]
fn a_direct_unanswered_mail_waits_for_an_answer_newest_first() {
    let conn = mailbox_db();
    thread(&conn, "old", "ada@example.org", 2_000);
    thread(&conn, "new", "bob@example.org", 3_000);
    thread(&conn, "ancient", "eve@example.org", 500);

    assert_eq!(waiting(&conn), vec!["new", "old"]);
    let rows = threads_awaiting_reply(&ReadConn::from_raw(&conn), 1_000, 1).expect("query");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].message_id, "new-1");
    assert_eq!(rows[0].from_address, "bob@example.org");
}

#[test]
fn an_answered_or_filed_conversation_no_longer_waits() {
    let conn = mailbox_db();
    thread(&conn, "answered", "ada@example.org", 2_000);
    message(&conn, "answered", "answered-2", "me@example.com", 2_500);
    thread(&conn, "flagged", "ada@example.org", 2_000);
    conn.execute(
        "UPDATE messages SET is_replied = 1 WHERE id = 'flagged-1'",
        [],
    )
    .expect("flag");
    thread(&conn, "filed", "ada@example.org", 2_000);
    conn.execute("DELETE FROM thread_folders WHERE thread_id = 'filed'", [])
        .expect("file away");
    thread(&conn, "again", "ada@example.org", 2_000);
    message(&conn, "again", "again-2", "me@example.com", 2_500);
    message(&conn, "again", "again-3", "ada@example.org", 3_000);

    assert_eq!(waiting(&conn), vec!["again"]);
}

#[test]
fn lists_robots_copies_invitations_and_muted_conversations_are_left_out() {
    let conn = mailbox_db();
    thread(&conn, "list", "news@example.org", 2_000);
    conn.execute(
        "UPDATE messages SET list_unsubscribe = '<mailto:u@example.org>' WHERE id = 'list-1'",
        [],
    )
    .expect("list");
    thread(&conn, "robot", "No-Reply@example.org", 2_000);
    thread(&conn, "robot2", "no_reply@example.org", 2_000);
    thread(&conn, "copy", "ada@example.org", 2_000);
    conn.execute(
        "UPDATE messages SET to_addresses = 'bob@example.org' WHERE id = 'copy-1'",
        [],
    )
    .expect("copy");
    thread(&conn, "invite", "ada@example.org", 2_000);
    conn.execute(
        "UPDATE messages SET has_meeting_invite = 1 WHERE id = 'invite-1'",
        [],
    )
    .expect("invite");
    thread(&conn, "muted", "ada@example.org", 2_000);
    conn.execute("UPDATE threads SET is_muted = 1 WHERE id = 'muted'", [])
        .expect("mute");
    thread(&conn, "noreplying", "anoreplyx@example.org", 2_000);
    thread(&conn, "kept", "norbert@example.org", 2_000);

    assert_eq!(waiting(&conn), vec!["kept"]);
}

#[test]
fn something_owed_noted_on_the_conversation_takes_it_off_the_waiting_ones() {
    let conn = mailbox_db();
    thread(&conn, "noted", "ada@example.org", 2_000);
    thread(&conn, "handled", "ada@example.org", 2_000);
    thread(&conn, "back", "ada@example.org", 5_000_000);
    conn.execute_batch(
        "INSERT INTO commitments VALUES
           ('c1', 'a', 'owed', NULL, 'noted', NULL, 1),
           ('c2', 'a', 'owed', NULL, 'handled', 10, 3),
           ('c3', 'a', 'owed', NULL, 'back', 10, 3),
           ('c4', 'a', 'awaited', NULL, 'back', NULL, 9000);",
    )
    .expect("commitments");

    // `back` got a new mail after its commitment was closed.
    assert_eq!(waiting(&conn), vec!["back"]);
}

#[test]
fn an_awaited_commitment_learns_of_the_first_answer_that_came() {
    let conn = mailbox_db();
    thread(&conn, "t", "ada@example.org", 500);
    message(&conn, "t", "mine", "me@example.com", 3_000);
    message(&conn, "t", "other", "bob@example.org", 4_000);
    message(&conn, "t", "first", "Ada@example.org", 5_000);
    message(&conn, "t", "second", "ada@example.org", 6_000);
    conn.execute_batch(
        "INSERT INTO commitments VALUES
           ('from-ada', 'a', 'awaited', 'ada@example.org', 't', NULL, 2),
           ('from-anyone', 'a', 'awaited', NULL, 't', NULL, 2),
           ('later', 'a', 'awaited', 'ada@example.org', 't', NULL, 7),
           ('closed', 'a', 'awaited', 'ada@example.org', 't', 9, 2),
           ('owed', 'a', 'owed', 'ada@example.org', 't', NULL, 2);",
    )
    .expect("commitments");

    let mut replies = commitment_replies(&ReadConn::from_raw(&conn)).expect("query");
    replies.sort();
    assert_eq!(
        replies,
        vec![
            ("from-ada".to_owned(), 5_000),
            ("from-anyone".to_owned(), 4_000),
        ]
    );
}
