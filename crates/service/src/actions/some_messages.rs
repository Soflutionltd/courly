//! Local writes of an operation aimed at some messages of a thread.
//!
//! A list showing one row per message acts on the message of the row, not
//! on its conversation: deleting one of two mails sent to someone leaves
//! the other in Sent. The worker passes those messages in
//! `ActionContext::only_messages`; this module writes the change on them,
//! then rebuilds the thread's folders and flags from all of its messages.

use super::context::ActionContext;
use super::operation::MailOperation;
use super::outcome::ActionError;
use db::db::queries_extra::{
    MessageFlag, delete_messages_and_cleanup_threads, move_some_thread_messages,
    set_some_thread_messages_flag,
};

/// What an operation does to the messages it is aimed at.
enum MessageChange {
    /// Out of the first folder when given, into the second when given.
    Move(Option<String>, Option<String>),
    Flag(MessageFlag, bool),
    Delete,
}

/// How `op` changes the messages it is aimed at, or the error for an
/// operation that only makes sense for a whole thread (labels, pin, mute,
/// snooze): the list never aims those at single messages.
fn message_change(op: &MailOperation) -> Result<MessageChange, ActionError> {
    let folder = |id: &str| Some(id.to_owned());
    Ok(match op {
        MailOperation::Archive => MessageChange::Move(folder("INBOX"), None),
        MailOperation::Trash => MessageChange::Move(folder("INBOX"), folder("TRASH")),
        MailOperation::SetSpam { to: true } => MessageChange::Move(folder("INBOX"), folder("SPAM")),
        MailOperation::RestoreSender { .. } | MailOperation::SetSpam { to: false } => {
            MessageChange::Move(folder("SPAM"), folder("INBOX"))
        }
        MailOperation::MoveToFolder { dest, source } => MessageChange::Move(
            source.as_ref().map(|source| source.as_str().to_owned()),
            Some(dest.as_str().to_owned()),
        ),
        MailOperation::SetRead { to } => MessageChange::Flag(MessageFlag::Read, *to),
        MailOperation::SetStarred { to } => MessageChange::Flag(MessageFlag::Starred, *to),
        MailOperation::PermanentDelete => MessageChange::Delete,
        MailOperation::AddLabel { .. }
        | MailOperation::RemoveLabel { .. }
        | MailOperation::ApplyLabelGroup { .. }
        | MailOperation::RemoveLabelGroup { .. }
        | MailOperation::SetPinned { .. }
        | MailOperation::SetMuted { .. }
        | MailOperation::Snooze { .. }
        | MailOperation::Unsnooze => {
            return Err(ActionError::invalid_state(
                "this action applies to a whole conversation, not to some of its messages",
            ));
        }
    })
}

/// Write `op` on the messages `message_ids` of the thread. Returns whether
/// anything changed.
pub(crate) async fn write(
    ctx: &ActionContext,
    op: &MailOperation,
    account_id: &str,
    thread_id: &str,
    message_ids: &[String],
) -> Result<bool, ActionError> {
    ctx.verify_thread_exists(account_id, thread_id)?;
    // A queued junk move has already committed the local change. Returning
    // NoOp on a retry would drop it before the provider ever received it.
    if ctx.suppress_pending_enqueue && matches!(op, MailOperation::SetSpam { .. }) {
        return Ok(true);
    }
    let change = message_change(op)?;
    let ids = serde_json::to_string(message_ids)
        .map_err(|e| ActionError::db(format!("serialize message ids: {e}")))?;
    let aid = account_id.to_owned();
    let tid = thread_id.to_owned();
    let owned_ids = message_ids.to_vec();
    ctx.write_db
        .clone()
        .with_write(move |conn| match change {
            MessageChange::Move(from, to) => {
                move_some_thread_messages(conn, &aid, &tid, &ids, from.as_deref(), to.as_deref())
            }
            MessageChange::Flag(flag, value) => {
                set_some_thread_messages_flag(conn, &aid, &tid, &ids, flag, value)
            }
            MessageChange::Delete => {
                let tx = conn
                    .transaction()
                    .map_err(|e| format!("begin message delete: {e}"))?;
                delete_messages_and_cleanup_threads(&tx, &aid, &owned_ids)?;
                tx.commit()
                    .map_err(|e| format!("commit message delete: {e}"))?;
                Ok(true)
            }
        })
        .await
        .map_err(ActionError::db)
}

#[cfg(test)]
mod tests {
    use super::*;
    use common::typed_ids::FolderId;

    #[test]
    fn a_move_names_the_folders_it_leaves_and_enters() {
        let Ok(MessageChange::Move(from, to)) = message_change(&MailOperation::MoveToFolder {
            dest: FolderId::from("TRASH"),
            source: Some(FolderId::from("SENT")),
        }) else {
            panic!("a move is a move");
        };
        assert_eq!(from.as_deref(), Some("SENT"));
        assert_eq!(to.as_deref(), Some("TRASH"));
    }

    #[test]
    fn whole_conversation_actions_refuse_single_messages() {
        assert!(message_change(&MailOperation::SetPinned { to: true }).is_err());
        assert!(message_change(&MailOperation::Unsnooze).is_err());
    }
}
