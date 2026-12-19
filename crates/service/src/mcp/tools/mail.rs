//! Filing tools: move, archive, trash, flags, labels, new folder.
//!
//! Each one builds the plan or request the app builds for the same gesture
//! and submits it to the action service through `handlers::dispatch`. The
//! action service journals it, applies it locally, syncs it to the provider
//! and retries a transient failure, exactly as for a click.

use std::sync::Arc;
use std::time::Duration;

use db::db::queries_extra::agent::{agent_folder_exists, agent_missing_threads};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use service_api::{
    ActionPlanAck, ActionWireOperation, ActionWirePlan, FolderCreateParams, FolderWriteAck,
    JobStatusResponse, OperationId, PlanId, RequestParams, WireFolderId, WireJobStatus,
    WireLabelId, WireMailOperation,
};

use super::{
    ToolError, ToolResult, notify_mailbox_changed, parse_args, read, require_account,
    service_request,
};
use crate::boot::BootSharedState;
use crate::mcp::limits::MAX_THREADS_PER_CALL;

/// How long a tool waits for the action worker before answering "queued".
const PLAN_WAIT: Duration = Duration::from_secs(3);
const PLAN_POLL: Duration = Duration::from_millis(100);
/// Labels one `set_labels` call may add and remove, together.
const MAX_LABELS_PER_CALL: usize = 20;
const MAX_FOLDER_NAME_CHARS: usize = 255;

/// The conversations a call targets: at least one, at most the bound, no
/// repeat, all existing on the account.
async fn check_threads(
    boot_state: &Arc<BootSharedState>,
    account_id: &str,
    thread_ids: Vec<String>,
) -> Result<Vec<String>, ToolError> {
    let mut unique: Vec<String> = Vec::with_capacity(thread_ids.len());
    for thread_id in thread_ids {
        if !unique.contains(&thread_id) {
            unique.push(thread_id);
        }
    }
    if unique.is_empty() {
        return Err(ToolError::rejected("thread_ids is empty."));
    }
    if unique.len() > MAX_THREADS_PER_CALL {
        return Err(ToolError::rejected(format!(
            "At most {MAX_THREADS_PER_CALL} conversations per call."
        )));
    }
    let (account, ids) = (account_id.to_string(), unique.clone());
    let missing = read(boot_state, move |conn| {
        agent_missing_threads(conn, &account, &ids)
    })
    .await?;
    if !missing.is_empty() {
        return Err(ToolError::rejected(format!(
            "Unknown conversation(s) on this account: {}.",
            missing.join(", ")
        )));
    }
    Ok(unique)
}

/// One plan applying every operation to every conversation.
pub(crate) fn build_plan(
    account_id: &str,
    thread_ids: &[String],
    operations: &[WireMailOperation],
) -> ActionWirePlan {
    let mut next_id = 0u32;
    let mut wire_operations = Vec::with_capacity(thread_ids.len() * operations.len());
    for thread_id in thread_ids {
        for operation in operations {
            wire_operations.push(ActionWireOperation {
                operation_id: OperationId(next_id),
                account_id: account_id.to_string(),
                thread_id: thread_id.clone(),
                operation: operation.clone(),
                message_ids: None,
            });
            next_id += 1;
        }
    }
    ActionWirePlan {
        plan_id: PlanId::new_v7(),
        operations: wire_operations,
    }
}

async fn job_status(
    boot_state: &Arc<BootSharedState>,
    plan_id: PlanId,
) -> Result<JobStatusResponse, ToolError> {
    service_request(boot_state, RequestParams::ActionJobStatus { plan_id }).await
}

/// How far a journaled plan, mail or calendar, got within a short wait:
/// `completed`, `partly_completed`, `failed`, or `queued` when the worker
/// has not finished it yet. With the job's summary once it has.
pub(super) async fn wait_for_plan(
    boot_state: &Arc<BootSharedState>,
    plan_id: PlanId,
) -> Result<(&'static str, Option<Value>), ToolError> {
    let deadline = tokio::time::Instant::now() + PLAN_WAIT;
    loop {
        match job_status(boot_state, plan_id).await? {
            JobStatusResponse::Journaled { status, summary }
                if matches!(
                    status,
                    WireJobStatus::Completed | WireJobStatus::Partial | WireJobStatus::Failed
                ) =>
            {
                let name = match status {
                    WireJobStatus::Completed => "completed",
                    WireJobStatus::Partial => "partly_completed",
                    _ => "failed",
                };
                let summary =
                    summary.and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok());
                return Ok((name, summary));
            }
            _ if tokio::time::Instant::now() >= deadline => return Ok(("queued", None)),
            _ => tokio::time::sleep(PLAN_POLL).await,
        }
    }
}

