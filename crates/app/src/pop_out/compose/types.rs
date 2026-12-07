use std::sync::Arc;

use iced::Point;
use rust_i18n::t;

use crate::db::ContactMatch;
use crate::ui::token_input::TokenId;

/// Account info for the From dropdown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountInfo {
    pub id: String,
    pub email: String,
    pub display_name: Option<String>,
    pub account_name: Option<String>,
    pub provider: String,
}

impl std::fmt::Display for AccountInfo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if let Some(ref name) = self.display_name {
            write!(f, "{name} <{}>", self.email)
        } else {
            write!(f, "{}", self.email)
        }
    }
}

/// An attachment queued for sending.
#[derive(Debug, Clone)]
pub struct ComposeAttachment {
    /// Original file name.
    pub name: String,
    /// MIME type (guessed from extension).
    pub mime_type: String,
    /// File contents.
    pub data: Arc<Vec<u8>>,
    /// Whether the file travels in the message or as a cloud download link.
    pub delivery: service_api::AttachmentDelivery,
    /// Optional explicit cloud host override when `delivery == CloudLink`.
    pub cloud_host: service_api::CloudAttachmentHost,
}

/// Largest total of attached file bytes a message carries before the
/// biggest files switch to cloud links. Gmail refuses a message over
/// 25 MB and Exchange Online over 35 MB by default, both counted after
/// base64 encoding, which adds a third: 18 MiB of files is about 24 MB
/// on the wire, under both.
pub const ATTACHED_BYTES_LIMIT: usize = 18 * 1024 * 1024;

/// Maximum single-file size accepted for cloud-link hosting via drag-and-drop
/// (512 MiB) so oversized files can switch to cloud links without exhausting RAM.
pub const CLOUD_LINK_MAX_BYTES: u64 = 512 * 1024 * 1024;

/// Switch the largest attached files to cloud links until what stays in
/// the message fits under `ATTACHED_BYTES_LIMIT`. A file the user already
/// set to a link is left alone, and so is everything once it fits.
pub fn link_oversized_attachments(attachments: &mut [ComposeAttachment]) {
    let attached_total = |attachments: &[ComposeAttachment]| -> usize {
        attachments
            .iter()
            .filter(|att| att.delivery == service_api::AttachmentDelivery::Attached)
            .map(|att| att.data.len())
            .sum()
    };
    while attached_total(attachments) > ATTACHED_BYTES_LIMIT {
        let Some(largest) = attachments
            .iter_mut()
            .filter(|att| att.delivery == service_api::AttachmentDelivery::Attached)
            .max_by_key(|att| att.data.len())
        else {
            return;
        };
        largest.delivery = service_api::AttachmentDelivery::CloudLink;
    }
}

impl ComposeAttachment {
    /// Human-readable file size.
    pub fn display_size(&self) -> String {
        let bytes = self.data.len();
        if bytes < 1024 {
            t!("compose.size_bytes", size = bytes).into_owned()
        } else if bytes < 1024 * 1024 {
            let size = format!("{:.1}", bytes as f64 / 1024.0);
            t!("compose.size_kb", size = size).into_owned()
        } else {
            let size = format!("{:.1}", bytes as f64 / (1024.0 * 1024.0));
            t!("compose.size_mb", size = size).into_owned()
        }
    }
}

/// A file dropped on a message, once looked at.
#[derive(Debug, Clone)]
pub enum DroppedFile {
    /// Read, ready to attach.
    Read(ComposeAttachment),
    /// Larger on its own than the sending account takes: not read.
    TooLarge { name: String, size: u64 },
    /// It could not be read: a folder, or a file the app may not open.
    Unreadable { name: String, error: String },
}

/// What one message can carry for an account of `provider` (the accounts
/// table's protocol), in bytes once encoded: Gmail takes 25 MB, Exchange
/// Online 35 MB by default, the most common limit of other servers too.
pub fn attachment_limit(provider: &str) -> usize {
    const MB: usize = 1024 * 1024;
    if provider == "gmail_api" {
        25 * MB
    } else {
        35 * MB
    }
}

/// The size of `bytes` once encoded in a message: base64 makes every three
/// bytes four.
pub fn encoded_size(bytes: usize) -> usize {
    bytes.div_ceil(3) * 4
}

/// A size as the compose shows it, in megabytes.
pub fn megabytes(bytes: usize) -> String {
    format!("{:.1}", bytes as f64 / (1024.0 * 1024.0))
}

