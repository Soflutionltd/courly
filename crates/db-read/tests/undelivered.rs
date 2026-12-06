use db_read::ReadConn;
use db_read::db::queries_extra::query_thread_list_decorations;

/// The real schema, with one account and two sent conversations: `bounced`,
/// returned by the mail server, and `delivered`, answered by an
/// out-of-office reply only.
fn mailbox() -> rusqlite::Connection {
    let conn = rusqlite::Connection::open_in_memory().expect("in-memory db");
    db::db::migrations::run_all(&conn).expect("migrations");
    conn.execute_batch(
        "INSERT INTO accounts (id, email, provider) VALUES ('a', 'me@example.com', 'imap');
         INSERT INTO threads (id, account_id) VALUES ('bounced', 'a'), ('delivered', 'a');",
    )
    .expect("account and threads");
    message(
        &conn,
        "sent-1",
        "bounced",
        "me@example.com",
        "Hello",
        Some("sent-1@example.com"),
        None,
    );
    message(
        &conn,
        "report",
        "bounced",
        "MicrosoftExchange329e71ec@example.com",
        "Non remis : Hello",
        Some("report@example.com"),
        Some("sent-1@example.com"),
    );
    message(
        &conn,
        "sent-2",
        "delivered",
        "me@example.com",
        "Hi",
        Some("sent-2@example.com"),
        None,
    );
    message(
        &conn,
        "away",
        "delivered",
        "postmaster@example.org",
        "Automatic reply: Hi",
        Some("away@example.org"),
        Some("sent-2@example.com"),
    );
    message(
        &conn,
        "late",
        "delivered",
        "mailer-daemon@example.org",
        "Delivery Status Notification (Delay)",
        Some("late@example.org"),
        Some("sent-2@example.com"),
    );
    conn
}

fn message(
    conn: &rusqlite::Connection,
    id: &str,
    thread_id: &str,
    from: &str,
    subject: &str,
    message_id_header: Option<&str>,
    in_reply_to_header: Option<&str>,
) {
    conn.execute(
        "INSERT INTO messages (id, account_id, thread_id, from_address, subject, date,
                               message_id_header, in_reply_to_header)
         VALUES (?1, 'a', ?2, ?3, ?4, 1000, ?5, ?6)",
        rusqlite::params![
            id,
            thread_id,
            from,
            subject,
            message_id_header,
            in_reply_to_header
        ],
    )
    .expect("message");
}

fn undelivered(conn: &rusqlite::Connection, thread_id: &str) -> Vec<String> {
    query_thread_list_decorations(
        &ReadConn::from_raw(conn),
        &[("a".to_owned(), thread_id.to_owned())],
    )
    .expect("decorations")
    .into_iter()
    .flat_map(|decoration| decoration.undelivered_message_ids)
    .collect()
}

#[test]
fn a_delivery_failure_report_crosses_out_the_message_it_returns() {
    let conn = mailbox();
    assert_eq!(undelivered(&conn, "bounced"), ["sent-1"]);
}

#[test]
fn an_out_of_office_reply_or_a_delay_notice_is_no_failure() {
    let conn = mailbox();
    assert!(undelivered(&conn, "delivered").is_empty());
}
