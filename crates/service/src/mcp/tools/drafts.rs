//! Draft tools. These only ever write a `local_drafts` row, through the
//! writer the draft WAL drain uses; sending one is `send.rs`, under its own
//! grant.

use std::sync::Arc;

use db::db::queries_extra::SaveLocalDraftParams;
use db::db::queries_extra::agent::{
    AgentMessage, get_agent_message, latest_agent_message_in_thread,
};
use db::db::queries_extra::html_to_plain_text;
use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::outgoing;
use super::{
    ToolError, ToolResult, bare_addresses, is_address, notify_mailbox_changed, parse_args, read,
    require_account,
};
use crate::boot::BootSharedState;
use crate::mcp::limits::{MAX_DRAFT_CHARS, MAX_DRAFT_RECIPIENTS};

const MAX_SUBJECT_CHARS: usize = 998;

fn escape_html(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            other => out.push(other),
        }
    }
    out
}

/// Plain text to the HTML the composer stores: blank lines separate
/// paragraphs, single line breaks stay line breaks, markup is escaped.
pub(crate) fn text_to_html(text: &str) -> String {
    text.replace("\r\n", "\n")
        .split("\n\n")
        .map(str::trim)
        .filter(|paragraph| !paragraph.is_empty())
        .map(|paragraph| format!("<p>{}</p>", escape_html(paragraph).replace('\n', "<br>")))
        .collect()
}

fn check_body(body: &str) -> Result<(), ToolError> {
    if body.chars().count() > MAX_DRAFT_CHARS {
        return Err(ToolError::rejected(format!(
            "body is longer than {MAX_DRAFT_CHARS} characters."
        )));
    }
    Ok(())
}

fn check_subject(subject: &str) -> Result<String, ToolError> {
    let subject = subject.trim();
    if subject.chars().any(char::is_control) {
        return Err(ToolError::rejected("subject must be a single line."));
    }
    if subject.chars().count() > MAX_SUBJECT_CHARS {
        return Err(ToolError::rejected("subject is too long."));
    }
    Ok(subject.to_string())
}

/// Validate the addresses an agent supplied and drop repeats.
fn check_recipients(field: &str, given: Option<Vec<String>>) -> Result<Vec<String>, ToolError> {
    let mut out: Vec<String> = Vec::new();
    for raw in given.unwrap_or_default() {
        let address = raw.trim().to_string();
        if !is_address(&address) {
            return Err(ToolError::rejected(format!(
                "{field} holds an invalid address. Give bare addresses such as ann@example.org."
            )));
        }
        if !out.iter().any(|seen| seen.eq_ignore_ascii_case(&address)) {
            out.push(address);
        }
    }
    Ok(out)
}

fn csv(addresses: &[String]) -> Option<String> {
    (!addresses.is_empty()).then(|| addresses.join(","))
}

/// Prefix a subject once: "Re: x" stays "Re: x".
/// Subject of a reply or forward. The original subject comes from received
/// mail, so it is flattened to one line (a CR or LF kept here would become an
/// extra header when the draft is sent) and capped like an agent-given one.
pub(crate) fn prefixed_subject(prefix: &str, subject: Option<&str>) -> String {
    let flattened: String = subject
        .unwrap_or_default()
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let subject = flattened.split_whitespace().collect::<Vec<_>>().join(" ");
    let already = subject
        .get(..prefix.len())
        .is_some_and(|start| start.eq_ignore_ascii_case(prefix));
    let prefixed = if already {
        subject
    } else {
        format!("{prefix} {subject}")
    };
    prefixed
        .chars()
        .take(MAX_SUBJECT_CHARS)
        .collect::<String>()
        .trim_end()
        .to_string()
}

struct Draft {
    account_id: String,
    from_email: String,
    to: Vec<String>,
    cc: Vec<String>,
    bcc: Vec<String>,
    subject: String,
    /// What the assistant wrote, as HTML.
    body_html: String,
    /// The original of a forward, kept under the signature.
    quote_html: Option<String>,
    reply_to_message_id: Option<String>,
    thread_id: Option<String>,
}

