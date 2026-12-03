//! Fonts the writer installs from the bottom of a font list.

use iced::Task;

use crate::app::ReadyApp;
use crate::font_install::InstalledFont;
use crate::message::Message;

impl ReadyApp {
    /// Fonts were copied into the writer's fonts folder: load them into the
    /// app so they are listed and drawn without a restart, then have the
    /// font lists read again.
    pub(crate) fn handle_fonts_installed(
        &mut self,
        result: Result<Vec<InstalledFont>, String>,
    ) -> Task<Message> {
        let fonts = match result {
            Ok(fonts) => fonts,
            Err(error) => {
                self.status_bar.show_confirmation(error);
                return Task::none();
            }
        };
        if fonts.is_empty() {
            return Task::none();
        }
        let count = fonts.len();
        let loads = fonts.into_iter().map(|font| {
            let name = font.name;
            iced::font::load(font.bytes).map(move |loaded| {
                if let Err(error) = loaded {
                    log::warn!("loading the installed font {name} failed: {error:?}");
                }
                Message::Noop
            })
        });
        Task::batch(loads).chain(Task::done(Message::FontsLoaded(count)))
    }
}
