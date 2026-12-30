#![cfg(test)]

use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use super::context::ActionContext;
use super::outcome::{ActionError, ActionOutcome, RemoteFailureKind};
use db::db::params;

// ── Test helpers ────────────────────────────────────────────────────

/// Create a minimal ActionContext backed by in-memory DBs + temp dirs.
/// Returns (ctx, _tmpdir) - keep _tmpdir alive for the test duration.
pub(crate) fn make_test_ctx() -> (ActionContext, tempfile::TempDir) {
    let tmp = tempfile::tempdir().expect("tempdir");

    // Main DB with full migrations
    let write_db = service_state::WriteDbState::from_pool(
        db::db::open_writer_pool(tmp.path()).expect("open writer pool"),
    );
    let db = db::db::open_reader_pool(tmp.path()).expect("open reader pool");

    // Stores: tempdir-backed
    let body_store = store::body_store::BodyStoreReadState::init(tmp.path()).expect("body store");
    let inline_images = store::inline_image_store::InlineImageStoreReadState::init(tmp.path())
        .expect("inline images");
    let search = search::SearchReadState::init(tmp.path()).expect("search");

    let ctx = ActionContext {
        db,
        write_db,
        body_store,
        inline_images,
        search,
        encryption_key: [0u8; 32],
        suppress_pending_enqueue: false,
        only_messages: None,
        in_flight: Arc::new(Mutex::new(HashSet::new())),
    };
    (ctx, tmp)
}

fn with_test_conn<T>(ctx: &ActionContext, f: impl FnOnce(&db::db::WriteConn<'_>) -> T) -> T {
    ctx.write_db
        .with_write_sync(|conn| Ok(f(conn)))
        .expect("test db access")
}

/// Insert a test account row (needed for FK constraints on pending_operations).
fn insert_test_account(ctx: &ActionContext, account_id: &str) {
    with_test_conn(ctx, |conn| {
        conn.execute(
            "INSERT INTO accounts (id, email, provider, is_active) VALUES (?1, ?2, ?3, 1)",
            params![account_id, format!("{account_id}@test.com"), "gmail_api"],
        )
        .expect("insert account");
        for (folder_id, name) in [("INBOX", "Inbox"), ("TRASH", "Trash"), ("SPAM", "Spam")] {
            conn.execute(
                "INSERT OR IGNORE INTO folders (account_id, id, name, is_undeletable)
                 VALUES (?1, ?2, ?3, 1)",
                params![account_id, folder_id, name],
            )
            .expect("insert folder");
        }
    });
}

/// Insert a test thread row.
fn insert_test_thread(ctx: &ActionContext, account_id: &str, thread_id: &str) {
    with_test_conn(ctx, |conn| {
        conn.execute(
            "INSERT OR IGNORE INTO threads (id, account_id, subject, snippet, last_message_at, is_read, is_starred) \
             VALUES (?1, ?2, 'test', '', 0, 0, 0)",
            params![thread_id, account_id],
        )
        .expect("insert thread");
    });
}

/// Insert a thread_folders row.
fn insert_thread_folder(ctx: &ActionContext, account_id: &str, thread_id: &str, folder_id: &str) {
    with_test_conn(ctx, |conn| {
        conn.execute(
            "INSERT OR IGNORE INTO thread_folders (account_id, thread_id, folder_id) VALUES (?1, ?2, ?3)",
            params![account_id, thread_id, folder_id],
        )
        .expect("insert thread_folder");
    });
}

/// Check if a thread_folders row exists.
fn has_thread_folder(
    ctx: &ActionContext,
    account_id: &str,
    thread_id: &str,
    folder_id: &str,
) -> bool {
    with_test_conn(ctx, |conn| {
        let count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM thread_folders WHERE account_id = ?1 AND thread_id = ?2 AND folder_id = ?3",
                params![account_id, thread_id, folder_id],
                |row| row.get(0),
            )
            .expect("query");
        count > 0
    })
}

/// Get thread.is_starred value.
fn get_thread_starred(ctx: &ActionContext, account_id: &str, thread_id: &str) -> bool {
    with_test_conn(ctx, |conn| {
        conn.query_row(
            "SELECT is_starred FROM threads WHERE account_id = ?1 AND id = ?2",
            params![account_id, thread_id],
            |row| row.get::<_, bool>(0),
        )
        .expect("query")
    })
}

/// Count pending ops for a resource.
fn count_pending_ops(
    ctx: &ActionContext,
    account_id: &str,
    resource_id: &str,
    op_type: &str,
) -> i64 {
    with_test_conn(ctx, |conn| {
        conn.query_row(
            "SELECT COUNT(*) FROM pending_operations \
             WHERE account_id = ?1 AND resource_id = ?2 AND operation_type = ?3 \
               AND status IN ('pending', 'executing')",
            params![account_id, resource_id, op_type],
            |row| row.get(0),
        )
        .expect("query")
    })
}

// ── FlightGuard tests ───────────────────────────────────────────────

#[test]
fn flight_guard_acquire_and_release() {
    let (ctx, _tmp) = make_test_ctx();

    // Acquire succeeds
    let guard = ctx.try_acquire_flight("acc1", "thread1");
    assert!(guard.is_some(), "first acquire should succeed");
    assert!(ctx.is_in_flight("acc1", "thread1"));

    // Second acquire for same thread fails
    let guard2 = ctx.try_acquire_flight("acc1", "thread1");
    assert!(guard2.is_none(), "duplicate acquire should fail");

    // Different thread succeeds
    let guard3 = ctx.try_acquire_flight("acc1", "thread2");
    assert!(guard3.is_some());

    // Drop first guard - thread1 released
    drop(guard);
    assert!(!ctx.is_in_flight("acc1", "thread1"));

    // Can re-acquire after drop
    let guard4 = ctx.try_acquire_flight("acc1", "thread1");
    assert!(guard4.is_some());

    drop(guard3);
    drop(guard4);
}

#[test]
fn flight_guard_different_accounts_independent() {
    let (ctx, _tmp) = make_test_ctx();

    let g1 = ctx.try_acquire_flight("acc1", "thread1");
    let g2 = ctx.try_acquire_flight("acc2", "thread1");
    assert!(g1.is_some());
    assert!(
        g2.is_some(),
        "same thread_id on different accounts should be independent"
    );
    drop(g1);
    drop(g2);
}

#[tokio::test]
async fn pending_op_retry_is_not_refused_by_its_own_flight_guard() {
    let (ctx, _tmp) = make_test_ctx();
    insert_test_account(&ctx, "acc1");
    insert_test_thread(&ctx, "acc1", "t1");
    with_test_conn(&ctx, |conn| {
        db::db::pending_ops::db_pending_ops_enqueue_sync(
            conn,
            "op1",
            "acc1",
            "star",
            "t1",
            r#"{"starred":true}"#,
            10,
        )
        .expect("enqueue star");
    });

    super::pending::process_pending_ops(&ctx, None).await;

    assert!(get_thread_starred(&ctx, "acc1", "t1"));
    assert!(!ctx.is_in_flight("acc1", "t1"));
}

