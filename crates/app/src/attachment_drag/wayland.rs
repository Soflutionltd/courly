//! The drag on Linux, where Courly runs on Wayland only: the core
//! data-device protocol, offering the file as a `text/uri-list` that file
//! managers, browsers and mail clients accept.
//!
//! winit keeps its seat to itself, so this module opens its own event queue
//! on the app's Wayland connection, as the clipboard does, and binds a seat
//! and the data-device manager there. A worker thread dispatches it. The
//! queue's own pointer records the serial of each button press: a drag must
//! name the press that started it, and the compositor sends pointer events
//! to every pointer the app holds on the seat.

use std::io::Write as _;
use std::os::fd::OwnedFd;
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};

use iced::window::raw_window_handle::{RawDisplayHandle, RawWindowHandle};
use wayland_backend::client::{Backend, ObjectId};
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::wl_data_device::{self, WlDataDevice};
use wayland_client::protocol::wl_data_device_manager::{DndAction, WlDataDeviceManager};
use wayland_client::protocol::wl_data_offer::WlDataOffer;
use wayland_client::protocol::wl_data_source::{self, WlDataSource};
use wayland_client::protocol::wl_pointer::{self, WlPointer};
use wayland_client::protocol::wl_registry::WlRegistry;
use wayland_client::protocol::wl_seat::{self, WlSeat};
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_client::{
    Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum, event_created_child,
};

/// The type the drop target is offered: one `file://` URI per line.
const URI_LIST: &str = "text/uri-list";

/// The data-device manager version that has drag actions.
const DND_ACTIONS_VERSION: u32 = 3;

/// What a drag needs, set up once by [`init`].
struct DragDevice {
    connection: Connection,
    queue: QueueHandle<Worker>,
    manager: WlDataDeviceManager,
    device: WlDataDevice,
    /// Serial of the last button press on one of the app's surfaces.
    press_serial: Arc<Mutex<Option<u32>>>,
}

static DRAG_DEVICE: OnceLock<Option<DragDevice>> = OnceLock::new();

/// Bind the seat and the data-device manager on a queue of the app's
/// connection, and start the thread that dispatches it. Runs once; on a
/// display that is not Wayland it leaves drags off.
pub(super) fn init(window: &dyn iced::window::Window) {
    let _ = DRAG_DEVICE.get_or_init(|| match set_up(window) {
        Ok(device) => Some(device),
        Err(error) => {
            log::warn!("attachment drag unavailable: {error}");
            None
        }
    });
}

fn set_up(window: &dyn iced::window::Window) -> Result<DragDevice, String> {
    let display = window
        .display_handle()
        .map_err(|error| format!("no display handle: {error}"))?;
    let RawDisplayHandle::Wayland(display) = display.as_raw() else {
        return Err("the display is not Wayland".to_owned());
    };
    // SAFETY: the display is winit's, open for the whole life of the app;
    // a guest backend never closes it.
    let backend = unsafe { Backend::from_foreign_display(display.display.as_ptr().cast()) };
    let connection = Connection::from_backend(backend);
    let (globals, mut queue): (_, EventQueue<Worker>) =
        registry_queue_init(&connection).map_err(|error| format!("registry: {error}"))?;
    let handle = queue.handle();
    let seat: WlSeat = globals
        .bind(&handle, 1..=7, ())
        .map_err(|error| format!("wl_seat: {error}"))?;
    let manager: WlDataDeviceManager = globals
        .bind(&handle, 1..=DND_ACTIONS_VERSION, ())
        .map_err(|error| format!("wl_data_device_manager: {error}"))?;
    let device = manager.get_data_device(&seat, &handle, ());
    let press_serial = Arc::new(Mutex::new(None));
    let mut worker = Worker {
        press_serial: Arc::clone(&press_serial),
        pointer: None,
        selection_offer: None,
        drag_offer: None,
    };
    // Get the seat's capabilities, hence its pointer, before the first press.
    queue
        .roundtrip(&mut worker)
        .map_err(|error| format!("roundtrip: {error}"))?;
    std::thread::Builder::new()
        .name("attachment-drag".to_owned())
        .spawn(move || {
            loop {
                if let Err(error) = queue.blocking_dispatch(&mut worker) {
                    log::warn!("attachment drag queue stopped: {error}");
                    break;
                }
            }
        })
        .map_err(|error| format!("worker thread: {error}"))?;
    Ok(DragDevice {
        connection,
        queue: handle,
        manager,
        device,
        press_serial,
    })
}

/// Start dragging `path` out of `window`, while the press that started it
/// is held.
pub(super) fn start(window: &dyn iced::window::Window, path: &Path) {
    if let Err(error) = try_start(window, path) {
        log::warn!("attachment drag of {}: {error}", path.display());
    }
}

