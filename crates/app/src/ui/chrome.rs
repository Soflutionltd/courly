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
    rail(mode, settings_open, commitments_open, false, false)
}
pub fn rail<'a>(
    mode: AppMode,
    settings_open: bool,
    commitments_open: bool,
    library: bool,
    azur: bool,
) -> Element<'a, Message> {
    let in_mail = mode == AppMode::Mail && !settings_open && !library;
    let in_calendar = mode == AppMode::Calendar && !settings_open && !library;
    let mail = Message::SetAppMode(AppMode::Mail);
    let envelope = if azur {
        use crate::ui::layout::{ICON_RAIL, RAIL_BUTTON_SIZE};
        use iced::widget::{button, svg};
        let glyph = svg(svg::Handle::from_memory(
            include_bytes!("../../../../assets/azur/mail.svg").as_slice(),
        ))
        .width(ICON_RAIL)
        .height(ICON_RAIL)
        .style(move |_, _| svg::Style {
            color: Some(if in_mail {
                theme::azur::LINK
            } else {
                theme::azur::SUBTLE
            }),
        });
        button(container(glyph).center(RAIL_BUTTON_SIZE))
            .padding(0)
            .style(theme::ButtonClass::Nav { active: in_mail }.style())
            .on_press(mail)
            .into()
    } else {
        widgets::rail_button(icon::mail(), in_mail, mail)
    };
    container(
        column![
            envelope,
            widgets::rail_button(
                icon::calendar(),
                in_calendar,
                Message::SetAppMode(AppMode::Calendar)
            ),
            widgets::rail_button(icon::check(), commitments_open, Message::OpenCommitments),
            iced::widget::tooltip(
                widgets::rail_button(
                    icon::puzzle(),
                    library,
                    Message::SidePanel(crate::ui::side_panel::SidePanelMessage::Manage)
                ),
                iced::widget::text(rust_i18n::t!("ext.library")).size(crate::ui::layout::TEXT_MD),
                iced::widget::tooltip::Position::Right,
            )
            .style(theme::ContainerClass::SelectMenu.style()),
            Space::new().height(Length::Fill),
            widgets::rail_button(icon::settings(), settings_open, Message::ToggleSettings),
        ]
        .spacing(if azur {
            crate::ui::layout::SPACE_MD
        } else {
            SPACE_XXS
        })
        .align_x(Alignment::Center),
    )
    .style(theme::azur::rail)
    .width(if azur {
        crate::ui::layout::AZUR_RAIL
    } else {
        APP_RAIL_WIDTH
    })
    .height(Length::Fill)
    .padding(Padding::from([
        if azur {
            crate::ui::layout::SPACE_SM
        } else {
            PANE_GAP
        },
        0.0,
    ]))
    .align_x(Alignment::Center)
    .into()
}

