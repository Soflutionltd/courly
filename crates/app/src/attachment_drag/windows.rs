//! The drag on Windows, through the `drag` crate: OLE `DoDragDrop` of the
//! file.

use std::path::Path;

/// Start dragging `path` out of `window`. Called on the main thread, while
/// the button that started the drag is still down; returns once the file
/// is dropped or the drag called off.
pub(super) fn start(window: &dyn iced::window::Window, path: &Path) {
    let options = drag::Options {
        skip_animatation_on_cancel_or_failure: false,
        mode: drag::DragMode::Copy,
    };
    // No image: the drag shows the system's copy cursor, the empty bytes
    // being refused by the crate's decoder without an error.
    let started = drag::start_drag(
        &window,
        drag::DragItem::Files(vec![path.to_path_buf()]),
        drag::Image::Raw(Vec::new()),
        |_result, _cursor| {},
        options,
    );
    if let Err(error) = started {
        log::warn!("attachment drag of {}: {error}", path.display());
    }
}
