//! The light appearance is independent from the indexed theme picker.
//! Keep the latter stable for saved preferences, including its legacy light entry.
use iced::{Color, Theme, theme::palette::Seed, widget::container};

pub(super) const SEED: Seed = Seed {
    background: Color::WHITE,
    text: Color::from_rgb8(25, 33, 45),
    primary: Color::from_rgb8(18, 108, 229),
    ..super::catalog::OUTLOOK_LIGHT
};

pub fn active(theme: &Theme) -> bool {
    theme.seed() == SEED
}

pub const TITLE: Color = Color::from_rgb8(230, 235, 241);
pub const LINE: Color = Color::from_rgb8(221, 228, 237);
pub const SUBTLE: Color = Color::from_rgb8(96, 108, 125);
pub const INK: Color = Color::from_rgb8(54, 65, 81);
pub const LINK: Color = Color::from_rgb8(6, 87, 190);
pub const HOVER: Color = Color::from_rgb8(238, 243, 249);
pub const SELECTED: Color = Color::from_rgb8(225, 236, 252);
pub const OUTLINE: Color = Color::from_rgb8(198, 223, 253);
pub const PANEL: Color = Color::from_rgb8(239, 242, 246);
pub const READER: Color = Color::from_rgb8(244, 246, 249);

fn surface(theme: &Theme, color: Color) -> container::Style {
    container::Style {
        background: active(theme).then_some(color.into()),
        ..Default::default()
    }
}

pub fn sidebar(theme: &Theme) -> container::Style {
    surface(theme, PANEL)
}

pub fn reader(theme: &Theme) -> container::Style {
    surface(theme, READER)
}

pub fn folder(id: &str) -> Color {
    match id {
        "INBOX" => Color::from_rgb8(46, 126, 223),
        "STARRED" => Color::from_rgb8(207, 142, 35),
        "SENT" | "OUTBOX" => Color::from_rgb8(65, 142, 214),
        "DRAFT" => Color::from_rgb8(151, 116, 183),
        "archive" => Color::from_rgb8(128, 115, 181),
        "SPAM" => Color::from_rgb8(214, 131, 52),
        "TRASH" => Color::from_rgb8(211, 96, 92),
        "SCHEDULED" | "SNOOZED" => Color::from_rgb8(90, 125, 179),
        _ => SUBTLE,
    }
}

pub fn initials(color: Color) -> (Color, Color) {
    (
        super::color::mix(Color::WHITE, color, 0.14),
        super::color::mix(SEED.text, color, 0.32),
    )
}

pub fn feature(_: &Theme) -> container::Style {
    container::Style {
        background: Some(Color::from_rgb8(235, 240, 247).into()),
        border: iced::border::rounded(crate::ui::layout::RADIUS_MESSAGE)
            .width(1)
            .color(LINE),
        ..Default::default()
    }
}

pub fn rail(theme: &Theme) -> container::Style {
    surface(theme, Color::WHITE)
}
pub fn line(theme: &Theme) -> container::Style {
    surface(theme, LINE)
}
pub fn chip(theme: &Theme) -> container::Style {
    container::Style {
        border: iced::border::rounded(crate::ui::layout::SPACE_MD),
        ..surface(theme, Color::from_rgb8(232, 235, 239))
    }
}
pub fn tile(_: &Theme) -> container::Style {
    container::Style {
        background: Some(Color::WHITE.into()),
        border: iced::border::rounded(crate::ui::layout::RADIUS_MESSAGE)
            .width(1)
            .color(LINE),
        ..Default::default()
    }
}
pub fn templates<'a, M: 'a>(size: f32) -> iced::Element<'a, M> {
    use iced::widget::svg;
    svg(svg::Handle::from_memory(
        include_bytes!("../../../../../assets/azur/templates.svg").as_slice(),
    ))
    .width(size)
    .height(size)
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::theme::{self, ButtonClass, ContainerClass};
    use iced::widget::button;

    #[test]
    fn only_default_light_uses_azur() {
        assert!(active(&theme::light_theme()));
        assert!(!active(&theme::dark_theme()));
        for (index, entry) in theme::THEMES.iter().enumerate() {
            let custom = theme::theme_by_index(index);
            assert_eq!(custom.seed(), entry.palette);
            assert!(!active(&custom));
            assert!(reader(&custom).background.is_none());
            assert!(sidebar(&custom).background.is_none());
        }
    }

    #[test]
    fn title_search_and_reader_use_distinct_surfaces() {
        let light = theme::light_theme();
        let style = |class: ContainerClass| class.style()(&light);
        assert_eq!(
            style(ContainerClass::TitleBar).background,
            Some(TITLE.into())
        );
        assert_eq!(
            style(ContainerClass::TitleSearchField).background,
            Some(Color::WHITE.into())
        );
        assert_eq!(reader(&light).background, Some(READER.into()));
        assert_eq!(
            style(ContainerClass::MessageCard).background,
            Some(Color::WHITE.into())
        );
        assert_eq!(style(ContainerClass::MessageCard).border.color, LINE);
    }

    #[test]
    fn selection_is_visible_on_starred_and_hovered_threads() {
        for starred in [false, true] {
            for status in [button::Status::Active, button::Status::Hovered] {
                let style = |selected| {
                    ButtonClass::ThreadCard { selected, starred }.style()(
                        &theme::light_theme(),
                        status,
                    )
                };
                assert_eq!(style(true).background, Some(SELECTED.into()));
                assert_ne!(style(false).background, style(true).background);
            }
        }
    }
}
