//! Calls an account's policy holds for the user's approval, and the
//! `agent.call` operations Settings uses to manage the policy.
//!
//! A held call keeps the agent's arguments in `agent_approvals` until the
//! user decides. Approving runs the tool exactly as the agent asked, through
//! the same dispatcher as an allowed call, and records it in the action
//! log; refusing or letting it expire drops the arguments. The agent learns
//! the outcome with `get_approval`.
//!
//! The description shown to the user (subjects, folder and label names,
//! recipients) is read here, once, when the call is held. It is for the
//! user's eyes only and never reaches the action log.

use std::sync::Arc;
use std::time::Instant;

use db::db::queries_extra::agent::{
    self, AgentApprovalClaim, AgentApprovalDbRow, AgentApprovalInsert, list_agent_accounts,
    list_agent_actions, list_agent_approvals, list_agent_policies,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use service_api::{
    AgentAck, AgentApprovalPending, AgentApprovalRow, AgentLevel, AgentLogRow, AgentPolicyRow,
    AgentRights, ApprovalStatus, Notification, ServiceError,
};

use super::audit::{self, Outcome};
use super::catalog;
use super::policy::{self, Access, Gate, StoredPolicy};
use super::tools::{self, ToolError, ToolResult, parse_args, read, require_account};
use crate::boot::BootSharedState;

/// A call nobody decided on within this long expires.
const EXPIRY_MS: i64 = 24 * 60 * 60 * 1000;
/// Subjects, recipients or labels shown per held call.
const MAX_ITEMS: usize = 5;
const MAX_ITEM_CHARS: usize = 120;
/// Characters of an outgoing text shown whole. Past this the user is told
/// how much is left out; `Detail::digest` still covers all of it.
const MAX_BODY_CHARS: usize = 50_000;
const MAX_ERROR_CHARS: usize = 300;
/// The agent picks its own name; this much of it is stored and shown.
const MAX_CLIENT_CHARS: usize = 80;
/// Calls that may wait at once. Past this the agent is told to wait for the
/// user instead of filling the queue.
const MAX_WAITING: u32 = 50;
/// A held call's arguments, as JSON.
const MAX_ARGS_BYTES: usize = 256 * 1024;
/// A carried-out call's answer kept for `get_approval`; larger ones are
/// not kept.
const MAX_RESULT_BYTES: usize = 16 * 1024;
/// Decided calls and log rows Settings shows.
const DECIDED_SHOWN: u32 = 30;
const LOG_SHOWN: u32 = 100;

/// Remember the authenticated connection even after the request arguments expire.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
enum ApprovalOrigin {
    Shared,
    Access(String),
}

impl ApprovalOrigin {
    fn from_id(id: Option<&str>) -> Self {
        id.map_or(Self::Shared, |id| Self::Access(id.to_owned()))
    }
}

/// What the user is shown about a held call, stored as `detail`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Detail {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    origin: Option<ApprovalOrigin>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    account_email: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    count: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    target: Option<String>,
    #[serde(default)]
    items: Vec<String>,
    /// The text that would go out. Dropped once the call is decided.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    body: Option<String>,
    /// Hash of the whole draft a send would take, markup included, so a
    /// change the shown text does not reveal is caught too.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    digest: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    variant: Option<String>,
}

fn now_ms() -> i64 {
    jiff::Timestamp::now().as_millisecond()
}

fn clip(text: &str, max_chars: usize) -> String {
    text.chars().take(max_chars).collect()
}

/// An outgoing text as shown for approval.
fn shown_body(text: &str) -> Option<String> {
    let text = text.trim();
    let total = text.chars().count();
    match total {
        0 => None,
        1..=MAX_BODY_CHARS => Some(text.to_string()),
        _ => Some(format!(
            "{}\n\n[... +{}]",
            clip(text, MAX_BODY_CHARS),
            total - MAX_BODY_CHARS
        )),
    }
}

/// Every recipient of a mail, none left out: the copies are named as such.
fn all_recipients(to: Vec<String>, cc: Vec<String>, bcc: Vec<String>) -> Vec<String> {
    to.into_iter()
        .chain(cc.into_iter().map(|address| format!("Cc: {address}")))
        .chain(bcc.into_iter().map(|address| format!("Bcc: {address}")))
        .collect()
}

/// Characters that reorder or hide text are written out, so what the user
/// reads is what would run.
fn reveal(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\u{061C}'
            | '\u{200B}'
            | '\u{200E}'
            | '\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2060}'..='\u{2069}'
            | '\u{FEFF}' => out.push_str(&format!("[U+{:04X}]", u32::from(c))),
            _ => out.push(c),
        }
    }
    out
}

fn text_arg(args: &Map<String, Value>, key: &str) -> Option<String> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::to_string)
        .filter(|text| !text.trim().is_empty())
}

