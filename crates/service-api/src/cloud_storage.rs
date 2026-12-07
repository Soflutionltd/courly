//! Wire types for cloud-attachment storage connections and default host
//! preferences (`cloud_storage.get_config`, `cloud_storage.connect`,
//! `cloud_storage.disconnect`, `cloud_storage.set_default`).
//!
//! OAuth tokens for storage-only connections are persisted encrypted
//! Service-side and never returned over IPC.

use serde::{Deserialize, Serialize};

use crate::action::CloudAttachmentHost;
use crate::redacted::RedactedString;

/// Cloud drive provider for a standalone storage-only connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CloudStorageProvider {
    OneDrive,
    GoogleDrive,
}

impl CloudStorageProvider {
    pub fn display_name(self) -> &'static str {
        match self {
            Self::OneDrive => "OneDrive",
            Self::GoogleDrive => "Google Drive",
        }
    }
}

/// Public summary of one standalone storage-only connection (no tokens).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CloudStorageAccountSummary {
    pub id: String,
    pub provider: CloudStorageProvider,
    pub email: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
}

/// Snapshot returned by `cloud_storage.get_config`, `cloud_storage.connect`,
/// `cloud_storage.disconnect`, and `cloud_storage.set_default`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CloudStorageConfigSummary {
    #[serde(default)]
    pub default_host: CloudAttachmentHost,
    #[serde(default)]
    pub storage_accounts: Vec<CloudStorageAccountSummary>,
    /// True when a Google OAuth client ID is already configured (env var,
    /// saved setting, or existing Google mail account).
    #[serde(default)]
    pub has_google_oauth_client: bool,
}

/// Parameters for `cloud_storage.connect`: exchange a browser-captured OAuth
/// authorization code for storage-only Drive/OneDrive tokens and persist them
/// encrypted Service-side.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CloudStorageConnectParams {
    pub provider: CloudStorageProvider,
    pub code: RedactedString,
    pub redirect_uri: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code_verifier: Option<String>,
    pub client_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_secret: Option<RedactedString>,
}

/// Parameters for `cloud_storage.disconnect`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CloudStorageDisconnectParams {
    pub storage_id: String,
}

/// Parameters for `cloud_storage.set_default`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CloudStorageSetDefaultParams {
    pub default_host: CloudAttachmentHost,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cloud_storage_config_round_trips() {
        let cfg = CloudStorageConfigSummary {
            default_host: CloudAttachmentHost::StorageAccount {
                storage_id: "gdrive:alice@example.com".into(),
            },
            storage_accounts: vec![CloudStorageAccountSummary {
                id: "gdrive:alice@example.com".into(),
                provider: CloudStorageProvider::GoogleDrive,
                email: "alice@example.com".into(),
                display_name: Some("Alice".into()),
            }],
            has_google_oauth_client: true,
        };
        let json = serde_json::to_value(&cfg).expect("serialize");
        let back: CloudStorageConfigSummary = serde_json::from_value(json).expect("deserialize");
        assert_eq!(cfg, back);
    }
}