pub fn workspace_bar<'a>(
    mode: AppMode,
    library: bool,
    mailbox: (&'a str, bool),
    studio: Option<(bool, &'a str)>,
    search: Element<'a, Message>,
    account: Option<&str>,
    trailing: Option<Element<'a, Message>>,
) -> Element<'a, Message> {
    use crate::ui::{layout::*, side_panel::SidePanelMessage as Panel};
    use iced::widget::{button, responsive, text};
    use rust_i18n::t;
    let (folder, composing) = mailbox;
    let tabs = responsive(move |size| -> Element<Message> {
        let compact = size.width < AZUR_TABS;
        let mut group = row![].align_y(Alignment::Center).spacing(SPACE_XXS);
        let editing = studio.is_some_and(|(active, _)| active);
        let mut tabs = Vec::new();
        let mail = !editing && !library && mode == AppMode::Mail;
        let inbox = t!("main.folder.inbox");
        let other_folder = !folder.is_empty() && folder != inbox.as_ref() && !composing;
        tabs.push((
            icon::inbox(),
            inbox,
            mail && !composing && !other_folder,
            Message::SidePanel(Panel::Inbox),
            None,
        ));
        if composing || other_folder {
            tabs.push((
                icon::mail(),
                if composing {
                    t!("azur.draft")
                } else {
                    std::borrow::Cow::Borrowed(folder)
                },
                mail,
                Message::SetAppMode(AppMode::Mail),
                Some(Message::SidePanel(if composing {
                    Panel::CloseEditor
                } else {
                    Panel::Inbox
                })),
            ));
        }
        if library {
            tabs.push((
                icon::puzzle(),
                t!("ext.title"),
                !editing,
                Message::SidePanel(Panel::Manage),
                Some(Message::SidePanel(Panel::BackToMail)),
            ));
        } else if mode == AppMode::Calendar {
            tabs.push((
                icon::calendar(),
                t!("main.menu_bar.calendar"),
                !editing,
                Message::SetAppMode(AppMode::Calendar),
                Some(Message::SidePanel(Panel::BackToMail)),
            ));
        }
        if let Some((active, title)) = studio {
            use crate::studio::{Event, message};
            tabs.push((
                icon::layout_template(),
                std::borrow::Cow::Borrowed(title),
                active,
                message(Event::Resume),
                Some(message(Event::CloseTab)),
            ));
        }
        for (glyph, label, active, event, close) in tabs {
            let mut face = row![glyph.size(ICON_XL).style(if active {
                theme::TextClass::Accent.style()
            } else {
                theme::TextClass::Muted.style()
            })]
            .align_y(Alignment::Center)
            .spacing(SPACE_XS);
            if !compact || active && size.width > AZUR_ACTIVE_TAB_MIN {
                face = face.push(
                    container(
                        text(label)
                            .font(crate::font::text_semibold())
                            .size(TEXT_LG)
                            .wrapping(text::Wrapping::None)
                            .ellipsis(text::Ellipsis::End),
                    )
                    .width(Length::Shrink.max(if size.width < 310. {
                        68
                    } else {
                        AZUR_TAB_LABEL
                    }))
                    .clip(true),
                );
            }
            let mut tab = row![
                button(face)
                    .on_press(event)
                    .padding([SPACE_XS, SPACE_SM])
                    .style(theme::ButtonClass::BareTransparent.style())
            ]
            .align_y(Alignment::Center);
            if let Some(close) = close {
                tab = tab.push(widgets::nav_icon_button(icon::x(), false, close));
            }
            group = group.push(container(tab).style(move |_| {
                if active {
                    container::Style {
                        background: Some(theme::azur::SELECTED.into()),
                        border: iced::border::rounded(RADIUS_LG),
                        ..Default::default()
                    }
                } else {
                    Default::default()
                }
            }));
        }
        group
            .push(widgets::nav_icon_button(
                icon::plus(),
                false,
                Message::SidePanel(Panel::NewMail),
            ))
            .push(drag_area(Length::Fill))
            .height(Length::Fill)
            .into()
    })
    .width(Length::Fill)
    .height(Length::Fill);
    let profile = account.map(|name| {
        button(widgets::avatar_circle(name, AVATAR_THREAD_CARD))
            .padding(0)
            .on_press(Message::ToggleSettings)
            .style(theme::ButtonClass::BareTransparent.style())
    });
    let left = row![
        drag_area(Length::Fixed(if cfg!(target_os = "macos") {
            TRAFFIC_LIGHTS_INSET
        } else {
            SPACE_SM
        })),
        tabs,
        drag_area(Length::Fixed(SPACE_SM)),
    ]
    .width(Length::FillPortion(3))
    .height(Length::Fill);
    let right = row![drag_area(Length::Fixed(SPACE_SM))]
        .extend(trailing)
        .push(Space::new().width(SPACE_XS))
        .extend(profile.map(Element::from))
        .push(drag_area(Length::Fixed(SPACE_MD)))
        .height(Length::Fill)
        .align_y(Alignment::Center);
    let bar = row![
        left,
        container(search).width(Length::FillPortion(2).max(AZUR_SEARCH)),
        right.width(Length::Shrink)
    ]
    .height(Length::Fill)
    .align_y(Alignment::Center);
    container(bar)
        .height(AZUR_HEADER)
        .width(Length::Fill)
        .style(theme::ContainerClass::TitleBar.style())
        .into()
}

pub fn folders<'a>(
    switcher: Element<'a, Message>,
    content: Element<'a, Message>,
    query: &'a str,
) -> Element<'a, Message> {
    use crate::ui::{layout::*, sidebar::SidebarMessage};
    use iced::widget::{button, text, text_input};
    use rust_i18n::t;
    let new = button(
        container(
            row![
                icon::pencil().size(ICON_XL),
                text(t!("main.ribbon.new_mail"))
                    .size(TEXT_LG)
                    .font(crate::font::text_semibold())
            ]
            .spacing(SPACE_XS)
            .align_y(Alignment::Center),
        )
        .center(Length::Fill),
    )
    .style(theme::azur::compose)
    .on_press(Message::Compose)
    .height(AZUR_BAR_BUTTON)
    .width(Length::Fill);
    let input = text_input(t!("azur.find_folder"), query)
        .on_input(|value| Message::Sidebar(SidebarMessage::FilterFolders(value)))
        .size(TEXT_MD)
        .padding(PAD_INPUT)
        .style(theme::TextInputClass::TitleSearch.style());
    let mut field =
        row![icon::search().size(ICON_LG).style(text::secondary), input].align_y(Alignment::Center);
    if !query.is_empty() {
        field = field.push(widgets::nav_icon_button(
            icon::x(),
            false,
            Message::Sidebar(SidebarMessage::FilterFolders(String::new())),
        ));
    }
    let head = container(
        column![
            new,
            switcher,
            (!query.is_empty()).then(|| container(field)
                .padding([0., SPACE_XS])
                .style(theme::ContainerClass::TitleSearchField.style()))
        ]
        .spacing(SPACE_SM),
    )
    .padding([AZUR_SECTION, SPACE_MD]);
    container(column![head, content].height(Length::Fill))
        .style(theme::azur::sidebar)
        .into()
}
