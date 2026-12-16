//! Blocked senders: mail from these addresses goes to Spam.
//!
//! Addresses are stored lowercased and trimmed so a lookup never misses on
//! case. A block holds on every account: the same newsletter often reaches
//! several of the user's addresses, and a block that only covered the one
//! it was made on would let the copies through. The table keeps one row per
//! account and address because each Microsoft account enforces the block
//! with its own server rule, whose id lives on that account's row.

use super::super::WriteConn;
use super::super::WriterPool;
use super::super::types::DbBlockedSender;
use crate::db::query_as;
use rusqlite::params;

/// Canonical form of an address for storage and comparison.
pub fn normalize_sender_address(address: &str) -> String {
    address.trim().to_lowercase()
}

/// Block `sender_address` on every account. Returns `false` when it was
/// already blocked on `account_id`, the account the user blocked it from.
pub fn block_sender(
    conn: &WriteConn<'_>,
    account_id: &str,
    sender_address: &str,
) -> Result<bool, String> {
    let address = normalize_sender_address(sender_address);
    if address.is_empty() {
        return Err("cannot block an empty sender address".to_owned());
    }
    // A later explicit block supersedes all earlier inbox exceptions.
    conn.execute("DELETE FROM wanted_senders WHERE address = ?1", [&address])
        .map_err(|e| format!("revoke inbox exception: {e}"))?;
    let id = uuid::Uuid::new_v4().to_string();
    let inserted = conn
        .execute(
            "INSERT OR IGNORE INTO blocked_senders (id, account_id, sender_address)
             VALUES (?1, ?2, ?3)",
            params![id, account_id, address],
        )
        .map_err(|e| format!("block sender: {e}"))?;
    spread_blocks_to_all_accounts(conn)?;
    Ok(inserted == 1)
}

/// Give every account each block that another account holds, dated like the
/// earliest of them so mail that reached any account after the first block
/// is caught. Covers accounts added after the block too. Returns how many
/// rows were added.
pub fn spread_blocks_to_all_accounts(conn: &WriteConn<'_>) -> Result<usize, String> {
    let mut stmt = conn
        .prepare(
            "SELECT a.id, b.sender_address, b.since
             FROM (SELECT sender_address, MIN(created_at) AS since
                   FROM blocked_senders GROUP BY sender_address) b
             CROSS JOIN accounts a
             WHERE NOT EXISTS (
                 SELECT 1 FROM blocked_senders x
                 WHERE x.account_id = a.id AND x.sender_address = b.sender_address
             )",
        )
        .map_err(|e| format!("prepare block spread: {e}"))?;
    let missing = stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
            ))
        })
        .map_err(|e| format!("block spread: {e}"))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("block spread row: {e}"))?;
    for (account_id, address, since) in &missing {
        conn.execute(
            "INSERT OR IGNORE INTO blocked_senders (id, account_id, sender_address, created_at)
             VALUES (?1, ?2, ?3, ?4)",
            params![uuid::Uuid::new_v4().to_string(), account_id, address, since],
        )
        .map_err(|e| format!("spread block: {e}"))?;
    }
    Ok(missing.len())
}

/// Every account's row for `sender_address`, so the caller can delete each
/// account's server rule before unblocking.
pub fn blocked_sender_rows(
    conn: &WriteConn<'_>,
    sender_address: &str,
) -> Result<Vec<DbBlockedSender>, String> {
    let address = normalize_sender_address(sender_address);
    query_as::<DbBlockedSender>(
        conn,
        "SELECT id, account_id, sender_address, provider_rule_id, created_at
         FROM blocked_senders WHERE sender_address = ?1
         ORDER BY account_id",
        &[&address],
    )
}

/// Unblock `sender_address` on every account. Returns the rows removed, so
/// the caller knows whether it was blocked at all.
pub fn unblock_sender(
    conn: &WriteConn<'_>,
    sender_address: &str,
) -> Result<Vec<DbBlockedSender>, String> {
    let removed = blocked_sender_rows(conn, sender_address)?;
    conn.execute(
        "DELETE FROM blocked_senders WHERE sender_address = ?1",
        params![normalize_sender_address(sender_address)],
    )
    .map_err(|e| format!("unblock sender: {e}"))?;
    Ok(removed)
}

