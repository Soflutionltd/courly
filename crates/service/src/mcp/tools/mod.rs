//! Tool execution: one entry point, [`call`], that every `tools/call`
//! request goes through. It finds the tool in the catalog, applies the rate
//! limit, asks the account's policy, runs or holds the tool, bounds the
//! answer and records the call.
//!
//! Tools that change mail build the `RequestParams` the app would send and
//! hand it to `handlers::dispatch`; none of them writes a mail table itself.

mod attachments;
mod automate;
mod calendar;
pub(super) mod drafts;
pub(super) mod mail;
mod outgoing;
mod read;
mod send;
mod templates;
mod unsubscribe;

use std::sync::Arc;
use std::time::Instant;

use rmcp::model::{CallToolResult, ContentBlock};
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};
use service_api::{AgentCapability, RequestParams};

use super::approvals;
use super::audit::{self, Outcome};
use super::catalog::{self, Risk};
use super::limits::{self, RetryAfter};
use super::policy::{self, Access, Gate};
use crate::boot::BootSharedState;

/// Why a tool did not produce an answer.
#[derive(Debug)]
pub(crate) struct ToolError {
    /// What the agent is told.
    pub message: String,
    pub outcome: Outcome,
    /// What the action log keeps instead of `message`, when `message` may
    /// quote the agent's arguments.
    pub log_as: Option<&'static str>,
}

impl ToolError {
    /// The agent asked for something that cannot be done as asked: bad
    /// argument, unknown identifier, refused destination.
    pub(crate) fn rejected(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            outcome: Outcome::Rejected,
            log_as: None,
        }
    }

    /// Courly could not do it: database, provider or file system error.
    pub(crate) fn failed(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            outcome: Outcome::Error,
            log_as: None,
        }
    }

    /// What may be stored about this error: never the agent's arguments.
    pub(crate) fn logged(&self) -> String {
        self.log_as
            .map_or_else(|| self.message.clone(), str::to_string)
    }
}

pub(crate) type ToolResult = Result<Value, ToolError>;

pub(crate) fn failure(text: &str) -> CallToolResult {
    CallToolResult::error(vec![ContentBlock::text(text)])
}

/// Deserialize a tool's arguments. Unknown fields are refused so a typo
/// never silently changes what a tool does. The decoder's message can quote
/// a mistyped value (a body passed where a list was expected), so the
/// action log keeps a fixed text instead.
pub(crate) fn parse_args<T: DeserializeOwned>(args: &Map<String, Value>) -> Result<T, ToolError> {
    serde_json::from_value(Value::Object(args.clone())).map_err(|error| ToolError {
        message: format!("Invalid arguments: {error}"),
        outcome: Outcome::Rejected,
        log_as: Some("invalid arguments"),
    })
}

/// Run a Service request through the same dispatcher as an IPC frame from
/// the app, and decode its ack.
pub(crate) async fn service_request<T: DeserializeOwned>(
    boot_state: &Arc<BootSharedState>,
    params: RequestParams,
) -> Result<T, ToolError> {
    let method = params.method_name();
    let value = crate::handlers::dispatch(params, Instant::now(), Arc::clone(boot_state))
        .await
        .map_err(|error| ToolError::failed(format!("{method} failed: {error}")))?;
    serde_json::from_value(value).map_err(|error| {
        ToolError::failed(format!("{method} returned an unexpected answer: {error}"))
    })
}

pub(crate) fn read_db(boot_state: &Arc<BootSharedState>) -> Result<db::db::ReadDbState, ToolError> {
    boot_state
        .read_db_state()
        .ok_or_else(|| ToolError::failed("Courly is still starting. Retry in a few seconds."))
}

