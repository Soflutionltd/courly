//! Observe the system route without probing an external host.
use std::ffi::c_void;
use std::ptr::NonNull;

use block2::RcBlock;
use dispatch2::DispatchQueue;
use tokio::sync::watch;

#[link(name = "Network", kind = "framework")]
unsafe extern "C" {
    fn nw_path_monitor_create() -> *mut c_void;
    fn nw_path_monitor_set_update_handler(monitor: *mut c_void, handler: *const c_void);
    fn nw_path_monitor_set_queue(monitor: *mut c_void, queue: *const c_void);
    fn nw_path_monitor_start(monitor: *mut c_void);
    fn nw_path_monitor_cancel(monitor: *mut c_void);
    fn nw_path_get_status(path: *mut c_void) -> i32;
    fn nw_release(object: *mut c_void);
}

pub(super) struct PathMonitor(NonNull<c_void>);

// SAFETY: the serial dispatch queue owns callback execution. Only cancellation
// and release move with this guard, both supported from any thread.
unsafe impl Send for PathMonitor {}

impl Drop for PathMonitor {
    fn drop(&mut self) {
        // SAFETY: one retained reference from create, released exactly once.
        unsafe {
            nw_path_monitor_cancel(self.0.as_ptr());
            nw_release(self.0.as_ptr());
        }
    }
}

pub(super) fn start(sender: watch::Sender<Option<bool>>) -> Option<PathMonitor> {
    // SAFETY: create takes no arguments and returns a retained object.
    let Some(monitor) = NonNull::new(unsafe { nw_path_monitor_create() }) else {
        log::warn!("Network path monitoring unavailable");
        return None;
    };
    let queue = DispatchQueue::new("com.soflution.courly.network", None);
    let callback = RcBlock::new(move |path: *mut c_void| {
        // SAFETY: Network supplies a valid path for the duration of this call.
        let disconnected = match unsafe { nw_path_get_status(path) } {
            1 => false,    // satisfied
            2 | 3 => true, // unsatisfied or requires connection
            _ => return,
        };
        sender.send_if_modified(|current| {
            let changed = *current != Some(disconnected);
            *current = Some(disconnected);
            changed
        });
    });
    // SAFETY: Network copies the handler and retains the serial queue.
    unsafe {
        nw_path_monitor_set_update_handler(monitor.as_ptr(), RcBlock::as_ptr(&callback).cast());
        nw_path_monitor_set_queue(monitor.as_ptr(), std::ptr::from_ref(&*queue).cast());
        nw_path_monitor_start(monitor.as_ptr());
    }
    Some(PathMonitor(monitor))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[tokio::test]
    async fn observes_the_initial_system_route_without_sending_a_request() {
        let (sender, mut receiver) = watch::channel(None);
        let monitor = start(sender).expect("path monitor");
        tokio::time::timeout(Duration::from_secs(5), receiver.changed())
            .await
            .expect("initial path callback")
            .expect("path monitor active");
        assert!(receiver.borrow().is_some());
        drop(monitor);
    }
}