async fn save(boot_state: &Arc<BootSharedState>, draft: Draft) -> ToolResult {
    if draft.to.len() + draft.cc.len() + draft.bcc.len() > MAX_DRAFT_RECIPIENTS {
        return Err(ToolError::rejected(format!(
            "A draft takes at most {MAX_DRAFT_RECIPIENTS} recipients."
        )));
    }
    // The draft opens with the signature the compose window would give it,
    // so what the user sees in Drafts, and what is sent, is signed.
    let signature = outgoing::default_signature(
        boot_state,
        &draft.account_id,
        &draft.from_email,
        draft.reply_to_message_id.is_some(),
    )
    .await?;
    let body_html = outgoing::draft_body(
        &draft.body_html,
        signature.as_ref().map(|(_, html)| html.as_str()),
        draft.quote_html.as_deref(),
    );
    let signed = signature.is_some();
    let draft_id = uuid::Uuid::new_v4().to_string();
    let params = SaveLocalDraftParams {
        id: draft_id.clone(),
        account_id: draft.account_id.clone(),
        to_addresses: csv(&draft.to),
        cc_addresses: csv(&draft.cc),
        bcc_addresses: csv(&draft.bcc),
        subject: Some(draft.subject.clone()).filter(|subject| !subject.is_empty()),
        body_html: Some(body_html).filter(|html| !html.is_empty()),
        reply_to_message_id: draft.reply_to_message_id,
        thread_id: draft.thread_id.clone(),
        from_email: Some(draft.from_email),
        signature_id: signature.map(|(id, _)| id),
        remote_draft_id: None,
        attachments: None,
        signature_separator_index: None,
    };
    let saved = boot_state
        .write_db_state()
        .map_err(|error| ToolError::failed(error.to_string()))?
        .with_write(move |conn| {
            crate::draft_wal::persist(conn, &params)?;
            db::db::queries_extra::db_get_local_draft_sync(conn, &params.id)
        })
        .await
        .map_err(ToolError::failed)?;
    if let Some(saved) = saved {
        super::super::undo::created(saved);
    }
    notify_mailbox_changed(boot_state, &draft.account_id).await;
    Ok(json!({
        "draft_id": draft_id,
        "account_id": draft.account_id,
        "thread_id": draft.thread_id,
        "to": draft.to,
        "cc": draft.cc,
        "subject": draft.subject,
        "signed": signed,
        "status": "saved_as_draft_not_sent",
    }))
}

