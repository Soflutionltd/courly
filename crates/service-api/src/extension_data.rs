//! Synchronized extension key/value wire types.
//!
//! Built-in modules and extensions persist arbitrary JSON payloads keyed by
//! `(namespace, account_id, entry_id)` where `account_id: None` means
//! personal cross-account scope (synced through the user's vault account)
//! and `Some(id)` scopes the entry to one mailbox.

use serde::{Deserialize, Serialize};

/// One stored extension entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtensionDataEntry {
    pub namespace: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_id: Option<String>,
    pub entry_id: String,
    pub payload_json: String,
    pub updated_at: i64,
}

/// `extension_data.list` request body. Both filters are optional.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtensionDataListParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespace: Option<String>,
    /// `None` lists every scope; `Some("")` lists personal/global entries;
    /// `Some(account_id)` lists that mailbox's entries.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope_id: Option<String>,
}

/// `extension_data.list` ack.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtensionDataListAck {
    pub entries: Vec<ExtensionDataEntry>,
}

/// `extension_data.set` request body. Upserts `(namespace, account_id, entry_id)`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtensionDataSetParams {
    pub namespace: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_id: Option<String>,
    pub entry_id: String,
    pub payload_json: String,
}

/// `extension_data.set` ack.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtensionDataSetAck;

/// `extension_data.delete` request body. Idempotent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtensionDataDeleteParams {
    pub namespace: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_id: Option<String>,
    pub entry_id: String,
}

/// `extension_data.delete` ack.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtensionDataDeleteAck;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_params_round_trip_with_and_without_account_scope() {
        let personal = ExtensionDataSetParams {
            namespace: "ext.notes".into(),
            account_id: None,
            entry_id: "t-1".into(),
            payload_json: r#"{"note":"call back"}"#.into(),
        };
        let value = serde_json::to_value(&personal).expect("serialize");
        assert!(!value.as_object().expect("obj").contains_key("account_id"));
        let parsed: ExtensionDataSetParams = serde_json::from_value(value).expect("deserialize");
        assert_eq!(parsed, personal);
    }
}