fn list_arg(args: &Map<String, Value>, key: &str) -> Vec<String> {
    args.get(key)
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn count_of(items: &[String]) -> Option<u32> {
    u32::try_from(items.len()).ok()
}

fn shown(items: impl IntoIterator<Item = String>) -> Vec<String> {
    items
        .into_iter()
        .take(MAX_ITEMS)
        .map(|item| clip(&item, MAX_ITEM_CHARS))
        .collect()
}

/// `read`, `unstarred`... for each flag a `set_flags` call changes.
fn flag_changes(args: &Map<String, Value>) -> Option<String> {
    let changes: Vec<&str> = [
        ("read", "read", "unread"),
        ("starred", "starred", "unstarred"),
        ("pinned", "pinned", "unpinned"),
    ]
    .into_iter()
    .filter_map(|(key, on, off)| {
        args.get(key)
            .and_then(Value::as_bool)
            .map(|value| if value { on } else { off })
    })
    .collect();
    (!changes.is_empty()).then(|| changes.join(","))
}

/// Read what the user needs to recognize the call.
async fn describe(
    boot_state: &Arc<BootSharedState>,
    tool: &str,
    args: &Map<String, Value>,
    account_id: Option<String>,
) -> Result<Detail, ToolError> {
    let Some(account_id) = account_id else {
        return Ok(Detail::default());
    };
    let tool = tool.to_string();
    let args = args.clone();
    read(boot_state, move |conn| {
        let account = account_id.as_str();
        let thread_ids = list_arg(&args, "thread_ids");
        let subjects = |ids: &[String]| {
            let first: Vec<String> = ids.iter().take(MAX_ITEMS).cloned().collect();
            agent::agent_thread_subjects(conn, account, &first)
        };
        let message_subject = |message_id: Option<String>, thread_id: Option<String>| {
            let message = match (message_id, thread_id) {
                (Some(id), _) => agent::get_agent_message(conn, account, &id)?,
                (None, Some(thread)) => {
                    agent::latest_agent_message_in_thread(conn, account, &thread)?
                }
                (None, None) => None,
            };
            Ok::<_, String>(message.and_then(|message| message.subject))
        };
        let detail = match tool.as_str() {
            "move_messages" => {
                let destination = text_arg(&args, "dest_folder_id");
                let target = match destination {
                    Some(folder_id) => Some(
                        agent::list_agent_folders(conn, Some(account))?
                            .into_iter()
                            .find(|folder| folder.id == folder_id)
                            .map_or(folder_id, |folder| folder.name),
                    ),
                    None => None,
                };
                Detail {
                    count: count_of(&thread_ids),
                    target,
                    items: shown(subjects(&thread_ids)?),
                    variant: text_arg(&args, "action"),
                    ..Detail::default()
                }
            }
            "set_flags" => Detail {
                count: count_of(&thread_ids),
                items: shown(subjects(&thread_ids)?),
                variant: flag_changes(&args),
                ..Detail::default()
            },
            "set_labels" => {
                let labels = agent::list_agent_labels(conn, Some(account))?;
                let name = |id: &String| {
                    labels
                        .iter()
                        .find(|label| &label.id == id)
                        .map_or_else(|| id.clone(), |label| label.name.clone())
                };
                let changes: Vec<String> = list_arg(&args, "add")
                    .iter()
                    .map(|id| format!("+{}", name(id)))
                    .chain(
                        list_arg(&args, "remove")
                            .iter()
                            .map(|id| format!("-{}", name(id))),
                    )
                    .collect();
                Detail {
                    count: count_of(&thread_ids),
                    target: (!changes.is_empty()).then(|| changes.join(", ")),
                    items: shown(subjects(&thread_ids)?),
                    ..Detail::default()
                }
            }
            "create_folder" => Detail {
                target: text_arg(&args, "name"),
                ..Detail::default()
            },
            "save_attachment" => {
                let file = match text_arg(&args, "attachment_id") {
                    Some(id) => agent::get_agent_attachment(conn, account, &id)?
                        .and_then(|attachment| attachment.filename),
                    None => None,
                };
                Detail {
                    target: text_arg(&args, "directory"),
                    items: shown(file),
                    ..Detail::default()
                }
            }
            "save_template" => Detail {
                target: text_arg(&args, "name"),
                ..Detail::default()
            },
            "create_draft" => {
                let recipients: Vec<String> = ["to", "cc", "bcc"]
                    .iter()
                    .flat_map(|key| list_arg(&args, key))
                    .collect();
                Detail {
                    count: count_of(&recipients),
                    target: text_arg(&args, "subject"),
                    items: shown(recipients),
                    ..Detail::default()
                }
            }
            "send_draft" => {
                let draft = match text_arg(&args, "draft_id") {
                    Some(id) => agent::get_agent_draft(conn, account, &id)?,
                    None => None,
                };
                let field = |list: &Option<String>| {
                    tools::bare_addresses(list.as_deref().unwrap_or_default())
                };
                let recipients: Vec<String> = draft
                    .as_ref()
                    .map(|draft| {
                        all_recipients(
                            field(&draft.to_addresses),
                            field(&draft.cc_addresses),
                            field(&draft.bcc_addresses),
                        )
                    })
                    .unwrap_or_default();
                Detail {
                    count: count_of(&recipients),
                    body: draft.as_ref().and_then(|draft| {
                        shown_body(&tools::outgoing::draft_text(
                            draft.body_html.as_deref().unwrap_or_default(),
                        ))
                    }),
                    digest: draft.as_ref().map(tools::send::draft_digest),
                    target: draft.and_then(|draft| draft.subject),
                    items: recipients,
                    ..Detail::default()
                }
            }
            "send_reply" => {
                let message = match (text_arg(&args, "message_id"), text_arg(&args, "thread_id")) {
                    (Some(id), _) => agent::get_agent_message(conn, account, &id)?,
                    (None, Some(thread)) => {
                        agent::latest_agent_message_in_thread(conn, account, &thread)?
                    }
                    (None, None) => None,
                };
                let own = agent::get_agent_account_email(conn, account)?.unwrap_or_default();
                let reply_all = args
                    .get("reply_all")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let recipients: Vec<String> = message
                    .as_ref()
                    .map(|message| {
                        let (to, cc) = tools::drafts::reply_recipients(message, &own, reply_all);
                        all_recipients(to, cc, Vec::new())
                    })
                    .unwrap_or_default();
                Detail {
                    count: count_of(&recipients),
                    target: message.and_then(|message| message.subject),
                    items: recipients,
                    body: text_arg(&args, "body").and_then(|body| shown_body(&body)),
                    variant: reply_all.then(|| "reply_all".to_string()),
                    ..Detail::default()
                }
            }
            "create_rule" => {
                // The values the rule matches and where it files mail, so
                // the user sees what it will catch before approving it.
                let folders = agent::list_agent_folders(conn, Some(account))?;
                let labels = agent::list_agent_labels(conn, Some(account))?;
                let values: Vec<String> = ["conditions", "exceptions"]
                    .iter()
                    .filter_map(|key| args.get(*key).and_then(Value::as_array))
                    .flatten()
                    .map(|condition| {
                        let field = condition
                            .get("field")
                            .and_then(Value::as_str)
                            .unwrap_or_default();
                        let words: Vec<&str> = condition
                            .get("values")
                            .and_then(Value::as_array)
                            .map(|values| values.iter().filter_map(Value::as_str).collect())
                            .unwrap_or_default();
                        if words.is_empty() {
                            field.to_string()
                        } else {
                            format!("{field}: {}", words.join(", "))
                        }
                    })
                    .collect();
                let actions: Vec<String> = args
                    .get("actions")
                    .and_then(Value::as_array)
                    .map(|actions| {
                        actions
                            .iter()
                            .map(|action| {
                                let kind = action
                                    .get("type")
                                    .and_then(Value::as_str)
                                    .unwrap_or_default();
                                let folder = action.get("folder_id").and_then(Value::as_str);
                                let label = action.get("label_id").and_then(Value::as_str);
                                match (folder, label) {
                                    (Some(id), _) => format!(
                                        "{kind}: {}",
                                        folders
                                            .iter()
                                            .find(|folder| folder.id == id)
                                            .map_or(id, |folder| folder.name.as_str())
                                    ),
                                    (None, Some(id)) => format!(
                                        "{kind}: {}",
                                        labels
                                            .iter()
                                            .find(|label| label.id == id)
                                            .map_or(id, |label| label.name.as_str())
                                    ),
                                    (None, None) => kind.to_string(),
                                }
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                Detail {
                    target: text_arg(&args, "name"),
                    items: shown(values.into_iter().chain(actions)),
                    ..Detail::default()
                }
            }
            "delete_rule" => {
                let name = match text_arg(&args, "rule_id") {
                    Some(id) => db::db::queries_extra::rules::list_rules(conn)?
                        .into_iter()
                        .find(|rule| rule.id == id && rule.account_id == account)
                        .map(|rule| rule.name),
                    None => None,
                };
                Detail {
                    target: name,
                    ..Detail::default()
                }
            }
            "unsubscribe" => {
                let sender = match text_arg(&args, "message_id") {
                    Some(id) => agent::get_agent_list_headers(conn, account, &id)?
                        .and_then(|headers| headers.from_address),
                    None => None,
                };
                Detail {
                    target: sender,
                    ..Detail::default()
                }
            }
            "set_auto_reply" => {
                let enabled = args
                    .get("enabled")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let window: Vec<String> = ["starts_at", "ends_at"]
                    .iter()
                    .filter_map(|key| text_arg(&args, key))
                    .collect();
                Detail {
                    target: text_arg(&args, "body")
                        .filter(|_| enabled)
                        .map(|body| clip(body.trim(), MAX_ITEM_CHARS)),
                    items: shown(window),
                    body: text_arg(&args, "body")
                        .filter(|_| enabled)
                        .and_then(|body| shown_body(&body)),
                    variant: Some(if enabled { "on" } else { "off" }.to_string()),
                    ..Detail::default()
                }
            }
            "create_event" => {
                let when: Vec<String> = ["start", "end"]
                    .iter()
                    .filter_map(|key| text_arg(&args, key))
                    .collect();
                Detail {
                    target: text_arg(&args, "title"),
                    items: shown(when),
                    variant: args
                        .get("all_day")
                        .and_then(Value::as_bool)
                        .filter(|all_day| *all_day)
                        .map(|_| "all_day".to_string()),
                    ..Detail::default()
                }
            }
            "respond_to_invite" => {
                // An instance of a recurring series answers for the series.
                let event = match text_arg(&args, "event_id") {
                    Some(id) => {
                        let stored = id
                            .split_once("__recur_")
                            .map_or(id.as_str(), |(series, _)| series);
                        db::db::queries_extra::calendars::get_calendar_event_sync(conn, stored)?
                            .filter(|event| event.account_id == account)
                    }
                    None => None,
                };
                let organizer = event
                    .as_ref()
                    .and_then(|event| event.organizer_email.clone());
                let comment = text_arg(&args, "comment")
                    .map(|comment| clip(comment.trim(), MAX_ITEM_CHARS))
                    .filter(|comment| !comment.is_empty());
                Detail {
                    target: event.and_then(|event| event.title.or(event.summary)),
                    items: shown(organizer.into_iter().chain(comment)),
                    variant: text_arg(&args, "response"),
                    ..Detail::default()
                }
            }
            "draft_reply" => Detail {
                target: message_subject(
                    text_arg(&args, "message_id"),
                    text_arg(&args, "thread_id"),
                )?,
                variant: args
                    .get("reply_all")
                    .and_then(Value::as_bool)
                    .filter(|all| *all)
                    .map(|_| "reply_all".to_string()),
                ..Detail::default()
            },
            "draft_forward" => {
                let recipients = list_arg(&args, "to");
                Detail {
                    count: count_of(&recipients),
                    target: message_subject(text_arg(&args, "message_id"), None)?,
                    items: shown(recipients),
                    ..Detail::default()
                }
            }
            _ => Detail::default(),
        };
        Ok(detail)
    })
    .await
}

/// Calls still waiting and not yet past their expiry.
async fn waiting_count(boot_state: &Arc<BootSharedState>) -> Result<u32, ToolError> {
    let since = now_ms() - EXPIRY_MS;
    read(boot_state, move |conn| {
        agent::count_pending_agent_approvals(conn, since)
    })
    .await
}

/// Tell the app something waits, with the current count. Best effort: the
/// app may be closed, and Settings reads the queue when it opens.
async fn announce(boot_state: &Arc<BootSharedState>, client: &str, tool: &str) {
    let Some(sender) = boot_state.notification_sender() else {
        return;
    };
    let pending = match waiting_count(boot_state).await {
        Ok(count) => count,
        Err(error) => {
            log::warn!(
                "agent approvals: cannot count waiting calls: {}",
                error.message
            );
            return;
        }
    };
    let notification = Notification::AgentApprovalPending(AgentApprovalPending {
        pending,
        client: clip(client, MAX_CLIENT_CHARS),
        tool: tool.to_string(),
        service_generation: 0,
    });
    if sender.send(notification).await.is_err() {
        log::debug!("agent approvals: outbound queue closed, waiting call not announced");
    }
}

/// An answer to "the newest message of a conversation" is held as an answer
/// to the message that is newest now: a mail arriving before the user
/// decides must not change whom the approved answer goes to.
async fn pin_answered_message(
    boot_state: &Arc<BootSharedState>,
    tool: &str,
    args: &Map<String, Value>,
) -> Result<Map<String, Value>, ToolError> {
    let mut args = args.clone();
    if !matches!(tool, "send_reply" | "draft_reply") || text_arg(&args, "message_id").is_some() {
        return Ok(args);
    }
    let account_id = text_arg(&args, "account_id").unwrap_or_default();
    let message =
        tools::drafts::source_message(boot_state, &account_id, None, text_arg(&args, "thread_id"))
            .await?;
    args.remove("thread_id");
    args.insert("message_id".into(), Value::String(message.id));
    Ok(args)
}

/// Hold a call for the user's approval and tell the agent how to follow it.
pub(crate) async fn hold(
    boot_state: &Arc<BootSharedState>,
    tool: &str,
    args: &Map<String, Value>,
    client: &str,
    access_id: Option<&str>,
) -> ToolResult {
    tools::check_args(tool, args)?;
    let args = &pin_answered_message(boot_state, tool, args).await?;
    // A tuple is unambiguous: old calls stored a bare object. No tool parameter
    // can provide or overwrite the authenticated installation.
    let args_json = match access_id {
        Some(id) => serde_json::json!([id, args]).to_string(),
        None => Value::Object(args.clone()).to_string(),
    };
    if args_json.len() > MAX_ARGS_BYTES {
        return Err(ToolError::rejected(
            "The call is too large to hold for approval. Send a smaller one.",
        ));
    }
    if waiting_count(boot_state).await? >= MAX_WAITING {
        return Err(ToolError::rejected(format!(
            "{MAX_WAITING} actions already wait for the user's approval. Wait until the \
             user decides on them (check with get_approval) before asking for more."
        )));
    }
    let account_id = text_arg(args, "account_id");
    let account_email = match account_id.as_deref() {
        Some(id) => Some(require_account(boot_state, id).await?),
        None => None,
    };
    let mut detail = describe(boot_state, tool, args, account_id.clone()).await?;
    detail.account_email = account_email;
    detail.origin = Some(ApprovalOrigin::from_id(access_id));
    let row = AgentApprovalInsert {
        created_at_ms: now_ms(),
        client: clip(client, MAX_CLIENT_CHARS),
        tool: tool.to_string(),
        account_id,
        args_json,
        detail_json: serde_json::to_string(&detail)
            .map_err(|error| ToolError::failed(format!("Could not record the call: {error}")))?,
    };
    let write_db = boot_state
        .write_db_state()
        .map_err(|error| ToolError::failed(error.to_string()))?;
    let approval_id = write_db
        .with_write(move |conn| agent::insert_agent_approval(conn, &row))
        .await
        .map_err(ToolError::failed)?;
    announce(boot_state, client, tool).await;
    Ok(json!({
        "status": "approval_required",
        "approval_id": approval_id,
        "message": "The user's settings require approval for this action. It waits in Courly \
                    (Settings > AI) and runs once the user approves it. Tell the \
                    user, then check it with get_approval; do not ask for it again.",
    }))
}

fn status_of(stored: &str) -> ApprovalStatus {
    match stored {
        "pending" => ApprovalStatus::Pending,
        "running" => ApprovalStatus::Running,
        "done" => ApprovalStatus::Done,
        "denied" => ApprovalStatus::Denied,
        "expired" => ApprovalStatus::Expired,
        _ => ApprovalStatus::Failed,
    }
}

fn status_name(status: ApprovalStatus) -> &'static str {
    match status {
        ApprovalStatus::Pending => "pending",
        ApprovalStatus::Running => "running",
        ApprovalStatus::Done => "done",
        ApprovalStatus::Failed => "failed",
        ApprovalStatus::Denied => "denied",
        ApprovalStatus::Expired => "expired",
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GetApprovalArgs {
    approval_id: i64,
}

/// The `get_approval` tool. An agent sees only the calls it asked for, on
/// accounts it may still read; anything else answers exactly like an id
/// that does not exist, so ids cannot be probed.
pub(crate) async fn get_approval(
    boot_state: &Arc<BootSharedState>,
    args: &Map<String, Value>,
    access: &Access,
    client: &str,
) -> ToolResult {
    let GetApprovalArgs { approval_id } = parse_args(args)?;
    expire(boot_state).await;
    let unknown = || ToolError::rejected(format!("Unknown approval_id {approval_id}."));
    let row = read(boot_state, move |conn| {
        agent::get_agent_approval(conn, approval_id)
    })
    .await?
    .ok_or_else(unknown)?;
    let visible = row
        .account_id
        .as_deref()
        .is_none_or(|account_id| !access.is_hidden(account_id));
    // Old entries without an origin remain available to the user in Courly only.
    let origin = serde_json::from_str::<Detail>(&row.detail_json)
        .ok()
        .and_then(|detail| detail.origin);
    if origin != Some(ApprovalOrigin::from_id(access.access_id.as_deref()))
        || row.client != clip(client, MAX_CLIENT_CHARS)
        || !visible
    {
        return Err(unknown());
    }
    let result = row
        .result
        .as_deref()
        .and_then(|text| serde_json::from_str::<Value>(text).ok());
    Ok(json!({
        "approval_id": row.id,
        "tool": row.tool,
        "status": status_name(status_of(&row.status)),
        "decided_at": row.decided_at,
        "error": row.error,
        "result": result,
    }))
}

/// Expire calls nobody decided on in time.
async fn expire(boot_state: &Arc<BootSharedState>) {
    let Ok(write_db) = boot_state.write_db_state() else {
        return;
    };
    let cutoff = now_ms() - EXPIRY_MS;
    if let Err(error) = write_db
        .with_write(move |conn| agent::expire_agent_approvals(conn, cutoff))
        .await
    {
        log::warn!("agent approvals: expiry failed: {error}");
    }
}

/// At startup: a call left `running` by a Service that stopped mid-way is
/// marked failed, never run a second time.
pub(crate) async fn recover(boot_state: &Arc<BootSharedState>) {
    let Ok(write_db) = boot_state.write_db_state() else {
        return;
    };
    match write_db
        .with_write(agent::fail_interrupted_agent_approvals)
        .await
    {
        Ok(0) => {}
        Ok(count) => log::warn!("agent approvals: {count} interrupted call(s) marked failed"),
        Err(error) => log::warn!("agent approvals: recovery failed: {error}"),
    }
}

fn approval_row(row: AgentApprovalDbRow) -> AgentApprovalRow {
    let detail: Detail = serde_json::from_str(&row.detail_json).unwrap_or_default();
    AgentApprovalRow {
        id: row.id,
        created_at: row.created_at,
        client: row.client,
        tool: row.tool,
        account_email: detail.account_email,
        count: detail.count,
        target: detail.target.as_deref().map(reveal),
        items: detail.items.iter().map(|item| reveal(item)).collect(),
        body: detail.body.as_deref().map(reveal),
        variant: detail.variant,
        status: status_of(&row.status),
        decided_at: row.decided_at,
        error: row.error,
    }
}

fn internal(error: impl std::fmt::Display) -> ServiceError {
    ServiceError::Internal(error.to_string())
}

/// Policies, approvals and the recent log, as `agent.call` answers.
pub(crate) async fn overview(boot_state: &Arc<BootSharedState>) -> Result<AgentAck, ServiceError> {
    expire(boot_state).await;
    let write_db = boot_state.write_db_state()?;
    let available = super::lock(&boot_state.mcp().history).available();
    write_db
        .with_read(move |conn| {
            let mut stored: std::collections::HashMap<String, StoredPolicy> =
                list_agent_policies(conn)?
                    .into_iter()
                    .map(|(account_id, json)| (account_id, StoredPolicy::parse(&json)))
                    .collect();
            let policies = list_agent_accounts(conn)?
                .into_iter()
                .map(|account| {
                    let doc = stored.remove(&account.id).unwrap_or_default();
                    let rights = doc.base;
                    AgentPolicyRow {
                        assistants: doc.assistants,
                        level: AgentLevel::of(&rights),
                        rights,
                        account_id: account.id,
                        email: account.email,
                    }
                })
                .collect();
            let approvals = list_agent_approvals(conn, DECIDED_SHOWN)?
                .into_iter()
                .map(approval_row)
                .collect();
            let log = list_agent_actions(conn, LOG_SHOWN)?
                .into_iter()
                .map(|row| AgentLogRow {
                    can_undo: available.contains_key(&row.id),
                    undo_draft_id: available.get(&row.id).cloned().flatten(),
                    id: row.id,
                    created_at: row.created_at,
                    client: row.client,
                    tool: row.tool,
                    account_id: row.account_id,
                    summary: row.summary,
                    outcome: row.outcome,
                    error: row.error,
                    duration_ms: row.duration_ms,
                })
                .collect();
            Ok(AgentAck {
                policies,
                approvals,
                log,
                decided: None,
            })
        })
        .await
        .map_err(internal)
}

pub(crate) enum PolicyChange {
    Default(AgentRights),
    Individual(String, Option<service_api::AssistantPolicy>),
}

/// Store an account's grants.
pub(crate) async fn set_policy(
    boot_state: &Arc<BootSharedState>,
    account_id: String,
    change: PolicyChange,
) -> Result<(), ServiceError> {
    if let PolicyChange::Individual(id, _) = &change
        && !matches!(policy::individual_id(boot_state, id), Ok(Some(_)))
    {
        return Err(ServiceError::InvalidParams {
            method: "agent.call".into(),
            message: "An active individual assistant access is required.".into(),
        });
    }
    let write_db = boot_state.write_db_state()?;
    write_db
        .with_write(move |conn| {
            let known = list_agent_accounts(&conn.as_read())?
                .iter()
                .any(|account| account.id == account_id);
            if !known {
                return Err(format!("unknown account {account_id}"));
            }
            let mut stored = list_agent_policies(&conn.as_read())?
                .into_iter()
                .find(|(id, _)| id == &account_id)
                .map(|(_, json)| StoredPolicy::parse(&json))
                .unwrap_or_default();
            match change {
                PolicyChange::Default(rights) => {
                    stored.base = rights.normalized();
                    if stored.base.read == service_api::AgentGrant::Deny {
                        stored.assistants.clear();
                    }
                }
                PolicyChange::Individual(id, Some(mut policy)) => {
                    policy.rights = policy.rights.normalized();
                    stored.assistants.insert(id, policy);
                }
                PolicyChange::Individual(id, None) => {
                    stored.assistants.remove(&id);
                }
            }
            let json = serde_json::to_string(&stored).map_err(|error| error.to_string())?;
            agent::set_agent_policy(conn, &account_id, &json, now_ms())
        })
        .await
        .map_err(|message| ServiceError::InvalidParams {
            method: "agent.call".into(),
            message,
        })
}

/// Approve (carry it out now) or refuse a held call. Returns where it ends.
pub(crate) async fn decide(
    boot_state: &Arc<BootSharedState>,
    approval_id: i64,
    approve: bool,
) -> Result<ApprovalStatus, ServiceError> {
    expire(boot_state).await;
    let write_db = boot_state.write_db_state()?;
    if !approve {
        let denied = write_db
            .with_write(move |conn| agent::deny_agent_approval(conn, approval_id, now_ms()))
            .await
            .map_err(internal)?;
        return current_status(
            boot_state,
            approval_id,
            denied.then_some(ApprovalStatus::Denied),
        )
        .await;
    }
    if redescribe_if_changed(boot_state, approval_id).await? {
        // Still waiting, with the new description: the user reads it and
        // decides again.
        return Ok(ApprovalStatus::Pending);
    }
    let claim = write_db
        .with_write(move |conn| {
            let Some(claim) = agent::claim_agent_approval(conn, approval_id, now_ms())? else {
                return Ok(None);
            };
            let digest = agent::get_agent_approval(&conn.as_read(), approval_id)?
                .and_then(|row| serde_json::from_str::<Detail>(&row.detail_json).ok())
                .and_then(|detail| detail.digest);
            Ok(Some((claim, digest)))
        })
        .await
        .map_err(internal)?;
    let Some((claim, digest)) = claim else {
        // Already decided, expired, or decided from another window.
        return current_status(boot_state, approval_id, None).await;
    };

    // From here on the row is `running`: every path ends in `finish`, so a
    // failure never leaves it stuck until the next start.
    let Carried { error, result } = carry_out(boot_state, &claim, digest).await;
    let error = error.map(|text| clip(&text, MAX_ERROR_CHARS));
    let stored_error = error.clone();
    let finished = write_db
        .with_write(move |conn| {
            agent::finish_agent_approval(
                conn,
                approval_id,
                stored_error.as_deref(),
                result.as_deref(),
            )
        })
        .await;
    if let Err(message) = finished {
        // The database refused the write; `recover` marks the row failed
        // at the next start, and the action itself is already logged.
        log::warn!("agent approvals: cannot record the outcome of {approval_id}: {message}");
        return Err(internal(message));
    }
    Ok(if error.is_none() {
        ApprovalStatus::Done
    } else {
        ApprovalStatus::Failed
    })
}

/// The installation that asked, if any, and its arguments, as `hold` stored
/// them.
fn stored_call(args_json: &str) -> Result<(Option<String>, Map<String, Value>), String> {
    #[derive(serde::Deserialize)]
    #[serde(untagged)]
    enum PendingCall {
        Scoped(String, Map<String, Value>),
        Legacy(Map<String, Value>),
    }
    match serde_json::from_str(args_json) {
        Ok(PendingCall::Scoped(id, args)) => Ok((Some(id), args)),
        Ok(PendingCall::Legacy(args)) => Ok((None, args)),
        Err(error) => Err(format!("stored arguments unreadable: {error}")),
    }
}

/// Describe a waiting call again. When what it touches is no longer what
/// the user was shown (a draft edited, a rule renamed), store the new
/// description and answer `true`: that approval was for something else.
async fn redescribe_if_changed(
    boot_state: &Arc<BootSharedState>,
    approval_id: i64,
) -> Result<bool, ServiceError> {
    let write_db = boot_state.write_db_state()?;
    let Some((call, detail_json)) = write_db
        .with_read(move |conn| agent::pending_agent_approval(conn, approval_id))
        .await
        .map_err(internal)?
    else {
        return Ok(false);
    };
    // Unreadable arguments fail in `carry_out`, which reports them.
    let Ok((_, args)) = stored_call(&call.args_json) else {
        return Ok(false);
    };
    let shown: Detail = serde_json::from_str(&detail_json).unwrap_or_default();
    let account_id = text_arg(&args, "account_id");
    let mut current = describe(boot_state, &call.tool, &args, account_id)
        .await
        .map_err(|error| internal(error.message))?;
    current.origin = shown.origin.clone();
    current.account_email = shown.account_email.clone();
    if current == shown {
        return Ok(false);
    }
    let detail_json = serde_json::to_string(&current).map_err(internal)?;
    write_db
        .with_write(move |conn| agent::redescribe_agent_approval(conn, approval_id, &detail_json))
        .await
        .map_err(internal)
}

/// How an approved call ended: the error to show the user, or the tool's
/// answer to hand the agent.
struct Carried {
    error: Option<String>,
    result: Option<String>,
}

impl Carried {
    fn failed(error: impl Into<String>) -> Self {
        Self {
            error: Some(error.into()),
            result: None,
        }
    }
}

/// Run an approved call. Nothing here returns early with `?`: whatever
/// happens is reported in the returned value so the caller can finish the
/// row.
async fn carry_out(
    boot_state: &Arc<BootSharedState>,
    claim: &AgentApprovalClaim,
    digest: Option<String>,
) -> Carried {
    let started = Instant::now();
    let Some(spec) = catalog::find(&claim.tool) else {
        return Carried::failed(format!("unknown tool {}", claim.tool));
    };
    let (access_id, args) = match stored_call(&claim.args_json) {
        Ok(call) => call,
        Err(message) => return Carried::failed(message),
    };
    let access = match policy::load(boot_state, access_id.as_deref()).await {
        Ok(access) => access,
        Err(message) => return Carried::failed(message),
    };
    let account_id = args.get("account_id").and_then(Value::as_str);
    // The user approved this call, which settles `ask`. A refusal set since
    // (the capability now denied, or the account hidden) still wins.
    let mut undo = None;
    let (outcome, error, result) = match access.gate(spec.capability, account_id) {
        Gate::Forbidden(message) => (Outcome::Forbidden, Some(message), None),
        Gate::Run | Gate::Hold => {
            // Boxed: a write tool goes back through `handlers::dispatch`,
            // which is what called this function.
            let (ran, receipt) = super::undo::track(Box::pin(tools::send::approved_as(
                digest,
                tools::run(boot_state, spec.name, &args, &access, &claim.client),
            )))
            .await;
            undo = receipt;
            match ran {
                Ok(value) => {
                    let error = match value.get("status").and_then(Value::as_str) {
                        Some("failed") => Some("The action failed.".to_string()),
                        Some("partly_completed") => {
                            Some("Only part of the action was carried out.".to_string())
                        }
                        _ => None,
                    };
                    let result = serde_json::to_string(&value)
                        .ok()
                        .filter(|text| text.len() <= MAX_RESULT_BYTES);
                    let outcome = if error.is_some() {
                        Outcome::Error
                    } else {
                        Outcome::Ok
                    };
                    (outcome, error, result)
                }
                // `logged` never quotes the agent's arguments, which may
                // hold a draft's text.
                Err(error) => (error.outcome, Some(error.logged()), None),
            }
        }
    };
    audit::record_with_undo(
        boot_state,
        audit::Entry {
            client: &claim.client,
            tool: spec.name,
            risk: spec.risk,
            args: &args,
            outcome,
            error: error.as_deref(),
            duration_ms: i64::try_from(started.elapsed().as_millis()).unwrap_or(i64::MAX),
        },
        undo,
    )
    .await;
    Carried { error, result }
}

async fn current_status(
    boot_state: &Arc<BootSharedState>,
    approval_id: i64,
    known: Option<ApprovalStatus>,
) -> Result<ApprovalStatus, ServiceError> {
    if let Some(status) = known {
        return Ok(status);
    }
    let row = read(boot_state, move |conn| {
        agent::get_agent_approval(conn, approval_id)
    })
    .await
    .map_err(|error| ServiceError::Internal(error.message))?;
    row.map(|row| status_of(&row.status))
        .ok_or_else(|| ServiceError::InvalidParams {
            method: "agent.call".into(),
            message: format!("unknown approval {approval_id}"),
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flag_changes_name_each_flag_set() {
        let args = json!({ "read": true, "starred": false, "account_id": "a" });
        assert_eq!(
            flag_changes(args.as_object().expect("object")).as_deref(),
            Some("read,unstarred")
        );
        assert_eq!(flag_changes(&Map::new()), None);
    }

    #[test]
    fn a_long_text_says_how_much_is_left_out_and_hidden_characters_show() {
        assert_eq!(shown_body("  "), None);
        assert_eq!(shown_body(" Hi \n").as_deref(), Some("Hi"));
        let long = shown_body(&"x".repeat(MAX_BODY_CHARS + 7)).expect("shown");
        assert!(long.ends_with("[... +7]"));
        assert_eq!(reveal("a\u{202E}b\u{200B}"), "a[U+202E]b[U+200B]");
        assert_eq!(reveal("h\u{e9} \u{1F600}\nok"), "h\u{e9} \u{1F600}\nok");
    }

    #[test]
    fn every_recipient_is_listed_and_copies_are_named() {
        let to: Vec<String> = (0..9)
            .map(|index| format!("p{index}@example.org"))
            .collect();
        let all = all_recipients(
            to,
            vec!["c@example.org".into()],
            vec!["b@example.org".into()],
        );
        assert_eq!(all.len(), 11);
        assert_eq!(all[9], "Cc: c@example.org");
        assert_eq!(all[10], "Bcc: b@example.org");
    }

    #[test]
    fn a_stored_status_round_trips_and_an_unknown_one_reads_as_failed() {
        for status in [
            ApprovalStatus::Pending,
            ApprovalStatus::Running,
            ApprovalStatus::Done,
            ApprovalStatus::Failed,
            ApprovalStatus::Denied,
            ApprovalStatus::Expired,
        ] {
            assert_eq!(status_of(status_name(status)), status);
        }
        assert_eq!(status_of("garbage"), ApprovalStatus::Failed);
    }

    #[test]
    fn long_items_are_cut_and_few_are_shown() {
        let items = shown((0..20).map(|index| format!("{index}{}", "x".repeat(500))));
        assert_eq!(items.len(), MAX_ITEMS);
        assert!(
            items
                .iter()
                .all(|item| item.chars().count() == MAX_ITEM_CHARS)
        );
    }
}