// ── Local mutation tests ────────────────────────────────────────────

#[tokio::test]
async fn archive_local_removes_inbox_label() {
    let (ctx, _tmp) = make_test_ctx();
    insert_test_account(&ctx, "acc1");
    insert_test_thread(&ctx, "acc1", "t1");
    insert_thread_folder(&ctx, "acc1", "t1", "INBOX");
    assert!(has_thread_folder(&ctx, "acc1", "t1", "INBOX"));

    let result = super::archive::archive_local(&ctx, "acc1", "t1").await;
    assert!(result.is_ok());
    assert!(!has_thread_folder(&ctx, "acc1", "t1", "INBOX"));
}

#[tokio::test]
async fn archive_local_is_idempotent() {
    let (ctx, _tmp) = make_test_ctx();
    insert_test_account(&ctx, "acc1");
    insert_test_thread(&ctx, "acc1", "t1");
    // No INBOX label - archive is a no-op but should not error
    let result = super::archive::archive_local(&ctx, "acc1", "t1").await;
    assert!(result.is_ok());
}

#[tokio::test]
async fn star_local_sets_flag() {
    let (ctx, _tmp) = make_test_ctx();
    insert_test_account(&ctx, "acc1");
    insert_test_thread(&ctx, "acc1", "t1");
    assert!(!get_thread_starred(&ctx, "acc1", "t1"));

    let result = super::star::star_local(&ctx, "acc1", "t1", true).await;
    assert!(result.is_ok());
    assert!(get_thread_starred(&ctx, "acc1", "t1"));

    // Unstar
    let result = super::star::star_local(&ctx, "acc1", "t1", false).await;
    assert!(result.is_ok());
    assert!(!get_thread_starred(&ctx, "acc1", "t1"));
}

#[tokio::test]
async fn trash_local_removes_inbox_adds_trash() {
    let (ctx, _tmp) = make_test_ctx();
    insert_test_account(&ctx, "acc1");
    insert_test_thread(&ctx, "acc1", "t1");
    insert_thread_folder(&ctx, "acc1", "t1", "INBOX");

    let result = super::trash::trash_local(&ctx, "acc1", "t1").await;
    assert!(result.is_ok());
    assert!(!has_thread_folder(&ctx, "acc1", "t1", "INBOX"));
    assert!(has_thread_folder(&ctx, "acc1", "t1", "TRASH"));
}

#[tokio::test]
async fn a_rejected_trash_puts_the_thread_back() {
    use super::local_snapshot::{capture, settle_remote_failure};
    use super::operation::MailOperation;

    let (ctx, _tmp) = make_test_ctx();
    insert_test_account(&ctx, "acc1");
    insert_test_thread(&ctx, "acc1", "t1");
    insert_thread_folder(&ctx, "acc1", "t1", "INBOX");

    let snapshot = capture(&ctx, &MailOperation::Trash, "acc1", "t1")
        .await
        .expect("snapshot");
    super::trash::trash_local(&ctx, "acc1", "t1")
        .await
        .expect("trash locally");
    super::star::star_local(&ctx, "acc1", "t1", true)
        .await
        .expect("star locally");

    let outcome = settle_remote_failure(
        &ctx,
        snapshot,
        ActionOutcome::LocalOnly {
            retryable: false,
            reason: ActionError::remote_with_kind(RemoteFailureKind::Permanent, "HTTP 400"),
        },
    )
    .await;

    assert!(outcome.is_failed());
    assert!(has_thread_folder(&ctx, "acc1", "t1", "INBOX"));
    assert!(!has_thread_folder(&ctx, "acc1", "t1", "TRASH"));
    assert!(!get_thread_starred(&ctx, "acc1", "t1"));
}

/// File the thread's one message in the Inbox, as a Graph or JMAP sync does.
fn insert_inbox_message(ctx: &ActionContext, account_id: &str, thread_id: &str) {
    with_test_conn(ctx, |conn| {
        conn.execute(
            "INSERT INTO messages (id, account_id, thread_id, date, is_read) \
             VALUES ('m1', ?1, ?2, 1, 0)",
            params![account_id, thread_id],
        )
        .expect("insert message");
        conn.execute(
            "INSERT INTO message_folders (account_id, message_id, folder_id) \
             VALUES (?1, 'm1', 'INBOX')",
            params![account_id],
        )
        .expect("insert message folder");
    });
}

/// A conversation as Graph syncs it: a mail received in the Inbox and the
/// user's reply in Sent, both messages of one thread.
fn insert_answered_conversation(ctx: &ActionContext, account_id: &str, thread_id: &str) {
    with_test_conn(ctx, |conn| {
        conn.execute(
            "INSERT OR IGNORE INTO folders (account_id, id, name, is_undeletable) \
             VALUES (?1, 'SENT', 'Sent', 1)",
            params![account_id],
        )
        .expect("insert sent folder");
    });
    insert_inbox_message(ctx, account_id, thread_id);
    insert_thread_folder(ctx, account_id, thread_id, "INBOX");
    insert_thread_folder(ctx, account_id, thread_id, "SENT");
    with_test_conn(ctx, |conn| {
        conn.execute(
            "INSERT INTO messages (id, account_id, thread_id, date, is_read) \
             VALUES ('m2', ?1, ?2, 2, 1)",
            params![account_id, thread_id],
        )
        .expect("insert reply");
        conn.execute(
            "INSERT INTO message_folders (account_id, message_id, folder_id) \
             VALUES (?1, 'm2', 'SENT')",
            params![account_id],
        )
        .expect("insert reply folder");
    });
}

fn target_ids(targets: Vec<conduit_types::ObjectId>) -> Vec<String> {
    targets.into_iter().map(|target| target.0).collect()
}