/// Record the provider-side rule that enforces this block.
pub fn set_blocked_sender_rule_id(
    conn: &WriteConn<'_>,
    account_id: &str,
    sender_address: &str,
    provider_rule_id: Option<&str>,
) -> Result<(), String> {
    let address = normalize_sender_address(sender_address);
    conn.execute(
        "UPDATE blocked_senders SET provider_rule_id = ?3
         WHERE account_id = ?1 AND sender_address = ?2",
        params![account_id, address, provider_rule_id],
    )
    .map_err(|e| format!("set blocked sender rule: {e}"))?;
    Ok(())
}

/// The account's blocked list, sorted by address.
/// Every block, on any account, that no server rule enforces yet.
pub fn blocked_senders_without_rule(conn: &WriteConn<'_>) -> Result<Vec<DbBlockedSender>, String> {
    query_as::<DbBlockedSender>(
        conn,
        "SELECT id, account_id, sender_address, provider_rule_id, created_at
         FROM blocked_senders WHERE provider_rule_id IS NULL
         ORDER BY account_id, sender_address",
        &[],
    )
}

pub fn list_blocked_senders(
    conn: &WriteConn<'_>,
    account_id: &str,
) -> Result<Vec<DbBlockedSender>, String> {
    query_as::<DbBlockedSender>(
        conn,
        "SELECT id, account_id, sender_address, provider_rule_id, created_at
         FROM blocked_senders WHERE account_id = ?1
         ORDER BY sender_address",
        &[&account_id],
    )
}

/// Which of `sender_addresses` are blocked on the account, normalized.
pub fn blocked_among(
    conn: &WriteConn<'_>,
    account_id: &str,
    sender_addresses: &[String],
) -> Result<Vec<String>, String> {
    let mut blocked = Vec::new();
    for address in sender_addresses {
        let address = normalize_sender_address(address);
        let count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM blocked_senders WHERE account_id = ?1 AND sender_address = ?2",
                params![account_id, address],
                |row| row.get(0),
            )
            .map_err(|e| format!("blocked lookup: {e}"))?;
        if count > 0 && !blocked.contains(&address) {
            blocked.push(address);
        }
    }
    Ok(blocked)
}

/// Remember only a sender confirmed by a single-message action, after
/// the move has succeeded or has been queued for an offline retry.
pub fn remember_wanted_sender(
    conn: &WriteConn<'_>,
    account: &str,
    address: &str,
    since_ms: i64,
) -> Result<(), String> {
    let address = normalize_sender_address(address);
    if !address.split_once('@').is_some_and(|(local, domain)| {
        !local.is_empty() && !domain.is_empty() && !domain.contains('@')
    }) || address.contains(char::is_whitespace)
        || address.contains(['<', '>', ',', ';'])
    {
        return Err("invalid sender address".into());
    }
    conn.execute(
        "INSERT OR IGNORE INTO wanted_senders(account_id,address,since_ms) VALUES (?1,?2,?3)",
        params![account, address, since_ms],
    )
    .map_err(|e| format!("save inbox exception: {e}"))?;
    Ok(())
}

/// Reject stale clicks, a different sender or a mixed conversation.
pub fn check_junk_sender(
    conn: &WriteConn<'_>,
    account: &str,
    thread: &str,
    message: &str,
    address: &str,
) -> Result<(), String> {
    conn.query_row("SELECT 1 FROM messages m JOIN message_folders f
        ON f.account_id = m.account_id AND f.message_id = m.id AND f.folder_id = 'SPAM'
        WHERE m.account_id = ?1 AND m.thread_id = ?2 AND m.id = ?3 AND lower(trim(m.from_address)) = ?4
          AND replace(replace(replace(replace(lower(coalesce(m.auth_results,'')), ' ', ''),char(9),''),char(13),''),char(10),'') NOT LIKE '%dmarc=fail%'
          AND replace(replace(replace(replace(lower(coalesce(m.auth_results,'')), ' ', ''),char(9),''),char(13),''),char(10),'') NOT LIKE '%compauth=fail%'",
        params![account,thread,message,normalize_sender_address(address)], |_| Ok(()))
        .map_err(|e|format!("junk sender changed: {e}"))
}

