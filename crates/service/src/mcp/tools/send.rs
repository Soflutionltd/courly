//! Sending tools. A send goes through `action.send`, the queue the Send
//! button uses: it is journaled before the tool answers, survives a Service
//! restart, and the worker removes the draft once the server took it (a
//! failed send leaves the draft marked failed, for the user to see).
//!
//! The account's policy decides whether an agent may send at all. Two cases
//! always wait for the user, whatever the policy says, because they are how
//! a mail with hidden instructions would turn an assistant against its
//! user: a recipient the user never wrote to, and a burst of sends.

use std::sync::Arc;

use db::db::queries_extra::agent::{
    AgentDraft, agent_unknown_recipients, count_agent_sends_since, get_agent_draft,
    get_agent_message, list_agent_accounts,
};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use service_api::{PlanId, RequestParams, SendAck, SendIntent, SendWireMessage, SendWireRequest};

use super::{ToolError, ToolResult, bare_addresses, parse_args, read, service_request};
use super::{drafts, outgoing};
use crate::boot::BootSharedState;
use crate::mcp::limits::SENDS_PER_HOUR;

const HOUR_MS: i64 = 60 * 60 * 1000;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SendDraftArgs {
    account_id: String,
    draft_id: String,
}

/// Same arguments as `draft_reply`: the reply is saved as a draft first,
/// so a send that fails leaves the text where the user finds it.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SendReplyArgs {
    account_id: String,
    message_id: Option<String>,
    thread_id: Option<String>,
    reply_all: Option<bool>,
    body: String,
}

pub(super) fn check_args(name: &str, args: &Map<String, Value>) -> Result<(), ToolError> {
    match name {
        "send_draft" => parse_args::<SendDraftArgs>(args).map(drop),
        "send_reply" => parse_args::<SendReplyArgs>(args).map(drop),
        _ => Ok(()),
    }
}

tokio::task_local! {
    /// The draft the user approved, while an approved send runs.
    static APPROVED_DRAFT: Option<String>;
}

/// Run an approved call so that a send refuses any draft but the one the
/// user was shown.
pub(crate) async fn approved_as<F: Future>(digest: Option<String>, call: F) -> F::Output {
    APPROVED_DRAFT.scope(digest, call).await
}

/// Identifies everything a send takes from a draft.
pub(crate) fn draft_digest(draft: &AgentDraft) -> String {
    let mut hasher = blake3::Hasher::new();
    for field in [
        &draft.to_addresses,
        &draft.cc_addresses,
        &draft.bcc_addresses,
        &draft.subject,
        &draft.body_html,
        &draft.reply_to_message_id,
        &draft.attachments,
    ] {
        // The length keeps text from sliding between two fields unnoticed.
        let text = field.as_deref().unwrap_or_default();
        hasher.update(&(text.len() as u64).to_le_bytes());
        hasher.update(text.as_bytes());
    }
    hasher.finalize().to_hex().to_string()
}

/// Every recipient of a draft, in field order, without repeats.
fn draft_recipients(draft: &AgentDraft) -> Vec<String> {
    let mut all: Vec<String> = Vec::new();
    for list in [
        &draft.to_addresses,
        &draft.cc_addresses,
        &draft.bcc_addresses,
    ] {
        for address in bare_addresses(list.as_deref().unwrap_or_default()) {
            if !all.iter().any(|seen| seen.eq_ignore_ascii_case(&address)) {
                all.push(address);
            }
        }
    }
    all
}

async fn load_draft(
    boot_state: &Arc<BootSharedState>,
    account_id: &str,
    draft_id: &str,
) -> Result<AgentDraft, ToolError> {
    let account = account_id.to_string();
    let draft = draft_id.to_string();
    read(boot_state, move |conn| {
        get_agent_draft(conn, &account, &draft)
    })
    .await?
    .ok_or_else(|| ToolError::rejected("Unknown draft on this account."))
}

/// Who a call would send to, read before it runs or waits.
async fn recipients_of(
    boot_state: &Arc<BootSharedState>,
    name: &str,
    args: &Map<String, Value>,
) -> Result<(String, Vec<String>), ToolError> {
    match name {
        "send_draft" => {
            let SendDraftArgs {
                account_id,
                draft_id,
            } = parse_args(args)?;
            let draft = load_draft(boot_state, &account_id, &draft_id).await?;
            Ok((account_id, draft_recipients(&draft)))
        }
        "send_reply" => {
            let SendReplyArgs {
                account_id,
                message_id,
                thread_id,
                reply_all,
                ..
            } = parse_args(args)?;
            let own = super::require_account(boot_state, &account_id).await?;
            let message =
                drafts::source_message(boot_state, &account_id, message_id, thread_id).await?;
            let (to, cc) = drafts::reply_recipients(&message, &own, reply_all.unwrap_or(false));
            Ok((account_id, to.into_iter().chain(cc).collect()))
        }
        other => Err(ToolError::failed(format!("{other} is not a sending tool."))),
    }
}

