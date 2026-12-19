pub(crate) mod extras;
mod helpers;
mod messages;
mod modals;
pub(crate) mod photo_shrink;
pub mod proofread;
mod quote;
pub(crate) mod schedule;
mod state;
mod subject;
mod token_handlers;
mod types;
mod update;
mod view;

pub use helpers::mime_from_extension;
pub use messages::{ComposeMessage, ComposeMode};
#[cfg(test)]
pub use quote::HtmlBlock;
pub(crate) use quote::text_to_html;
pub use quote::{ComposePreview, ReplySource, embeddable_body};
#[cfg(target_os = "macos")]
pub(crate) use state::push_recipient;
pub use state::{ComposeState, PendingTranslation};
pub use types::{
    ATTACHED_BYTES_LIMIT, AttachmentData, CLOUD_LINK_MAX_BYTES, ComposeAttachment, DroppedFile,
    GroupSaveSuccess, RecipientField, attachment_limit, encoded_size, format_size_bytes,
};
#[cfg(test)]
pub use types::{AccountInfo, BulkPasteBanner};
pub use update::{click_on_translated_text, update_compose};
pub(crate) use view::compose_actions;
pub use view::view_compose_window;
