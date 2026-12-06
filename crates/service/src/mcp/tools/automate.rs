//! Standing changes: mail rules and the automatic reply.
//!
//! A rule goes through `rules.call`, the request Settings sends, so the
//! engine checks it before it is stored. The automatic reply is read and
//! written on the account's server (Exchange, Gmail, JMAP); IMAP has none.
//!
//! Both outlive the agent's task and act on mail nobody looks at, which is
//! how a mail with hidden instructions would make an assistant forward or
//! hide the user's mail for good. Creating a rule and changing the
//! automatic reply therefore always wait for the user, whatever the policy
//! says (see `catalog::ToolSpec::always_asks`).

use std::sync::Arc;
use std::time::SystemTime;

use db::db::queries_extra::agent::{list_agent_folders, list_agent_labels};
use db::db::queries_extra::html_to_plain_text;
use db::db::queries_extra::rules::{StoredRule, list_rules as stored_rules};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use service_api::{RequestParams, RulesAck, RulesParams};
use sync::rules::{Condition, MatchMode, RuleAction, RuleSpec};

use super::drafts::text_to_html;
use super::{ToolError, ToolResult, parse_args, read, require_account, service_request};
use crate::boot::BootSharedState;
use crate::conduit::settings::{AccountSettingsSurface, VacationConfig};
use crate::mcp::policy::Access;