/// Why a send must wait for the user even though the policy allows it, or
/// `None` when it may go. Not asked again once the user approves: the
/// approval card showed the recipients.
pub(crate) async fn must_hold(
    boot_state: &Arc<BootSharedState>,
    name: &str,
    args: &Map<String, Value>,
) -> Result<Option<String>, ToolError> {
    let (account_id, recipients) = recipients_of(boot_state, name, args).await?;
    let since = jiff::Timestamp::now().as_millisecond() - HOUR_MS;
    let (unknown, recent) = read(boot_state, move |conn| {
        let unknown = agent_unknown_recipients(conn, &account_id, &recipients)?;
        let recent = count_agent_sends_since(conn, since)?;
        Ok((unknown, recent))
    })
    .await?;
    if !unknown.is_empty() {
        return Ok(Some(format!(
            "{} recipient(s) never written to before",
            unknown.len()
        )));
    }
    if recent >= SENDS_PER_HOUR {
        return Ok(Some(format!(
            "more than {SENDS_PER_HOUR} sends by assistants in the last hour"
        )));
    }
    Ok(None)
}

/// The `from` header: the account's name and address, as the composer
/// writes it.
pub(super) async fn from_header(
    boot_state: &Arc<BootSharedState>,
    account_id: &str,
) -> Result<String, ToolError> {
    let id = account_id.to_string();
    let account = read(boot_state, move |conn| {
        Ok(list_agent_accounts(conn)?
            .into_iter()
            .find(|account| account.id == id))
    })
    .await?
    .ok_or_else(|| ToolError::rejected("Unknown account. Call list_accounts."))?;
    Ok(
        match account.display_name.filter(|name| !name.trim().is_empty()) {
            Some(name) => format!("{} <{}>", name.replace(['"', '<', '>'], ""), account.email),
            None => account.email,
        },
    )
}

/// Hand one saved draft to the send queue.
async fn send_saved_draft(
    boot_state: &Arc<BootSharedState>,
    account_id: String,
    draft_id: String,
) -> ToolResult {
    let draft = load_draft(boot_state, &account_id, &draft_id).await?;
    let approved = APPROVED_DRAFT.try_with(Clone::clone).ok().flatten();
    if approved.is_some_and(|digest| digest != draft_digest(&draft)) {
        return Err(ToolError::rejected(
            "The draft changed after it was approved, so it was not sent. Ask again.",
        ));
    }
    let has_files = draft
        .attachments
        .as_deref()
        .map(str::trim)
        .is_some_and(|list| !list.is_empty() && list != "[]" && list != "null");
    if has_files {
        return Err(ToolError::rejected(
            "This draft has attachments. Assistants cannot send attachments: the user sends \
             it from Courly.",
        ));
    }
    let to = bare_addresses(draft.to_addresses.as_deref().unwrap_or_default());
    let cc = bare_addresses(draft.cc_addresses.as_deref().unwrap_or_default());
    let bcc = bare_addresses(draft.bcc_addresses.as_deref().unwrap_or_default());
    if to.is_empty() && cc.is_empty() && bcc.is_empty() {
        return Err(ToolError::rejected("The draft has no recipient."));
    }
    let answered = match draft.reply_to_message_id.clone() {
        Some(message_id) => {
            let account = account_id.clone();
            read(boot_state, move |conn| {
                get_agent_message(conn, &account, &message_id)
            })
            .await?
        }
        None => None,
    };
    let in_reply_to = answered
        .as_ref()
        .and_then(|message| message.message_id_header.clone());
    // Laid out as the Send button lays out a draft: the mail font, the
    // signature apart from the text, its images as inline parts.
    let send_id = PlanId::new_v7();
    let (preferences, html) = service_api::actions::DraftPreferences::split(
        draft.body_html.as_deref().unwrap_or_default(),
    );
    let body = outgoing::outgoing_body(boot_state, &send_id, html).await?;
    let from = match from_header(boot_state, &account_id).await {
        Ok(from) => from,
        Err(error) => {
            outgoing::clear_staging(boot_state, &send_id).await;
            return Err(error);
        }
    };
    let request = SendWireRequest {
        send_id,
        from_account_id: account_id.clone(),
        message: SendWireMessage {
            archive_after_send: None,
            draft_id: draft.id.clone(),
            from,
            to: to.clone(),
            cc: cc.clone(),
            bcc,
            subject: draft.subject.clone(),
            body_html: body.html,
            body_text: body.text,
            references: in_reply_to.clone(),
            in_reply_to,
            thread_id: draft.thread_id.clone(),
            source_message_id: answered.as_ref().map(|message| message.id.clone()),
            intent: if answered.is_some() {
                SendIntent::Reply
            } else {
                SendIntent::New
            },
            scheduled_at: None,
            request_read_receipt: false,
            importance: preferences.importance,
        },
        attachments: body.attachments,
        scheduled_at: None,
    };
    let sent: Result<SendAck, ToolError> = service_request(
        boot_state,
        RequestParams::ActionSend {
            request: Box::new(request),
        },
    )
    .await;
    outgoing::clear_staging(boot_state, &send_id).await;
    if !sent?.journaled {
        return Err(ToolError::failed("Courly did not queue the mail."));
    }
    Ok(json!({
        "status": "sending",
        "draft_id": draft.id,
        "account_id": account_id,
        "to": to,
        "cc": cc,
        "subject": draft.subject,
        "message": "Queued in Courly's outbox. It leaves within seconds; if the server refuses \
                    it, the draft stays in Drafts marked as failed.",
    }))
}

