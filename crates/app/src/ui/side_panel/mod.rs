//! The panel right of the mail view. It shows one module at a time and
//! opens or closes only when the user asks: no window size folds it.

pub mod extensions;
pub mod my_day;
pub mod templates;

use iced::widget::{Space, button, column, container, row, scrollable, text};
use iced::{Alignment, Element, Length};
use jiff::civil::Weekday;
use serde::{Deserialize, Serialize};

use crate::Message;
use crate::icon;
use crate::ui::layout::*;
use crate::ui::widgets;

/// A module the panel can show.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Module {
    #[default]
    MyDay,
    Templates,
}

impl Module {
    pub const ALL: [Self; 2] = [Self::MyDay, Self::Templates];

    fn icon<'a>(self) -> iced::widget::Text<'a> {
        match self {
            Self::MyDay => icon::calendar(),
            Self::Templates => icon::layout_template(),
        }
    }
}

pub struct SidePanel {
    pub dragging: Option<Module>,
    pub library_open: bool,
    pub workspace: Option<String>,
    pub studio: crate::studio::Studio,
    pub open: bool,
    pub module: Module,
    pub my_day: my_day::MyDay,
    pub templates: templates::Templates,
}

impl SidePanel {
    pub fn new(open: bool, module: Module) -> Self {
        Self {
            dragging: None,
            library_open: false,
            workspace: None,
            studio: Default::default(),
            open,
            module,
            my_day: my_day::MyDay::new(jiff::Zoned::now().date()),
            templates: templates::Templates::default(),
        }
    }

    /// Whether the My Day agenda is on screen and needs fresh events.
    pub fn shows_my_day(&self) -> bool {
        self.open && self.workspace.is_none() && self.module == Module::MyDay
    }

    /// Whether the templates list is on screen and needs loading.
    pub fn shows_templates(&self) -> bool {
        self.open && self.workspace.is_none() && self.module == Module::Templates
    }
}

#[derive(Debug, Clone)]
pub enum SidePanelMessage {
    Manage,
    BackToMail,
    Drag(Option<Module>),
    Move(Module),
    Studio(crate::studio::Event),
    Toggle,
    Close,
    Show(Module),
    MyDay(my_day::MyDayMessage),
    Templates(templates::TemplatesMessage),
}

fn panel_message(message: SidePanelMessage) -> Message {
    Message::SidePanel(message)
}

pub fn view<'a>(
    registry: &'a extensions::Registry,
    panel: &'a SidePanel,
    compose_visible: bool,
    active: Option<&str>,
    week_start: Weekday,
    calendars: Vec<my_day::AccountCalendars<'a>>,
    accounts: &[(&'a str, &'a str)],
) -> Element<'a, Message> {
    let mut tabs = row![].spacing(SPACE_XXS).align_y(Alignment::Center);
    for module in registry.tabs() {
        let active = panel.workspace.is_none() && module == panel.module;
        let cell = iced::widget::container(module.icon().size(ICON_XL).style(if active {
            crate::ui::theme::TextClass::Accent.style()
        } else {
            text::secondary
        }))
        .padding(PAD_ICON_BTN);
        tabs = tabs.push(
            iced::widget::mouse_area(cell)
                .interaction(iced::mouse::Interaction::Pointer)
                .on_press(panel_message(SidePanelMessage::Drag(Some(module))))
                .on_enter(panel_message(SidePanelMessage::Move(module)))
                .on_release(panel_message(SidePanelMessage::Show(module))),
        );
    }
    let manage = panel_message(SidePanelMessage::Manage);
    let header = container(
        row![
            tabs,
            widgets::nav_icon_button(icon::plus(), false, manage.clone()),
            Space::new().width(Length::Fill),
            widgets::nav_icon_button(
                icon::panel_right_close(),
                false,
                panel_message(SidePanelMessage::Close),
            ),
        ]
        .align_y(Alignment::Center),
    )
    .padding(PAD_SIDE_PANEL);

    let body = if let Some(id) = &panel.workspace
        && let Some(local) = registry.packages.get(id).filter(|local| local.enabled)
    {
        let meta = &local.current.manifest;
        column![
            text(&meta.name)
                .size(TEXT_TITLE)
                .font(crate::font::text_semibold()),
            text(if rust_i18n::locale().starts_with("fr") {
                &meta.description_fr
            } else {
                &meta.description
            }),
            text(rust_i18n::t!("ext.isolated"))
                .size(TEXT_SM)
                .style(text::secondary),
            button(text(rust_i18n::t!("ext.open"))).on_press(Message::Settings(
                crate::ui::settings::SettingsMessage::Market(
                    crate::extension_store::Action::Launch(id.clone())
                )
            )),
        ]
        .padding(PAD_SIDE_PANEL)
        .spacing(SPACE_SM)
        .into()
    } else if registry.tabs().next().is_none()
        && !(panel.module == Module::Templates && registry.enabled())
    {
        button(text(rust_i18n::t!("ext.title")))
            .on_press(manage)
            .into()
    } else {
        match panel.module {
            Module::MyDay => my_day::view(&panel.my_day, week_start, calendars)
                .map(|message| panel_message(SidePanelMessage::MyDay(message))),
            Module::Templates => templates::view(&panel.templates, accounts, registry, active)
                .map(|message| panel_message(SidePanelMessage::Templates(message))),
        }
    };

    let mut content = column![
        header,
        widgets::divider(),
        scrollable(body)
            .spacing(SCROLLBAR_SPACING)
            .height(Length::Fill),
    ];
    if panel.shows_templates() && registry.enabled() && compose_visible {
        content = content.push(widgets::divider());
        for (label, copy) in [
            (rust_i18n::t!("ext.advanced"), false),
            (rust_i18n::t!("ext.copy"), true),
        ] {
            content = content.push(
                button(text(label).size(TEXT_SM))
                    .width(Length::Fill)
                    .on_press(crate::studio::message(crate::studio::Event::Compose(copy))),
            );
        }
    }
    crate::ui::pane_card::pane_card(
        container(content)
            .width(Length::Fill)
            .height(Length::Fill)
            .style(crate::ui::theme::azur::sidebar),
    )
}