/// Submit a plan to the action service and report how far it got.
async fn execute(
    boot_state: &Arc<BootSharedState>,
    account_id: &str,
    thread_ids: &[String],
    operations: &[WireMailOperation],
) -> ToolResult {
    let mut plan = build_plan(account_id, thread_ids, operations);
    let before = super::super::undo::snapshot(boot_state, account_id, thread_ids).await;
    if let Some(rows) = &before
        && matches!(operations, [WireMailOperation::MoveToFolder { .. }])
    {
        for (row, item) in rows.iter().zip(&mut plan.operations) {
            row.set_source(&mut item.operation);
        }
    }
    let answer = submit(boot_state, account_id, thread_ids.len(), plan).await?;
    if answer["status"] == "completed"
        && let Some(before) = before
    {
        super::super::undo::filed(boot_state, account_id, thread_ids, operations, before).await;
    }
    Ok(answer)
}

pub(crate) async fn submit(
    boot_state: &Arc<BootSharedState>,
    account_id: &str,
    count: usize,
    plan: ActionWirePlan,
) -> ToolResult {
    let operation_count = plan.operations.len();
    let ack: ActionPlanAck =
        service_request(boot_state, RequestParams::ActionExecutePlan { plan }).await?;
    if !ack.journaled {
        return Err(ToolError::failed(
            "The action service did not accept the plan.",
        ));
    }

    let (status, summary) = wait_for_plan(boot_state, ack.plan_id).await?;
    notify_mailbox_changed(boot_state, account_id).await;
    Ok(json!({
        "plan_id": ack.plan_id.to_string(),
        "threads": count,
        "operations": operation_count,
        "status": status,
        "summary": summary,
    }))
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum MoveAction {
    Move,
    Archive,
    Trash,
}

/// Whether a filing call's arguments decode, without running it, so a call
/// held for approval is checked before it waits.
pub(super) fn check_args(name: &str, args: &Map<String, Value>) -> Result<(), ToolError> {
    match name {
        "move_messages" => parse_args::<MoveArgs>(args).map(drop),
        "set_flags" => parse_args::<FlagArgs>(args).map(drop),
        "set_labels" => parse_args::<LabelArgs>(args).map(drop),
        "create_folder" => parse_args::<FolderArgs>(args).map(drop),
        _ => Ok(()),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MoveArgs {
    account_id: String,
    thread_ids: Vec<String>,
    action: MoveAction,
    dest_folder_id: Option<String>,
}

pub(super) async fn move_messages(
    boot_state: &Arc<BootSharedState>,
    args: &Map<String, Value>,
) -> ToolResult {
    let MoveArgs {
        account_id,
        thread_ids,
        action,
        dest_folder_id,
    } = parse_args(args)?;
    require_account(boot_state, &account_id).await?;
    let operation = match (action, dest_folder_id) {
        (MoveAction::Move, Some(dest)) => {
            let (account, folder) = (account_id.clone(), dest.clone());
            let exists = read(boot_state, move |conn| {
                agent_folder_exists(conn, &account, &folder)
            })
            .await?;
            if !exists {
                return Err(ToolError::rejected(format!(
                    "Unknown folder \"{dest}\" on this account. Call list_folders."
                )));
            }
            WireMailOperation::MoveToFolder {
                dest: WireFolderId(dest),
                source: None,
            }
        }
        (MoveAction::Move, None) => {
            return Err(ToolError::rejected("action move needs dest_folder_id."));
        }
        (MoveAction::Archive, None) => WireMailOperation::Archive,
        (MoveAction::Trash, None) => WireMailOperation::Trash,
        (MoveAction::Archive | MoveAction::Trash, Some(_)) => {
            return Err(ToolError::rejected(
                "dest_folder_id only goes with action move.",
            ));
        }
    };
    let thread_ids = check_threads(boot_state, &account_id, thread_ids).await?;
    execute(boot_state, &account_id, &thread_ids, &[operation]).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FlagArgs {
    account_id: String,
    thread_ids: Vec<String>,
    read: Option<bool>,
    starred: Option<bool>,
    pinned: Option<bool>,
}

pub(super) async fn set_flags(
    boot_state: &Arc<BootSharedState>,
    args: &Map<String, Value>,
) -> ToolResult {
    let FlagArgs {
        account_id,
        thread_ids,
        read: read_flag,
        starred,
        pinned,
    } = parse_args(args)?;
    require_account(boot_state, &account_id).await?;
    let operations: Vec<WireMailOperation> = [
        read_flag.map(|to| WireMailOperation::SetRead { to }),
        starred.map(|to| WireMailOperation::SetStarred { to }),
        pinned.map(|to| WireMailOperation::SetPinned { to }),
    ]
    .into_iter()
    .flatten()
    .collect();
    if operations.is_empty() {
        return Err(ToolError::rejected(
            "Give at least one of read, starred and pinned.",
        ));
    }
    let thread_ids = check_threads(boot_state, &account_id, thread_ids).await?;
    execute(boot_state, &account_id, &thread_ids, &operations).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LabelArgs {
    account_id: String,
    thread_ids: Vec<String>,
    add: Option<Vec<String>>,
    remove: Option<Vec<String>>,
}

pub(super) async fn set_labels(
    boot_state: &Arc<BootSharedState>,
    args: &Map<String, Value>,
) -> ToolResult {
    let LabelArgs {
        account_id,
        thread_ids,
        add,
        remove,
    } = parse_args(args)?;
    require_account(boot_state, &account_id).await?;
    let add = add.unwrap_or_default();
    let remove = remove.unwrap_or_default();
    if add.is_empty() && remove.is_empty() {
        return Err(ToolError::rejected(
            "Give at least one label id in add or remove.",
        ));
    }
    if add.len() + remove.len() > MAX_LABELS_PER_CALL {
        return Err(ToolError::rejected(format!(
            "At most {MAX_LABELS_PER_CALL} labels per call."
        )));
    }
    if add.iter().any(|label| remove.contains(label)) {
        return Err(ToolError::rejected(
            "A label cannot be both added and removed.",
        ));
    }
    let operations: Vec<WireMailOperation> = add
        .into_iter()
        .map(|label| WireMailOperation::AddLabel {
            label_id: WireLabelId(label),
        })
        .chain(
            remove
                .into_iter()
                .map(|label| WireMailOperation::RemoveLabel {
                    label_id: WireLabelId(label),
                }),
        )
        .collect();
    let thread_ids = check_threads(boot_state, &account_id, thread_ids).await?;
    execute(boot_state, &account_id, &thread_ids, &operations).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FolderArgs {
    account_id: String,
    name: String,
    parent_id: Option<String>,
}

pub(super) async fn create_folder(
    boot_state: &Arc<BootSharedState>,
    args: &Map<String, Value>,
) -> ToolResult {
    let FolderArgs {
        account_id,
        name,
        parent_id,
    } = parse_args(args)?;
    require_account(boot_state, &account_id).await?;
    let name = name.trim().to_string();
    if name.is_empty() || name.chars().count() > MAX_FOLDER_NAME_CHARS {
        return Err(ToolError::rejected("name must hold 1 to 255 characters."));
    }
    if name
        .chars()
        .any(|c| c.is_control() || c == '/' || c == '\\')
    {
        return Err(ToolError::rejected(
            "name cannot hold a slash or a control character.",
        ));
    }
    if let Some(parent) = parent_id.clone() {
        let account = account_id.clone();
        let exists = read(boot_state, move |conn| {
            agent_folder_exists(conn, &account, &parent)
        })
        .await?;
        if !exists {
            return Err(ToolError::rejected(
                "Unknown parent folder on this account. Call list_folders.",
            ));
        }
    }
    let ack: FolderWriteAck = service_request(
        boot_state,
        RequestParams::FolderCreate {
            params: FolderCreateParams {
                account_id: account_id.clone(),
                name: name.clone(),
                parent_id,
            },
        },
    )
    .await?;
    notify_mailbox_changed(boot_state, &account_id).await;
    Ok(json!({ "folder_id": ack.folder_id, "name": name, "account_id": account_id }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plan_applies_every_operation_to_every_conversation_on_one_account() {
        let threads = vec!["t1".to_string(), "t2".to_string()];
        let operations = [
            WireMailOperation::SetRead { to: true },
            WireMailOperation::SetStarred { to: false },
        ];
        let plan = build_plan("a1", &threads, &operations);
        assert_eq!(plan.operations.len(), 4);
        let ids: Vec<u32> = plan.operations.iter().map(|op| op.operation_id.0).collect();
        assert_eq!(ids, vec![0, 1, 2, 3]);
        assert!(plan.operations.iter().all(|op| op.account_id == "a1"));
        assert_eq!(plan.operations[2].thread_id, "t2");
        assert_eq!(
            plan.operations[3].operation,
            WireMailOperation::SetStarred { to: false }
        );
    }

    #[test]
    fn no_filing_tool_can_build_a_permanent_delete() {
        // The wire type has the variant; the tools never construct it. This
        // pins the three move actions to their reversible operations.
        for (action, expected) in [("archive", "archive"), ("trash", "trash")] {
            let parsed: MoveAction = serde_json::from_value(json!(action)).expect("known action");
            let operation = match parsed {
                MoveAction::Archive => WireMailOperation::Archive,
                MoveAction::Trash => WireMailOperation::Trash,
                MoveAction::Move => WireMailOperation::MoveToFolder {
                    dest: WireFolderId("x".into()),
                    source: None,
                },
            };
            assert_eq!(
                serde_json::to_value(&operation).expect("json")["kind"],
                expected
            );
        }
        assert!(serde_json::from_value::<MoveAction>(json!("delete")).is_err());
        assert!(serde_json::from_value::<MoveAction>(json!("permanent_delete")).is_err());
    }
}
