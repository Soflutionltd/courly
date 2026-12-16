//! Main-window chrome in the Outlook layout: the brand-colored title bar
//! with the search field and the vertical app rail. The command ribbon
//! lives in [`crate::ui::toolbar`].

use iced::widget::{Space, column, container, mouse_area, row};
use iced::{Alignment, Element, Length, Padding};

use crate::app::AppMode;
use crate::icon;
use crate::message::Message;
use crate::ui::layout::{
    APP_RAIL_WIDTH, PANE_GAP, SPACE_XXS, TITLE_BAR_HEIGHT, TITLE_SEARCH_MAX_WIDTH,
    TRAFFIC_LIGHTS_INSET,
};
use crate::ui::theme;
use crate::ui::widgets;

/// Empty title bar space that moves the window when pressed and zooms it
/// on a double click, since the system title bar is transparent and
/// covered by this one.
pub(super) fn drag_area<'a>(width: Length) -> Element<'a, Message> {
    mouse_area(container(Space::new()).width(width).height(Length::Fill))
        .on_press(Message::DragMainWindow)
        .on_double_click(Message::ToggleMaximizeMainWindow)
        .into()
}

/// `trailing` sits at the right end of the bar: the update pill.
pub fn title_bar<'a>(
    search: Element<'a, Message>,
    trailing: Option<Element<'a, Message>>,
) -> Element<'a, Message> {
    let left_inset = if cfg!(target_os = "macos") {
        TRAFFIC_LIGHTS_INSET
    } else {
        PANE_GAP
    };
    let search_slot = container(search)
        .width(Length::FillPortion(2).max(TITLE_SEARCH_MAX_WIDTH))
        .align_y(Alignment::Center);

    // The pill takes the right end of the space after the search, so the
    // search stays centered and the rest of that space still moves the
    // window.
    let right: Element<'a, Message> = match trailing {
        Some(trailing) => container(
            row![
                drag_area(Length::Fill),
                trailing,
                drag_area(Length::Fixed(PANE_GAP)),
            ]
            .height(Length::Fill)
            .align_y(Alignment::Center),
        )
        .width(Length::FillPortion(1))
        .height(Length::Fill)
        .into(),
        None => drag_area(Length::FillPortion(1)),
    };

    container(
        row![
            drag_area(Length::Fixed(left_inset)),
            drag_area(Length::FillPortion(1)),
            search_slot,
            right,
        ]
        .height(Length::Fill)
        .align_y(Alignment::Center),
    )
    .height(TITLE_BAR_HEIGHT)
    .width(Length::Fill)
    .padding(Padding::from([SPACE_XXS, 0.0]))
    .style(theme::ContainerClass::TitleBar.style())
    .into()
}

pub fn app_rail<'a>(
    mode: AppMode,
    settings_open: bool,
    commitments_open: bool,
) -> Element<'a, Message> {
    let in_mail = mode == AppMode::Mail && !settings_open;
    let in_calendar = mode == AppMode::Calendar && !settings_open;
    container(
        column![
            widgets::rail_button(icon::mail(), in_mail, Message::SetAppMode(AppMode::Mail)),
            widgets::rail_button(
                icon::calendar(),
                in_calendar,
                Message::SetAppMode(AppMode::Calendar)
            ),
            widgets::rail_button(icon::check(), commitments_open, Message::OpenCommitments),
            iced::widget::tooltip(
                widgets::rail_button(
                    icon::puzzle(),
                    false,
                    Message::SidePanel(crate::ui::side_panel::SidePanelMessage::Manage)
                ),
                iced::widget::text(rust_i18n::t!("ext.library")).size(crate::ui::layout::TEXT_MD),
                iced::widget::tooltip::Position::Right,
            )
            .style(theme::ContainerClass::SelectMenu.style()),
            Space::new().height(Length::Fill),
            widgets::rail_button(icon::settings(), settings_open, Message::ToggleSettings),
        ]
        .spacing(SPACE_XXS)
        .align_x(Alignment::Center),
    )
    .width(APP_RAIL_WIDTH)
    .height(Length::Fill)
    .padding(Padding::from([PANE_GAP, 0.0]))
    .align_x(Alignment::Center)
    .into()
}
