//! Files dragged from the Finder onto a message being written: the message
//! is covered by the drop target while they hover, and each one dropped is
//! attached, unless the message cannot carry it.

use std::path::PathBuf;
use std::sync::Arc;

use iced::Task;

use crate::pop_out::compose::{
    ComposeAttachment, ComposeMessage, DroppedFile, attachment_limit, mime_from_extension,
};
use crate::pop_out::{PopOutMessage, PopOutWindow};
use crate::{Message, ReadyApp};

impl ReadyApp {
    /// The message being written in `window`: the compose window itself,
    /// or the reply written in the main window's reading pane.
    fn compose_in_window(&self, window: iced::window::Id) -> Option<iced::window::Id> {
        let is_compose = |id: &iced::window::Id| {
            matches!(self.pop_out_windows.get(id), Some(PopOutWindow::Compose(_)))
        };
        if is_compose(&window) {
            return Some(window);
        }
        if window == self.main_window_id {
            return self.inline_compose.filter(is_compose);
        }
        None
    }

    /// Files are dragged over `window` (`true`), or left it: the message
    /// written there shows the drop target, or hides it.
    pub(crate) fn handle_files_hovering(
        &mut self,
        window: iced::window::Id,
        hovering: bool,
    ) -> Task<Message> {
        match self.compose_in_window(window) {
            Some(compose) => self.update(Message::PopOut(
                compose,
                PopOutMessage::Compose(ComposeMessage::FileHover(hovering)),
            )),
            None => Task::none(),
        }
    }

    /// A file was dropped on `window`: it is read and attached to the
    /// message written there, within what the sending account takes.
    pub(crate) fn handle_file_dropped(
        &mut self,
        window: iced::window::Id,
        path: PathBuf,
    ) -> Task<Message> {
        let Some(compose) = self.compose_in_window(window) else {
            return Task::none();
        };
        let provider = match self.pop_out_windows.get(&compose) {
            Some(PopOutWindow::Compose(state)) => state.from_account.as_ref().and_then(|from| {
                self.sidebar
                    .accounts
                    .iter()
                    .find(|account| account.id == from.id)
                    .map(|account| account.provider.clone())
            }),
            _ => None,
        };
        let limit = attachment_limit(provider.as_deref().unwrap_or_default());
        Task::perform(read_dropped_file(path, limit), move |file| {
            Message::PopOut(
                compose,
                PopOutMessage::Compose(ComposeMessage::FileDropped { file, limit }),
            )
        })
    }
}

/// Read a dropped file, unless it is larger on its own than `limit` bytes
/// once encoded: such a file is not read at all.
async fn read_dropped_file(path: PathBuf, limit: usize) -> DroppedFile {
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string());
    let metadata = match tokio::fs::metadata(&path).await {
        Ok(metadata) => metadata,
        Err(error) => {
            return DroppedFile::Unreadable {
                name,
                error: error.to_string(),
            };
        }
    };
    if metadata.is_dir() {
        return DroppedFile::Unreadable {
            name,
            error: rust_i18n::t!("compose.drop_folder").into_owned(),
        };
    }
    let size = metadata.len();
    if size > crate::pop_out::compose::CLOUD_LINK_MAX_BYTES {
        return DroppedFile::TooLarge { name, size };
    }
    let encoded = usize::try_from(size).map(crate::pop_out::compose::encoded_size);
    let oversized_for_mail = size > crate::pop_out::compose::ATTACHED_BYTES_LIMIT as u64
        || encoded.is_err()
        || encoded.is_ok_and(|encoded| encoded > limit);
    if oversized_for_mail {
        // Keep oversized files on disk so multi-gigabyte cloud links never
        // allocate gigabytes of RAM in the compose UI.
        return DroppedFile::Read(ComposeAttachment {
            mime_type: mime_from_extension(&name),
            name,
            data: crate::pop_out::compose::AttachmentData::File { path, size },
            delivery: service_api::AttachmentDelivery::CloudLink,
            cloud_host: service_api::CloudAttachmentHost::Auto,
        });
    }
    match tokio::fs::read(&path).await {
        Ok(data) => DroppedFile::Read(ComposeAttachment {
            mime_type: mime_from_extension(&name),
            name,
            data: crate::pop_out::compose::AttachmentData::Memory(Arc::new(data)),
            delivery: service_api::AttachmentDelivery::Attached,
            cloud_host: service_api::CloudAttachmentHost::Auto,
        }),
        Err(error) => DroppedFile::Unreadable {
            name,
            error: error.to_string(),
        },
    }
}
