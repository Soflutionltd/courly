//! The panel right of the mail view. It shows one module at a time and
//! opens or closes only when the user asks: no window size folds it.

pub mod daily;
pub mod extensions;
pub mod library;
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
    pub library_tab: bool,
    pub calendar_tab: bool,
    pub reading_tabs: Vec<iced::window::Id>,
    pub active_reader: Option<iced::window::Id>,
    pub tab_menu: bool,
    pub library_open: bool,
    pub catalog_view: library::Browser,
    pub workspace: Option<String>,
    pub studio: crate::studio::Studio,
    pub(crate) previous_widths: Option<(f32, f32)>,
    pub(crate) slide: crate::ui::motion::Motion<()>,
    pub open: bool,
    pub module: Module,
    pub my_day: my_day::MyDay,
    pub templates: templates::Templates,
}

impl SidePanel {
    pub fn new(open: bool, module: Module) -> Self {
        Self {
            dragging: None,
            library_tab: false,
            calendar_tab: false,
            reading_tabs: Vec::new(),
            active_reader: None,
            tab_menu: false,
            library_open: false,
            catalog_view: Default::default(),
            workspace: None,
            studio: Default::default(),
            previous_widths: None,
            slide: Default::default(),
            open,
            module,
            my_day: my_day::MyDay::new(jiff::Zoned::now().date()),
            templates: templates::Templates::default(),
        }
    }

    /// Remember the real widths before the clamp. When reversing mid-slide
    /// the destination is exactly the previous starting point.
    pub(crate) fn toggle_widths(&mut self, open: bool, current: (f32, f32)) -> (f32, f32) {
        if open == self.open {
            return current;
        }
        let previous = self.previous_widths.replace(current);
        if open {
            current
        } else {
            previous.unwrap_or(current)
        }
    }

    pub(crate) fn set_open(&mut self, open: bool) {
        if self.open != open {
            self.slide.start((), open);
            self.open = open;
        }
    }

