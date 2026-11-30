//! Closing the main window leaves Courly running, so mail keeps arriving.
//!
//! The window is not destroyed: the whole app is hidden, as the Hide menu
//! item does, and a click on the Dock icon brings every window back where
//! it was. Quitting stays an explicit act (the Quit menu item).

/// Hide the app instead of closing its main window. An error means the
/// platform cannot do it, and the caller closes the window as before.
pub(crate) fn hide_app() -> Result<(), String> {
    platform::hide_app()
}

#[cfg(target_os = "macos")]
mod platform {
    use std::sync::atomic::{AtomicBool, Ordering};

    use objc2::MainThreadMarker;
    use objc2_app_kit::NSApplication;
    use objc2_foundation::{NSActivityOptions, NSProcessInfo, NSString};

    /// The App Nap exemption is taken once and kept for the process.
    static STAYING_AWAKE: AtomicBool = AtomicBool::new(false);

    pub(super) fn hide_app() -> Result<(), String> {
        let mtm = MainThreadMarker::new()
            .ok_or_else(|| "the app can only be hidden from the main thread".to_string())?;
        stay_awake();
        NSApplication::sharedApplication(mtm).hide(None);
        Ok(())
    }

    /// A hidden app is a candidate for App Nap, which slows its timers
    /// down: the periodic mail check would drift by minutes. Declaring an
    /// activity exempts the process; the system may still sleep when idle.
    fn stay_awake() {
        if STAYING_AWAKE.swap(true, Ordering::Relaxed) {
            return;
        }
        let reason = NSString::from_str("Checking for new mail while the window is closed");
        let activity = NSProcessInfo::processInfo().beginActivityWithOptions_reason(
            NSActivityOptions::UserInitiatedAllowingIdleSystemSleep,
            &reason,
        );
        // The activity lasts as long as its token: it is never ended, so
        // the token is deliberately kept for the life of the process.
        std::mem::forget(activity);
    }
}

#[cfg(not(target_os = "macos"))]
mod platform {
    pub(super) fn hide_app() -> Result<(), String> {
        Err("keeping the app running without a window is available on macOS only".to_string())
    }
}