/// The trigger only queues new junk. Recheck membership, identity and
/// authentication at processing time, even if a sync changed them.
pub fn wanted_junk(conn: &WriteConn<'_>) -> Result<Vec<BlockedInboxThread>, String> {
    let mut stmt=conn.prepare("SELECT m.account_id, m.thread_id, m.id
        FROM wanted_mail q INDEXED BY wanted_pending
        CROSS JOIN messages m ON m.account_id=q.account_id AND m.id=q.message_id
        CROSS JOIN message_folders f ON f.account_id=m.account_id AND f.message_id=m.id AND f.folder_id='SPAM'
        WHERE q.handled=0 AND lower(trim(m.from_address))=q.address
          AND NOT EXISTS (SELECT 1 FROM message_folders other WHERE other.account_id=m.account_id
                           AND other.message_id=m.id AND other.folder_id IN ('TRASH','SENT','DRAFT'))
          AND replace(replace(replace(replace(lower(coalesce(m.auth_results,'')), ' ', ''),char(9),''),char(13),''),char(10),'') NOT LIKE '%dmarc=fail%'
          AND replace(replace(replace(replace(lower(coalesce(m.auth_results,'')), ' ', ''),char(9),''),char(13),''),char(10),'') NOT LIKE '%compauth=fail%'
        ORDER BY m.account_id,m.thread_id LIMIT 100").map_err(|e|e.to_string())?;
    let rows = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    Ok(group_by_thread(rows))
}

pub fn finish_wanted_mail(
    conn: &WriteConn<'_>,
    account: &str,
    messages: &[String],
) -> Result<(), String> {
    for message in messages {
        conn.execute(
            "UPDATE wanted_mail SET handled=1 WHERE account_id=?1 AND message_id=?2",
            params![account, message],
        )
        .map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// One inbox thread holding mail that arrived from a blocked sender after the
/// block and has not been sent to Spam yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockedInboxThread {
    pub account_id: String,
    pub thread_id: String,
    pub message_ids: Vec<String>,
}

/// Inbox mail from blocked senders that the sweep has not handled. Mail
/// older than the block stays where it is, and a message the sweep already
/// sent to Spam is never picked again, so moving it back to the inbox by
/// hand sticks.
///
/// Runs on every action-worker wakeup, so it must stay cheap on very large
/// mailboxes: the two `CROSS JOIN`s pin the whole join order, the (small)
/// blocked list first, then only the messages dated after each block through
/// `idx_messages_date`, then their folder rows. Nothing is left to the
/// planner, because the app links the system SQLite on macOS and Linux: with
/// a plain `JOIN` on `message_folders`, some versions start by scanning that
/// table and reach `messages` by primary key, once per folder row.
pub fn blocked_inbox_threads(conn: &WriteConn<'_>) -> Result<Vec<BlockedInboxThread>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT m.account_id, m.thread_id, m.id
             FROM blocked_senders b
             CROSS JOIN messages m INDEXED BY idx_messages_date
               ON m.account_id = b.account_id
              AND m.date >= b.created_at * 1000
             CROSS JOIN message_folders mf
               ON mf.account_id = m.account_id AND mf.message_id = m.id
              AND mf.folder_id = 'INBOX'
             WHERE lower(trim(m.from_address)) = b.sender_address
               AND NOT EXISTS (
                   SELECT 1 FROM wanted_senders w
                   WHERE w.account_id = m.account_id AND w.address = lower(trim(m.from_address))
               )
               AND NOT EXISTS (
                   SELECT 1 FROM blocked_sender_moves bm
                   WHERE bm.account_id = m.account_id AND bm.message_id = m.id
               )
             ORDER BY m.account_id, m.thread_id",
        )
        .map_err(|e| format!("prepare blocked inbox lookup: {e}"))?;
    let rows = stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })
        .map_err(|e| format!("blocked inbox lookup: {e}"))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("blocked inbox row: {e}"))?;
    Ok(group_by_thread(rows))
}