    pub(crate) fn remove_reader(&mut self, id: iced::window::Id) -> bool {
        let Some(index) = self.reading_tabs.iter().position(|tab| *tab == id) else {
            return false;
        };
        self.reading_tabs.remove(index);
        if self.active_reader == Some(id) {
            self.active_reader = self
                .reading_tabs
                .get(index)
                .or_else(|| self.reading_tabs.last())
                .copied();
        }
        true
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
    Browse(library::Event),
    ToggleTabs,
    DismissTabs,
    SelectReader(iced::window::Id),
    CloseReader(iced::window::Id),
    SelectDraft(iced::window::Id),
    CloseDraft(iced::window::Id),
    CloseCalendar,
    CloseLibrary,
    CloseEditor,
    NewMail,
    Inbox,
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

pub struct Sources<'a> {
    pub calendars: Vec<my_day::AccountCalendars<'a>>,
    pub subscriptions: &'a [crate::ui::settings::Subscription],
    pub focus: &'a crate::ui::sidebar::focus::Focus,
}

pub fn view<'a>(
    registry: &'a extensions::Registry,
    panel: &'a SidePanel,
    compose_visible: bool,
    active: Option<&str>,
    week_start: Weekday,
    sources: Sources<'a>,
    accounts: &[(&'a str, &'a str)],
) -> Element<'a, Message> {
    let mut tabs = row![].spacing(SPACE_XXS).align_y(Alignment::Center);
    for module in registry.tabs() {
        let active = panel.workspace.is_none() && module == panel.module;
        let caption = match module {
            Module::MyDay => rust_i18n::t!("daily.title"),
            Module::Templates => rust_i18n::t!("ext.name"),
        };
        let cell = container(
            text(caption)
                .size(TEXT_MD)
                .font(crate::font::text_semibold())
                .wrapping(text::Wrapping::None)
                .ellipsis(text::Ellipsis::End),
        )
        .center_x(Length::Fill)
        .padding([SPACE_XS, SPACE_XXS])
        .style(move |theme| {
            if active {
                if crate::ui::theme::azur::active(theme) {
                    crate::ui::theme::azur::tile(theme)
                } else {
                    crate::ui::theme::ContainerClass::Base.style()(theme)
                }
            } else {
                Default::default()
            }
        });
        tabs = tabs.push(
            iced::widget::mouse_area(cell)
                .interaction(iced::mouse::Interaction::Pointer)
                .on_press(panel_message(SidePanelMessage::Drag(Some(module))))
                .on_enter(panel_message(SidePanelMessage::Move(module)))
                .on_release(panel_message(SidePanelMessage::Show(module))),
        );
    }
    let manage = panel_message(SidePanelMessage::Manage);
    let heading: Element<'_, Message> = match panel
        .workspace
        .as_ref()
        .and_then(|id| registry.packages.get(id))
    {
        Some(pkg) => text(&pkg.current.manifest.name)
            .size(TEXT_TITLE)
            .font(crate::font::text_bold())
            .into(),
        None => {
            let caption = match panel.module {
                Module::MyDay => rust_i18n::t!("daily.title"),
                Module::Templates => rust_i18n::t!("ext.name"),
            };
            let mark: Element<'_, Message> =
                if panel.module == Module::Templates && registry.enabled() {
                    crate::ui::theme::azur::templates(AVATAR_THREAD_CARD_COMPACT)
                } else {
                    panel.module.icon().size(ICON_RAIL).into()
                };
            row![
                mark,
                text(caption)
                    .size(TEXT_TITLE)
                    .font(crate::font::text_bold())
            ]
            .spacing(SPACE_XS)
            .align_y(Alignment::Center)
            .into()
        }
    };
    let header = container(
        column![
            row![
                heading,
                Space::new().width(Length::Fill),
                widgets::nav_icon_button(icon::plus(), false, manage.clone()),
                widgets::nav_icon_button(icon::x(), false, panel_message(SidePanelMessage::Close))
            ]
            .align_y(Alignment::Center),
            container(tabs)
                .padding(SPACE_XXXS)
                .width(Length::Fill)
                .style(crate::ui::theme::azur::chip)
        ]
        .spacing(SPACE_SM),
    )
    .padding(PAD_SIDE_PANEL);

    let body = if let Some(page) = panel.my_day.daily.page {
        daily::page(
            &panel.my_day.daily,
            page,
            sources.subscriptions,
            sources.focus,
        )
        .map(daily::message)
    } else if let Some(id) = &panel.workspace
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
            Module::MyDay => my_day::view(&panel.my_day, week_start, sources.calendars)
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
    if panel.my_day.daily.page.is_none()
        && panel.shows_templates()
        && registry.enabled()
        && compose_visible
    {
        content = content.push(widgets::divider());
        for (label, copy) in [
            (rust_i18n::t!("ext.advanced"), false),
            (rust_i18n::t!("ext.copy"), true),
        ] {
            content = content.push(
                button(text(label).size(TEXT_MD))
                    .style(crate::ui::theme::ButtonClass::Action.style())
                    .padding(PAD_NAV_ITEM)
                    .width(Length::Fill)
                    .on_press(crate::studio::message(crate::studio::Event::Compose(copy))),
            );
        }
    }
    crate::ui::pane_card::pane_card(
        container(content)
            .width(Length::Fill)
            .height(Length::Fill)
            .style(crate::ui::theme::azur::reader),
    )
}

#[test]
fn reversing_a_clamped_panel_restores_the_original_columns() {
    let mut panel = SidePanel::new(false, Module::MyDay);
    let initial = (260., 468.);
    let clamped = (220., 350.);
    assert_eq!(panel.toggle_widths(true, initial), initial);
    panel.open = true;
    assert_eq!(panel.toggle_widths(true, clamped), clamped);
    assert_eq!(panel.toggle_widths(false, clamped), initial);
    assert_eq!(panel.previous_widths, Some(clamped));
    panel.previous_widths = None;
    assert_eq!(panel.toggle_widths(false, clamped), clamped);
}

#[test]
fn closing_readers_never_takes_focus_from_a_draft_or_closes_another_window() {
    let mut panel = SidePanel::new(false, Module::MyDay);
    let [first, middle, last, draft] = std::array::from_fn(|_| iced::window::Id::unique());
    panel.reading_tabs = vec![first, middle, last];
    assert!(!panel.remove_reader(draft));
    assert!(panel.remove_reader(first));
    assert_eq!(panel.active_reader, None);
    panel.active_reader = Some(middle);
    assert!(panel.remove_reader(middle));
    assert_eq!(panel.active_reader, Some(last));
    assert!(!panel.remove_reader(middle));
    assert!(panel.remove_reader(last));
    assert_eq!(panel.active_reader, None);
}
