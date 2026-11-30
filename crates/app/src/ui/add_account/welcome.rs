//! The first screen of a first launch: what Courly does, and one button to
//! add the first mailbox.

use iced::widget::{Space, column, container, row, svg, text};
use iced::{Alignment, Element, Length};
use rust_i18n::t;

use crate::font;
use crate::icon;
use crate::ui::layout::*;

use super::state::{AddAccountMessage, AddAccountWizard};
use super::views::primary_button;

/// One thing Courly does, as a line of the welcome screen.
fn highlight<'a>(
    mark: iced::widget::Text<'a>,
    title: std::borrow::Cow<'a, str>,
    detail: std::borrow::Cow<'a, str>,
) -> Element<'a, AddAccountMessage> {
    row![
        // A fixed slot, so the texts align whatever the icon's own width.
        container(mark.size(ICON_XL).style(text::primary))
            .width(Length::Fixed(SPACE_LG))
            .align_x(Alignment::Center),
        column![
            text(title)
                .size(TEXT_LG)
                .style(text::base)
                .font(iced::Font {
                    weight: iced::font::Weight::Semibold,
                    ..font::text()
                }),
            text(detail).size(TEXT_MD).style(text::secondary),
        ]
        .spacing(SPACE_XXXS)
        .width(Length::Fill),
    ]
    .spacing(SPACE_SM)
    .align_y(Alignment::Start)
    .into()
}

impl AddAccountWizard {
    pub(super) fn view_welcome(&self) -> Element<'_, AddAccountMessage> {
        let logo = svg::Handle::from_memory(include_bytes!("../../../../../assets/icon.svg"));
        let highlights = column![
            highlight(
                icon::inbox(),
                t!("account_setup.welcome_all_title"),
                t!("account_setup.welcome_all_detail"),
            ),
            highlight(
                icon::shield(),
                t!("account_setup.welcome_safe_title"),
                t!("account_setup.welcome_safe_detail"),
            ),
            highlight(
                icon::lock(),
                t!("account_setup.welcome_code_title"),
                t!("account_setup.welcome_code_detail"),
            ),
            highlight(
                icon::check(),
                t!("account_setup.welcome_owed_title"),
                t!("account_setup.welcome_owed_detail"),
            ),
        ]
        .spacing(SPACE_MD)
        .width(Length::Fill);

        column![
            container(
                svg(logo)
                    .width(Length::Fixed(WELCOME_ICON_SIZE))
                    .height(Length::Fixed(WELCOME_ICON_SIZE))
                    .content_fit(iced::ContentFit::Contain),
            )
            .width(Length::Fixed(WELCOME_ICON_SIZE))
            .height(Length::Fixed(WELCOME_ICON_SIZE)),
            text(t!("account_setup.welcome_title"))
                .size(TEXT_HEADING)
                .style(text::base)
                .font(iced::Font {
                    weight: iced::font::Weight::Bold,
                    ..font::text()
                }),
            text(t!("account_setup.welcome_intro"))
                .size(TEXT_LG)
                .style(text::secondary)
                .align_x(Alignment::Center),
            Space::new().height(SPACE_XS),
            highlights,
            Space::new().height(SPACE_XS),
            primary_button(
                t!("account_setup.welcome_add_first"),
                AddAccountMessage::StartSetup,
            ),
        ]
        .spacing(SPACE_MD)
        .align_x(Alignment::Center)
        .width(Length::Fill)
        .into()
    }
}