/// Every inbox message from `sender_address`, on any account and whatever
/// its date, that the sweep has not handled. Run once when the user blocks
/// the address, so copies that reached the other accounts just before the
/// click go to Spam too. Walks each account's inbox through
/// `idx_message_folders_folder`, which one click can afford but a wakeup
/// cannot, hence the separate query.
pub fn inbox_threads_from(
    conn: &WriteConn<'_>,
    sender_address: &str,
) -> Result<Vec<BlockedInboxThread>, String> {
    let address = normalize_sender_address(sender_address);
    let mut stmt = conn
        .prepare(
            "SELECT m.account_id, m.thread_id, m.id
             FROM accounts a
             CROSS JOIN message_folders mf INDEXED BY idx_message_folders_folder
               ON mf.account_id = a.id AND mf.folder_id = 'INBOX'
             CROSS JOIN messages m
               ON m.account_id = mf.account_id AND m.id = mf.message_id
             WHERE lower(trim(m.from_address)) = ?1
               AND NOT EXISTS (
                   SELECT 1 FROM wanted_senders w
                   WHERE w.account_id = m.account_id AND w.address = lower(trim(m.from_address))
               )
               AND NOT EXISTS (
                   SELECT 1 FROM blocked_sender_moves bm
                   WHERE bm.account_id = m.account_id AND bm.message_id = m.id
               )
             ORDER BY m.account_id, m.thread_id",
        )
        .map_err(|e| format!("prepare blocked catch-up: {e}"))?;
    let rows = stmt
        .query_map([&address], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })
        .map_err(|e| format!("blocked catch-up: {e}"))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("blocked catch-up row: {e}"))?;
    Ok(group_by_thread(rows))
}

/// Fold (account, thread, message) rows sorted by account then thread into
/// one entry per thread.
fn group_by_thread(rows: Vec<(String, String, String)>) -> Vec<BlockedInboxThread> {
    let mut threads: Vec<BlockedInboxThread> = Vec::new();
    for (account_id, thread_id, message_id) in rows {
        match threads.last_mut() {
            Some(last) if last.account_id == account_id && last.thread_id == thread_id => {
                last.message_ids.push(message_id);
            }
            _ => threads.push(BlockedInboxThread {
                account_id,
                thread_id,
                message_ids: vec![message_id],
            }),
        }
    }
    threads
}

/// Remember that these messages were sent to Spam by the block sweep.
pub fn record_blocked_moves(
    conn: &WriteConn<'_>,
    account_id: &str,
    message_ids: &[String],
) -> Result<(), String> {
    for message_id in message_ids {
        conn.execute(
            "INSERT OR IGNORE INTO blocked_sender_moves (account_id, message_id) VALUES (?1, ?2)",
            params![account_id, message_id],
        )
        .map_err(|e| format!("record blocked move: {e}"))?;
    }
    Ok(())
}

pub async fn db_block_sender(
    db: &WriterPool,
    account_id: String,
    sender_address: String,
) -> Result<bool, String> {
    db.with_write(move |conn| block_sender(conn, &account_id, &sender_address))
        .await
}

pub async fn db_unblock_sender(
    db: &WriterPool,
    sender_address: String,
) -> Result<Vec<DbBlockedSender>, String> {
    db.with_write(move |conn| unblock_sender(conn, &sender_address))
        .await
}

pub async fn db_set_blocked_sender_rule_id(
    db: &WriterPool,
    account_id: String,
    sender_address: String,
    provider_rule_id: Option<String>,
) -> Result<(), String> {
    db.with_write(move |conn| {
        set_blocked_sender_rule_id(
            conn,
            &account_id,
            &sender_address,
            provider_rule_id.as_deref(),
        )
    })
    .await
}

