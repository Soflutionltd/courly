//! Wire types for the local MCP server that lets AI agents on this machine
//! work with the mailboxes (`mcp.status`, `mcp.set_enabled`, `mcp.access`).
//!
//! The server itself lives in the Service (`crates/service/src/mcp/`); the UI
//! switches it on or off, shows where agents connect, and lists the accesses:
//! one bearer token per agent, each removable on its own. A token reaches the
//! UI once, when the user creates an access by hand, and travels in a
//! [`RedactedString`] so it never reaches a log line.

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

/// `mcp.access` request body: create, remove or migrate accesses.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum McpAccessParams {
    /// A new access. With `client`, it belongs to the `courly --mcp-stdio`
    /// bridge started as `--client <client>`: the token goes to the
    /// keychain for the bridge and never to the UI, and an existing access
    /// of that client is kept. Without, it is for an agent set up by hand
    /// and the answer carries its token, once.
    Create {
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        client: Option<String>,
    },
    /// Remove an access: its token stops working at once.
    Delete { id: String },
    /// Give each listed bridge client its own access, then retire the token
    /// every agent used to share. `clients` holds `(client, name)` pairs.
    Migrate { clients: Vec<(String, String)> },
}

/// One agent's access, as Settings lists it. The token itself is never part
/// of it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpAccess {
    pub id: String,
    pub name: String,
    /// The bridge client it belongs to, `None` for an access made by hand.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client: Option<String>,
    /// Unix milliseconds.
    pub created_at: i64,
    /// Unix milliseconds of the latest request it authorized.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_used_at: Option<i64>,
}

impl McpAccess {
    pub fn is_individual(&self) -> bool {
        matches!(
            self.client.as_deref(),
            Some("claude-desktop" | "claude-code" | "cursor" | "codex")
        )
    }
}

/// Answer to every `mcp.*` request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpStatusAck {
    pub enabled: bool,
    pub state: McpServerState,
    /// Port the listener is bound to, or would bind to when switched on.
    pub port: u16,
    /// Address agents connect to, e.g. `http://127.0.0.1:47831/mcp`.
    pub url: String,
    /// Every access, oldest first.
    #[serde(default)]
    pub accesses: Vec<McpAccess>,
    /// The token every agent shared before accesses existed is still in
    /// the keychain: the app hands its bridge clients their own accesses
    /// (`McpAccessParams::Migrate`).
    #[serde(default)]
    pub shared_token: bool,
    /// The token of the access just created by hand, shown once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new_token: Option<RedactedString>,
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
            accesses: vec![McpAccess {
                id: "x1".into(),
                name: "Cursor".into(),
                client: Some("cursor".into()),
                created_at: 1_700_000_000_000,
                last_used_at: None,
            }],
            shared_token: false,
            new_token: Some(RedactedString::new("a".repeat(64))),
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
    fn access_params_are_tagged_by_operation() {
        let create = McpAccessParams::Create {
            name: "Script".into(),
            client: None,
        };
        assert_eq!(
            serde_json::to_value(&create).expect("serialize"),
            serde_json::json!({ "op": "create", "name": "Script" })
        );
        let delete: McpAccessParams =
            serde_json::from_value(serde_json::json!({ "op": "delete", "id": "x1" }))
                .expect("deserialize");
        assert_eq!(delete, McpAccessParams::Delete { id: "x1".into() });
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