/// Run a read-only query. The connection refuses any statement that writes.
pub(crate) async fn read<T, F>(boot_state: &Arc<BootSharedState>, query: F) -> Result<T, ToolError>
where
    F: FnOnce(&db::db::ReadConn<'_>) -> Result<T, String> + Send + 'static,
    T: Send + 'static,
{
    read_db(boot_state)?
        .with_read(query)
        .await
        .map_err(ToolError::failed)
}

/// The address of `account_id`, or a rejection when no such account exists.
pub(crate) async fn require_account(
    boot_state: &Arc<BootSharedState>,
    account_id: &str,
) -> Result<String, ToolError> {
    let id = account_id.to_string();
    read(boot_state, move |conn| {
        db::db::queries_extra::agent::get_agent_account_email(conn, &id)
    })
    .await?
    .ok_or_else(|| {
        ToolError::rejected(format!(
            "Unknown account \"{account_id}\". Call list_accounts."
        ))
    })
}

/// Tell the app its lists are out of date for this account, the way the
/// sync engine does after writing server-side changes. Best effort: the app
/// may be closed, and its next load reads the new state anyway.
pub(crate) async fn notify_mailbox_changed(boot_state: &Arc<BootSharedState>, account_id: &str) {
    let Some(sender) = boot_state.notification_sender() else {
        return;
    };
    let notification = service_api::Notification::MailboxChanged(service_api::MailboxChanged {
        account_id: account_id.to_string(),
        service_generation: 0,
    });
    if sender.send(notification).await.is_err() {
        log::debug!("mcp: outbound queue closed, mailbox change not announced");
    }
}

/// Whether a write tool's arguments decode, without running it. A call held
/// for approval is checked first, so the user is never asked to approve a
/// call that can only fail.
pub(crate) fn check_args(name: &str, args: &Map<String, Value>) -> Result<(), ToolError> {
    match name {
        "move_messages" | "set_flags" | "set_labels" | "create_folder" => {
            mail::check_args(name, args)
        }
        "save_template" => templates::check_args(args),
        "create_draft" | "draft_reply" | "draft_forward" => drafts::check_args(name, args),
        "send_draft" | "send_reply" => send::check_args(name, args),
        "create_rule" | "delete_rule" | "set_auto_reply" => automate::check_args(name, args),
        "unsubscribe" => unsubscribe::check_args(args),
        "create_event" | "respond_to_invite" => calendar::check_args(name, args),
        "save_attachment" => attachments::check_save_args(args),
        _ => Ok(()),
    }
}

/// Run a tool the policy already let through. `access` hides the accounts
/// agents may not read from the tools that read across accounts; `client`
/// is the agent asking, which only sees its own approvals.
pub(crate) async fn run(
    boot_state: &Arc<BootSharedState>,
    name: &str,
    args: &Map<String, Value>,
    access: &Access,
    client: &str,
) -> ToolResult {
    match name {
        "list_accounts" => read::list_accounts(boot_state, args, access).await,
        "list_folders" => read::list_folders(boot_state, args, access).await,
        "search_messages" => read::search_messages(boot_state, args, access).await,
        "get_thread" => read::get_thread(boot_state, args).await,
        "get_message" => read::get_message(boot_state, args).await,
        "new_messages_since" => read::new_messages_since(boot_state, args, access).await,
        "list_templates" | "save_template" | "preview_template" => {
            templates::require_installed(boot_state).await?;
            match name {
                "list_templates" => read::list_templates(boot_state, args, access).await,
                "save_template" => templates::save(boot_state, args).await,
                _ => templates::preview(args),
            }
        }
        "get_approval" => approvals::get_approval(boot_state, args, access, client).await,
        "list_attachments" => attachments::list_attachments(boot_state, args).await,
        "get_attachment_text" => attachments::get_attachment_text(boot_state, args).await,
        "save_attachment" => attachments::save_attachment(boot_state, args).await,
        "create_draft" => drafts::create_draft(boot_state, args).await,
        "draft_reply" => drafts::draft_reply(boot_state, args).await,
        "draft_forward" => drafts::draft_forward(boot_state, args).await,
        "send_draft" => send::send_draft(boot_state, args).await,
        "send_reply" => send::send_reply(boot_state, args).await,
        "move_messages" => mail::move_messages(boot_state, args).await,
        "set_flags" => mail::set_flags(boot_state, args).await,
        "set_labels" => mail::set_labels(boot_state, args).await,
        "create_folder" => mail::create_folder(boot_state, args).await,
        "list_rules" => automate::list_rules(boot_state, args, access).await,
        "create_rule" => automate::create_rule(boot_state, args).await,
        "delete_rule" => automate::delete_rule(boot_state, args).await,
        "get_auto_reply" => automate::get_auto_reply(boot_state, args).await,
        "set_auto_reply" => automate::set_auto_reply(boot_state, args).await,
        "unsubscribe" => unsubscribe::unsubscribe(boot_state, args).await,
        "list_calendars" => calendar::list_calendars(boot_state, args, access).await,
        "list_events" => calendar::list_events(boot_state, args, access).await,
        "get_event" => calendar::get_event(boot_state, args).await,
        "find_free_time" => calendar::find_free_time(boot_state, args, access).await,
        "create_event" => calendar::create_event(boot_state, args).await,
        "respond_to_invite" => calendar::respond_to_invite(boot_state, args).await,
        other => Err(ToolError::failed(format!(
            "Tool \"{other}\" is declared but has no implementation."
        ))),
    }
}

/// Execute one `tools/call`.
pub(crate) async fn call(
    boot_state: &Arc<BootSharedState>,
    name: &str,
    args: Map<String, Value>,
    client: &str,
) -> CallToolResult {
    let started = Instant::now();
    let runtime = boot_state.mcp();
    runtime.note_call(client);

    let elapsed_ms =
        |started: Instant| i64::try_from(started.elapsed().as_millis()).unwrap_or(i64::MAX);

    let Some(spec) = catalog::find(name) else {
        let message = format!("Unknown tool \"{name}\". Call tools/list.");
        audit::record(
            boot_state,
            audit::Entry {
                client,
                tool: name,
                risk: Risk::Read,
                args: &args,
                outcome: Outcome::Rejected,
                error: Some("unknown tool"),
                duration_ms: elapsed_ms(started),
            },
        )
        .await;
        return failure(&message);
    };

    if let Err(RetryAfter(wait)) = runtime
        .limiter()
        .admit(spec.name, spec.risk, Instant::now())
    {
        let message = format!(
            "Rate limit reached for {}. Retry in {} seconds.",
            spec.name,
            wait.as_secs().max(1)
        );
        audit::record(
            boot_state,
            audit::Entry {
                client,
                tool: spec.name,
                risk: spec.risk,
                args: &args,
                outcome: Outcome::RateLimited,
                error: None,
                duration_ms: elapsed_ms(started),
            },
        )
        .await;
        return failure(&message);
    }

    let access = match policy::load(boot_state).await {
        Ok(access) => access,
        Err(message) => {
            audit::record(
                boot_state,
                audit::Entry {
                    client,
                    tool: spec.name,
                    risk: spec.risk,
                    args: &args,
                    outcome: Outcome::Error,
                    error: Some(&message),
                    duration_ms: elapsed_ms(started),
                },
            )
            .await;
            return failure(&message);
        }
    };
    let account_id = args.get("account_id").and_then(Value::as_str);
    let mut hold_reason = None;
    let held = match access.gate(spec.capability, account_id) {
        // Standing changes wait for the user whatever the grant says.
        Gate::Run if spec.always_asks() => true,
        // Some sends wait for the user whatever the grant says.
        Gate::Run if spec.capability == AgentCapability::Send => {
            match send::must_hold(boot_state, spec.name, &args).await {
                Ok(reason) => {
                    hold_reason = reason;
                    hold_reason.is_some()
                }
                Err(error) => {
                    audit::record(
                        boot_state,
                        audit::Entry {
                            client,
                            tool: spec.name,
                            risk: spec.risk,
                            args: &args,
                            outcome: error.outcome,
                            error: Some(&error.logged()),
                            duration_ms: elapsed_ms(started),
                        },
                    )
                    .await;
                    return failure(&error.message);
                }
            }
        }
        Gate::Run => false,
        Gate::Hold => true,
        Gate::Forbidden(message) => {
            audit::record(
                boot_state,
                audit::Entry {
                    client,
                    tool: spec.name,
                    risk: spec.risk,
                    args: &args,
                    outcome: Outcome::Forbidden,
                    error: None,
                    duration_ms: elapsed_ms(started),
                },
            )
            .await;
            return failure(&message);
        }
    };

    let (result, undo) = super::undo::track(async {
        if held {
            approvals::hold(boot_state, spec.name, &args, client)
                .await
                .map(|mut answer| {
                    if let (Some(reason), Some(object)) = (hold_reason, answer.as_object_mut()) {
                        object.insert("reason".into(), Value::String(reason));
                    }
                    answer
                })
        } else {
            run(boot_state, spec.name, &args, &access, client).await
        }
    })
    .await;
    let success = if held { Outcome::Pending } else { Outcome::Ok };
    let (response, outcome, error) = match result {
        Ok(value) => match serde_json::to_string(&value) {
            Ok(text) if text.len() <= limits::MAX_RESPONSE_BYTES => (
                CallToolResult::success(vec![ContentBlock::text(text)]),
                success,
                None,
            ),
            Ok(_) => {
                let message = "The answer is too large. Ask for less: lower limit or max chars.";
                (
                    failure(message),
                    Outcome::Rejected,
                    Some(message.to_string()),
                )
            }
            Err(error) => {
                let message = format!("Could not encode the answer: {error}");
                (failure(&message), Outcome::Error, Some(message))
            }
        },
        Err(error) => (failure(&error.message), error.outcome, Some(error.logged())),
    };

    audit::record_with_undo(
        boot_state,
        audit::Entry {
            client,
            tool: spec.name,
            risk: spec.risk,
            args: &args,
            outcome,
            error: error.as_deref(),
            duration_ms: elapsed_ms(started),
        },
        undo,
    )
    .await;
    response
}

/// Split a stored address list ("Ann <ann@x.org>, bob@y.org") into bare
/// addresses, in order, without duplicates.
pub(crate) fn bare_addresses(list: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut depth = 0u32;
    let mut quoted = false;
    let mut current = String::new();
    let flush = |piece: &mut String, out: &mut Vec<String>| {
        let raw = std::mem::take(piece);
        let address = match (raw.rfind('<'), raw.rfind('>')) {
            (Some(open), Some(close)) if open < close => raw[open + 1..close].trim().to_string(),
            _ => raw.trim().trim_matches('"').trim().to_string(),
        };
        if is_address(&address) && !out.iter().any(|seen| seen.eq_ignore_ascii_case(&address)) {
            out.push(address);
        }
    };
    for character in list.chars() {
        match character {
            '"' => {
                quoted = !quoted;
                current.push(character);
            }
            '<' if !quoted => {
                depth += 1;
                current.push(character);
            }
            '>' if !quoted => {
                depth = depth.saturating_sub(1);
                current.push(character);
            }
            ',' | ';' if !quoted && depth == 0 => flush(&mut current, &mut out),
            _ => current.push(character),
        }
    }
    flush(&mut current, &mut out);
    out
}

/// A bare address an agent may put in a draft: one `@` with text on both
/// sides, no space, separator, bracket or control character.
pub(crate) fn is_address(candidate: &str) -> bool {
    let Some((local, domain)) = candidate.split_once('@') else {
        return false;
    };
    !local.is_empty()
        && domain.contains('.')
        && !domain.starts_with('.')
        && !domain.ends_with('.')
        && !domain.contains('@')
        && candidate.len() <= 254
        && !candidate.chars().any(|c| {
            c.is_whitespace() || c.is_control() || matches!(c, ',' | ';' | '<' | '>' | '"')
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stored_address_lists_split_into_bare_addresses() {
        assert_eq!(
            bare_addresses("Ann Lee <ann@example.org>, bob@example.org"),
            vec!["ann@example.org", "bob@example.org"]
        );
        assert_eq!(
            bare_addresses("\"Lee, Ann\" <ann@example.org>; ANN@example.org"),
            vec!["ann@example.org"]
        );
        assert!(bare_addresses("").is_empty());
        assert!(bare_addresses("undisclosed-recipients:;").is_empty());
    }

    #[test]
    fn only_plain_addresses_are_accepted_in_a_draft() {
        assert!(is_address("ann@example.org"));
        assert!(!is_address("ann"));
        assert!(!is_address("@example.org"));
        assert!(!is_address("ann@localhost"));
        assert!(!is_address("ann@example.org, eve@evil.example"));
        assert!(!is_address("Ann <ann@example.org>"));
        assert!(!is_address("ann@example.org\nBcc: eve@evil.example"));
    }

    #[test]
    fn unknown_arguments_are_refused() {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Args {
            account_id: String,
        }
        let good = serde_json::json!({ "account_id": "a" });
        let parsed = parse_args::<Args>(good.as_object().expect("object")).expect("accepted");
        assert_eq!(parsed.account_id, "a");
        let typo = serde_json::json!({ "account_id": "a", "acount_id": "typo" });
        let error = parse_args::<Args>(typo.as_object().expect("object"))
            .err()
            .expect("refused");
        assert_eq!(error.outcome, Outcome::Rejected);
    }

    #[test]
    fn a_mistyped_argument_reaches_the_agent_but_not_the_log() {
        #[derive(Debug, serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Args {
            to: Vec<String>,
        }
        let good = serde_json::json!({ "to": ["ann@example.org"] });
        let parsed = parse_args::<Args>(good.as_object().expect("object")).expect("accepted");
        assert_eq!(parsed.to.len(), 1);
        let mistyped = serde_json::json!({ "to": "private draft text" });
        let error = parse_args::<Args>(mistyped.as_object().expect("object")).expect_err("refused");
        assert!(error.message.contains("private draft text"));
        assert_eq!(error.logged(), "invalid arguments");
        assert_eq!(
            ToolError::rejected("Unknown folder.").logged(),
            "Unknown folder."
        );
    }
}