#[tokio::test]
async fn a_conversation_deleted_from_the_inbox_keeps_the_replies_sent() {
    use super::dispatch_target::resolve_move_targets;
    use super::operation::MailOperation;
    use crate::conduit::ConduitProviderKind;
    use common::typed_ids::FolderId;

    let (ctx, _tmp) = make_test_ctx();
    insert_test_account(&ctx, "acc1");
    insert_test_thread(&ctx, "acc1", "t1");
    insert_answered_conversation(&ctx, "acc1", "t1");
    let targets = |op: MailOperation| {
        let ctx = &ctx;
        async move {
            target_ids(
                resolve_move_targets(ctx, "acc1", "t1", ConduitProviderKind::Graph, &op)
                    .await
                    .expect("targets"),
            )
        }
    };
    let to_trash_from = |source: &str| MailOperation::MoveToFolder {
        dest: FolderId::from("TRASH"),
        source: Some(FolderId::from(source)),
    };

    // Out of the Inbox: the mail received, not the reply in Sent.
    assert_eq!(targets(to_trash_from("INBOX")).await, ["m1"]);
    // Out of Sent: the reply alone.
    assert_eq!(targets(to_trash_from("SENT")).await, ["m2"]);
    // From a view that names no folder: the whole conversation.
    assert_eq!(targets(MailOperation::Trash).await, ["m1", "m2"]);
    // A folder none of its messages is filed in: the whole conversation
    // rather than a move that takes nothing.
    assert_eq!(targets(to_trash_from("archive")).await, ["m1", "m2"]);

    // The local side agrees: the thread leaves the Inbox and stays in Sent.
    super::move_to_folder::move_local(
        &ctx,
        "acc1",
        "t1",
        &FolderId::from("TRASH"),
        Some(&FolderId::from("INBOX")),
    )
    .await
    .expect("move locally");
    assert!(!has_thread_folder(&ctx, "acc1", "t1", "INBOX"));
    assert!(has_thread_folder(&ctx, "acc1", "t1", "TRASH"));
    assert!(has_thread_folder(&ctx, "acc1", "t1", "SENT"));
}

/// Two mails sent one after the other in one conversation, as a list of
/// Sent showing one row per message lists them: `s1` then `s2`, both
/// unread so that flags can be seen to change on one only.
fn insert_two_sent_mails(ctx: &ActionContext, account_id: &str, thread_id: &str) {
    with_test_conn(ctx, |conn| {
        conn.execute(
            "INSERT OR IGNORE INTO folders (account_id, id, name, is_undeletable) \
             VALUES (?1, 'SENT', 'Sent', 1)",
            params![account_id],
        )
        .expect("insert sent folder");
        for (id, date) in [("s1", 1), ("s2", 2)] {
            conn.execute(
                "INSERT INTO messages (id, account_id, thread_id, date, is_read) \
                 VALUES (?1, ?2, ?3, ?4, 0)",
                params![id, account_id, thread_id, date],
            )
            .expect("insert sent mail");
            conn.execute(
                "INSERT INTO message_folders (account_id, message_id, folder_id) \
                 VALUES (?1, ?2, 'SENT')",
                params![account_id, id],
            )
            .expect("insert sent mail folder");
        }
    });
    insert_thread_folder(ctx, account_id, thread_id, "SENT");
}

fn message_folders(ctx: &ActionContext, account_id: &str, message_id: &str) -> Vec<String> {
    with_test_conn(ctx, |conn| {
        let mut stmt = conn
            .prepare(
                "SELECT folder_id FROM message_folders \
                 WHERE account_id = ?1 AND message_id = ?2 ORDER BY folder_id",
            )
            .expect("prepare");
        stmt.query_map(params![account_id, message_id], |row| {
            row.get::<_, String>(0)
        })
        .expect("query")
        .collect::<Result<Vec<_>, _>>()
        .expect("rows")
    })
}

fn message_is_read(ctx: &ActionContext, account_id: &str, message_id: &str) -> bool {
    with_test_conn(ctx, |conn| {
        conn.query_row(
            "SELECT is_read FROM messages WHERE account_id = ?1 AND id = ?2",
            params![account_id, message_id],
            |row| row.get::<_, bool>(0),
        )
        .expect("query")
    })
}

#[tokio::test]
async fn deleting_one_of_two_sent_mails_leaves_the_other_in_sent() {
    use super::dispatch_target::resolve_move_targets;
    use super::operation::MailOperation;
    use crate::conduit::ConduitProviderKind;
    use common::typed_ids::FolderId;

    let (ctx, _tmp) = make_test_ctx();
    insert_test_account(&ctx, "acc1");
    insert_test_thread(&ctx, "acc1", "t1");
    insert_two_sent_mails(&ctx, "acc1", "t1");
    let ctx = ActionContext {
        only_messages: Some(vec!["s1".to_owned()].into()),
        ..ctx
    };
    let delete = MailOperation::MoveToFolder {
        dest: FolderId::from("TRASH"),
        source: Some(FolderId::from("SENT")),
    };

    // The provider is asked to move the first mail alone.
    let targets = resolve_move_targets(&ctx, "acc1", "t1", ConduitProviderKind::Graph, &delete)
        .await
        .expect("targets");
    assert_eq!(target_ids(targets), ["s1"]);

    // Locally, the first mail goes to the trash and the second stays in
    // Sent: the conversation is in both folders.
    let changed = super::some_messages::write(&ctx, &delete, "acc1", "t1", &["s1".to_owned()])
        .await
        .expect("write");
    assert!(changed);
    assert_eq!(message_folders(&ctx, "acc1", "s1"), ["TRASH"]);
    assert_eq!(message_folders(&ctx, "acc1", "s2"), ["SENT"]);
    assert!(has_thread_folder(&ctx, "acc1", "t1", "SENT"));
    assert!(has_thread_folder(&ctx, "acc1", "t1", "TRASH"));

    // Marking it read marks it alone; the conversation stays unread.
    let read = MailOperation::SetRead { to: true };
    super::some_messages::write(&ctx, &read, "acc1", "t1", &["s1".to_owned()])
        .await
        .expect("mark read");
    assert!(message_is_read(&ctx, "acc1", "s1"));
    assert!(!message_is_read(&ctx, "acc1", "s2"));

    // Deleting it for good takes it alone; the conversation stays.
    super::some_messages::write(
        &ctx,
        &MailOperation::PermanentDelete,
        "acc1",
        "t1",
        &["s1".to_owned()],
    )
    .await
    .expect("delete for good");
    assert!(message_folders(&ctx, "acc1", "s1").is_empty());
    assert_eq!(message_folders(&ctx, "acc1", "s2"), ["SENT"]);
    ctx.verify_thread_exists("acc1", "t1")
        .expect("the conversation keeps its other mail");
}

/// What a sync pass touching the thread does to its folders.
fn sync_recompute(ctx: &ActionContext, account_id: &str, thread_id: &str) {
    ctx.write_db
        .with_write_sync(|conn| {
            let tx = conn.transaction().map_err(|e| e.to_string())?;
            db::db::queries_extra::recompute_thread_folders_from_messages(
                &tx, account_id, thread_id,
            )?;
            tx.commit().map_err(|e| e.to_string())
        })
        .expect("recompute thread folders");
}

#[tokio::test]
async fn a_sync_pass_after_a_local_trash_keeps_the_thread_out_of_the_inbox() {
    let (ctx, _tmp) = make_test_ctx();
    insert_test_account(&ctx, "acc1");
    insert_test_thread(&ctx, "acc1", "t1");
    insert_thread_folder(&ctx, "acc1", "t1", "INBOX");
    insert_inbox_message(&ctx, "acc1", "t1");

    super::trash::trash_local(&ctx, "acc1", "t1")
        .await
        .expect("trash locally");
    sync_recompute(&ctx, "acc1", "t1");

    assert!(!has_thread_folder(&ctx, "acc1", "t1", "INBOX"));
    assert!(has_thread_folder(&ctx, "acc1", "t1", "TRASH"));
}

