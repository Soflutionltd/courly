#![allow(dead_code)]

use iced::widget::{Space, button, column, container, row, rule, text};
use iced::{Alignment, Element, Length};

use crate::icon;
use crate::ui::layout::{
    ICON_XS, PAD_COLLAPSIBLE_HEADER, PAD_SECTION_HEADER, PAD_STAT_ROW, SECTION_BREAK_THICKNESS,
    SPACE_SM, SPACE_XS, SPACE_XXS, TEXT_MD, TEXT_SM, TEXT_TITLE, TEXT_XS,
};
use crate::ui::theme;

pub fn leading_slot<'a, M: 'a>(content: impl Into<Element<'a, M>>, size: f32) -> Element<'a, M> {
    container(content)
        .width(Length::Fixed(size))
        .height(Length::Fixed(size))
        .center(Length::Shrink)
        .into()
}

pub fn count_badge<'a, M: 'a>(count: i64) -> Element<'a, M> {
    if count == 0 {
        return Space::new().width(0).height(0).into();
    }
    container(
        text(count.to_string())
            .size(TEXT_SM)
            .font(crate::font::text_semibold())
            .style(|theme| {
                if theme::azur::active(theme) {
                    text::Style {
                        color: Some(theme::azur::INK),
                    }
                } else {
                    theme::TextClass::Accent.style()(theme)
                }
            }),
    )
    .padding([crate::ui::layout::SPACE_XXXS, SPACE_XS])
    .style(theme::azur::chip)
    .into()
}

/// Mail columns keep the full drag target but meet without a stroke, even on hover.
pub(crate) fn pane_separator<'a, M: 'a>(
    divider: crate::app::Divider,
    highlighted: bool,
) -> Element<'a, M> {
    let content: Element<'a, M> = if divider == crate::app::Divider::Extensions {
        let stroke = if highlighted {
            theme::RuleClass::ResizeHandle
        } else {
            theme::RuleClass::Subtle
        };
        rule::vertical(crate::ui::layout::SEPARATOR_STROKE)
            .style(stroke.style())
            .into()
    } else {
        Space::new().into()
    };
    container(content)
        // Centering an odd stroke in an even hit area blurs it across two pixels at 1x.
        .padding(iced::Padding {
            left: ((crate::app::DIVIDER_WIDTH - crate::ui::layout::SEPARATOR_STROKE) / 2.0).floor(),
            ..Default::default()
        })
        .width(crate::app::DIVIDER_WIDTH)
        .height(Length::Fill)
        .style(move |palette| {
            if !theme::azur::active(palette) {
                theme::ContainerClass::Canvas.style()(palette)
            } else if divider == crate::app::Divider::ThreadList {
                theme::azur::reader(palette)
            } else {
                theme::azur::rail(palette)
            }
        })
        .into()
}

pub fn divider<'a, M: 'a>() -> Element<'a, M> {
    rule::horizontal(1)
        .style(theme::RuleClass::Divider.style())
        .into()
}

/// The line between two sections of the sidebar (folders, smart folders,
/// categories), with room above and under it so the sections read apart.
pub fn section_break<'a, M: 'a>() -> Element<'a, M> {
    column![
        Space::new().height(SPACE_SM),
        rule::horizontal(SECTION_BREAK_THICKNESS).style(theme::RuleClass::Divider.style()),
        Space::new().height(SPACE_XS),
    ]
    .into()
}

pub fn collapsible_section<'a, M: Clone + 'a>(
    title: impl text::IntoFragment<'a>,
    expanded: bool,
    on_toggle: M,
    children: Vec<Element<'a, M>>,
) -> Element<'a, M> {
    collapsible_section_with_header(title, expanded, on_toggle, |header| header, children)
}

/// A collapsible section whose header row goes through `header` first: a
/// section can give its title its own right-click menu, anchored to the
/// title rather than to the whole section.
pub fn collapsible_section_with_header<'a, M: Clone + 'a>(
    title: impl text::IntoFragment<'a>,
    expanded: bool,
    on_toggle: M,
    header: impl FnOnce(Element<'a, M>) -> Element<'a, M>,
    children: Vec<Element<'a, M>>,
) -> Element<'a, M> {
    let chevron = if expanded {
        icon::chevron_down()
    } else {
        icon::chevron_right()
    };

    let header_row = button(
        row![
            container(
                text(title)
                    .size(TEXT_XS)
                    .style(theme::TextClass::Tertiary.style())
            )
            .align_y(Alignment::Center),
            Space::new().width(Length::Fill),
            container(
                chevron
                    .size(ICON_XS)
                    .style(theme::TextClass::Tertiary.style())
            )
            .align_y(Alignment::Center),
        ]
        .align_y(Alignment::Center),
    )
    .on_press(on_toggle)
    .padding(PAD_COLLAPSIBLE_HEADER)
    .style(theme::ButtonClass::Action.style())
    .width(Length::Fill);

    let mut col = column![header(header_row.into())].spacing(SPACE_XXS);

    if expanded {
        for child in children {
            col = col.push(child);
        }
    }

    col.into()
}

pub fn empty_placeholder<'a, M: 'a>(
    title: impl text::IntoFragment<'a>,
    subtitle: impl text::IntoFragment<'a>,
) -> Element<'a, M> {
    container(
        column![
            text(title)
                .size(TEXT_TITLE)
                .style(theme::TextClass::Tertiary.style()),
            text(subtitle)
                .size(TEXT_MD)
                .style(theme::TextClass::Tertiary.style()),
        ]
        .spacing(SPACE_XXS)
        .align_x(Alignment::Center),
    )
    .center_x(Length::Fill)
    .center_y(Length::Fill)
    .width(Length::Fill)
    .height(Length::Fill)
    .into()
}

pub fn section_header<'a, M: 'a>(label: &'a str) -> Element<'a, M> {
    container(
        text(label)
            .size(TEXT_XS)
            .style(theme::TextClass::Tertiary.style()),
    )
    .padding(PAD_SECTION_HEADER)
    .width(Length::Fill)
    .into()
}

pub fn stat_row<'a, M: 'a>(label: &'a str, value: &'a str) -> Element<'a, M> {
    container(
        row![
            text(label)
                .size(TEXT_SM)
                .style(theme::TextClass::Tertiary.style()),
            Space::new().width(Length::Fill),
            text(value).size(TEXT_SM).style(text::secondary),
        ]
        .align_y(Alignment::Center),
    )
    .padding(PAD_STAT_ROW)
    .width(Length::Fill)
    .into()
}