/// Longest rule name an agent may give.
const MAX_RULE_NAME_CHARS: usize = 120;
/// Conditions and exceptions of one rule, together.
const MAX_RULE_CONDITIONS: usize = 20;
const MAX_RULE_ACTIONS: usize = 10;
/// Longest automatic reply, in characters.
const MAX_AUTO_REPLY_CHARS: usize = 10_000;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ListRulesArgs {
    account_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateRuleArgs {
    account_id: String,
    name: String,
    #[serde(default, rename = "match")]
    match_mode: MatchMode,
    conditions: Vec<Condition>,
    #[serde(default)]
    exceptions: Vec<Condition>,
    actions: Vec<RuleAction>,
    #[serde(default)]
    stop_processing: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DeleteRuleArgs {
    account_id: String,
    rule_id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GetAutoReplyArgs {
    account_id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SetAutoReplyArgs {
    account_id: String,
    enabled: bool,
    subject: Option<String>,
    body: Option<String>,
    starts_at: Option<String>,
    ends_at: Option<String>,
}

/// Checked arguments of `set_auto_reply`.
struct AutoReply {
    enabled: bool,
    subject: Option<String>,
    body: Option<String>,
    starts_at: Option<jiff::Timestamp>,
    ends_at: Option<jiff::Timestamp>,
}

pub(super) fn check_args(name: &str, args: &Map<String, Value>) -> Result<(), ToolError> {
    match name {
        "create_rule" => rule_spec(parse_args(args)?).map(drop),
        "delete_rule" => parse_args::<DeleteRuleArgs>(args).map(drop),
        "set_auto_reply" => auto_reply(parse_args(args)?).map(drop),
        _ => Ok(()),
    }
}

/// The rule an agent described, checked by the engine. Returns the account,
/// the name and the rule.
fn rule_spec(args: CreateRuleArgs) -> Result<(String, String, RuleSpec), ToolError> {
    let name = args.name.trim().to_string();
    if name.is_empty() || name.chars().count() > MAX_RULE_NAME_CHARS || name.contains('\n') {
        return Err(ToolError::rejected(format!(
            "name must be one line of 1 to {MAX_RULE_NAME_CHARS} characters."
        )));
    }
    if args.conditions.len() + args.exceptions.len() > MAX_RULE_CONDITIONS {
        return Err(ToolError::rejected(format!(
            "A rule has at most {MAX_RULE_CONDITIONS} conditions and exceptions."
        )));
    }
    if args.actions.len() > MAX_RULE_ACTIONS {
        return Err(ToolError::rejected(format!(
            "A rule has at most {MAX_RULE_ACTIONS} actions."
        )));
    }
    let spec = RuleSpec {
        match_mode: args.match_mode,
        conditions: args.conditions,
        exceptions: args.exceptions,
        actions: args.actions,
        stop_processing: args.stop_processing,
    };
    spec.validate().map_err(ToolError::rejected)?;
    Ok((args.account_id, name, spec))
}

fn timestamp(field: &str, text: Option<String>) -> Result<Option<jiff::Timestamp>, ToolError> {
    text.filter(|text| !text.trim().is_empty())
        .map(|text| {
            text.trim().parse::<jiff::Timestamp>().map_err(|_| {
                ToolError::rejected(format!(
                    "{field} must be an RFC 3339 time with its offset, such as \
                     2026-12-24T18:00:00+01:00."
                ))
            })
        })
        .transpose()
}

fn auto_reply(args: SetAutoReplyArgs) -> Result<(String, AutoReply), ToolError> {
    let subject = args
        .subject
        .map(|subject| subject.trim().to_string())
        .filter(|subject| !subject.is_empty());
    if subject
        .as_deref()
        .is_some_and(|subject| subject.contains(['\r', '\n']) || subject.chars().count() > 200)
    {
        return Err(ToolError::rejected(
            "subject must be one line of at most 200 characters.",
        ));
    }
    let body = args.body.filter(|body| !body.trim().is_empty());
    if body
        .as_deref()
        .is_some_and(|body| body.chars().count() > MAX_AUTO_REPLY_CHARS)
    {
        return Err(ToolError::rejected(format!(
            "body is longer than {MAX_AUTO_REPLY_CHARS} characters."
        )));
    }
    if args.enabled && body.is_none() {
        return Err(ToolError::rejected(
            "body is required to turn the automatic reply on.",
        ));
    }
    let starts_at = timestamp("starts_at", args.starts_at)?;
    let ends_at = timestamp("ends_at", args.ends_at)?;
    if let (Some(start), Some(end)) = (starts_at, ends_at)
        && end <= start
    {
        return Err(ToolError::rejected("ends_at must be after starts_at."));
    }
    if args.enabled && ends_at.is_some_and(|end| end <= jiff::Timestamp::now()) {
        return Err(ToolError::rejected("ends_at is already past."));
    }
    Ok((
        args.account_id,
        AutoReply {
            enabled: args.enabled,
            subject,
            body,
            starts_at,
            ends_at,
        },
    ))
}

/// A stored rule as an agent reads it: the two documents decoded.
fn rule_view(rule: &StoredRule) -> Value {
    let document = |text: &str| serde_json::from_str::<Value>(text).unwrap_or(Value::Null);
    json!({
        "rule_id": rule.id,
        "account_id": rule.account_id,
        "name": rule.name,
        "enabled": rule.is_enabled,
        "criteria": document(&rule.criteria_json),
        "actions": document(&rule.actions_json),
        "hit_count": rule.hit_count,
    })
}

pub(super) async fn list_rules(
    boot_state: &Arc<BootSharedState>,
    args: &Map<String, Value>,
    access: &Access,
) -> ToolResult {
    let ListRulesArgs { account_id } = parse_args(args)?;
    if let Some(account_id) = account_id.as_deref() {
        require_account(boot_state, account_id).await?;
    }
    let rules = read(boot_state, stored_rules).await?;
    let rules: Vec<Value> = rules
        .iter()
        .filter(|rule| !access.is_hidden(&rule.account_id))
        .filter(|rule| {
            account_id
                .as_deref()
                .is_none_or(|account| rule.account_id == account)
        })
        .map(rule_view)
        .collect();
    Ok(json!({
        "rules": rules,
        "note": "Rules run in this order on mail as it arrives. Folder and label ids are those \
                 of list_folders.",
    }))
}

/// Refuse a rule whose folder or label is not one of the account's.
async fn check_targets(
    boot_state: &Arc<BootSharedState>,
    account_id: &str,
    spec: &RuleSpec,
) -> Result<(), ToolError> {
    let account = account_id.to_string();
    let (folders, labels) = read(boot_state, move |conn| {
        let folders = list_agent_folders(conn, Some(&account))?;
        let labels = list_agent_labels(conn, Some(&account))?;
        Ok((folders, labels))
    })
    .await?;
    for action in &spec.actions {
        match action {
            RuleAction::MoveToFolder { folder_id }
                if !folders.iter().any(|folder| &folder.id == folder_id) =>
            {
                return Err(ToolError::rejected(
                    "Unknown folder_id on this account. Call list_folders.",
                ));
            }
            RuleAction::AddLabel { label_id }
                if !labels.iter().any(|label| &label.id == label_id) =>
            {
                return Err(ToolError::rejected(
                    "Unknown label_id on this account. Call list_folders.",
                ));
            }
            _ => {}
        }
    }
    Ok(())
}

pub(super) async fn create_rule(
    boot_state: &Arc<BootSharedState>,
    args: &Map<String, Value>,
) -> ToolResult {
    let (account_id, name, spec) = rule_spec(parse_args(args)?)?;
    require_account(boot_state, &account_id).await?;
    check_targets(boot_state, &account_id, &spec).await?;
    let (criteria_json, actions_json) = spec.to_json();
    let ack: RulesAck = service_request(
        boot_state,
        RequestParams::Rules {
            params: RulesParams::Save {
                id: None,
                account_id: account_id.clone(),
                name: name.clone(),
                is_enabled: true,
                criteria_json,
                actions_json,
            },
        },
    )
    .await?;
    let rule_id = ack
        .saved_id
        .ok_or_else(|| ToolError::failed("Courly did not say which rule it stored."))?;
    Ok(json!({
        "status": "created",
        "rule_id": rule_id,
        "account_id": account_id,
        "name": name,
        "message": "The rule is on and acts on mail as it arrives. The user sees it in \
                    Settings, Rules.",
    }))
}

pub(super) async fn delete_rule(
    boot_state: &Arc<BootSharedState>,
    args: &Map<String, Value>,
) -> ToolResult {
    let DeleteRuleArgs {
        account_id,
        rule_id,
    } = parse_args(args)?;
    let id = rule_id.clone();
    let rule = read(boot_state, move |conn| {
        Ok(stored_rules(conn)?.into_iter().find(|rule| rule.id == id))
    })
    .await?
    .filter(|rule| rule.account_id == account_id)
    .ok_or_else(|| ToolError::rejected("Unknown rule on this account. Call list_rules."))?;
    let _: RulesAck = service_request(
        boot_state,
        RequestParams::Rules {
            params: RulesParams::Delete {
                rule_id: rule.id.clone(),
            },
        },
    )
    .await?;
    Ok(json!({
        "status": "deleted",
        "rule_id": rule.id,
        "name": rule.name,
    }))
}

fn settings(boot_state: &Arc<BootSharedState>) -> Result<AccountSettingsSurface, ToolError> {
    let runtime = boot_state
        .sync_runtime()
        .ok_or_else(|| ToolError::failed("Courly is still starting. Retry in a few seconds."))?;
    Ok(AccountSettingsSurface::new(runtime.resident_engine()))
}

fn rfc3339(time: Option<SystemTime>) -> Option<String> {
    time.and_then(|time| jiff::Timestamp::try_from(time).ok())
        .map(|time| time.to_string())
}

pub(super) async fn get_auto_reply(
    boot_state: &Arc<BootSharedState>,
    args: &Map<String, Value>,
) -> ToolResult {
    let GetAutoReplyArgs { account_id } = parse_args(args)?;
    require_account(boot_state, &account_id).await?;
    let config = settings(boot_state)?
        .vacation_get(&account_id)
        .await
        .map_err(|error| {
            ToolError::failed(format!(
                "The server's automatic reply could not be read: {error}"
            ))
        })?;
    let Some(config) = config else {
        return Ok(json!({ "account_id": account_id, "enabled": false }));
    };
    let body = config
        .body_text
        .clone()
        .filter(|text| !text.trim().is_empty())
        .or_else(|| {
            config
                .body_html
                .as_deref()
                .map(html_to_plain_text)
                .filter(|text| !text.trim().is_empty())
        });
    Ok(json!({
        "account_id": account_id,
        "enabled": config.is_enabled,
        "subject": config.subject,
        "body": body,
        "starts_at": rfc3339(config.starts_at),
        "ends_at": rfc3339(config.ends_at),
    }))
}

pub(super) async fn set_auto_reply(
    boot_state: &Arc<BootSharedState>,
    args: &Map<String, Value>,
) -> ToolResult {
    let (account_id, reply) = auto_reply(parse_args(args)?)?;
    require_account(boot_state, &account_id).await?;
    let config = VacationConfig {
        is_enabled: reply.enabled,
        subject: reply.subject.clone(),
        body_html: reply.body.as_deref().map(text_to_html),
        body_text: reply.body,
        starts_at: reply.starts_at.map(SystemTime::from),
        ends_at: reply.ends_at.map(SystemTime::from),
    };
    settings(boot_state)?
        .vacation_set(&account_id, config)
        .await
        .map_err(|error| {
            ToolError::failed(format!("The server refused the automatic reply: {error}"))
        })?;
    Ok(json!({
        "status": if reply.enabled { "on" } else { "off" },
        "account_id": account_id,
        "starts_at": reply.starts_at.map(|time| time.to_string()),
        "ends_at": reply.ends_at.map(|time| time.to_string()),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn object(value: &Value) -> Map<String, Value> {
        value.as_object().cloned().expect("object")
    }

    #[test]
    fn a_rule_needs_a_condition_an_action_and_a_one_line_name() {
        let good = object(&json!({
            "account_id": "a",
            "name": "Newsletters",
            "conditions": [{ "field": "is_mailing_list" }],
            "actions": [{ "type": "move_to_folder", "folder_id": "f1" }],
        }));
        assert!(check_args("create_rule", &good).is_ok());
        let mut no_condition = good.clone();
        no_condition.insert("conditions".into(), json!([]));
        assert!(check_args("create_rule", &no_condition).is_err());
        let mut no_word = good.clone();
        no_word.insert("conditions".into(), json!([{ "field": "from" }]));
        assert!(check_args("create_rule", &no_word).is_err());
        let mut two_lines = good.clone();
        two_lines.insert("name".into(), json!("A\nB"));
        assert!(check_args("create_rule", &two_lines).is_err());
        let mut unknown_action = good;
        unknown_action.insert("actions".into(), json!([{ "type": "forward_to" }]));
        assert!(check_args("create_rule", &unknown_action).is_err());
    }

    #[test]
    fn an_automatic_reply_needs_a_body_and_a_sane_window() {
        let on = object(&json!({
            "account_id": "a",
            "enabled": true,
            "body": "Back on Monday.",
            "starts_at": "2099-12-24T00:00:00Z",
            "ends_at": "2099-12-31T00:00:00+01:00",
        }));
        assert!(check_args("set_auto_reply", &on).is_ok());
        let mut empty = on.clone();
        empty.insert("body".into(), json!("  "));
        assert!(check_args("set_auto_reply", &empty).is_err());
        let mut reversed = on.clone();
        reversed.insert("ends_at".into(), json!("2099-12-01T00:00:00Z"));
        assert!(check_args("set_auto_reply", &reversed).is_err());
        let mut no_offset = on;
        no_offset.insert("starts_at".into(), json!("2099-12-24 00:00"));
        assert!(check_args("set_auto_reply", &no_offset).is_err());
        let off = object(&json!({ "account_id": "a", "enabled": false }));
        assert!(check_args("set_auto_reply", &off).is_ok());
    }
}