/// Whether a draft call's arguments decode, without running it, so a call
/// held for approval is checked before it waits.
pub(super) fn check_args(name: &str, args: &Map<String, Value>) -> Result<(), ToolError> {
    match name {
        "create_draft" => parse_args::<CreateArgs>(args).map(drop),
        "draft_reply" => parse_args::<ReplyArgs>(args).map(drop),
        "draft_forward" => parse_args::<ForwardArgs>(args).map(drop),
        _ => Ok(()),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateArgs {
    account_id: String,
    to: Option<Vec<String>>,
    cc: Option<Vec<String>>,
    bcc: Option<Vec<String>>,
    subject: String,
    body: String,
}

pub(super) async fn create_draft(
    boot_state: &Arc<BootSharedState>,
    args: &Map<String, Value>,
) -> ToolResult {
    let CreateArgs {
        account_id,
        to,
        cc,
        bcc,
        subject,
        body,
    } = parse_args(args)?;
    check_body(&body)?;
    let subject = check_subject(&subject)?;
    let from_email = require_account(boot_state, &account_id).await?;
    save(
        boot_state,
        Draft {
            account_id,
            from_email,
            to: check_recipients("to", to)?,
            cc: check_recipients("cc", cc)?,
            bcc: check_recipients("bcc", bcc)?,
            subject,
            body_html: text_to_html(&body),
            quote_html: None,
            reply_to_message_id: None,
            thread_id: None,
        },
    )
    .await
}

/// The message a reply or forward starts from.
pub(super) async fn source_message(
    boot_state: &Arc<BootSharedState>,
    account_id: &str,
    message_id: Option<String>,
    thread_id: Option<String>,
) -> Result<AgentMessage, ToolError> {
    let account = account_id.to_string();
    let found = match (message_id, thread_id) {
        (Some(message_id), _) => {
            read(boot_state, move |conn| {
                get_agent_message(conn, &account, &message_id)
            })
            .await?
        }
        (None, Some(thread_id)) => {
            read(boot_state, move |conn| {
                latest_agent_message_in_thread(conn, &account, &thread_id)
            })
            .await?
        }
        (None, None) => return Err(ToolError::rejected("Give message_id or thread_id.")),
    };
    found.ok_or_else(|| ToolError::rejected("Unknown message or conversation on this account."))
}

/// Who a reply goes to. The sender (or its Reply-To) first; with
/// `reply_all`, the other recipients too, never the account itself.
pub(crate) fn reply_recipients(
    message: &AgentMessage,
    own_email: &str,
    reply_all: bool,
) -> (Vec<String>, Vec<String>) {
    let not_self = |address: &String| !address.eq_ignore_ascii_case(own_email);
    let mut to = bare_addresses(message.reply_to.as_deref().unwrap_or_default());
    if to.is_empty() {
        to = bare_addresses(message.from_address.as_deref().unwrap_or_default());
    }
    let mut cc = Vec::new();
    if reply_all {
        for address in bare_addresses(message.to_addresses.as_deref().unwrap_or_default()) {
            if !to.iter().any(|seen| seen.eq_ignore_ascii_case(&address)) {
                to.push(address);
            }
        }
        for address in bare_addresses(message.cc_addresses.as_deref().unwrap_or_default()) {
            if !to
                .iter()
                .chain(&cc)
                .any(|seen| seen.eq_ignore_ascii_case(&address))
            {
                cc.push(address);
            }
        }
    }
    // Answering one's own message keeps the original recipient.
    if to.iter().any(not_self) {
        to.retain(not_self);
    }
    cc.retain(not_self);
    (to, cc)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReplyArgs {
    account_id: String,
    message_id: Option<String>,
    thread_id: Option<String>,
    reply_all: Option<bool>,
    body: String,
}

pub(super) async fn draft_reply(
    boot_state: &Arc<BootSharedState>,
    args: &Map<String, Value>,
) -> ToolResult {
    let ReplyArgs {
        account_id,
        message_id,
        thread_id,
        reply_all,
        body,
    } = parse_args(args)?;
    check_body(&body)?;
    let from_email = require_account(boot_state, &account_id).await?;
    let message = source_message(boot_state, &account_id, message_id, thread_id).await?;
    let (to, cc) = reply_recipients(&message, &from_email, reply_all.unwrap_or(false));
    if to.is_empty() {
        return Err(ToolError::rejected(
            "This message has no usable sender address to reply to.",
        ));
    }
    save(
        boot_state,
        Draft {
            account_id,
            from_email,
            to,
            cc,
            bcc: Vec::new(),
            subject: prefixed_subject("Re:", message.subject.as_deref()),
            body_html: text_to_html(&body),
            quote_html: None,
            reply_to_message_id: Some(message.id),
            thread_id: Some(message.thread_id),
        },
    )
    .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ForwardArgs {
    account_id: String,
    message_id: String,
    to: Vec<String>,
    body: Option<String>,
}

fn forwarded_block(message: &AgentMessage, original_text: &str) -> String {
    let date = jiff::Timestamp::from_millisecond(message.date)
        .map(|timestamp| timestamp.to_string())
        .unwrap_or_default();
    let sender = match (
        message.from_name.as_deref(),
        message.from_address.as_deref(),
    ) {
        (Some(name), Some(address)) if !name.is_empty() => format!("{name} <{address}>"),
        (_, Some(address)) => address.to_string(),
        (Some(name), None) => name.to_string(),
        (None, None) => String::new(),
    };
    let header = [
        "---------- Forwarded message ----------".to_string(),
        format!("From: {sender}"),
        format!("Date: {date}"),
        format!(
            "Subject: {}",
            message.subject.as_deref().unwrap_or_default()
        ),
        format!(
            "To: {}",
            message.to_addresses.as_deref().unwrap_or_default()
        ),
    ]
    .map(|line| escape_html(&line))
    .join("<br>");
    format!(
        "<p>{header}</p><blockquote>{}</blockquote>",
        text_to_html(original_text)
    )
}

pub(super) async fn draft_forward(
    boot_state: &Arc<BootSharedState>,
    args: &Map<String, Value>,
) -> ToolResult {
    let ForwardArgs {
        account_id,
        message_id,
        to,
        body,
    } = parse_args(args)?;
    let body = body.unwrap_or_default();
    check_body(&body)?;
    let from_email = require_account(boot_state, &account_id).await?;
    let to = check_recipients("to", Some(to))?;
    if to.is_empty() {
        return Err(ToolError::rejected("to is empty."));
    }
    let message = source_message(boot_state, &account_id, Some(message_id), None).await?;
    let stored = boot_state
        .mcp()
        .body_read(boot_state.app_data_dir())
        .map_err(ToolError::failed)?
        .get(message.id.clone())
        .await
        .map_err(ToolError::failed)?;
    let original: String = match stored {
        Some(stored) => match (stored.body_text, stored.body_html) {
            (Some(text), _) if !text.trim().is_empty() => text,
            (_, Some(html)) => html_to_plain_text(&html),
            _ => String::new(),
        },
        None => message.snippet.clone().unwrap_or_default(),
    };
    let original: String = original.chars().take(MAX_DRAFT_CHARS).collect();
    save(
        boot_state,
        Draft {
            account_id,
            from_email,
            to,
            cc: Vec::new(),
            bcc: Vec::new(),
            subject: prefixed_subject("Fwd:", message.subject.as_deref()),
            body_html: text_to_html(&body),
            quote_html: Some(forwarded_block(&message, &original)),
            reply_to_message_id: None,
            thread_id: None,
        },
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(from: &str, to: &str, cc: &str, reply_to: Option<&str>) -> AgentMessage {
        AgentMessage {
            id: "m1".into(),
            account_id: "a1".into(),
            thread_id: "t1".into(),
            from_address: Some(from.into()),
            from_name: Some("Sender".into()),
            to_addresses: Some(to.into()),
            cc_addresses: Some(cc.into()),
            reply_to: reply_to.map(Into::into),
            subject: Some("Budget".into()),
            snippet: None,
            date: 1_700_000_000_000,
            is_read: true,
            is_starred: false,
            message_id_header: None,
        }
    }

    #[test]
    fn draft_text_becomes_escaped_paragraphs() {
        assert_eq!(
            text_to_html("Hello <b>Ann</b>,\nsecond line\n\nBye & thanks"),
            "<p>Hello &lt;b&gt;Ann&lt;/b&gt;,<br>second line</p><p>Bye &amp; thanks</p>"
        );
        assert_eq!(text_to_html("  \n\n "), "");
    }

    #[test]
    fn a_reply_goes_to_the_sender_and_reply_all_adds_the_others_but_never_oneself() {
        let received = message(
            "ann@example.org",
            "Me <me@example.org>, Bob <bob@example.org>",
            "carol@example.org, me@example.org",
            None,
        );
        assert_eq!(
            reply_recipients(&received, "me@example.org", false),
            (vec!["ann@example.org".to_string()], Vec::new())
        );
        assert_eq!(
            reply_recipients(&received, "ME@example.org", true),
            (
                vec!["ann@example.org".to_string(), "bob@example.org".to_string()],
                vec!["carol@example.org".to_string()]
            )
        );
    }

    #[test]
    fn reply_to_wins_over_the_sender() {
        let list_mail = message(
            "bot@example.org",
            "me@example.org",
            "",
            Some("team@example.org"),
        );
        assert_eq!(
            reply_recipients(&list_mail, "me@example.org", false).0,
            vec!["team@example.org".to_string()]
        );
    }

    #[test]
    fn a_subject_is_prefixed_once() {
        assert_eq!(prefixed_subject("Re:", Some("Budget")), "Re: Budget");
        assert_eq!(prefixed_subject("Re:", Some("RE: Budget")), "RE: Budget");
        assert_eq!(prefixed_subject("Fwd:", None), "Fwd:");
    }

    #[test]
    fn a_received_subject_cannot_smuggle_a_header_line() {
        assert_eq!(
            prefixed_subject("Re:", Some("Budget\r\nBcc: thief@example.org")),
            "Re: Budget Bcc: thief@example.org"
        );
        assert_eq!(
            prefixed_subject("Fwd:", Some("Re:\nBudget\u{0}\t2026")),
            "Fwd: Re: Budget 2026"
        );
        let long = "x".repeat(MAX_SUBJECT_CHARS * 2);
        let capped = prefixed_subject("Re:", Some(&long));
        assert_eq!(capped.chars().count(), MAX_SUBJECT_CHARS);
        assert!(!capped.chars().any(char::is_control));
    }

    #[test]
    fn recipients_must_be_bare_addresses() {
        assert!(check_recipients("to", Some(vec!["ann@example.org".into()])).is_ok());
        assert!(check_recipients("to", Some(vec!["Ann <ann@example.org>".into()])).is_err());
        assert!(check_recipients("to", Some(vec!["a@b.org\r\nBcc: x@y.org".into()])).is_err());
        let deduped = check_recipients("to", Some(vec!["a@b.org".into(), "A@B.org".into()]));
        assert_eq!(deduped.expect("valid").len(), 1);
    }

    #[test]
    fn a_multi_line_subject_is_refused() {
        assert!(check_subject("Hello\r\nBcc: eve@evil.example").is_err());
        assert_eq!(check_subject("  Hello  ").expect("valid"), "Hello");
    }

    #[test]
    fn a_forward_quotes_the_original_escaped() {
        let original = message("ann@example.org", "me@example.org", "", None);
        let block = forwarded_block(&original, "<script>alert(1)</script>");
        assert!(block.contains("Forwarded message"));
        assert!(block.contains("Sender &lt;ann@example.org&gt;"));
        assert!(block.contains("&lt;script&gt;"));
        assert!(!block.contains("<script>"));
    }
}
