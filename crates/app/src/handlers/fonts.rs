//! Fonts the writer installs from the bottom of a font list.

use iced::Task;
use rust_i18n::t;

use crate::app::ReadyApp;
use crate::font_install::InstallOutcome;
use crate::message::Message;
use crate::pop_out::PopOutWindow;

impl ReadyApp {
    /// Fonts were copied into the writer's fonts folder: load them into the
    /// app so they are listed and drawn without a restart, then have the
    /// font lists read again. `origin` is the compose window the install
    /// was asked from, if any.
    pub(crate) fn handle_fonts_installed(
        &mut self,
        origin: Option<iced::window::Id>,
        outcome: InstallOutcome,
    ) -> Task<Message> {
        let InstallOutcome { installed, errors } = outcome;
        if installed.is_empty() {
            self.handle_fonts_loaded(origin, 0, errors);
            return Task::none();
        }
        let count = installed.len();
        let loads: Vec<Task<Message>> = installed
            .into_iter()
            .map(|font| {
                let name = font.name;
                iced::font::load(font.bytes).map(move |loaded| {
                    if let Err(error) = loaded {
                        log::warn!("loading the installed font {name} failed: {error:?}");
                    }
                    Message::Noop
                })
            })
            .collect();
        Task::batch(loads).chain(Task::done(Message::FontsLoaded(origin, count, errors)))
    }

    /// `count` installed fonts are loaded: list them, and say what came of
    /// the install, with why the others failed, where it was asked for.
    pub(crate) fn handle_fonts_loaded(
        &mut self,
        origin: Option<iced::window::Id>,
        count: usize,
        errors: Vec<String>,
    ) {
        let mut lines = Vec::with_capacity(errors.len() + 1);
        if count > 0 {
            crate::ui::widgets::forget_installed_font_families();
            lines.push(t!("compose.format.fonts_installed", count = count).into_owned());
        }
        lines.extend(errors);
        if !lines.is_empty() {
            self.show_font_feedback(origin, lines.join(" "));
        }
    }

    /// Show `text` in the compose window `origin` when it is still open,
    /// else in the main window's status bar.
    pub(crate) fn show_font_feedback(&mut self, origin: Option<iced::window::Id>, text: String) {
        if let Some(PopOutWindow::Compose(state)) =
            origin.and_then(|id| self.pop_out_windows.get_mut(&id))
        {
            state.status = Some(text);
            return;
        }
        self.status_bar.show_confirmation(text);
    }
}