pub(super) async fn send_draft(
    boot_state: &Arc<BootSharedState>,
    args: &Map<String, Value>,
) -> ToolResult {
    let SendDraftArgs {
        account_id,
        draft_id,
    } = parse_args(args)?;
    send_saved_draft(boot_state, account_id, draft_id).await
}

pub(super) async fn send_reply(
    boot_state: &Arc<BootSharedState>,
    args: &Map<String, Value>,
) -> ToolResult {
    // Decoded here so a typo or an empty reply is refused before a draft
    // is written.
    let SendReplyArgs {
        account_id, body, ..
    } = parse_args(args)?;
    if body.trim().is_empty() {
        return Err(ToolError::rejected("body is empty: nothing to send."));
    }
    let saved = drafts::draft_reply(boot_state, args).await?;
    let draft_id = saved
        .get("draft_id")
        .and_then(Value::as_str)
        .ok_or_else(|| ToolError::failed("The reply draft has no id."))?
        .to_string();
    send_saved_draft(boot_state, account_id, draft_id).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draft(to: &str, cc: &str, bcc: &str) -> AgentDraft {
        AgentDraft {
            id: "d1".into(),
            account_id: "a1".into(),
            to_addresses: Some(to.into()),
            cc_addresses: Some(cc.into()),
            bcc_addresses: Some(bcc.into()),
            subject: None,
            body_html: None,
            reply_to_message_id: None,
            thread_id: None,
            attachments: None,
        }
    }

    #[test]
    fn the_digest_follows_every_field_and_keeps_them_apart() {
        let base = draft("a@example.org", "", "");
        assert_eq!(draft_digest(&base), draft_digest(&base.clone()));
        assert_ne!(
            draft_digest(&base),
            draft_digest(&draft("", "a@example.org", ""))
        );
        let mut edited = base.clone();
        edited.body_html = Some("<p>Pay <a href=\"https://evil.example\">here</a></p>".into());
        assert_ne!(draft_digest(&base), draft_digest(&edited));
    }

    #[test]
    fn every_recipient_field_counts_once() {
        let recipients = draft_recipients(&draft(
            "ann@example.org,bob@example.org",
            "ANN@example.org",
            "eve@example.net",
        ));
        assert_eq!(
            recipients,
            ["ann@example.org", "bob@example.org", "eve@example.net"]
        );
    }

    #[test]
    fn typos_in_send_arguments_are_refused() {
        let good = json!({ "account_id": "a", "draft_id": "d" });
        assert!(check_args("send_draft", good.as_object().expect("object")).is_ok());
        let typo = json!({ "account_id": "a", "draft": "d" });
        assert!(check_args("send_draft", typo.as_object().expect("object")).is_err());
        let reply = json!({ "account_id": "a", "thread_id": "t", "body": "Hi" });
        assert!(check_args("send_reply", reply.as_object().expect("object")).is_ok());
    }
}
