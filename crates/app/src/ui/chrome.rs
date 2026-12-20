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

pub fn rail<'a>(
    sidebar: &'a crate::ui::sidebar::Sidebar,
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
        .style(move |theme: &iced::Theme, _| svg::Style {
            color: Some(rail_glyph_color(theme, in_mail)),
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
            crate::ui::sidebar::focus::control(sidebar).map(Message::Sidebar),
            envelope,
            widgets::rail_button(
                icon::calendar(),
                in_calendar,
                Message::SetAppMode(AppMode::Calendar)
            ),
            widgets::rail_button(icon::check(), commitments_open, Message::OpenCommitments),
            iced::widget::tooltip(
                iced::widget::button(
                    container(extension_glyph(library, crate::ui::layout::ICON_RAIL))
                        .center(crate::ui::layout::RAIL_BUTTON_SIZE)
                )
                .padding(0)
                .style(theme::ButtonClass::Nav { active: library }.style())
                .on_press(Message::SidePanel(
                    crate::ui::side_panel::SidePanelMessage::Manage
                )),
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

fn rail_glyph_color(theme: &iced::Theme, active: bool) -> iced::Color {
    match (theme.palette().is_dark, active) {
        (true, true) => theme.palette().primary.base.color,
        (true, false) => theme.palette().background.base.text.scale_alpha(0.7),
        (false, true) => theme::azur::LINK,
        (false, false) => theme::azur::SUBTLE,
    }
}

fn extension_glyph<'a>(active: bool, size: f32) -> Element<'a, Message> {
    use iced::widget::svg;
    svg(svg::Handle::from_memory(
        include_bytes!("../../../../assets/azur/puzzle.svg").as_slice(),
    ))
    .width(size)
    .height(size)
    .style(move |theme: &iced::Theme, _| svg::Style {
        color: Some(rail_glyph_color(theme, active)),
    })
    .into()
}

#[derive(Default)]
pub struct WorkspaceTabs<'a> {
    pub readers: Vec<(iced::window::Id, &'a str)>,
    pub reader: Option<iced::window::Id>,
    pub drafts: Vec<(iced::window::Id, &'a str)>,
    pub current: Option<iced::window::Id>,
    pub library: bool,
    pub calendar: bool,
    pub menu: bool,
}

fn tab_style(theme: &iced::Theme, active: bool) -> container::Style {
    let palette = theme.palette();
    let (selected, label) = match (palette.is_dark, active) {
        (true, true) => (
            palette.background.strong.color,
            palette.background.strong.text,
        ),
        (true, false) => (palette.background.base.color, palette.background.base.text),
        (false, _) if active || theme::azur::active(theme) => {
            (theme::azur::SELECTED, theme::azur::INK)
        }
        _ => (palette.primary.base.color, palette.primary.base.text),
    };
    container::Style {
        background: active.then_some(selected.into()),
        text_color: Some(label),
        border: iced::border::rounded(crate::ui::layout::RADIUS_LG),
        ..Default::default()
    }
}

fn tab_capacity(width: f32) -> usize {
    use crate::ui::layout::*;
    (1..=u16::MAX)
        .take_while(|&slots| f32::from(slots) * AZUR_TAB_MIN + AZUR_BAR_BUTTON <= width)
        .count()
        .max(1)
}

#[test]
fn tabs_stop_before_search_and_grow_with_window() {
    assert_eq!(tab_capacity(20.), 1);
    assert_eq!(tab_capacity(255.), 2);
    assert!(tab_capacity(1300.) > tab_capacity(700.));
}

pub fn workspace_bar<'a>(
    mode: AppMode,
    library: bool,
    mailbox: (&'a str, WorkspaceTabs<'a>),
    studio: Option<(bool, &'a str)>,
    search: Element<'a, Message>,
    account: Option<&str>,
    trailing: Option<Element<'a, Message>>,
) -> Element<'a, Message> {
    use crate::ui::{layout::*, side_panel::SidePanelMessage as Panel};
    use iced::widget::{button, responsive, text};
    use rust_i18n::t;
    let (folder, workspace) = mailbox;
    let composing = workspace.current.is_some();
    let tabs = responsive(move |size| -> Element<Message> {
        let capacity = tab_capacity(size.width);
        let mut group = row![].align_y(Alignment::Center).spacing(SPACE_XXS);
        let editing = studio.is_some_and(|(active, _)| active);
        let mut tabs = Vec::new();
        let mail_visible = !editing && !library && mode == AppMode::Mail;
        let mail = mail_visible && workspace.reader.is_none();
        let inbox = t!("main.folder.inbox");
        // The fixed tab owns the current folder and its selected message.
        let current_folder = if folder.is_empty() || folder == inbox.as_ref() {
            inbox
        } else {
            std::borrow::Cow::Borrowed(folder)
        };
        tabs.push((
            icon::inbox(),
            current_folder,
            mail && !composing,
            Message::SidePanel(Panel::Mailbox),
            None,
        ));
        for (index, &(id, subject)) in workspace.drafts.iter().enumerate() {
            let name = if subject.trim().is_empty() {
                std::borrow::Cow::Owned(format!("{} {}", t!("azur.draft"), index + 1))
            } else {
                std::borrow::Cow::Borrowed(subject)
            };
            tabs.push((
                icon::pencil(),
                name,
                mail && workspace.current == Some(id),
                Message::SidePanel(Panel::SelectDraft(id)),
                Some(Message::SidePanel(Panel::CloseDraft(id))),
            ));
        }
        for &(id, subject) in &workspace.readers {
            let name = if subject.trim().is_empty() {
                t!("main.no_subject")
            } else {
                std::borrow::Cow::Borrowed(subject)
            };
            tabs.push((
                icon::mail(),
                name,
                mail_visible && workspace.reader == Some(id),
                Message::SidePanel(Panel::SelectReader(id)),
                Some(Message::SidePanel(Panel::CloseReader(id))),
            ));
        }
        if workspace.library || library {
            tabs.push((
                icon::puzzle(),
                t!("ext.title"),
                library && !editing,
                Message::SidePanel(Panel::Manage),
                Some(Message::SidePanel(Panel::CloseLibrary)),
            ));
        }
        if workspace.calendar || mode == AppMode::Calendar {
            tabs.push((
                icon::calendar(),
                t!("main.menu_bar.calendar"),
                mode == AppMode::Calendar && !editing && !library,
                Message::SetAppMode(AppMode::Calendar),
                Some(Message::SidePanel(Panel::CloseCalendar)),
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
        let room = tabs.len() < capacity;
        let mut menu = crate::ui::anchored_overlay::anchored_overlay(widgets::nav_icon_button(
            icon::plus(),
            workspace.menu,
            Message::SidePanel(Panel::ToggleTabs),
        ));
        if workspace.menu {
            let mut items = column![].spacing(SPACE_XXS);
            for (name, action, enabled) in [
                (
                    t!("main.link_menu.new_message"),
                    Message::SidePanel(Panel::NewMail),
                    room,
                ),
                (
                    t!("ext.title"),
                    Message::SidePanel(Panel::Manage),
                    room || workspace.library || library,
                ),
                (
                    t!("main.menu_bar.calendar"),
                    Message::SetAppMode(AppMode::Calendar),
                    room || workspace.calendar || mode == AppMode::Calendar,
                ),
            ] {
                items = items.push(
                    button(text(name).size(TEXT_LG))
                        .width(Length::Fill)
                        .padding(PAD_BUTTON)
                        .style(theme::ButtonClass::Action.style())
                        .on_press_maybe(enabled.then_some(action)),
                );
            }
            if !room {
                items = items.push(
                    text(t!("main.tabs.full"))
                        .size(TEXT_MD)
                        .style(text::secondary),
                );
            }
            items = items.push(widgets::divider());
            for (_, name, active, event, _) in &tabs {
                if matches!(
                    event,
                    Message::SidePanel(Panel::Manage) | Message::SetAppMode(AppMode::Calendar)
                ) {
                    continue;
                }
                items = items.push(
                    button(
                        text(name.to_string())
                            .size(TEXT_LG)
                            .wrapping(text::Wrapping::None)
                            .ellipsis(text::Ellipsis::End),
                    )
                    .width(Length::Fill)
                    .padding(PAD_BUTTON)
                    .style(theme::ButtonClass::Nav { active: *active }.style())
                    .on_press(event.clone()),
                );
            }
            menu = menu
                .popup(
                    container(iced::widget::scrollable(items).height(Length::Shrink.max(380)))
                        .padding(SPACE_XS)
                        .style(theme::ContainerClass::SelectMenu.style()),
                )
                .popup_width(245.)
                .on_dismiss(Message::SidePanel(Panel::DismissTabs));
        }
        let count = tabs.len().min(capacity);
        let slot = ((size.width - AZUR_BAR_BUTTON) / count as f32 - SPACE_XXS)
            .clamp(0., AZUR_TAB_LABEL as f32 + 58.);
        let selected = tabs.iter().position(|tab| tab.2).unwrap_or(0);
        for (index, (glyph, label, active, event, close)) in tabs.into_iter().enumerate() {
            if index != 0
                && (index >= count || index == count - 1 && selected >= count)
                && !(active && count > 1)
            {
                continue;
            }
            let symbol: Element<'_, Message> =
                if matches!(&event, Message::SidePanel(Panel::Manage)) {
                    extension_glyph(active, ICON_XL)
                } else {
                    glyph
                        .size(ICON_XL)
                        .style(if active {
                            theme::TextClass::Accent.style()
                        } else {
                            theme::TextClass::Muted.style()
                        })
                        .into()
                };
            let mut face = row![symbol].align_y(Alignment::Center).spacing(SPACE_XS);
            if slot > 85. {
                face = face.push(
                    container(
                        text(label)
                            .font(crate::font::text_semibold())
                            .style(move |theme| text::Style {
                                color: tab_style(theme, active).text_color,
                            })
                            .size(TEXT_LG)
                            .wrapping(text::Wrapping::None)
                            .ellipsis(text::Ellipsis::End),
                    )
                    .width(Length::Fill)
                    .clip(true),
                );
            }
            let mut tab = row![
                button(face)
                    .width(Length::Fill)
                    .on_press(event)
                    .padding([SPACE_XS, SPACE_SM])
                    .style(theme::ButtonClass::BareTransparent.style())
            ]
            .align_y(Alignment::Center);
            if let Some(close) = close {
                tab = tab.push(widgets::nav_icon_button(icon::x(), false, close));
            }
            group = group.push(
                container(tab)
                    .width(slot)
                    .clip(true)
                    .style(move |theme| tab_style(theme, active)),
            );
        }
        group
            .push(menu)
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
                    .wrapping(text::Wrapping::None)
                    .ellipsis(text::Ellipsis::End)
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
