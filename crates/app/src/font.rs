#![allow(dead_code)] // Typography helpers; not all weights/sizes are wired in yet.

use std::borrow::Cow;
use std::sync::OnceLock;

use iced::Pixels;
use iced::font::{Style, Weight};
use iced::widget::text::LineHeight;

// ── Runtime font family ─────────────────────────────────

// On Windows the bundled TTF files expose "Inter Variable" as their family.
// Preserve the current font selection on all other platforms.
const BUNDLED_UI_FONT: &str = if cfg!(windows) {
    "Inter Variable"
} else if cfg!(target_os = "macos") {
    "Geist"
} else {
    "Inter"
};

/// The detected UI font family name, or the bundled fallback.
static UI_FONT_FAMILY: OnceLock<&'static str> = OnceLock::new();

/// Set the UI font family detected from the system.
///
/// Must be called once before the iced app starts. If never called (or called
/// with `None`), the bundled UI font is used.
pub fn set_system_ui_font(family: Option<String>) {
    let name: &'static str = match family {
        Some(f) if f != BUNDLED_UI_FONT => Box::leak(f.into_boxed_str()),
        _ => BUNDLED_UI_FONT,
    };
    let _ = UI_FONT_FAMILY.set(name);
}

fn ui_family() -> &'static str {
    UI_FONT_FAMILY.get().copied().unwrap_or(BUNDLED_UI_FONT)
}

// ── Font constants ───────────────────────────────────────

pub const ICON: iced::Font = iced::Font::new("lucide");

pub fn section() -> iced::Font {
    if cfg!(target_os = "macos") {
        iced::Font {
            weight: Weight::Medium,
            ..iced::Font::new("Geist Mono")
        }
    } else {
        text_semibold()
    }
}

pub fn text() -> iced::Font {
    iced::Font::new(ui_family())
}

pub fn text_bold() -> iced::Font {
    iced::Font {
        weight: Weight::Bold,
        ..iced::Font::new(ui_family())
    }
}

pub fn text_italic() -> iced::Font {
    iced::Font {
        style: Style::Italic,
        ..iced::Font::new(ui_family())
    }
}

pub fn text_bold_italic() -> iced::Font {
    iced::Font {
        weight: Weight::Bold,
        style: Style::Italic,
        ..iced::Font::new(ui_family())
    }
}

pub fn text_semibold() -> iced::Font {
    iced::Font {
        weight: Weight::Semibold,
        ..iced::Font::new(ui_family())
    }
}

pub fn text_light() -> iced::Font {
    iced::Font {
        weight: Weight::Light,
        ..iced::Font::new(ui_family())
    }
}

/// Monospace font for source view and code blocks.
/// Uses `Default::default()` intentionally - system monospace, not Inter.
pub fn monospace() -> iced::Font {
    iced::Font {
        family: iced::font::Family::Monospace,
        ..Default::default()
    }
}

// ── Sizes ────────────────────────────────────────────────

pub const TEXT_SIZE: f32 = 13.0;
pub const ICON_SIZE: f32 = 14.0;

// ── Line height ──────────────────────────────────────────

pub const DEFAULT_LINE_HEIGHT: f32 = 1.4;

pub fn line_height() -> LineHeight {
    LineHeight::Relative(DEFAULT_LINE_HEIGHT)
}

/// Resolve the absolute line height in pixels for a given font size.
pub fn resolve_line_height(font_size: f32) -> f32 {
    line_height().to_absolute(Pixels(font_size)).0
}

// ── Font loading ─────────────────────────────────────────

pub fn load() -> Vec<Cow<'static, [u8]>> {
    let mut fonts = Vec::with_capacity(3);
    #[cfg(target_os = "macos")]
    for face in [
        include_bytes!("../fonts/Geist-Regular.ttf").as_slice(),
        include_bytes!("../fonts/Geist-Medium.ttf").as_slice(),
        include_bytes!("../fonts/Geist-SemiBold.ttf").as_slice(),
        include_bytes!("../fonts/GeistMono-Medium.ttf").as_slice(),
    ] {
        fonts.push(Cow::Borrowed(face));
    }
    if ui_family() == BUNDLED_UI_FONT {
        fonts.push(Cow::Borrowed(
            include_bytes!("../fonts/InterVariable.ttf").as_slice(),
        ));
        fonts.push(Cow::Borrowed(
            include_bytes!("../fonts/InterVariable-Italic.ttf").as_slice(),
        ));
    }
    fonts.push(Cow::Borrowed(
        include_bytes!("../fonts/lucide.ttf").as_slice(),
    ));
    fonts
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn windows_bundled_family_matches_both_faces() {
        use iced::advanced::graphics::text::cosmic_text::fontdb;

        let mut db = fontdb::Database::new();
        db.load_font_data(include_bytes!("../fonts/InterVariable.ttf").to_vec());
        db.load_font_data(include_bytes!("../fonts/InterVariable-Italic.ttf").to_vec());
        assert_eq!(db.faces().count(), 2);
        for face in db.faces() {
            assert!(
                face.families
                    .iter()
                    .any(|(name, _)| name == BUNDLED_UI_FONT)
            );
        }
    }

    #[test]
    fn bundled_font_count_matches_active_ui_family() {
        let loaded = load();
        let extra_faces = if cfg!(target_os = "macos") { 4 } else { 0 };
        #[cfg(target_os = "macos")]
        {
            let mut db = iced::advanced::graphics::text::cosmic_text::fontdb::Database::new();
            for face in &loaded[..extra_faces] {
                db.load_font_data(face.to_vec());
            }
            for (family, count) in [("Geist", 3), ("Geist Mono", 1)] {
                assert_eq!(
                    db.faces()
                        .filter(|face| face.families.iter().any(|(name, _)| name == family))
                        .count(),
                    count
                );
            }
        }
        if ui_family() == BUNDLED_UI_FONT {
            assert_eq!(loaded.len(), 3 + extra_faces);
        } else {
            assert_eq!(loaded.len(), 1 + extra_faces);
        }
    }
}
