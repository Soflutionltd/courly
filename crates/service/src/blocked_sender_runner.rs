//! Blocked sender sweep.
//!
//! On each action-worker wakeup the sweep looks for inbox mail that arrived
//! from a blocked sender after the block, on any account, and sends each
//! such thread to Spam through the standard `SetSpam` action, so the
//! provider moves it too. It shares the wakeup with the snooze runner: any
//! action, a `pending_ops.kick`, the UI's 60 s tick, or new mail landing on
//! an account.
//!
//! Blocking an address also queues a one-time catch-up: every inbox message
//! from it, whatever its date, on every account, so a copy that reached
//! another of the user's addresses just before the click goes too.
//!
//! A message is recorded once the move succeeds and is never picked again,
//! so a thread the user moves back to the inbox by hand stays there. A failed
//! move is left unrecorded and retried on the next wakeup.

use std::sync::{Mutex, PoisonError};

use db::db::queries_extra::BlockedInboxThread;

use super::actions::{ActionContext, ActionOutcome, MailOperation, batch_execute};
use crate::sync::SyncRuntime;

/// Addresses blocked since the last wakeup, whose whole inbox mail the next
/// sweep sends to Spam.
static CATCH_UP: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Queue the one-time catch-up of `address`, run on the next wakeup.
pub(crate) fn queue_catch_up(address: &str) {
    let mut queued = CATCH_UP.lock().unwrap_or_else(PoisonError::into_inner);
    if !queued.iter().any(|queued| queued == address) {
        queued.push(address.to_owned());
    }
}

/// Add `thread` to `found`, folding its messages into an entry for the same
/// thread so no thread is sent to Spam twice in one sweep.
fn merge_thread(found: &mut Vec<BlockedInboxThread>, thread: BlockedInboxThread) {
    match found
        .iter_mut()
        .find(|known| known.account_id == thread.account_id && known.thread_id == thread.thread_id)
    {
        Some(known) => {
            for message_id in thread.message_ids {
                if !known.message_ids.contains(&message_id) {
                    known.message_ids.push(message_id);
                }
            }
        }
        None => found.push(thread),
    }
}

/// A provider may still file wanted mail as junk. Never expand an
/// exception to other messages in the same conversation.
pub(crate) async fn drain_wanted_mail(ctx: &ActionContext, runtime: Option<&SyncRuntime>) {
    let pending = match ctx
        .write_db
        .with_write(db::db::queries_extra::wanted_junk)
        .await
    {
        Ok(pending) => pending,
        Err(error) => {
            log::warn!("wanted mail: {error}");
            return;
        }
    };
    for thread in pending {
        let scoped = ActionContext {
            only_messages: Some(thread.message_ids.clone().into()),
            ..ctx.clone()
        };
        let operations = vec![(
            thread.account_id.clone(),
            thread.thread_id,
            MailOperation::SetSpam { to: false },
        )];
        let outcomes = batch_execute(&scoped, runtime, operations).await;
        if !matches!(
            outcomes.first(),
            Some(
                ActionOutcome::Success
                    | ActionOutcome::LocalOnly {
                        retryable: true,
                        ..
                    }
            )
        ) {
            continue;
        }
        if let Err(error) = ctx
            .write_db
            .with_write(move |conn| {
                db::db::queries_extra::finish_wanted_mail(
                    conn,
                    &thread.account_id,
                    &thread.message_ids,
                )
            })
            .await
        {
            log::warn!("wanted mail completion: {error}");
        }
    }
}

pub(crate) async fn drain_blocked_senders(ctx: &ActionContext, sync_runtime: Option<&SyncRuntime>) {
    // Accounts added since a block get it before anything is looked up.
    if let Err(error) = ctx
        .write_db
        .with_write(db::db::queries_extra::spread_blocks_to_all_accounts)
        .await
    {
        log::warn!("blocked sender sweep: blocks not spread to every account: {error}");
    }
    if let Some(runtime) = sync_runtime {
        crate::handlers::sender::create_missing_junk_rules(runtime, &ctx.write_db).await;
    }
    let catch_up = std::mem::take(&mut *CATCH_UP.lock().unwrap_or_else(PoisonError::into_inner));
    let addresses = catch_up.clone();
    let found = match ctx
        .write_db
        .with_write(move |conn| {
            let mut found = db::db::queries_extra::blocked_inbox_threads(conn)?;
            for address in &addresses {
                for thread in db::db::queries_extra::inbox_threads_from(conn, address)? {
                    merge_thread(&mut found, thread);
                }
            }
            Ok::<Vec<BlockedInboxThread>, String>(found)
        })
        .await
    {
        Ok(found) => found,
        Err(error) => {
            log::warn!("blocked sender sweep: query failed: {error}");
            for address in &catch_up {
                queue_catch_up(address);
            }
            return;
        }
    };
    if found.is_empty() {
        return;
    }

    let mut moved = 0usize;
    for thread in found {
        // An inbox thread can contain both blocked and wanted senders.
        let scoped = ActionContext {
            only_messages: Some(thread.message_ids.clone().into()),
            ..ctx.clone()
        };
        let operations = vec![(
            thread.account_id.clone(),
            thread.thread_id.clone(),
            MailOperation::SetSpam { to: true },
        )];
        let outcomes = batch_execute(&scoped, sync_runtime, operations).await;
        if let Some(ActionOutcome::Failed { error }) = outcomes.first() {
            log::warn!(
                "blocked sender sweep: spam {}/{} failed: {}",
                thread.account_id,
                thread.thread_id,
                error.user_message(),
            );
            continue;
        }
        let account_id = thread.account_id;
        let message_ids = thread.message_ids;
        match ctx
            .write_db
            .with_write(move |conn| {
                db::db::queries_extra::record_blocked_moves(conn, &account_id, &message_ids)
            })
            .await
        {
            Ok(()) => moved += 1,
            Err(error) => log::warn!("blocked sender sweep: record failed: {error}"),
        }
    }
    if moved > 0 {
        log::info!("blocked sender sweep: sent {moved} thread(s) to Spam");
    }
}
