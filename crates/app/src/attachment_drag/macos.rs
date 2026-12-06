//! The drag on macOS: an AppKit dragging session of the file's URL, with
//! the file's Finder icon under the cursor.
//!
//! Written here rather than through the `drag` crate, which places the
//! icon at the cursor's window coordinates: winit's view counts y from the
//! top, so the icon started mirrored, far from the cursor.

use std::path::Path;

use iced::window::raw_window_handle::RawWindowHandle;
use objc2::rc::Retained;
use objc2::runtime::{NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{AnyThread as _, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSApplication, NSDragOperation, NSDraggingContext, NSDraggingItem, NSDraggingSession,
    NSDraggingSource, NSEvent, NSEventModifierFlags, NSEventType, NSImage, NSView, NSWorkspace,
};
use objc2_foundation::{NSArray, NSPoint, NSRect, NSSize, NSString, NSURL};

/// Side, in points, of the icon that follows the cursor: Finder's own size
/// for a dragged file.
const IMAGE_SIDE: f64 = 64.0;

define_class!(
    /// The source of the drag: it allows a copy, the file staying in Courly.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "CourlyAttachmentDragSource"]
    struct AttachmentDragSource;

    unsafe impl NSObjectProtocol for AttachmentDragSource {}

    unsafe impl NSDraggingSource for AttachmentDragSource {
        #[unsafe(method(draggingSession:sourceOperationMaskForDraggingContext:))]
        fn operation_mask(
            &self,
            _session: &NSDraggingSession,
            _context: NSDraggingContext,
        ) -> NSDragOperation {
            NSDragOperation::Copy
        }
    }
);

impl AttachmentDragSource {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        // SAFETY: `init` of NSObject on a freshly allocated instance.
        unsafe { msg_send![Self::alloc(mtm), init] }
    }
}

/// Start dragging `path` out of `window`. Called on the main thread, while
/// the button that started the drag is still down.
pub(super) fn start(window: &dyn iced::window::Window, path: &Path) {
    if let Err(error) = try_start(window, path) {
        log::warn!("attachment drag of {}: {error}", path.display());
    }
}

fn try_start(window: &dyn iced::window::Window, path: &Path) -> Result<(), String> {
    let mtm = MainThreadMarker::new().ok_or("not on the main thread")?;
    let path_text = path.to_str().ok_or("the path is not UTF-8")?;
    let handle = window
        .window_handle()
        .map_err(|error| format!("no window handle: {error}"))?;
    let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
        return Err("the window is not an AppKit view".to_owned());
    };
    // SAFETY: the view is the window's, alive while `window` is borrowed.
    let view: &NSView = unsafe { handle.ns_view.cast::<NSView>().as_ref() };
    let ns_window = view.window().ok_or("the view has no window")?;

    let in_window = ns_window.mouseLocationOutsideOfEventStream();
    // The frame of a dragged item is in the view's coordinates, which count
    // y from the top in winit's view.
    let cursor = view.convertPoint_fromView(in_window, None);
    let frame = NSRect::new(
        NSPoint::new(cursor.x - IMAGE_SIDE / 2.0, cursor.y - IMAGE_SIDE / 2.0),
        NSSize::new(IMAGE_SIDE, IMAGE_SIDE),
    );
    let icon: Retained<NSImage> =
        NSWorkspace::sharedWorkspace().iconForFile(&NSString::from_str(path_text));
    icon.setSize(NSSize::new(IMAGE_SIDE, IMAGE_SIDE));

    let url = NSURL::fileURLWithPath_isDirectory(&NSString::from_str(path_text), false);
    let item = NSDraggingItem::initWithPasteboardWriter(
        NSDraggingItem::alloc(),
        &ProtocolObject::from_retained(url),
    );
    // SAFETY: an NSImage is valid contents for a dragging frame.
    unsafe { item.setDraggingFrame_contents(frame, Some(&*icon)) };
    let items = NSArray::from_retained_slice(&[item]);

    let timestamp = NSApplication::sharedApplication(mtm)
        .currentEvent()
        .map_or(0.0, |event| event.timestamp());
    let event = NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
        NSEventType::LeftMouseDragged,
        in_window,
        NSEventModifierFlags::empty(),
        timestamp,
        ns_window.windowNumber(),
        None,
        0,
        1,
        1.0,
    )
    .ok_or("no drag event")?;
    let source = AttachmentDragSource::new(mtm);
    view.beginDraggingSessionWithItems_event_source(
        &items,
        &event,
        ProtocolObject::from_ref(&*source),
    );
    Ok(())
}
