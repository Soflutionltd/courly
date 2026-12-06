mod helpers;
mod messages;
mod modals;
pub mod proofread;
mod quote;
mod state;
mod token_handlers;
mod types;
mod update;
mod view;

pub use helpers::mime_from_extension;
pub use messages::{ComposeMessage, ComposeMode};
pub use quote::{ComposePreview, ReplySource, embeddable_body};
#[cfg(test)]
pub use quote::HtmlBlock;
pub use state::{ComposeState, PendingTranslation};
pub use types::{
    ComposeAttachment, DroppedFile, GroupSaveSuccess, RecipientField, attachment_limit,
    encoded_size,
};
#[cfg(test)]
pub use types::AccountInfo;
pub use update::{click_on_translated_text, update_compose};
pub use view::view_compose_window;
