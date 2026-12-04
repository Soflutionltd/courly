//! The drag on macOS and Windows, through the `drag` crate: an AppKit
//! dragging session of the file URL, or OLE `DoDragDrop` of the file.

use std::path::Path;

/// Courly's icon, shown under the cursor should AppKit not give the file's.
#[cfg(target_os = "macos")]
const FALLBACK_IMAGE: &[u8] = include_bytes!("../../../../assets/icons/64x64.png");

/// Side, in points, of the image that follows the cursor: Finder's own
/// size for a dragged file.
#[cfg(target_os = "macos")]
const IMAGE_SIDE: f64 = 64.0;

/// Start dragging `path` out of `window`. Called on the main thread, while
/// the button that started the drag is still down.
pub(super) fn start(window: &dyn iced::window::Window, path: &Path) {
    let options = drag::Options {
        skip_animatation_on_cancel_or_failure: false,
        mode: drag::DragMode::Copy,
    };
    let started = drag::start_drag(
        &window,
        drag::DragItem::Files(vec![path.to_path_buf()]),
        drag_image(path),
        |_result, _cursor| {},
        options,
    );
    if let Err(error) = started {
        log::warn!("attachment drag of {}: {error}", path.display());
    }
}

/// The file's own icon, as Finder shows it when the file itself is dragged.
#[cfg(target_os = "macos")]
fn drag_image(path: &Path) -> drag::Image {
    file_icon_png(path).map_or_else(
        || drag::Image::Raw(FALLBACK_IMAGE.to_vec()),
        drag::Image::Raw,
    )
}

#[cfg(target_os = "macos")]
fn file_icon_png(path: &Path) -> Option<Vec<u8>> {
    use objc2::AllocAnyThread as _;
    use objc2_app_kit::{NSBitmapImageFileType, NSBitmapImageRep, NSWorkspace};
    use objc2_foundation::{NSDictionary, NSPoint, NSRect, NSSize, NSString};

    let size = NSSize::new(IMAGE_SIDE, IMAGE_SIDE);
    let icon = NSWorkspace::sharedWorkspace().iconForFile(&NSString::from_str(path.to_str()?));
    icon.setSize(size);
    let mut rect = NSRect::new(NSPoint::new(0.0, 0.0), size);
    // SAFETY: `rect` is a valid rectangle for the call to read and write;
    // no context or hints are passed.
    let image = unsafe { icon.CGImageForProposedRect_context_hints(&mut rect, None, None) }?;
    let bitmap = NSBitmapImageRep::initWithCGImage(NSBitmapImageRep::alloc(), &image);
    // Points, not pixels: the PNG then says its resolution, so a Retina
    // rendering is not shown twice as large.
    bitmap.setSize(size);
    // SAFETY: an empty properties dictionary is valid for every file type.
    let png = unsafe {
        bitmap.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new())
    }?;
    Some(png.to_vec())
}

/// No image on Windows: the drag shows the system's copy cursor, the bytes
/// being refused by the `drag` crate's decoder without an error.
#[cfg(target_os = "windows")]
fn drag_image(_path: &Path) -> drag::Image {
    drag::Image::Raw(Vec::new())
}
