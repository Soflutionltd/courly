//! Leaving a mailing list for the user, with the same code as the
//! reading pane's Unsubscribe button (`common::unsubscribe`).
//!
//! An agent only takes the two ways that need no judgement: the RFC 8058
//! one-click POST and the RFC 2369 `mailto:` message. A list that only
//! offers a web page is left by the user, from Courly: submitting a form
//! on a page the sender wrote is not something to do unseen. A message
//! that reads as a bill, an order or an account notice is refused, as the
//! reading pane withholds its button, and so is one whose DKIM check
//! failed.

use std::sync::Arc;

use common::unsubscribe::{
    ListHeaders, UnsubscribeMethod, UnsubscribeStatus, is_transactional, method_for, post_one_click,
};
use db::db::queries_extra::agent::{get_agent_list_headers, list_agent_message_attachments};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use service_api::{PlanId, RequestParams, SendAck, SendIntent, SendWireMessage, SendWireRequest};

use super::drafts::text_to_html;
use super::send::from_header;
use super::{ToolError, ToolResult, parse_args, read, require_account, service_request};
use crate::boot::BootSharedState;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UnsubscribeArgs {
    account_id: String,
    message_id: String,
}

pub(super) fn check_args(args: &Map<String, Value>) -> Result<(), ToolError> {
    parse_args::<UnsubscribeArgs>(args).map(drop)
}

/// The way out a message offers an agent, or why there is none.
async fn method_of(
    boot_state: &Arc<BootSharedState>,
    account_id: &str,
    message_id: &str,
) -> Result<(Option<String>, UnsubscribeMethod), ToolError> {
    let account = account_id.to_string();
    let message = message_id.to_string();
    let (headers, attachments) = read(boot_state, move |conn| {
        let headers = get_agent_list_headers(conn, &account, &message)?;
        let attachments = list_agent_message_attachments(conn, &account, &message)?;
        Ok((headers, attachments))
    })
    .await?;
    let headers = headers.ok_or_else(|| ToolError::rejected("Unknown message on this account."))?;
    let names = attachments
        .iter()
        .filter_map(|attachment| attachment.filename.as_deref());
    if is_transactional(headers.subject.as_deref(), names) {
        return Err(ToolError::rejected(
            "This message reads as a bill, an order or an account notice: Courly does not \
             unsubscribe from it. Ask the user.",
        ));
    }
    let method = method_for(ListHeaders {
        list_unsubscribe: headers.list_unsubscribe.as_deref(),
        list_unsubscribe_post: headers.list_unsubscribe_post.as_deref(),
        auth_results: headers.auth_results.as_deref(),
        body_html: None,
    })
    .ok_or_else(|| {
        ToolError::rejected(
            "This message offers no unsubscribe header Courly trusts (none, or its DKIM \
             check failed).",
        )
    })?;
    if let UnsubscribeMethod::Page { .. } = method {
        return Err(ToolError::rejected(
            "This list only offers a web page. The user leaves it from Courly, with the \
             Unsubscribe button of the message.",
        ));
    }
    Ok((headers.from_address, method))
}

/// Send the `mailto:` message from the account that received the list.
async fn send_mail(
    boot_state: &Arc<BootSharedState>,
    account_id: &str,
    to: String,
    subject: String,
    body: String,
) -> Result<(), ToolError> {
    let request = SendWireRequest {
        send_id: PlanId::new_v7(),
        from_account_id: account_id.to_string(),
        message: SendWireMessage {
            archive_after_send: None,
            draft_id: uuid::Uuid::new_v4().to_string(),
            from: from_header(boot_state, account_id).await?,
            to: vec![to],
            cc: Vec::new(),
            bcc: Vec::new(),
            subject: Some(subject),
            body_html: text_to_html(&body),
            body_text: body,
            references: None,
            in_reply_to: None,
            thread_id: None,
            source_message_id: None,
            intent: SendIntent::New,
            scheduled_at: None,
            request_read_receipt: false,
            importance: None,
        },
        attachments: Vec::new(),
        scheduled_at: None,
    };
    let ack: SendAck = service_request(
        boot_state,
        RequestParams::ActionSend {
            request: Box::new(request),
        },
    )
    .await?;
    if ack.journaled {
        Ok(())
    } else {
        Err(ToolError::failed(
            "Courly did not queue the unsubscribe mail.",
        ))
    }
}

pub(super) async fn unsubscribe(
    boot_state: &Arc<BootSharedState>,
    args: &Map<String, Value>,
) -> ToolResult {
    let UnsubscribeArgs {
        account_id,
        message_id,
    } = parse_args(args)?;
    require_account(boot_state, &account_id).await?;
    let (sender, method) = method_of(boot_state, &account_id, &message_id).await?;
    match method {
        UnsubscribeMethod::OneClick { url } => {
            let status = post_one_click(url).await.map_err(|error| {
                ToolError::failed(format!("The list's server refused: {error}"))
            })?;
            if status != UnsubscribeStatus::Done {
                return Err(ToolError::failed("The list's server did not confirm."));
            }
            Ok(json!({
                "status": "unsubscribed",
                "method": "one_click",
                "sender": sender,
            }))
        }
        UnsubscribeMethod::Mail { to, subject, body } => {
            send_mail(boot_state, &account_id, to.clone(), subject, body).await?;
            Ok(json!({
                "status": "request_sent",
                "method": "mail",
                "sender": sender,
                "to": to,
                "message": "The list's unsubscribe address was written to. Lists usually \
                            take a few days to stop.",
            }))
        }
        UnsubscribeMethod::Page { .. } => Err(ToolError::rejected(
            "This list only offers a web page. The user leaves it from Courly.",
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unsubscribe_needs_an_account_and_a_message() {
        let good = json!({ "account_id": "a", "message_id": "m" });
        assert!(check_args(good.as_object().expect("object")).is_ok());
        let typo = json!({ "account_id": "a", "message": "m" });
        assert!(check_args(typo.as_object().expect("object")).is_err());
    }
}