#[tokio::test]
async fn a_sync_pass_after_a_local_archive_keeps_the_thread_out_of_the_inbox() {
    let (ctx, _tmp) = make_test_ctx();
    insert_test_account(&ctx, "acc1");
    insert_test_thread(&ctx, "acc1", "t1");
    insert_thread_folder(&ctx, "acc1", "t1", "INBOX");
    insert_inbox_message(&ctx, "acc1", "t1");

    super::archive::archive_local(&ctx, "acc1", "t1")
        .await
        .expect("archive locally");
    sync_recompute(&ctx, "acc1", "t1");

    assert!(!has_thread_folder(&ctx, "acc1", "t1", "INBOX"));
}

#[tokio::test]
async fn a_rejected_trash_files_the_messages_back_too() {
    use super::local_snapshot::{capture, settle_remote_failure};
    use super::operation::MailOperation;

    let (ctx, _tmp) = make_test_ctx();
    insert_test_account(&ctx, "acc1");
    insert_test_thread(&ctx, "acc1", "t1");
    insert_thread_folder(&ctx, "acc1", "t1", "INBOX");
    insert_inbox_message(&ctx, "acc1", "t1");

    let snapshot = capture(&ctx, &MailOperation::Trash, "acc1", "t1")
        .await
        .expect("snapshot");
    super::trash::trash_local(&ctx, "acc1", "t1")
        .await
        .expect("trash locally");
    let outcome = settle_remote_failure(
        &ctx,
        snapshot,
        ActionOutcome::LocalOnly {
            retryable: false,
            reason: ActionError::remote_with_kind(RemoteFailureKind::Permanent, "HTTP 400"),
        },
    )
    .await;
    sync_recompute(&ctx, "acc1", "t1");

    assert!(outcome.is_failed());
    assert!(has_thread_folder(&ctx, "acc1", "t1", "INBOX"));
    assert!(!has_thread_folder(&ctx, "acc1", "t1", "TRASH"));
}

#[tokio::test]
async fn a_retryable_failure_keeps_the_local_change() {
    use super::local_snapshot::{capture, settle_remote_failure};
    use super::operation::MailOperation;

    let (ctx, _tmp) = make_test_ctx();
    insert_test_account(&ctx, "acc1");
    insert_test_thread(&ctx, "acc1", "t1");
    insert_thread_folder(&ctx, "acc1", "t1", "INBOX");

    let snapshot = capture(&ctx, &MailOperation::Trash, "acc1", "t1")
        .await
        .expect("snapshot");
    super::trash::trash_local(&ctx, "acc1", "t1")
        .await
        .expect("trash locally");

    let outcome = settle_remote_failure(
        &ctx,
        snapshot,
        ActionOutcome::LocalOnly {
            retryable: true,
            reason: ActionError::remote_with_kind(RemoteFailureKind::Transient, "timeout"),
        },
    )
    .await;

    assert!(outcome.is_local_only());
    assert!(has_thread_folder(&ctx, "acc1", "t1", "TRASH"));
}

// ── Public action tests (no provider → LocalOnly) ───────────────────

#[tokio::test]
async fn archive_nonexistent_thread_does_not_succeed() {
    let (ctx, _tmp) = make_test_ctx();
    let outcomes = super::batch::batch_execute(
        &ctx,
        None,
        vec![(
            "nonexistent".to_string(),
            "t1".to_string(),
            super::MailOperation::Archive,
        )],
    )
    .await;
    let outcome = outcomes.into_iter().next().expect("one outcome");
    assert!(
        !outcome.is_success(),
        "archiving nonexistent thread should not return Success, got {outcome:?}"
    );
}

#[tokio::test]
async fn offline_graph_pin_keeps_the_latest_direction_until_confirmed() {
    let (ctx, _dir) = make_test_ctx();
    insert_test_account(&ctx, "acc1");
    insert_test_thread(&ctx, "acc1", "t1");
    with_test_conn(&ctx, |conn| {
        conn.execute(
            "UPDATE accounts SET provider = 'graph' WHERE id = 'acc1'",
            [],
        )
        .expect("configure the test Graph account");
    });
    for pinned in [true, false] {
        assert!(
            super::pin::pin(&ctx, "acc1", "t1", pinned)
                .await
                .is_success()
        );
        super::pending::process_pending_ops(&ctx, None).await;
        with_test_conn(&ctx, |conn| {
            let state: (i64, bool, i64) = conn.query_row(
                "SELECT count(*), json_extract(params, '$.pinned'), retry_count FROM pending_operations
                 WHERE account_id='acc1' AND resource_id='t1' AND operation_type='pin' AND status='pending'",
                [], |row| Ok((row.get(0)?,row.get(1)?,row.get(2)?)),
            ).expect("read the queued pin operation");
            assert_eq!(state, (1, pinned, 1));
        });
    }
}

#[tokio::test]
async fn pin_is_local_only_success() {
    let (ctx, _tmp) = make_test_ctx();
    insert_test_account(&ctx, "acc1");
    insert_test_thread(&ctx, "acc1", "t1");

    let outcome = super::pin::pin(&ctx, "acc1", "t1", true).await;
    assert!(outcome.is_success());
}