/// Which recipient field is currently active for autocomplete.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecipientField {
    To,
    Cc,
    Bcc,
}

/// State for the recipient autocomplete dropdown.
pub struct AutocompleteState {
    /// Current query being searched.
    pub query: String,
    /// Results from the most recent autocomplete search.
    pub results: Vec<ContactMatch>,
    /// Currently highlighted index in the results list.
    pub highlighted: Option<usize>,
    /// Generation counter to discard stale results.
    pub search_generation: rtsk::generation::GenerationCounter<rtsk::generation::Autocomplete>,
    /// Which recipient field is currently active.
    pub active_field: RecipientField,
    /// The suggestion right-clicked, showing under it the item that stops
    /// suggesting its address.
    pub forget_offer: Option<usize>,
}

impl AutocompleteState {
    pub fn new() -> Self {
        Self {
            query: String::new(),
            results: Vec::new(),
            highlighted: None,
            search_generation: rtsk::generation::GenerationCounter::new(),
            active_field: RecipientField::To,
            forget_offer: None,
        }
    }
}

/// Active drag state for a token being moved between fields.
#[allow(dead_code)] // token_id/source_field/label populated for inspection during drag overlay rework
pub struct ComposeTokenDrag {
    pub token_id: TokenId,
    pub source_field: RecipientField,
    pub label: String,
    pub current_position: Point,
}

/// A Bcc nudge banner shown when a group token is added to To or Cc.
#[allow(dead_code)] // source_field stays populated for the upcoming undo path
pub struct BccNudgeBanner {
    pub group_name: String,
    pub token_id: TokenId,
    pub source_field: RecipientField,
}

/// Successful save-as-group result. Carries the bits needed to mint the
/// replacement group token.
#[derive(Debug, Clone)]
pub struct GroupSaveSuccess {
    pub group_id: String,
    pub name: String,
    pub member_count: i64,
}

/// A bulk paste banner shown when 10+ addresses are pasted. Tracks which
/// field the paste landed in and which token ids were added so the
/// "Save as group" flow can replace exactly those tokens (not whatever the
/// user has typed since) with a single group token.
pub struct BulkPasteBanner {
    pub count: usize,
    pub field: RecipientField,
    pub token_ids: Vec<TokenId>,
}

/// What the right-click context menu is targeting. A specific token
/// gives the full menu (Cut/Copy/Paste/Delete/Expand-group/Move-to);
/// the field's empty area gives a Paste-only menu, since Cut/Copy/Delete
/// have no target.
pub enum ContextMenuKind {
    Token { token_id: TokenId, is_group: bool },
    Field,
}

/// State for the right-click context menu in a recipient field.
pub struct TokenContextMenuState {
    pub field: RecipientField,
    pub position: Point,
    pub kind: ContextMenuKind,
}

#[cfg(test)]
mod tests {
    use super::*;
    use service_api::AttachmentDelivery::{Attached, CloudLink};

    fn file(
        name: &str,
        mib: usize,
        delivery: service_api::AttachmentDelivery,
    ) -> ComposeAttachment {
        ComposeAttachment {
            name: name.to_string(),
            mime_type: "application/octet-stream".to_string(),
            data: Arc::new(vec![0; mib * 1024 * 1024]),
            delivery,
            cloud_host: service_api::CloudAttachmentHost::Auto,
        }
    }

    fn deliveries(attachments: &[ComposeAttachment]) -> Vec<service_api::AttachmentDelivery> {
        attachments.iter().map(|att| att.delivery).collect()
    }

    #[test]
    fn small_files_stay_in_the_message() {
        let mut attachments = vec![file("a", 5, Attached), file("b", 10, Attached)];
        link_oversized_attachments(&mut attachments);
        assert_eq!(deliveries(&attachments), vec![Attached, Attached]);
    }

    #[test]
    fn the_largest_files_switch_to_links_until_the_rest_fits() {
        let mut attachments = vec![
            file("small", 4, Attached),
            file("huge", 40, Attached),
            file("medium", 16, Attached),
        ];
        link_oversized_attachments(&mut attachments);
        assert_eq!(
            deliveries(&attachments),
            vec![Attached, CloudLink, CloudLink]
        );
    }

    #[test]
    fn a_file_already_linked_does_not_count() {
        let mut attachments = vec![file("linked", 100, CloudLink), file("doc", 10, Attached)];
        link_oversized_attachments(&mut attachments);
        assert_eq!(deliveries(&attachments), vec![CloudLink, Attached]);
    }
}