fn try_start(window: &dyn iced::window::Window, path: &Path) -> Result<(), String> {
    let Some(Some(drag)) = DRAG_DEVICE.get() else {
        return Err("no data device".to_owned());
    };
    let serial = drag
        .press_serial
        .lock()
        .map_err(|_| "press serial lock poisoned".to_owned())?
        .ok_or_else(|| "no button press seen".to_owned())?;
    let handle = window
        .window_handle()
        .map_err(|error| format!("no window handle: {error}"))?;
    let RawWindowHandle::Wayland(handle) = handle.as_raw() else {
        return Err("the window is not a Wayland surface".to_owned());
    };
    // SAFETY: the surface is the window's, alive while `window` is borrowed;
    // the id is only used for the request below.
    let surface_id =
        unsafe { ObjectId::from_ptr(WlSurface::interface(), handle.surface.as_ptr().cast()) }
            .map_err(|error| format!("surface: {error}"))?;
    let surface = WlSurface::from_id(&drag.connection, surface_id)
        .map_err(|error| format!("surface: {error}"))?;

    let source = drag
        .manager
        .create_data_source(&drag.queue, Arc::new(uri_list(path)?));
    source.offer(URI_LIST.to_owned());
    if drag.manager.version() >= DND_ACTIONS_VERSION {
        source.set_actions(DndAction::Copy);
    }
    drag.device
        .start_drag(Some(&source), &surface, None, serial);
    drag.connection
        .flush()
        .map_err(|error| format!("flush: {error}"))
}

/// `path` as a `text/uri-list` entry: a `file://` URI, every byte outside
/// the unreserved set and `/` percent-encoded, ended by CRLF.
fn uri_list(path: &Path) -> Result<String, String> {
    use std::os::unix::ffi::OsStrExt as _;

    if !path.is_absolute() {
        return Err(format!("{} is not absolute", path.display()));
    }
    let mut uri = String::from("file://");
    for &byte in path.as_os_str().as_bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'/' | b'-' | b'_' | b'.' | b'~') {
            uri.push(char::from(byte));
        } else {
            uri.push_str(&format!("%{byte:02X}"));
        }
    }
    uri.push_str("\r\n");
    Ok(uri)
}

/// State of the queue's worker thread.
struct Worker {
    press_serial: Arc<Mutex<Option<u32>>>,
    pointer: Option<WlPointer>,
    /// Offers the compositor makes this data device: the clipboard's and
    /// the one of a drag over the app. Courly reads neither (winit and the
    /// clipboard have their own); each is destroyed once replaced or gone.
    selection_offer: Option<WlDataOffer>,
    drag_offer: Option<WlDataOffer>,
}

impl Dispatch<WlRegistry, GlobalListContents> for Worker {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: <WlRegistry as Proxy>::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<WlSeat, ()> for Worker {
    fn event(
        worker: &mut Self,
        seat: &WlSeat,
        event: wl_seat::Event,
        (): &(),
        _: &Connection,
        queue: &QueueHandle<Self>,
    ) {
        let wl_seat::Event::Capabilities {
            capabilities: WEnum::Value(capabilities),
        } = event
        else {
            return;
        };
        let has_pointer = capabilities.contains(wl_seat::Capability::Pointer);
        match (&worker.pointer, has_pointer) {
            (None, true) => worker.pointer = Some(seat.get_pointer(queue, ())),
            (Some(_), false) => {
                if let Some(pointer) = worker.pointer.take()
                    && pointer.version() >= 3
                {
                    pointer.release();
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<WlPointer, ()> for Worker {
    fn event(
        worker: &mut Self,
        _: &WlPointer,
        event: wl_pointer::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_pointer::Event::Button {
            serial,
            state: WEnum::Value(wl_pointer::ButtonState::Pressed),
            ..
        } = event
            && let Ok(mut press_serial) = worker.press_serial.lock()
        {
            *press_serial = Some(serial);
        }
    }
}

impl Dispatch<WlDataDeviceManager, ()> for Worker {
    fn event(
        _: &mut Self,
        _: &WlDataDeviceManager,
        _: <WlDataDeviceManager as Proxy>::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<WlDataDevice, ()> for Worker {
    fn event(
        worker: &mut Self,
        _: &WlDataDevice,
        event: wl_data_device::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_data_device::Event::Selection { id } => {
                if let Some(old) = std::mem::replace(&mut worker.selection_offer, id) {
                    old.destroy();
                }
            }
            wl_data_device::Event::Enter { id, .. } => {
                if let Some(old) = std::mem::replace(&mut worker.drag_offer, id) {
                    old.destroy();
                }
            }
            wl_data_device::Event::Leave | wl_data_device::Event::Drop => {
                if let Some(old) = worker.drag_offer.take() {
                    old.destroy();
                }
            }
            _ => {}
        }
    }

    event_created_child!(Worker, WlDataDevice, [
        wl_data_device::EVT_DATA_OFFER_OPCODE => (WlDataOffer, ()),
    ]);
}

impl Dispatch<WlDataOffer, ()> for Worker {
    fn event(
        _: &mut Self,
        _: &WlDataOffer,
        _: <WlDataOffer as Proxy>::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

/// A drag's source carries the `text/uri-list` it hands out.
impl Dispatch<WlDataSource, Arc<String>> for Worker {
    fn event(
        _: &mut Self,
        source: &WlDataSource,
        event: wl_data_source::Event,
        uri_list: &Arc<String>,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_data_source::Event::Send { mime_type, fd } => {
                if mime_type == URI_LIST {
                    write_to(fd, uri_list.as_bytes());
                }
            }
            wl_data_source::Event::Cancelled | wl_data_source::Event::DndFinished => {
                source.destroy();
            }
            _ => {}
        }
    }
}

/// Hand the drop target its data. The pipe closes when `fd` drops.
fn write_to(fd: OwnedFd, bytes: &[u8]) {
    let mut pipe = std::fs::File::from(fd);
    if let Err(error) = pipe.write_all(bytes) {
        log::warn!("attachment drag: writing the uri list: {error}");
    }
}
