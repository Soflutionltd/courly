//! The light appearance is independent from the indexed theme picker.
//! Keep the latter stable for saved preferences, including its legacy light entry.
use iced::{Color, Theme, theme::palette::Seed, widget::container};

pub(super) const SEED: Seed = Seed {
    background: Color::WHITE,
    text: Color::from_rgb8(25, 33, 45),
    primary: Color::from_rgb8(18, 108, 229),
    ..super::catalog::OUTLOOK_LIGHT
};

/// Both window colors use the same tabs, compose lifecycle, ribbon and pane layout.
/// The light-specific surface colors below must remain exclusive to White.
pub fn workspace(theme: &Theme) -> bool {
    active(theme) || theme.seed() == super::catalog::OUTLOOK_DARK
}

pub fn active(theme: &Theme) -> bool {
    theme.seed() == SEED
}

pub const TITLE: Color = Color::from_rgb8(251, 251, 253);
pub const LINE: Color = Color::from_rgb8(228, 228, 233);
pub const SUBTLE: Color = Color::from_rgb8(108, 107, 120);
pub const INK: Color = Color::from_rgb8(43, 42, 51);
pub const LINK: Color = Color::from_rgb8(53, 86, 145);
pub const HOVER: Color = Color::from_rgb8(243, 244, 249);
pub const SELECTED: Color = Color::from_rgb8(234, 242, 255);
pub const PANEL: Color = Color::from_rgb8(221, 218, 228);
pub const READER: Color = Color::from_rgb8(255, 255, 255);

fn surface(theme: &Theme, color: Color) -> container::Style {
    container::Style {
        background: active(theme).then_some(color.into()),
        ..Default::default()
    }
}

pub fn sidebar(theme: &Theme) -> container::Style {
    let mut style = surface(theme, PANEL);
    if active(theme) {
        let wash = iced::gradient::Linear::new(iced::Radians(std::f32::consts::PI))
            .add_stop(0.0, PANEL)
            .add_stop(0.55, Color::from_rgb8(234, 223, 224))
            .add_stop(1.0, Color::from_rgb8(246, 221, 215));
        style.background = Some(wash.into());
    }
    style
}

pub fn reader(theme: &Theme) -> container::Style {
    surface(theme, READER)
}

pub fn conversation(theme: &Theme) -> container::Style {
    surface(theme, Color::from_rgb8(248, 249, 251))
}

pub fn compose(theme: &Theme, status: iced::widget::button::Status) -> iced::widget::button::Style {
    let mut style = super::ButtonClass::Primary.style()(theme, status);
    if active(theme) {
        style.background = Some(
            match status {
                iced::widget::button::Status::Hovered => INK,
                _ => Color::from_rgb8(62, 61, 72),
            }
            .into(),
        );
        style.text_color = Color::WHITE;
    }
    style
}

pub fn initials(color: Color) -> (Color, Color) {
    (
        super::color::mix(Color::WHITE, color, 0.14),
        super::color::mix(SEED.text, color, 0.32),
    )
}

pub fn feature(theme: &Theme) -> container::Style {
    library_card(theme, Color::from_rgb8(235, 240, 247))
}

fn library_card(theme: &Theme, light: Color) -> container::Style {
    let (fill, edge) = if theme.palette().is_dark {
        let background = theme.palette().background;
        (background.weaker.color, background.stronger.color)
    } else {
        (light, LINE)
    };
    container::Style {
        background: Some(fill.into()),
        border: iced::border::rounded(crate::ui::layout::RADIUS_MESSAGE)
            .width(1)
            .color(edge),
        ..Default::default()
    }
}

pub fn rail(theme: &Theme) -> container::Style {
    sidebar(theme)
}
pub fn line(theme: &Theme) -> container::Style {
    if theme.palette().is_dark {
        container::background(theme.palette().background.weak.color)
    } else {
        surface(theme, LINE)
    }
}
pub fn chip(theme: &Theme) -> container::Style {
    container::Style {
        border: iced::border::rounded(crate::ui::layout::SPACE_MD),
        ..surface(theme, Color::from_rgb8(232, 235, 239))
    }
}
pub fn tile(theme: &Theme) -> container::Style {
    library_card(theme, Color::WHITE)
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
    fn both_colors_keep_the_tabbed_workspace_and_legible_controls() {
        for appearance in [theme::light_theme(), theme::dark_theme()] {
            assert!(workspace(&appearance));
            let background = appearance.palette().background;
            assert_ne!(background.base.color, background.strong.color);
        }
        let black = theme::dark_theme();
        assert_ne!(tile(&black).background, Some(Color::WHITE.into()));
        assert_ne!(
            feature(&black).background,
            feature(&theme::light_theme()).background
        );
    }

    #[test]
    fn black_appearance_uses_a_black_window_and_keeps_white_mail_optional() {
        use crate::ui::settings::types::EmailBodyBackground;
        let black = theme::dark_theme();
        assert_eq!(black.palette().background.base.color, Color::BLACK);
        assert!(black.palette().is_dark);
        let previous = theme::EMAIL_BODY_BG_PREF.get();
        theme::set_email_body_background(EmailBodyBackground::Auto);
        let body = theme::email_body_appearance(&black);
        assert!(body.dark);
        assert_eq!(body.background, [0; 3]);
        theme::set_email_body_background(EmailBodyBackground::AlwaysWhite);
        assert!(!theme::email_body_appearance(&black).dark);
        theme::set_email_body_background(previous);
    }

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
        let card = style(ContainerClass::MessageCard);
        assert_eq!(card.border.color, LINE);
        assert_eq!(card.border.width, 0.);
        assert_ne!(conversation(&light).background, card.background);
        assert!(card.shadow.blur_radius > 0. && card.shadow.offset.y > 0.);
        assert!(card.shadow.color.a > 0. && card.shadow.color.a < 0.2);
        assert!(conversation(&theme::dark_theme()).background.is_none());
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