#[tokio::test]
async fn snooze_sets_state_and_removes_inbox() {
    let (ctx, _tmp) = make_test_ctx();
    insert_test_account(&ctx, "acc1");
    insert_test_thread(&ctx, "acc1", "t1");
    insert_thread_folder(&ctx, "acc1", "t1", "INBOX");

    let outcome = super::snooze::snooze(&ctx, "acc1", "t1", 1234567890).await;
    assert!(outcome.is_success());
    assert!(!has_thread_folder(&ctx, "acc1", "t1", "INBOX"));

    let (is_snoozed, snooze_until): (bool, i64) = with_test_conn(&ctx, |conn| {
        conn.query_row(
            "SELECT is_snoozed, snooze_until FROM threads WHERE account_id = 'acc1' AND id = 't1'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .expect("query")
    });
    assert!(is_snoozed);
    assert_eq!(snooze_until, 1234567890);
}

#[tokio::test]
async fn unsnooze_restores_inbox() {
    let (ctx, _tmp) = make_test_ctx();
    insert_test_account(&ctx, "acc1");
    insert_test_thread(&ctx, "acc1", "t1");

    // Snooze first
    super::snooze::snooze(&ctx, "acc1", "t1", 999).await;

    // Unsnooze
    let outcome = super::snooze::unsnooze(&ctx, "acc1", "t1").await;
    assert!(outcome.is_success());
    assert!(has_thread_folder(&ctx, "acc1", "t1", "INBOX"));
}

#[tokio::test]
async fn a_sync_pass_after_a_snooze_keeps_the_thread_out_of_the_inbox_until_unsnoozed() {
    let (ctx, _tmp) = make_test_ctx();
    insert_test_account(&ctx, "acc1");
    insert_test_thread(&ctx, "acc1", "t1");
    insert_thread_folder(&ctx, "acc1", "t1", "INBOX");
    insert_inbox_message(&ctx, "acc1", "t1");

    let outcome = super::snooze::snooze(&ctx, "acc1", "t1", 1234567890).await;
    assert!(outcome.is_success());
    sync_recompute(&ctx, "acc1", "t1");
    assert!(!has_thread_folder(&ctx, "acc1", "t1", "INBOX"));

    let outcome = super::snooze::unsnooze(&ctx, "acc1", "t1").await;
    assert!(outcome.is_success());
    sync_recompute(&ctx, "acc1", "t1");
    assert!(has_thread_folder(&ctx, "acc1", "t1", "INBOX"));
}

// ── Pending-ops dedup tests ─────────────────────────────────────────

#[tokio::test]
async fn enqueue_replaces_existing_pending_op() {
    let (ctx, _tmp) = make_test_ctx();
    insert_test_account(&ctx, "acc1");

    // First enqueue
    let outcome = ActionOutcome::LocalOnly {
        reason: ActionError::remote("network error"),
        retryable: true,
    };
    super::pending::enqueue_if_retryable(
        &ctx,
        &outcome,
        "acc1",
        "star",
        "t1",
        r#"{"starred":true}"#,
    )
    .await;
    assert_eq!(count_pending_ops(&ctx, "acc1", "t1", "star"), 1);

    // Second enqueue with opposite params - should replace, not duplicate
    super::pending::enqueue_if_retryable(
        &ctx,
        &outcome,
        "acc1",
        "star",
        "t1",
        r#"{"starred":false}"#,
    )
    .await;
    assert_eq!(count_pending_ops(&ctx, "acc1", "t1", "star"), 1);

    // Verify params were updated to the latest
    let params: String = with_test_conn(&ctx, |conn| {
        conn.query_row(
            "SELECT params FROM pending_operations WHERE account_id = 'acc1' AND resource_id = 't1' AND operation_type = 'star'",
            [],
            |row| row.get(0),
        )
        .expect("query")
    });
    assert_eq!(params, r#"{"starred":false}"#);
}

#[tokio::test]
async fn enqueue_suppressed_when_flag_set() {
    let (mut ctx, _tmp) = make_test_ctx();
    insert_test_account(&ctx, "acc1");
    ctx.suppress_pending_enqueue = true;

    let outcome = ActionOutcome::LocalOnly {
        reason: ActionError::remote("network error"),
        retryable: true,
    };
    super::pending::enqueue_if_retryable(&ctx, &outcome, "acc1", "star", "t1", "{}").await;
    assert_eq!(count_pending_ops(&ctx, "acc1", "t1", "star"), 0);
}

#[tokio::test]
async fn enqueue_skipped_for_permanent_errors() {
    let (ctx, _tmp) = make_test_ctx();
    insert_test_account(&ctx, "acc1");

    let outcome = ActionOutcome::LocalOnly {
        reason: ActionError::remote_with_kind(RemoteFailureKind::Permanent, "forbidden"),
        retryable: true, // policy says retry, but error kind overrides
    };
    super::pending::enqueue_if_retryable(&ctx, &outcome, "acc1", "star", "t1", "{}").await;
    assert_eq!(count_pending_ops(&ctx, "acc1", "t1", "star"), 0);
}

// ── Per-type retry policy tests ─────────────────────────────────────

#[tokio::test]
async fn folder_actions_get_10_max_retries() {
    let (ctx, _tmp) = make_test_ctx();
    insert_test_account(&ctx, "acc1");

    let outcome = ActionOutcome::LocalOnly {
        reason: ActionError::remote("error"),
        retryable: true,
    };
    super::pending::enqueue_if_retryable(&ctx, &outcome, "acc1", "archive", "t1", "{}").await;

    let max: i64 = with_test_conn(&ctx, |conn| {
        conn.query_row(
            "SELECT max_retries FROM pending_operations WHERE resource_id = 't1'",
            [],
            |row| row.get(0),
        )
        .expect("query")
    });
    assert_eq!(max, 10);
}

#[tokio::test]
async fn flag_actions_get_5_max_retries() {
    let (ctx, _tmp) = make_test_ctx();
    insert_test_account(&ctx, "acc1");

    let outcome = ActionOutcome::LocalOnly {
        reason: ActionError::remote("error"),
        retryable: true,
    };
    super::pending::enqueue_if_retryable(&ctx, &outcome, "acc1", "star", "t1", "{}").await;

    let max: i64 = with_test_conn(&ctx, |conn| {
        conn.query_row(
            "SELECT max_retries FROM pending_operations WHERE resource_id = 't1'",
            [],
            |row| row.get(0),
        )
        .expect("query")
    });
    assert_eq!(max, 5);
}

// ── Batch executor tests ────────────────────────────────────────────

#[tokio::test]
async fn batch_pin_is_local_only_success() {
    let (ctx, _tmp) = make_test_ctx();
    insert_test_account(&ctx, "acc1");
    insert_test_thread(&ctx, "acc1", "t1");
    insert_test_thread(&ctx, "acc1", "t2");

    let outcomes = super::batch::batch_execute(
        &ctx,
        None,
        vec![
            (
                "acc1".to_string(),
                "t1".to_string(),
                super::MailOperation::SetPinned { to: true },
            ),
            (
                "acc1".to_string(),
                "t2".to_string(),
                super::MailOperation::SetPinned { to: true },
            ),
        ],
    )
    .await;

    assert_eq!(outcomes.len(), 2);
    assert!(outcomes[0].is_success());
    assert!(outcomes[1].is_success());
}

#[tokio::test]
async fn batch_preserves_target_order() {
    let (ctx, _tmp) = make_test_ctx();
    insert_test_account(&ctx, "acc1");
    insert_test_account(&ctx, "acc2");
    insert_test_thread(&ctx, "acc1", "t1");
    insert_test_thread(&ctx, "acc2", "t2");
    insert_test_thread(&ctx, "acc1", "t3");

    // Mixed accounts - outcomes should be in same order as targets
    let outcomes = super::batch::batch_execute(
        &ctx,
        None,
        vec![
            (
                "acc1".to_string(),
                "t1".to_string(),
                super::MailOperation::SetPinned { to: true },
            ),
            (
                "acc2".to_string(),
                "t2".to_string(),
                super::MailOperation::SetPinned { to: true },
            ),
            (
                "acc1".to_string(),
                "t3".to_string(),
                super::MailOperation::SetPinned { to: true },
            ),
        ],
    )
    .await;

    assert_eq!(outcomes.len(), 3);
    // All should succeed for pin (local-only)
    assert!(outcomes.iter().all(ActionOutcome::is_success));
}

#[tokio::test]
async fn batch_archive_without_accounts_returns_local_only() {
    let (ctx, _tmp) = make_test_ctx();
    // No sync runtime means no resident engine handle, so the batch takes the
    // degraded path.

    let outcomes = super::batch::batch_execute(
        &ctx,
        None,
        vec![
            (
                "nonexistent".to_string(),
                "t1".to_string(),
                super::MailOperation::Archive,
            ),
            (
                "nonexistent".to_string(),
                "t2".to_string(),
                super::MailOperation::Archive,
            ),
        ],
    )
    .await;

    assert_eq!(outcomes.len(), 2);
    // Both should be LocalOnly or Failed.
    for o in &outcomes {
        assert!(o.is_local_only() || o.is_failed());
    }
}

#[tokio::test]
async fn batch_respects_flight_guard() {
    let (ctx, _tmp) = make_test_ctx();
    insert_test_account(&ctx, "acc1");
    insert_test_thread(&ctx, "acc1", "t1");
    insert_test_thread(&ctx, "acc1", "t2");

    // Hold flight guard on t1
    let _guard = ctx.try_acquire_flight("acc1", "t1");

    let outcomes = super::batch::batch_execute(
        &ctx,
        None,
        vec![
            (
                "acc1".to_string(),
                "t1".to_string(),
                super::MailOperation::SetPinned { to: true },
            ),
            (
                "acc1".to_string(),
                "t2".to_string(),
                super::MailOperation::SetPinned { to: true },
            ),
        ],
    )
    .await;

    assert_eq!(outcomes.len(), 2);
    assert!(outcomes[0].is_failed(), "t1 should fail - in flight");
    assert!(outcomes[1].is_success(), "t2 should succeed");
}

// ── ActionOutcome / ActionError helper tests ────────────────────────

#[test]
fn action_error_retryable_classification() {
    // Bare remote errors default to Unknown, which remains retryable as a
    // constructor fallback even though the engine classifier no longer emits it.
    assert!(ActionError::remote("err").is_retryable());
    assert!(ActionError::remote_with_kind(RemoteFailureKind::Transient, "err").is_retryable());
    assert!(!ActionError::remote_with_kind(RemoteFailureKind::Permanent, "err").is_retryable());
    assert!(
        !ActionError::remote_with_kind(RemoteFailureKind::NotImplemented, "err").is_retryable()
    );
    assert!(!ActionError::db("err").is_retryable());
    assert!(!ActionError::not_found("err").is_retryable());
}

#[test]
fn action_outcome_helpers() {
    assert!(ActionOutcome::Success.is_success());
    assert!(!ActionOutcome::Success.is_failed());
    assert!(!ActionOutcome::Success.is_local_only());

    let lo = ActionOutcome::LocalOnly {
        reason: ActionError::remote("err"),
        retryable: true,
    };
    assert!(lo.is_local_only());
    assert!(!lo.is_success());

    let failed = ActionOutcome::Failed {
        error: ActionError::db("err"),
    };
    assert!(failed.is_failed());
}

// ── label_group composite tests ────────────────────────────────────

fn insert_label_group(ctx: &ActionContext, group_id: i64, name: &str) {
    with_test_conn(ctx, |conn| {
        conn.execute(
            "INSERT INTO label_groups (id, name, color_bg, color_fg) VALUES (?1, ?2, '#000', '#fff')",
            params![group_id, name],
        )
        .expect("insert label group");
    });
}

fn insert_label(ctx: &ActionContext, account_id: &str, label_id: &str, name: &str) {
    with_test_conn(ctx, |conn| {
        conn.execute(
            "INSERT INTO labels (account_id, id, name) VALUES (?1, ?2, ?3)",
            params![account_id, label_id, name],
        )
        .expect("insert label");
    });
}

fn insert_group_member(ctx: &ActionContext, group_id: i64, account_id: &str, label_id: &str) {
    with_test_conn(ctx, |conn| {
        conn.execute(
            "INSERT INTO label_group_members (group_id, account_id, label_id) VALUES (?1, ?2, ?3)",
            params![group_id, account_id, label_id],
        )
        .expect("insert member");
    });
}

fn has_pending_label_intent(
    ctx: &ActionContext,
    account_id: &str,
    thread_id: &str,
    label_id: &str,
    op: &str,
) -> bool {
    with_test_conn(ctx, |conn| {
        let count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM pending_thread_label_intents \
                 WHERE account_id = ?1 AND thread_id = ?2 AND label_id = ?3 AND op = ?4",
                params![account_id, thread_id, label_id, op],
                |row| row.get(0),
            )
            .expect("query");
        count > 0
    })
}

#[tokio::test]
async fn apply_label_group_local_initial_writes_member_intent() {
    let (ctx, _tmp) = make_test_ctx();
    insert_test_account(&ctx, "acc1");
    insert_test_thread(&ctx, "acc1", "t1");
    insert_label_group(&ctx, 1, "Work");
    insert_label(&ctx, "acc1", "labelA", "Label A");
    insert_group_member(&ctx, 1, "acc1", "labelA");

    let r = super::label_group::apply_label_group_local_initial(
        &ctx,
        "acc1",
        "t1",
        common::typed_ids::LabelGroupId(1),
    )
    .await;
    assert!(r.is_ok(), "{r:?}");
    assert!(has_pending_label_intent(
        &ctx, "acc1", "t1", "labelA", "Add"
    ));
}

#[tokio::test]
async fn apply_label_group_local_initial_zero_members_still_succeeds() {
    let (ctx, _tmp) = make_test_ctx();
    insert_test_account(&ctx, "acc1");
    insert_test_thread(&ctx, "acc1", "t1");
    insert_label_group(&ctx, 1, "Work");
    // No members - per redesign.md a zero-member group is valid and the
    // composite resolves locally.
    let r = super::label_group::apply_label_group_local_initial(
        &ctx,
        "acc1",
        "t1",
        common::typed_ids::LabelGroupId(1),
    )
    .await;
    assert!(r.is_ok());
    assert!(!has_pending_label_intent(
        &ctx, "acc1", "t1", "labelA", "Add"
    ));
}

#[tokio::test]
async fn apply_label_group_local_initial_unknown_group_errors() {
    let (ctx, _tmp) = make_test_ctx();
    insert_test_account(&ctx, "acc1");
    insert_test_thread(&ctx, "acc1", "t1");
    let r = super::label_group::apply_label_group_local_initial(
        &ctx,
        "acc1",
        "t1",
        common::typed_ids::LabelGroupId(99),
    )
    .await;
    assert!(r.is_err());
}

#[tokio::test]
async fn remove_label_group_local_initial_writes_remove_intent() {
    let (ctx, _tmp) = make_test_ctx();
    insert_test_account(&ctx, "acc1");
    insert_test_thread(&ctx, "acc1", "t1");
    insert_label_group(&ctx, 1, "Work");
    insert_label(&ctx, "acc1", "labelA", "Label A");
    insert_group_member(&ctx, 1, "acc1", "labelA");
    super::label_group::apply_label_group_local_initial(
        &ctx,
        "acc1",
        "t1",
        common::typed_ids::LabelGroupId(1),
    )
    .await
    .expect("apply");
    assert!(has_pending_label_intent(
        &ctx, "acc1", "t1", "labelA", "Add"
    ));

    super::label_group::remove_label_group_local_initial(
        &ctx,
        "acc1",
        "t1",
        common::typed_ids::LabelGroupId(1),
    )
    .await
    .expect("remove");
    assert!(has_pending_label_intent(
        &ctx, "acc1", "t1", "labelA", "Remove"
    ));
}

#[tokio::test]
async fn remove_label_group_with_no_attachment_succeeds() {
    let (ctx, _tmp) = make_test_ctx();
    insert_test_account(&ctx, "acc1");
    insert_test_thread(&ctx, "acc1", "t1");
    insert_label_group(&ctx, 1, "Work");
    // Never applied - remove must still resolve cleanly (idempotent).
    let outcome = super::label_group::remove_label_group(
        &ctx,
        "acc1",
        "t1",
        common::typed_ids::LabelGroupId(1),
    )
    .await;
    assert!(outcome.is_local_only() || outcome.is_success());
    assert!(!has_pending_label_intent(
        &ctx, "acc1", "t1", "labelA", "Remove"
    ));
}

#[tokio::test]
async fn apply_label_group_handles_member_label() {
    // Initial dispatch through the public path; no provider available
    // (no oauth setup), so it falls through the LocalOnly enqueue branch.
    // We assert the local mutation lands.
    let (ctx, _tmp) = make_test_ctx();
    insert_test_account(&ctx, "acc1");
    insert_test_thread(&ctx, "acc1", "t1");
    insert_label_group(&ctx, 1, "Work");
    insert_label(&ctx, "acc1", "labelA", "Label A");
    insert_group_member(&ctx, 1, "acc1", "labelA");

    let outcome = super::label_group::apply_label_group(
        &ctx,
        "acc1",
        "t1",
        common::typed_ids::LabelGroupId(1),
    )
    .await;
    // Provider construction will fail for this fake account; expect
    // LocalOnly with the composite-typed retry enqueued (NOT per-member
    // rows - that bypasses the preflight contract).
    assert!(outcome.is_local_only() || outcome.is_success());
    assert!(has_pending_label_intent(
        &ctx, "acc1", "t1", "labelA", "Add"
    ));
    // Composite type enqueued, not raw addLabel.
    let composite_count = count_pending_ops(&ctx, "acc1", "t1", "applyLabelGroup");
    let raw_count = count_pending_ops(&ctx, "acc1", "t1", "addLabel");
    assert!(
        composite_count > 0 || raw_count == 0,
        "expect composite-typed retry rather than raw addLabel rows: \
         composite={composite_count}, raw={raw_count}"
    );
    assert_eq!(
        raw_count, 0,
        "no per-member rows allowed in pending_operations"
    );
}

// ── retry classification (RecoveryClass -> pending journal) ──────────

/// Pins the enqueue gate that the B1 `account_error_to_action_error` mapping
/// feeds: a mutation failing with `RecoveryClass::Retry/Reconcile` or an
/// auto-recoverable `Engine` directive maps to `RemoteFailureKind::Transient`
/// and enqueues a `pending_operations` row, while terminal classes map to
/// `Permanent` and `Unsupported` to `NotImplemented`, both suppressing enqueue.
/// The `RecoveryClass -> RemoteFailureKind` mapping itself is covered in
/// `conduit::error_map`; this pins that the retryable bit, not the
/// `retryable:` field alone, gates the journal write.
#[tokio::test]
async fn pending_retry_classification() {
    let (ctx, _tmp) = make_test_ctx();
    insert_test_account(&ctx, "acc1");
    insert_test_thread(&ctx, "acc1", "t1");
    insert_test_thread(&ctx, "acc1", "t2");

    // Transient (Retry/Reconcile and auto-recoverable Engine) -> enqueued.
    let transient = ActionOutcome::LocalOnly {
        reason: ActionError::remote_with_kind(RemoteFailureKind::Transient, "503 unavailable"),
        retryable: true,
    };
    super::pending::enqueue_if_retryable(
        &ctx,
        &transient,
        "acc1",
        "star",
        "t1",
        r#"{"starred":true}"#,
    )
    .await;
    assert!(
        count_pending_ops(&ctx, "acc1", "t1", "star") > 0,
        "transient mutation failure must enqueue a retry"
    );

    // Permanent (RecoveryClass::AuthLost): even with `retryable: true` on the
    // outcome, the non-retryable reason kind must suppress the enqueue.
    let permanent = ActionOutcome::LocalOnly {
        reason: ActionError::remote_with_kind(RemoteFailureKind::Permanent, "401 revoked"),
        retryable: true,
    };
    super::pending::enqueue_if_retryable(
        &ctx,
        &permanent,
        "acc1",
        "star",
        "t2",
        r#"{"starred":true}"#,
    )
    .await;
    assert_eq!(
        count_pending_ops(&ctx, "acc1", "t2", "star"),
        0,
        "auth-lost mutation failure must not enqueue a retry"
    );

    // Unsupported (RecoveryClass::Unsupported) -> NotImplemented -> terminal.
    let unsupported = ActionOutcome::LocalOnly {
        reason: ActionError::remote_with_kind(RemoteFailureKind::NotImplemented, "unsupported"),
        retryable: true,
    };
    super::pending::enqueue_if_retryable(
        &ctx,
        &unsupported,
        "acc1",
        "star",
        "t2",
        r#"{"starred":true}"#,
    )
    .await;
    assert_eq!(
        count_pending_ops(&ctx, "acc1", "t2", "star"),
        0,
        "unsupported mutation failure must not enqueue a retry"
    );
}

#[tokio::test]
async fn retry_budget_only_for_retryable() {
    let (ctx, _tmp) = make_test_ctx();
    insert_test_account(&ctx, "acc1");

    let cases = [
        ("archive", "folder-thread", 10),
        ("applyLabelGroup", "label-thread", 7),
        ("star", "flag-thread", 5),
    ];

    for (op_type, resource_id, _max_retries) in cases {
        let permanent = ActionOutcome::LocalOnly {
            reason: ActionError::remote_with_kind(RemoteFailureKind::Permanent, "auth revoked"),
            retryable: true,
        };
        super::pending::enqueue_if_retryable(&ctx, &permanent, "acc1", op_type, resource_id, "{}")
            .await;
        assert_eq!(
            count_pending_ops(&ctx, "acc1", resource_id, op_type),
            0,
            "terminal {op_type} failure must not reach the retry budget"
        );
    }

    for (op_type, resource_id, max_retries) in cases {
        let transient = ActionOutcome::LocalOnly {
            reason: ActionError::remote_with_kind(RemoteFailureKind::Transient, "retry later"),
            retryable: true,
        };
        super::pending::enqueue_if_retryable(&ctx, &transient, "acc1", op_type, resource_id, "{}")
            .await;

        let stored_max: i64 = with_test_conn(&ctx, |conn| {
            conn.query_row(
                "SELECT max_retries FROM pending_operations \
                 WHERE account_id = ?1 AND resource_id = ?2 AND operation_type = ?3",
                params!["acc1", resource_id, op_type],
                |row| row.get(0),
            )
            .expect("query pending max_retries")
        });
        assert_eq!(stored_max, max_retries, "{op_type} retry ceiling");
    }
}

#[tokio::test]
async fn draft_delete_keeps_the_handle_on_failure_and_checks_the_account() {
    let (ctx, _dir) = make_test_ctx();
    insert_test_account(&ctx, "owner");
    with_test_conn(&ctx, |conn| {
        conn.execute(
            "INSERT INTO local_drafts (id, account_id, remote_draft_id) VALUES ('draft', 'owner', 'handle')",
            [],
        ).expect("draft");
    });
    let outcome = super::delete_draft(&ctx, None, "owner", "draft").await;
    assert!(matches!(outcome, ActionOutcome::Failed { .. }));
    with_test_conn(&ctx, |conn| {
        let handle =
            db::db::queries_extra::get_remote_draft_id_sync(conn, "draft").expect("lookup");
        assert_eq!(handle.as_deref(), Some("handle"));
        conn.execute(
            "UPDATE local_drafts SET remote_draft_id = NULL WHERE id = 'draft'",
            [],
        )
        .expect("unlink");
    });
    let outcome = super::delete_draft(&ctx, None, "other", "draft").await;
    assert!(matches!(outcome, ActionOutcome::Failed { .. }));
    for _ in 0..2 {
        let outcome = super::delete_draft(&ctx, None, "owner", "draft").await;
        assert!(matches!(outcome, ActionOutcome::Success));
    }
    with_test_conn(&ctx, |conn| {
        assert!(
            db::db::queries_extra::db_get_local_draft_sync(conn, "draft")
                .expect("lookup")
                .is_none()
        );
    });
}

#[test]
fn discarded_graph_drafts_do_not_reopen_as_unlinked_copies() {
    let (ctx, _dir) = make_test_ctx();
    insert_test_account(&ctx, "owner");
    insert_test_thread(&ctx, "owner", "thread");
    insert_two_sent_mails(&ctx, "owner", "thread");
    with_test_conn(&ctx, |conn| {
        conn.execute(
            "INSERT INTO folders (account_id, id, name) VALUES ('owner', 'DRAFT', 'Drafts')",
            [],
        )
        .expect("folder");
        conn.execute("INSERT INTO message_folders (account_id,message_id,folder_id) VALUES ('owner','s1','DRAFT'), ('owner','s2','DRAFT')", []).expect("drafts");
    });
    insert_thread_folder(&ctx, "owner", "thread", "DRAFT");
    let retire = |account, message| {
        with_test_conn(&ctx, |conn| {
            let tx = conn.transaction().expect("transaction");
            super::send::retire_graph_draft(&tx, account, message).expect("retire");
            tx.commit().expect("commit");
        });
    };
    retire("other", "s1");
    assert_eq!(message_folders(&ctx, "owner", "s1"), ["DRAFT", "SENT"]);
    retire("owner", "s1");
    assert_eq!(message_folders(&ctx, "owner", "s1"), ["SENT"]);
    assert!(has_thread_folder(&ctx, "owner", "thread", "DRAFT"));
    retire("owner", "s2");
    retire("owner", "s2");
    assert!(!has_thread_folder(&ctx, "owner", "thread", "DRAFT"));
    assert!(has_thread_folder(&ctx, "owner", "thread", "SENT"));
}

#[tokio::test]
async fn trash_only_retires_uploads_for_the_exact_draft_messages() {
    let (ctx, _dir) = make_test_ctx();
    insert_test_account(&ctx, "owner");
    insert_test_account(&ctx, "other");
    insert_test_thread(&ctx, "owner", "thread");
    insert_two_sent_mails(&ctx, "owner", "thread");
    with_test_conn(&ctx, |conn| {
        conn.execute(
            "INSERT INTO folders (account_id, id, name) VALUES ('owner', 'DRAFT', 'Drafts')",
            [],
        )
        .expect("draft folder");
        conn.execute("UPDATE message_folders SET folder_id = 'DRAFT' WHERE account_id = 'owner' AND message_id = 's1'", []).expect("draft message");
        conn.execute("INSERT INTO local_drafts (id, account_id, remote_draft_id) VALUES
          ('linked', 'owner', 's1'), ('unlinked', 'owner', NULL), ('sent', 'owner', 's2'), ('different', 'other', 's1')", []).expect("local copies");
    });
    insert_thread_folder(&ctx, "owner", "thread", "DRAFT");
    let uploading = with_test_conn(&ctx, |conn| {
        db::db::queries_extra::db_get_local_draft_sync(conn, "linked")
            .expect("read")
            .expect("draft")
    });
    super::move_to_folder::move_local(
        &ctx,
        "owner",
        "thread",
        &"TRASH".into(),
        Some(&"DRAFT".into()),
    )
    .await
    .expect("trash");
    assert_eq!(message_folders(&ctx, "owner", "s1"), ["TRASH"]);
    assert_eq!(message_folders(&ctx, "owner", "s2"), ["SENT"]);
    with_test_conn(&ctx, |conn| {
        let saved = db::db::queries_extra::db_get_local_draft_sync(conn, "linked")
            .expect("read")
            .expect("shadow");
        assert_eq!(saved.sync_status, "trashed");
        let discard =
            crate::draft_sync::finish_push(conn, &uploading, "late".into(), Some("s1".into()))
                .expect("late upload");
        assert_eq!(discard.as_deref(), Some("late"));
        assert_eq!(
            db::db::queries_extra::get_remote_draft_id_sync(conn, "linked")
                .expect("handle")
                .as_deref(),
            Some("s1")
        );
        assert_eq!(
            crate::draft_sync::finish_push(conn, &uploading, "s1".into(), None).expect("in-place"),
            None
        );
        let mut pending =
            db::db::queries_extra::get_all_pending_draft_ids_sync(conn).expect("pending");
        pending.sort();
        assert_eq!(
            pending,
            [
                ("other".into(), "different".into()),
                ("owner".into(), "sent".into()),
                ("owner".into(), "unlinked".into())
            ]
        );
    });
    super::move_to_folder::move_local(
        &ctx,
        "owner",
        "thread",
        &"DRAFT".into(),
        Some(&"TRASH".into()),
    )
    .await
    .expect("undo trash");
    with_test_conn(&ctx, |conn| {
        let restored = db::db::queries_extra::db_get_local_draft_sync(conn, "linked")
            .expect("read")
            .expect("shadow");
        assert_eq!(restored.sync_status, "synced");
    });
}
