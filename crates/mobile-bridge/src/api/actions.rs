//! Actions on a whole conversation, sent to the in-process engine as the
//! same journaled plan the desktop sends: the local change is immediate and
//! the provider is updated by the engine's action worker, retried if the
//! network is down.

use service_api::{
    ActionPlanAck, ActionWireOperation, ActionWirePlan, OperationId, PlanId, RequestParams,
    WireFolderId, WireMailOperation,
};

fn run_on_thread(
    account_id: String,
    thread_id: String,
    operation: WireMailOperation,
) -> Result<(), String> {
    run_action(account_id, thread_id, operation, None)
}

pub enum MessageAction {
    Unread,
    Flag,
    Unflag,
    Trash,
}

pub fn act_on_message(
    account_id: String,
    thread_id: String,
    message_id: String,
    action: MessageAction,
) -> Result<(), String> {
    if message_id.is_empty() {
        return Err("missing message id".into());
    }
    let operation = match action {
        MessageAction::Unread => WireMailOperation::SetRead { to: false },
        MessageAction::Flag => WireMailOperation::SetStarred { to: true },
        MessageAction::Unflag => WireMailOperation::SetStarred { to: false },
        MessageAction::Trash => WireMailOperation::Trash,
    };
    run_action(account_id, thread_id, operation, Some(vec![message_id]))
}

fn run_action(
    account_id: String,
    thread_id: String,
    operation: WireMailOperation,
    message_ids: Option<Vec<String>>,
) -> Result<(), String> {
    let plan = ActionWirePlan {
        plan_id: PlanId::new_v7(),
        operations: vec![ActionWireOperation {
            operation_id: OperationId(0),
            account_id,
            thread_id,
            operation,
            message_ids,
        }],
    };
    let ack: ActionPlanAck = super::engine::call(RequestParams::ActionExecutePlan { plan })?;
    if !ack.journaled {
        return Err("the engine refused the action".to_owned());
    }
    Ok(())
}

/// Move the conversation out of the inbox into the archive.
pub fn archive_thread(account_id: String, thread_id: String) -> Result<(), String> {
    run_on_thread(account_id, thread_id, WireMailOperation::Archive)
}

/// Move the conversation to the trash.
pub fn trash_thread(account_id: String, thread_id: String) -> Result<(), String> {
    run_on_thread(account_id, thread_id, WireMailOperation::Trash)
}

/// Put the conversation back in the inbox: what taking back a delete
/// (`from_trash`) or an archive does. The folder it is taken out of is
/// named: a move without its source only adds the inbox, and a
/// conversation still filed in Trash or Archive stays out of the list.
/// `INBOX`, `TRASH` and `archive` are the same folders for every provider,
/// the ones `trash_thread` and `archive_thread` file into.
pub fn restore_thread_to_inbox(
    account_id: String,
    thread_id: String,
    from_trash: bool,
) -> Result<(), String> {
    let source = if from_trash { "TRASH" } else { "archive" };
    run_on_thread(
        account_id,
        thread_id,
        WireMailOperation::MoveToFolder {
            dest: WireFolderId("INBOX".to_owned()),
            source: Some(WireFolderId(source.to_owned())),
        },
    )
}

/// Pin or unpin a conversation using the same operation as desktop.
pub fn set_thread_pinned(
    account_id: String,
    thread_id: String,
    pinned: bool,
) -> Result<(), String> {
    run_on_thread(
        account_id,
        thread_id,
        WireMailOperation::SetPinned { to: pinned },
    )
}

pub fn set_thread_label(
    account_id: String,
    thread_id: String,
    group_id: String,
    applied: bool,
) -> Result<(), String> {
    let group_id = service_api::WireLabelGroupId(
        group_id
            .parse::<i64>()
            .ok()
            .filter(|id| *id > 0)
            .ok_or("invalid label group")?,
    );
    run_on_thread(
        account_id,
        thread_id,
        if applied {
            WireMailOperation::ApplyLabelGroup { group_id }
        } else {
            WireMailOperation::RemoveLabelGroup { group_id }
        },
    )
}
