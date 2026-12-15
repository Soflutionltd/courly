//! Launch Services owns the setting. Never persist a second copy in preferences.
use block2::RcBlock;
use iced::Task;
use objc2_app_kit::NSWorkspace;
use objc2_foundation::{NSBundle, NSError, NSURL, ns_string};

use crate::ui::settings::SettingsMessage;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Status {
    #[default]
    Available,
    Waiting,
    Selected,
    Unchanged,
}

impl Status {
    pub(crate) fn refresh(&mut self) {
        if *self != Self::Waiting {
            *self = Self::read();
        }
    }

    fn read() -> Self {
        let handler = NSURL::URLWithString(ns_string!("mailto:"))
            .and_then(|url| NSWorkspace::sharedWorkspace().URLForApplicationToOpenURL(&url))
            .and_then(|app| app.path());
        if handler.is_some() && handler == NSBundle::mainBundle().bundleURL().path() {
            Self::Selected
        } else {
            Self::Available
        }
    }

    pub(crate) fn request(&mut self) -> Task<SettingsMessage> {
        if matches!(self, Self::Selected | Self::Waiting) {
            return Task::none();
        }
        let bundle = NSBundle::mainBundle();
        if bundle.bundleIdentifier().as_deref() != Some(ns_string!("com.soflution.mail")) {
            *self = Self::Unchanged;
            return Task::none();
        }
        *self = Self::Waiting;
        let (notify, mut done) = tokio::sync::mpsc::channel(1);
        // macOS may call back on a worker thread. Query the actual handler
        // on the UI thread after completion, including cancellation.
        let callback = RcBlock::new(move |_: *mut NSError| {
            let _ = notify.try_send(());
        });
        NSWorkspace::sharedWorkspace()
            .setDefaultApplicationAtURL_toOpenURLsWithScheme_completionHandler(
                &bundle.bundleURL(),
                ns_string!("mailto"),
                Some(&callback),
            );
        Task::perform(async move { done.recv().await }, |_| {
            SettingsMessage::DefaultMailFinished
        })
    }

    pub(crate) fn finish(&mut self) {
        *self = if Self::read() == Self::Selected {
            Self::Selected
        } else {
            Self::Unchanged
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refresh_preserves_pending_confirmation_and_never_prompts() {
        let mut status = Status::Waiting;
        status.refresh();
        assert_eq!(status, Status::Waiting);
        status.finish();
        assert!(matches!(status, Status::Selected | Status::Unchanged));
        status.refresh();
        assert_eq!(status, Status::read());
    }
}
