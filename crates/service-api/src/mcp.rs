//! Wire types for the local MCP server that lets AI agents on this machine
//! work with the mailboxes (`mcp.status`, `mcp.set_enabled`,
//! `mcp.regenerate_token`).
//!
//! The server itself lives in the Service (`crates/service/src/mcp/`); the UI
//! only switches it on or off and shows where agents connect. The bearer
//! token travels in a [`RedactedString`] so it never reaches a log line.

use serde::{Deserialize, Serialize};

use crate::redacted::RedactedString;

/// What the listener is doing right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum McpServerState {
    /// Switched off: nothing listens and the port is free.
    Off,
    /// Listening on 127.0.0.1.
    Running,
    /// Switched on, but another program already holds the port.
    PortInUse,
    /// Switched on, but the listener or the token store failed.
    Failed,
}

/// `mcp.status` request body.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpStatusParams {}

/// `mcp.set_enabled` request body. `port` replaces the stored port when
/// present; `0` asks the system for a free one (used by tests).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpSetEnabledParams {
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
}

/// `mcp.regenerate_token` request body.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpRegenerateTokenParams {}

/// Answer to all three `mcp.*` requests.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpStatusAck {
    pub enabled: bool,
    pub state: McpServerState,
    /// Port the listener is bound to, or would bind to when switched on.
    pub port: u16,
    /// Address agents connect to, e.g. `http://127.0.0.1:47831/mcp`.
    pub url: String,
    /// Bearer token, present only while the server is switched on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token: Option<RedactedString>,
    /// Unix milliseconds of the most recent agent call, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_call_at: Option<i64>,
    /// Name the most recent agent gave for itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_client: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_ack_round_trips_and_hides_the_token_from_debug() {
        let ack = McpStatusAck {
            enabled: true,
            state: McpServerState::Running,
            port: 47831,
            url: "http://127.0.0.1:47831/mcp".into(),
            token: Some(RedactedString::new("a".repeat(64))),
            last_call_at: Some(1_700_000_000_000),
            last_client: Some("Cursor".into()),
        };
        let json = serde_json::to_value(&ack).expect("serialize");
        assert_eq!(json["state"], "running");
        let recovered: McpStatusAck = serde_json::from_value(json).expect("deserialize");
        assert_eq!(ack, recovered);
        assert!(!format!("{ack:?}").contains(&"a".repeat(64)));
    }

    #[test]
    fn set_enabled_params_omit_an_absent_port() {
        let params = McpSetEnabledParams {
            enabled: false,
            port: None,
        };
        let json = serde_json::to_value(&params).expect("serialize");
        assert_eq!(json, serde_json::json!({ "enabled": false }));
    }
}
