//! The macOS choice for capitals at the start of sentences, which Courly's
//! setting follows until it is changed in Courly.

/// Whether macOS capitalizes sentences: System Settings > Keyboard > Text
/// Input > "Capitalize words automatically". On when never set, as on a
/// new Mac.
pub(crate) fn system_default() -> bool {
    platform::system_default()
}

#[cfg(target_os = "macos")]
mod platform {
    use objc2_foundation::{NSString, NSUserDefaults};

    pub(super) fn system_default() -> bool {
        let defaults = NSUserDefaults::standardUserDefaults();
        let key = NSString::from_str("NSAutomaticCapitalizationEnabled");
        defaults.objectForKey(&key).is_none() || defaults.boolForKey(&key)
    }
}

#[cfg(not(target_os = "macos"))]
mod platform {
    pub(super) fn system_default() -> bool {
        true
    }
}