pub async fn db_list_blocked_senders(
    db: &WriterPool,
    account_id: String,
) -> Result<Vec<DbBlockedSender>, String> {
    db.with_write(move |conn| list_blocked_senders(conn, &account_id))
        .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;

    fn open_with_account() -> Connection {
        let raw = Connection::open_in_memory().expect("open");
        crate::db::migrations::run_all(&raw).expect("migrate");
        raw.execute(
            "INSERT INTO accounts (id, email, provider) VALUES ('acc', 'me@example.com', 'imap')",
            [],
        )
        .expect("account");
        raw
    }

    #[test]
    fn blocking_is_case_insensitive_and_idempotent() {
        let raw = open_with_account();
        let conn = WriteConn::from_raw(&raw);
        assert!(block_sender(&conn, "acc", " Spammer@Example.COM ").expect("first block"));
        assert!(!block_sender(&conn, "acc", "spammer@example.com").expect("second block"));

        let list = list_blocked_senders(&conn, "acc").expect("list");
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].sender_address, "spammer@example.com");

        let hits = blocked_among(
            &conn,
            "acc",
            &[
                "SPAMMER@example.com".to_owned(),
                "friend@example.com".to_owned(),
            ],
        )
        .expect("lookup");
        assert_eq!(hits, vec!["spammer@example.com".to_owned()]);
    }

    #[test]
    fn unblocking_returns_the_rule_to_remove() {
        let raw = open_with_account();
        let conn = WriteConn::from_raw(&raw);
        block_sender(&conn, "acc", "spammer@example.com").expect("block");
        set_blocked_sender_rule_id(&conn, "acc", "spammer@example.com", Some("rule-1"))
            .expect("set rule");

        let removed = unblock_sender(&conn, "Spammer@example.com").expect("unblock");
        assert_eq!(removed.len(), 1);
        assert_eq!(removed[0].provider_rule_id.as_deref(), Some("rule-1"));
        assert!(list_blocked_senders(&conn, "acc").expect("list").is_empty());
        assert!(
            unblock_sender(&conn, "spammer@example.com")
                .expect("second unblock")
                .is_empty()
        );
    }

    fn add_account(raw: &Connection, id: &str) {
        raw.execute(
            "INSERT INTO accounts (id, email, provider) VALUES (?1, ?1 || '@example.com', 'imap')",
            [id],
        )
        .expect("account");
    }

    #[test]
    fn a_block_holds_on_every_account_and_an_unblock_lifts_it_everywhere() {
        let raw = open_with_account();
        add_account(&raw, "acc2");
        let conn = WriteConn::from_raw(&raw);
        assert!(block_sender(&conn, "acc", "spammer@example.com").expect("block"));
        assert_eq!(list_blocked_senders(&conn, "acc2").expect("list").len(), 1);

        // An account added after the block gets it, dated like the first.
        raw.execute("UPDATE blocked_senders SET created_at = 1000", [])
            .expect("fix block time");
        add_account(&raw, "acc3");
        assert_eq!(spread_blocks_to_all_accounts(&conn).expect("spread"), 1);
        assert_eq!(
            spread_blocks_to_all_accounts(&conn).expect("spread again"),
            0
        );
        let late = list_blocked_senders(&conn, "acc3").expect("list");
        assert_eq!(late.len(), 1);
        assert_eq!(late[0].created_at, 1000);

        let removed = unblock_sender(&conn, "spammer@example.com").expect("unblock");
        assert_eq!(removed.len(), 3);
        assert_eq!(spread_blocks_to_all_accounts(&conn).expect("spread"), 0);
        for account in ["acc", "acc2", "acc3"] {
            assert!(
                list_blocked_senders(&conn, account)
                    .expect("list")
                    .is_empty()
            );
        }
    }

    /// One inbox thread with one message from `from` dated `date_ms`.
    fn add_inbox_message(
        raw: &Connection,
        thread_id: &str,
        message_id: &str,
        from: &str,
        date_ms: i64,
    ) {
        raw.execute(
            "INSERT OR IGNORE INTO folders (account_id, id, name) VALUES ('acc', 'INBOX', 'Inbox')",
            [],
        )
        .expect("inbox folder");
        raw.execute(
            "INSERT OR IGNORE INTO threads (id, account_id) VALUES (?1, 'acc')",
            [thread_id],
        )
        .expect("thread");
        raw.execute(
            "INSERT INTO messages (id, account_id, thread_id, from_address, date)
             VALUES (?1, 'acc', ?2, ?3, ?4)",
            rusqlite::params![message_id, thread_id, from, date_ms],
        )
        .expect("message");
        raw.execute(
            "INSERT INTO message_folders (account_id, message_id, folder_id) VALUES ('acc', ?1, 'INBOX')",
            [message_id],
        )
        .expect("message folder");
    }

    #[test]
    fn inbox_exceptions_only_rescue_new_junk_from_the_same_address_and_account() {
        let raw = open_with_account();
        add_account(&raw, "other");
        let conn = WriteConn::from_raw(&raw);
        let address = "ann@example.test";
        let junk = |account: &str, id: &str, sender: &str, date: i64, auth: Option<&str>| {
            raw.execute(
                "INSERT OR IGNORE INTO folders (account_id,id,name) VALUES (?1,'SPAM','Junk')",
                [account],
            )
            .expect("folder");
            raw.execute(
                "INSERT OR IGNORE INTO threads (account_id,id) VALUES (?1,'mixed')",
                [account],
            )
            .expect("thread");
            raw.execute("INSERT INTO messages (account_id,id,thread_id,from_address,date,auth_results) VALUES (?1,?2,'mixed',?3,?4,?5)",
                params![account,id,sender,date,auth]).expect("message");
            raw.execute("INSERT INTO message_folders(account_id,message_id,folder_id) VALUES (?1,?2,'SPAM')",[account,id]).expect("junk");
        };
        junk("acc", "clicked", address, 50, None);
        assert!(check_junk_sender(&conn, "acc", "mixed", "clicked", "else@example.test").is_err());
        assert!(check_junk_sender(&conn, "acc", "mixed", "clicked", address).is_ok());
        remember_wanted_sender(&conn, "acc", " Ann@Example.test ", 100).expect("remember");
        junk("acc", "old", address, 49, None);
        junk("acc", "spoof", address, 101, Some("mx; DMARC = fail"));
        assert!(check_junk_sender(&conn, "acc", "mixed", "spoof", address).is_err());
        junk("acc", "someone", "bob@example.test", 102, None);
        junk("other", "copy", address, 104, None);
        junk(
            "acc",
            "next",
            "ANN@example.test",
            105,
            Some("mx; dmarc=pass"),
        );
        let selected = wanted_junk(&conn).expect("pending");
        assert_eq!(
            selected,
            vec![BlockedInboxThread {
                account_id: "acc".into(),
                thread_id: "mixed".into(),
                message_ids: vec!["next".into()]
            }]
        );
        finish_wanted_mail(&conn, "acc", &selected[0].message_ids).expect("done");
        raw.execute("DELETE FROM message_folders WHERE message_id='next'", [])
            .expect("remove");
        raw.execute(
            "INSERT INTO message_folders VALUES ('acc','next','SPAM')",
            [],
        )
        .expect("resync");
        assert!(wanted_junk(&conn).expect("once").is_empty());
        block_sender(&conn, "acc", address).expect("revoke");
        junk("acc", "blocked", address, 107, None);
        assert!(wanted_junk(&conn).expect("revoked").is_empty());
    }

    #[test]
    fn the_sweep_takes_only_mail_received_after_the_block_and_only_once() {
        let raw = open_with_account();
        let conn = WriteConn::from_raw(&raw);
        block_sender(&conn, "acc", "spammer@example.com").expect("block");
        raw.execute("UPDATE blocked_senders SET created_at = 1000", [])
            .expect("fix block time");

        add_inbox_message(&raw, "t-old", "m-old", "spammer@example.com", 999_000);
        add_inbox_message(&raw, "t-new", "m-new", " Spammer@Example.com ", 1_000_000);
        add_inbox_message(
            &raw,
            "t-friend",
            "m-friend",
            "friend@example.com",
            2_000_000,
        );

        let found = blocked_inbox_threads(&conn).expect("sweep");
        assert_eq!(
            found,
            vec![BlockedInboxThread {
                account_id: "acc".into(),
                thread_id: "t-new".into(),
                message_ids: vec!["m-new".into()],
            }]
        );

        record_blocked_moves(&conn, "acc", &found[0].message_ids).expect("record");
        assert!(
            blocked_inbox_threads(&conn)
                .expect("second sweep")
                .is_empty()
        );
    }

    #[test]
    fn blocking_catches_inbox_copies_on_every_account_whatever_their_date() {
        let raw = open_with_account();
        add_account(&raw, "acc2");
        let conn = WriteConn::from_raw(&raw);
        add_inbox_message(&raw, "t-here", "m-here", "spammer@example.com", 1_000);
        raw.execute_batch(
            "INSERT INTO folders (account_id, id, name) VALUES ('acc2', 'INBOX', 'Inbox');
             INSERT INTO threads (id, account_id) VALUES ('t-there', 'acc2');
             INSERT INTO messages (id, account_id, thread_id, from_address, date)
               VALUES ('m-there', 'acc2', 't-there', 'Spammer@Example.com', 2000);
             INSERT INTO message_folders (account_id, message_id, folder_id)
               VALUES ('acc2', 'm-there', 'INBOX');",
        )
        .expect("second account mail");
        block_sender(&conn, "acc", "spammer@example.com").expect("block");

        // Both copies predate the block, so the wakeup sweep leaves them...
        assert!(blocked_inbox_threads(&conn).expect("sweep").is_empty());
        // ...and the catch-up run at block time takes them, on both accounts.
        let caught = inbox_threads_from(&conn, " SPAMMER@example.com").expect("catch-up");
        let accounts: Vec<&str> = caught.iter().map(|t| t.account_id.as_str()).collect();
        assert_eq!(accounts, vec!["acc", "acc2"]);

        for thread in &caught {
            record_blocked_moves(&conn, &thread.account_id, &thread.message_ids).expect("record");
        }
        assert!(
            inbox_threads_from(&conn, "spammer@example.com")
                .expect("second catch-up")
                .is_empty()
        );
    }

    #[test]
    fn the_sweep_reads_messages_through_the_date_index() {
        let raw = open_with_account();
        let plan: Vec<String> = raw
            .prepare(
                "EXPLAIN QUERY PLAN
                 SELECT m.id FROM blocked_senders b
                 CROSS JOIN messages m INDEXED BY idx_messages_date
                   ON m.account_id = b.account_id AND m.date >= b.created_at * 1000
                 CROSS JOIN message_folders mf
                   ON mf.account_id = m.account_id AND mf.message_id = m.id
                  AND mf.folder_id = 'INBOX'
                 WHERE lower(trim(m.from_address)) = b.sender_address",
            )
            .expect("explain")
            .query_map([], |row| row.get::<_, String>(3))
            .expect("plan rows")
            .collect::<Result<_, _>>()
            .expect("plan");
        let joined = plan.join(" | ");
        assert!(
            joined.contains("idx_messages_date"),
            "expected the date index, got: {joined}"
        );
        assert!(
            !joined.contains("SCAN mf") && !joined.contains("SCAN m "),
            "no table may be scanned whole, got: {joined}"
        );
    }

    #[test]
    fn an_empty_address_is_refused() {
        let raw = open_with_account();
        let conn = WriteConn::from_raw(&raw);
        assert!(block_sender(&conn, "acc", "   ").is_err());
    }

    #[test]
    fn deleting_the_account_drops_its_blocks() {
        let raw = open_with_account();
        raw.execute_batch("PRAGMA foreign_keys = ON;")
            .expect("foreign keys");
        block_sender(&WriteConn::from_raw(&raw), "acc", "spammer@example.com").expect("block");
        raw.execute("DELETE FROM accounts WHERE id = 'acc'", [])
            .expect("delete account");
        let count: i64 = raw
            .query_row("SELECT COUNT(*) FROM blocked_senders", [], |row| row.get(0))
            .expect("count");
        assert_eq!(count, 0);
    }
}
