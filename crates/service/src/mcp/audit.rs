//! The agent action log: one `agent_actions` row per tool call, with the
//! name the agent gave for itself, the tool, its risk level and how it
//! ended. The row says what was touched, never what a mail says.

use std::sync::Arc;

use db::db::queries_extra::agent::{
    AgentActionInsert, insert_agent_action, prune_agent_actions, prune_agent_approvals,
};
use serde_json::{Map, Value};

use super::catalog::Risk;
use crate::boot::BootSharedState;

/// Rows older than this are dropped when the server starts.
const RETENTION_MS: i64 = 90 * 24 * 60 * 60 * 1000;
const MAX_ID_CHARS: usize = 80;
const MAX_SUMMARY_CHARS: usize = 400;
const MAX_ERROR_CHARS: usize = 300;

/// Arguments whose value is an identifier, a choice or a number, safe to
/// record as given. Every other string is recorded by its length only:
/// search text, draft bodies, subjects, recipients and paths are the user's
/// content.
const PLAIN_KEYS: &[&str] = &[
    "account_id",
    "thread_id",
    "message_id",
    "attachment_id",
    "draft_id",
    "rule_id",
    "folder_id",
    "dest_folder_id",
    "parent_id",
    "action",
    "format",
    "approval_id",
    "event_id",
    "calendar_id",
    "response",
];

/// How a call ended, as stored in `agent_actions.outcome`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Outcome {
    Ok,
    Error,
    RateLimited,
    Rejected,
    /// The account's policy refuses the tool.
    Forbidden,
    /// Held for the user's approval.
    Pending,
}

impl Outcome {
    fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Error => "error",
            Self::RateLimited => "rate_limited",
            Self::Rejected => "rejected",
            Self::Forbidden => "forbidden",
            Self::Pending => "pending",
        }
    }
}

fn clip(text: &str, max_chars: usize) -> String {
    text.chars().take(max_chars).collect()
}

/// `key=value` pairs describing a call without quoting any content.
pub(crate) fn summarize_args(args: &Map<String, Value>) -> String {
    let mut parts = Vec::with_capacity(args.len());
    for (key, value) in args {
        let rendered = match value {
            Value::String(text) if PLAIN_KEYS.contains(&key.as_str()) => clip(text, MAX_ID_CHARS),
            Value::String(text) => format!("<{} chars>", text.chars().count()),
            Value::Array(items) => format!("<{} items>", items.len()),
            Value::Bool(flag) => flag.to_string(),
            Value::Number(number) => number.to_string(),
            Value::Null => continue,
            Value::Object(_) => "<object>".to_string(),
        };
        parts.push(format!("{key}={rendered}"));
    }
    clip(&parts.join(" "), MAX_SUMMARY_CHARS)
}

/// One finished call, ready to record.
pub(crate) struct Entry<'a> {
    pub client: &'a str,
    pub tool: &'a str,
    pub risk: Risk,
    pub args: &'a Map<String, Value>,
    pub outcome: Outcome,
    pub error: Option<&'a str>,
    pub duration_ms: i64,
}

/// Write the row. A failure is logged and does not fail the call: the agent
/// already has its answer and the mail change, if any, already happened.
pub(crate) async fn record(boot_state: &Arc<BootSharedState>, entry: Entry<'_>) {
    record_with_undo(boot_state, entry, None).await;
}

pub(super) async fn record_with_undo(
    boot_state: &Arc<BootSharedState>,
    entry: Entry<'_>,
    undo: Option<super::undo::Undo>,
) {
    let row = AgentActionInsert {
        created_at_ms: jiff::Timestamp::now().as_millisecond(),
        client: clip(entry.client, MAX_ID_CHARS),
        tool: entry.tool.to_string(),
        risk: entry.risk.as_str(),
        account_id: entry
            .args
            .get("account_id")
            .and_then(Value::as_str)
            .map(|id| clip(id, MAX_ID_CHARS)),
        summary: summarize_args(entry.args),
        outcome: entry.outcome.as_str(),
        error: entry.error.map(|text| clip(text, MAX_ERROR_CHARS)),
        duration_ms: entry.duration_ms,
    };
    let Ok(write_db) = boot_state.write_db_state() else {
        log::warn!("agent action log: database not ready, call not recorded");
        return;
    };
    match write_db
        .with_write(move |conn| {
            insert_agent_action(conn, &row)?;
            Ok(conn.last_insert_rowid())
        })
        .await
    {
        Ok(id) => {
            if entry.outcome == Outcome::Ok
                && let Some(receipt) = undo
            {
                super::lock(&boot_state.mcp().history).insert(id, receipt);
            }
        }
        Err(error) => log::warn!("agent action log: {error}"),
    }
}

/// Drop log rows and decided approvals past the retention window.
pub(crate) async fn prune(boot_state: &Arc<BootSharedState>) {
    let Ok(write_db) = boot_state.write_db_state() else {
        return;
    };
    let cutoff = jiff::Timestamp::now().as_millisecond() - RETENTION_MS;
    match write_db
        .with_write(move |conn| {
            Ok(prune_agent_actions(conn, cutoff)? + prune_agent_approvals(conn, cutoff)?)
        })
        .await
    {
        Ok(0) => {}
        Ok(removed) => log::info!("agent action log: pruned {removed} old row(s)"),
        Err(error) => log::warn!("agent action log prune: {error}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_summary_keeps_identifiers_and_hides_content() {
        let args = json!({
            "account_id": "acct-1",
            "thread_ids": ["t1", "t2", "t3"],
            "action": "move",
            "dest_folder_id": "Projects",
            "body": "Private text of the draft",
            "query": "from:boss salary",
            "directory": "/Users/someone/Documents",
            "read": true,
            "limit": 10,
            "cursor": null,
        });
        let summary = summarize_args(args.as_object().expect("object"));
        assert!(summary.contains("account_id=acct-1"));
        assert!(summary.contains("thread_ids=<3 items>"));
        assert!(summary.contains("action=move"));
        assert!(summary.contains("dest_folder_id=Projects"));
        assert!(summary.contains("body=<25 chars>"));
        assert!(summary.contains("read=true"));
        assert!(summary.contains("limit=10"));
        for secret in ["Private", "salary", "someone", "cursor"] {
            assert!(!summary.contains(secret), "{secret} leaked into {summary}");
        }
    }

    #[test]
    fn an_oversized_summary_is_cut() {
        let mut args = Map::new();
        for index in 0..100 {
            args.insert(format!("flag_{index}"), Value::Bool(true));
        }
        assert_eq!(summarize_args(&args).chars().count(), MAX_SUMMARY_CHARS);
    }
}
