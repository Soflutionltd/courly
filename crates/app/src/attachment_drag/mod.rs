//! Dragging an attachment out of a mail into Finder, Explorer, a file
//! manager or another app, instead of saving it and dragging the saved file.
//!
//! When a chip is dragged (`ui::widgets::drag_source`), the attachment is
//! fetched and written to `<app_data>/dragged_attachments/<uuid>/<name>`,
//! under its own name since that is the name the dropped copy gets. The
//! native drag starts as soon as the file is there, provided the button is
//! still down; a release before that calls it off. The file is kept for the
//! next drag of the same attachment and swept after a day.
//!
//! The drag itself is the platform's own, so the drop target copies the
//! file as from any other app:
//! - macOS: an AppKit dragging session, see `macos.rs`;
//! - Windows: OLE `DoDragDrop` through the `drag` crate, see `windows.rs`;
//! - Linux: Courly runs on Wayland only, where the drag is the core
//!   data-device protocol with a `text/uri-list` offer, see `wayland.rs`.

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "linux")]
mod wayland;
#[cfg(target_os = "windows")]
mod windows;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use iced::{Task, window};

use crate::app::ReadyApp;
use crate::handlers::attachments::{
    AttachmentRef, OpenAttachmentParams, atomic_write, sanitize_attachment_filename,
};
use crate::message::Message;
use crate::service_client::ServiceClient;

/// Folder of the files written for drags, under the app data folder.
const DRAG_DIR: &str = "dragged_attachments";

/// How long a file written for a drag is kept. The drop target has copied
/// it long before; a day lets the next drag of the same attachment reuse it.
const DRAG_FILE_MAX_AGE: Duration = Duration::from_secs(24 * 60 * 60);

/// An attachment: its account, message and attachment ids.
pub(crate) type AttachmentKey = (String, String, String);

/// The files written for drags, and the drag waiting for its file.
#[derive(Debug, Default)]
pub(crate) struct AttachmentDrags {
    ready: HashMap<AttachmentKey, PathBuf>,
    /// The attachment being dragged and its window, while its file is
    /// written and the button is still down.
    pending: Option<(AttachmentKey, window::Id)>,
}

fn key_of(item: &AttachmentRef) -> AttachmentKey {
    (
        item.account_id.clone(),
        item.message_id.clone(),
        item.attachment_id.clone(),
    )
}

/// Set up what the platform's drag needs before the first press, once the
/// main window is open: on Wayland a drag must name the serial of the
/// button press that started it, which only a pointer listening from before
/// the press has seen.
pub(crate) fn init(main_window: window::Id) -> Task<Message> {
    #[cfg(target_os = "linux")]
    {
        window::run(main_window, wayland::init).discard()
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = main_window;
        Task::none()
    }
}

impl ReadyApp {
    /// An attachment chip of `window_id` is being dragged: start the drag
    /// with the attachment's file, writing it first if needed.
    pub(crate) fn handle_drag_attachment(
        &mut self,
        window_id: window::Id,
        params: OpenAttachmentParams,
    ) -> Task<Message> {
        let key = key_of(&params.item);
        if let Some(path) = self.attachment_drags.ready.get(&key)
            && path.is_file()
        {
            self.attachment_drags.pending = None;
            return start(window_id, path.clone());
        }
        let Some(client) = self.service_client.clone() else {
            log::warn!("drag_attachment: service_client unavailable");
            return Task::none();
        };
        let Some(app_data_dir) = crate::APP_DATA_DIR.get().cloned() else {
            log::warn!("drag_attachment: APP_DATA_DIR not set");
            return Task::none();
        };
        self.attachment_drags.pending = Some((key.clone(), window_id));
        Task::perform(
            write_drag_file(client, app_data_dir, params.item),
            move |written| Message::AttachmentDragReady(key.clone(), written),
        )
    }

    /// The button that started a drag came up before the drag took the
    /// pointer: a drag still waiting for its file is called off.
    pub(crate) fn release_attachment_drag(&mut self) {
        self.attachment_drags.pending = None;
    }

    pub(crate) fn handle_attachment_drag_ready(
        &mut self,
        key: AttachmentKey,
        written: Result<PathBuf, String>,
    ) -> Task<Message> {
        let waiting = self
            .attachment_drags
            .pending
            .as_ref()
            .is_some_and(|(pending, _)| *pending == key);
        let path = match written {
            Ok(path) => path,
            Err(error) => {
                log::warn!("drag_attachment: {error}");
                if waiting {
                    self.attachment_drags.pending = None;
                }
                return Task::none();
            }
        };
        self.attachment_drags.ready.insert(key, path.clone());
        match self.attachment_drags.pending.take() {
            Some((_, window_id)) if waiting => start(window_id, path),
            other => {
                self.attachment_drags.pending = other;
                Task::none()
            }
        }
    }
}

/// Start the platform's drag of `path` out of `window_id`, on the main
/// thread where the window lives.
fn start(window_id: window::Id, path: PathBuf) -> Task<Message> {
    #[cfg(target_os = "macos")]
    {
        window::run(window_id, move |window| macos::start(window, &path)).discard()
    }
    #[cfg(target_os = "windows")]
    {
        window::run(window_id, move |window| windows::start(window, &path)).discard()
    }
    #[cfg(target_os = "linux")]
    {
        window::run(window_id, move |window| wayland::start(window, &path)).discard()
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        let _ = (window_id, path);
        Task::none()
    }
}

/// Fetch the attachment and write it under its own name in a folder of its
/// own, where the drop target copies it from.
async fn write_drag_file(
    client: Arc<ServiceClient>,
    app_data_dir: PathBuf,
    item: AttachmentRef,
) -> Result<PathBuf, String> {
    let drag_dir = app_data_dir.join(DRAG_DIR);
    sweep_old_drag_files(&drag_dir).await;
    let ack = client
        .fetch_attachment(item.account_id, item.message_id, item.attachment_id)
        .await
        .map_err(|error| format!("fetch failed: {error}"))?;
    let source = app_data_dir.join(&ack.relative_path);
    let bytes = tokio::fs::read(&source)
        .await
        .map_err(|error| format!("read {}: {error}", source.display()))?;
    let folder = drag_dir.join(uuid::Uuid::new_v4().to_string());
    tokio::fs::create_dir_all(&folder)
        .await
        .map_err(|error| format!("mkdir {}: {error}", folder.display()))?;
    let name = sanitize_attachment_filename(item.filename.as_deref().unwrap_or("attachment"));
    let dest = folder.join(name);
    atomic_write(&dest, &bytes)
        .await
        .map_err(|error| format!("write {}: {error}", dest.display()))?;
    Ok(dest)
}

/// Remove the drag folders older than [`DRAG_FILE_MAX_AGE`]. Failures are
/// left for the next sweep: a file still open elsewhere cannot go on
/// Windows.
async fn sweep_old_drag_files(drag_dir: &Path) {
    let Ok(mut entries) = tokio::fs::read_dir(drag_dir).await else {
        return;
    };
    while let Ok(Some(entry)) = entries.next_entry().await {
        let stale = entry
            .metadata()
            .await
            .ok()
            .and_then(|meta| meta.modified().ok())
            .and_then(|modified| modified.elapsed().ok())
            .is_some_and(|age| age >= DRAG_FILE_MAX_AGE);
        if stale && let Err(error) = tokio::fs::remove_dir_all(entry.path()).await {
            log::debug!("drag files sweep: {}: {error}", entry.path().display());
        }
    }
}
