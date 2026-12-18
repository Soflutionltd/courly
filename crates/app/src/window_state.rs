use crate::ui::layout::{SIDEBAR_MIN_WIDTH_COMPACT, THREAD_LIST_MIN_WIDTH};
use iced::{Point, Size, window};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

const FILE_NAME: &str = "window.json";
const MIN_WIDTH: f32 = 640.0;
const MIN_HEIGHT: f32 = 400.0;
const DEFAULT_WIDTH: f32 = 1280.0;
const DEFAULT_HEIGHT: f32 = 800.0;
/// Farthest a saved coordinate may sit from the main display's origin.
const MAX_COORDINATE: f32 = 100_000.0;

/// Persisted window geometry. Saved as JSON in the app data directory.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WindowState {
    #[serde(default)]
    pub focus: crate::ui::sidebar::focus::Focus,
    pub width: f32,
    pub height: f32,
    pub x: Option<f32>,
    pub y: Option<f32>,
    pub maximized: bool,
    #[serde(default = "default_sidebar_width")]
    pub sidebar_width: f32,
    #[serde(default = "default_thread_list_width")]
    pub thread_list_width: f32,
    #[serde(default)]
    pub extensions: crate::ui::side_panel::extensions::Registry,
    #[serde(default, alias = "right_sidebar_open")]
    pub side_panel_open: bool,
    #[serde(default)]
    pub side_panel_module: crate::ui::side_panel::Module,
}

fn default_sidebar_width() -> f32 {
    180.0
}
fn default_thread_list_width() -> f32 {
    crate::ui::layout::THREAD_LIST_WIDTH
}

impl Default for WindowState {
    fn default() -> Self {
        Self {
            focus: Default::default(),
            width: DEFAULT_WIDTH,
            height: DEFAULT_HEIGHT,
            x: None,
            y: None,
            maximized: false,
            sidebar_width: default_sidebar_width(),
            thread_list_width: default_thread_list_width(),
            extensions: Default::default(),
            side_panel_open: false,
            side_panel_module: crate::ui::side_panel::Module::default(),
        }
    }
}

impl WindowState {
    /// Load from disk, falling back to defaults on any error.
    pub fn load(data_dir: &std::path::Path) -> Self {
        let path = Self::path(data_dir);
        let Ok(bytes) = std::fs::read(&path) else {
            return Self::default();
        };
        let Ok(mut state) = serde_json::from_slice::<Self>(&bytes) else {
            return Self::default();
        };
        state.sanitize();
        use crate::ui::side_panel::extensions::Status;
        if !state
            .extensions
            .packages
            .contains_key(crate::extension_store::TEMPLATES)
        {
            if state.extensions.templates == Status::Enabled {
                state.extensions.migrate = true;
            }
            state.extensions.templates = Status::Absent;
        }
        state
    }

    pub fn save(&self, data_dir: &std::path::Path) {
        if let Err(error) = self.try_save(data_dir) {
            log::error!("Window state not saved: {error}");
        }
    }
    pub fn try_save(&self, data_dir: &std::path::Path) -> std::io::Result<()> {
        let path = Self::path(data_dir);
        let temp = path.with_extension(format!("{}.tmp", std::process::id()));
        std::fs::write(&temp, serde_json::to_vec_pretty(self)?)?;
        std::fs::rename(temp, path)
    }

    /// Apply this state to iced's window settings.
    pub fn to_window_settings(&self) -> window::Settings {
        // Coordinates are relative to the main display, so a display placed
        // to its left or above it has negative ones: they are as valid as
        // positive ones.
        let position = match (self.x, self.y) {
            (Some(x), Some(y)) => window::Position::Specific(Point::new(x, y)),
            _ => window::Position::default(),
        };

        window::Settings {
            size: Size::new(self.width, self.height),
            position,
            maximized: self.maximized,
            min_size: Some(Size::new(MIN_WIDTH, MIN_HEIGHT)),
            exit_on_close_request: false,
            // The app's own title bar (search) runs under the traffic lights.
            #[cfg(target_os = "macos")]
            platform_specific: window::settings::PlatformSpecific {
                title_hidden: true,
                titlebar_transparent: true,
                fullsize_content_view: true,
            },
            ..Default::default()
        }
    }

    /// Update size from a window resize event.
    pub fn set_size(&mut self, size: Size) {
        self.width = size.width;
        self.height = size.height;
    }

    /// Update position from a window move event.
    pub fn set_position(&mut self, position: Point) {
        self.x = Some(position.x);
        self.y = Some(position.y);
    }

    /// Clamp values to sane ranges.
    fn sanitize(&mut self) {
        self.width = self.width.max(MIN_WIDTH);
        self.height = self.height.max(MIN_HEIGHT);
        // The narrowest density's minimum: the density, read later from the
        // settings, raises it to its own minimum.
        self.sidebar_width = self.sidebar_width.max(SIDEBAR_MIN_WIDTH_COMPACT);
        self.thread_list_width = self.thread_list_width.max(THREAD_LIST_MIN_WIDTH);

        // A position is kept only when it is a real, plausible pair. Negative
        // values are kept: they name a display left of or above the main one.
        let plausible = |v: f32| v.is_finite() && v.abs() <= MAX_COORDINATE;
        if !matches!((self.x, self.y), (Some(x), Some(y)) if plausible(x) && plausible(y)) {
            self.x = None;
            self.y = None;
        }
    }

    fn path(data_dir: &std::path::Path) -> PathBuf {
        data_dir.join(FILE_NAME)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state_at(x: Option<f32>, y: Option<f32>) -> WindowState {
        let mut state = WindowState {
            x,
            y,
            ..WindowState::default()
        };
        state.sanitize();
        state
    }

    #[test]
    fn only_a_previous_opt_in_migrates_to_an_independent_download() {
        use crate::ui::side_panel::extensions::Status;
        for previous in [Status::Absent, Status::Disabled, Status::Enabled] {
            let profile = tempfile::tempdir().expect("profile");
            let mut state = WindowState::default();
            state.extensions.templates = previous;
            state.extensions.favorites.push("my-template".into());
            state.try_save(profile.path()).expect("legacy state");
            let loaded = WindowState::load(profile.path());
            assert!(!loaded.extensions.enabled());
            assert_eq!(loaded.extensions.migrate, previous == Status::Enabled);
            assert_eq!(loaded.extensions.favorites, ["my-template"]);
        }
    }

    #[test]
    fn a_window_on_a_display_left_of_the_main_one_keeps_its_place() {
        let state = state_at(Some(-1920.0), Some(0.0));
        assert_eq!((state.x, state.y), (Some(-1920.0), Some(0.0)));
        assert!(matches!(
            state.to_window_settings().position,
            window::Position::Specific(point) if point == Point::new(-1920.0, 0.0)
        ));
    }

    #[test]
    fn a_broken_position_falls_back_to_the_default_place() {
        for (x, y) in [
            (Some(f32::NAN), Some(0.0)),
            (Some(0.0), None),
            (Some(1.0e9), Some(0.0)),
        ] {
            let state = state_at(x, y);
            assert_eq!((state.x, state.y), (None, None));
            assert!(matches!(
                state.to_window_settings().position,
                window::Position::Default
            ));
        }
    }
}
