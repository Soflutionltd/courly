use serde::Deserialize;

/// Simplified message representation for notification decisions. Mail
/// rules have their own, richer message facts in `rules.rs`.
#[derive(Debug, Clone, Deserialize)]
pub struct FilterableMessage {
    pub thread_id: String,
    pub from_name: Option<String>,
    pub from_address: Option<String>,
    pub to_addresses: Option<String>,
    pub subject: Option<String>,
    pub body_text: Option<String>,
    pub body_html: Option<String>,
    pub has_attachments: bool,
}
