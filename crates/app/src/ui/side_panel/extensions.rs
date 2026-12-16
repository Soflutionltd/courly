//! Installed packages and the verified catalog shown in Settings.
//! Installation grants access to the named surfaces, never to arbitrary code.
use super::Module;
use crate::ui::{layout::*, settings::SettingsMessage, theme};
use iced::widget::{Space, button, column, container, row, text, toggler};
use iced::{Alignment, Element, Length};
use rust_i18n::t;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    #[default]
    Absent,
    Disabled,
    Enabled,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Registry {
    pub packages: crate::extension_store::Packages,
    pub templates: Status,
    pub migrate: bool,
    pub calendar: bool,
    pub pinned: bool,
    pub compose: bool,
    pub assistants: bool,
    pub templates_first: bool,
    pub width: f32,
    pub favorites: Vec<String>,
    pub recent: Vec<String>,
}
impl Default for Registry {
    fn default() -> Self {
        Self {
            templates: Status::Absent,
            migrate: false,
            packages: Default::default(),
            calendar: true,
            pinned: true,
            compose: true,
            assistants: false,
            templates_first: false,
            width: SIDE_PANEL_WIDTH,
            favorites: vec![],
            recent: vec![],
        }
    }
}
#[derive(Clone, Copy, Debug)]
pub enum Change {
    Install,
    Uninstall,
    Assistants(bool),
    Enable(bool),
    Pin(bool),
    Compose(bool),
    Calendar(bool),
    Swap,
}
impl Registry {
    pub fn shortcut_label(&self, id: &str) -> Option<String> {
        let local = self.packages.get(id)?;
        if !local.enabled || local.current.manifest.id != id {
            return None;
        }
        if id == crate::extension_store::TEMPLATES {
            return self.enabled().then(|| t!("ext.name").into_owned());
        }
        Some(local.current.manifest.name.clone())
    }

    pub fn enabled(&self) -> bool {
        self.templates == Status::Enabled
    }
    pub fn tabs(&self) -> impl Iterator<Item = Module> + '_ {
        let mut order = Module::ALL;
        if self.templates_first {
            order.reverse();
        }
        order.into_iter().filter(|module| match module {
            Module::MyDay => self.calendar,
            Module::Templates => self.enabled() && self.pinned,
        })
    }
    pub fn resolve(&self, current: Module) -> Module {
        if self.tabs().any(|m| m == current) {
            current
        } else {
            self.tabs().next().unwrap_or_default()
        }
    }
    pub fn apply(&mut self, change: Change) {
        if let Change::Enable(enabled) = change
            && let Some(pkg) = self.packages.get_mut(crate::extension_store::TEMPLATES)
        {
            pkg.enabled = enabled;
        }
        match change {
            Change::Install => {
                self.templates = Status::Enabled;
                self.pinned = true;
                self.compose = true;
            }
            Change::Uninstall => {
                self.packages.remove(crate::extension_store::TEMPLATES);
                self.templates = Status::Absent;
                self.migrate = false;
                self.assistants = false;
            }
            Change::Assistants(allow) => self.assistants = allow,
            Change::Enable(on) if self.templates != Status::Absent => {
                self.templates = if on {
                    Status::Enabled
                } else {
                    Status::Disabled
                }
            }
            Change::Enable(_) => {}
            Change::Calendar(on) => self.calendar = on,
            Change::Compose(on) => self.compose = on,
            Change::Pin(on) => self.pinned = on,
            Change::Swap => self.templates_first = !self.templates_first,
        }
    }
    pub fn favorite(&mut self, id: String) {
        if self.favorites.contains(&id) {
            self.favorites.retain(|v| v != &id);
        } else {
            self.favorites.push(id);
        }
    }
    pub fn used(&mut self, id: String) {
        self.recent.retain(|v| v != &id);
        self.recent.insert(0, id);
        self.recent.truncate(8);
    }
}
pub fn library(
    settings_state: &crate::ui::settings::Settings,
    azur: bool,
    composing: bool,
) -> Element<'_, crate::Message> {
    use crate::{Message, icon, ui::widgets};
    use iced::widget::scrollable;
    let back = if composing {
        t!("ext.back_editor")
    } else {
        t!("ext.back_mail")
    };
    let header = row![
        button(
            row![icon::arrow_left(), text(back).size(TEXT_MD)]
                .spacing(SPACE_XS)
                .align_y(Alignment::Center)
        )
        .on_press(Message::SidePanel(super::SidePanelMessage::BackToMail))
        .style(
            if azur {
                theme::ButtonClass::Primary
            } else {
                theme::ButtonClass::Nav { active: true }
            }
            .style()
        )
        .padding(PAD_BUTTON),
        Space::new().width(Length::Fill),
    ]
    .padding(PAD_PANEL_HEADER);
    let catalog = catalog_content(
        settings_state,
        if azur {
            Surface::Azur
        } else {
            Surface::Library
        },
    )
    .map(Message::Settings);
    let list = if azur {
        column![
            text(t!("ext.library"))
                .font(crate::font::text_semibold())
                .size(TEXT_LIBRARY_HEADING),
            catalog,
        ]
    } else {
        column![
            row![
                icon::puzzle().size(ICON_RAIL),
                text(t!("ext.library"))
                    .font(crate::font::text_semibold())
                    .size(TEXT_HEADING)
            ]
            .spacing(SPACE_XS)
            .align_y(Alignment::Center),
            container(catalog)
                .padding(SPACE_LG)
                .style(theme::ContainerClass::SettingsSection.style()),
        ]
    }
    .spacing(SPACE_LG)
    .padding(PAD_SETTINGS_CONTENT);
    let page = scrollable(
        container(container(list).width(Length::Fill.max(if azur {
            LIBRARY_WIDTH
        } else {
            SETTINGS_CONTENT_MAX_WIDTH
        })))
        .center_x(Length::Fill),
    )
    .height(Length::Fill);
    container(column![
        crate::ui::chrome::title_bar(crate::ui::chrome::drag_area(Length::Fill), None),
        header,
        widgets::divider(),
        page,
    ])
    .width(Length::Fill)
    .height(Length::Fill)
    .style(
        if azur {
            theme::ContainerClass::Base
        } else {
            theme::ContainerClass::Content
        }
        .style(),
    )
    .into()
}

pub fn settings(settings: &crate::ui::settings::Settings) -> Element<'_, SettingsMessage> {
    column![
        text(t!("ext.title"))
            .size(TEXT_LG)
            .font(crate::font::text_semibold()),
        catalog_content(settings, Surface::Settings),
    ]
    .spacing(SPACE_MD)
    .into()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Surface {
    Settings,
    Library,
    Azur,
}

fn catalog_content(
    settings: &crate::ui::settings::Settings,
    surface: Surface,
) -> Element<'_, SettingsMessage> {
    use crate::extension_store::{Action, TEMPLATES};
    let market = &settings.marketplace;
    let action = |label: String, action: Action| {
        button(text(label).size(TEXT_MD))
            .padding(PAD_BUTTON)
            .on_press_maybe((!market.busy).then_some(SettingsMessage::Market(action)))
    };
    let state = &settings.extensions;
    let toggle =
        |label: std::borrow::Cow<'static, str>, value: bool, change: fn(bool) -> Change| {
            row![
                text(label).size(TEXT_LG),
                Space::new().width(Length::Fill),
                toggler(value).on_toggle(move |v| SettingsMessage::Extension(change(v)))
            ]
            .align_y(Alignment::Center)
        };
    let azur = surface == Surface::Azur;
    let mut title = if azur {
        row![
            container(crate::icon::layout_template().size(ICON_HERO))
                .center(SPACE_XXL)
                .style(theme::azur::extension_icon),
            column![
                text(t!("ext.name"))
                    .size(TEXT_HEADING)
                    .font(crate::font::text_semibold()),
                text(t!("ext.description"))
                    .size(TEXT_LG)
                    .style(theme::TextClass::Muted.style()),
            ]
            .spacing(SPACE_XXS)
            .width(Length::Fill),
        ]
    } else {
        row![
            crate::icon::layout_template()
                .size(ICON_RAIL)
                .style(theme::TextClass::Accent.style()),
            text(t!("ext.name"))
                .size(TEXT_TITLE)
                .font(crate::font::text_semibold()),
            Space::new().width(Length::Fill),
        ]
    }
    .spacing(if azur { SPACE_MD } else { SPACE_XS })
    .align_y(Alignment::Center);
    if surface != Surface::Settings && state.enabled() {
        title = title.push(
            action(
                t!("ext.open").into_owned(),
                Action::Launch(TEMPLATES.into()),
            )
            .style(theme::ButtonClass::Primary.style()),
        );
    }
    let install = || {
        action(
            t!("ext.install").into_owned(),
            Action::Install(TEMPLATES.into()),
        )
        .style(theme::ButtonClass::Primary.style())
    };
    if azur && state.templates == Status::Absent {
        title = title.push(install());
    }
    let version = text(if let Some(p) = state.packages.get(TEMPLATES) {
        t!("ext.version", version = p.current.manifest.version.as_str()).into_owned()
    } else if state.migrate {
        t!("ext.migrate").into_owned()
    } else {
        t!("ext.download").into_owned()
    })
    .size(TEXT_SM);
    let permissions = text(t!("ext.permissions")).size(TEXT_SM);
    let mut list = if azur {
        column![
            container(column![title, version, permissions].spacing(SPACE_SM))
                .width(Length::Fill)
                .padding(SPACE_LG)
                .style(theme::azur::feature),
        ]
    } else {
        column![
            title,
            text(t!("ext.description")).size(TEXT_LG),
            permissions,
            version
        ]
    }
    .spacing(SPACE_SM)
    .width(Length::Fill);
    if settings.extension_save_failed {
        list = list.push(text(t!("ext.save_failed")));
    }
    if state.templates == Status::Absent {
        if !azur {
            list = list.push(install());
        }
    } else {
        list = list.push(toggle(t!("ext.enabled"), state.enabled(), Change::Enable));
        if state.enabled() {
            list = list
                .push(toggle(t!("ext.pin"), state.pinned, Change::Pin))
                .push(toggle(
                    t!("ext.assistants"),
                    state.assistants,
                    Change::Assistants,
                ))
                .push(toggle(t!("ext.compose"), state.compose, Change::Compose));
            if state.pinned && state.calendar {
                list = list.push(
                    button(
                        text(if state.templates_first {
                            t!("ext.last")
                        } else {
                            t!("ext.first")
                        })
                        .size(TEXT_MD),
                    )
                    .padding(PAD_BUTTON)
                    .style(theme::ButtonClass::Nav { active: true }.style())
                    .on_press(SettingsMessage::Extension(Change::Swap)),
                );
            }
        }
        list = list.push(
            button(text(t!("ext.uninstall")).size(TEXT_MD))
                .style(theme::ButtonClass::Action.style())
                .padding(PAD_BUTTON)
                .on_press(SettingsMessage::Extension(Change::Uninstall)),
        );
    }
    if state.migrate {
        list = list.push(
            button(text(t!("ext.cancel_migration")))
                .on_press(SettingsMessage::Extension(Change::Uninstall)),
        );
    }
    for (id, local) in state
        .packages
        .iter()
        .filter(|(id, _)| id.as_str() != TEMPLATES)
    {
        let meta = &local.current.manifest;
        let key = id.clone();
        list = list
            .push(crate::ui::widgets::divider())
            .push(text(format!(
                "{} · {} · v{}",
                meta.name, meta.publisher, meta.version
            )))
            .push(row![
                text(t!("ext.active")),
                Space::new().width(Length::Fill),
                toggler(local.enabled)
                    .on_toggle(move |on| SettingsMessage::Market(Action::Toggle(key.clone(), on)))
            ]);
        if local.enabled {
            list = list.push(action(
                t!("ext.open").into_owned(),
                Action::Launch(id.clone()),
            ));
        }
        list = list.push(action(
            t!("ext.remove").into_owned(),
            Action::Remove(id.clone()),
        ));
    }
    list = list
        .push(crate::ui::widgets::divider())
        .push(toggle(t!("ext.calendar"), state.calendar, Change::Calendar))
        .push(crate::ui::widgets::divider())
        .push(action(
            if market.busy {
                t!("ext.checking")
            } else {
                t!("ext.check")
            }
            .into_owned(),
            Action::Check,
        ));
    if let Some(note) = &market.note {
        list = list.push(text(note).size(TEXT_SM));
    }
    if let Some(catalog) = &market.catalog {
        let results: Vec<_> = catalog
            .entries
            .iter()
            .filter(|e| e.manifest.id != TEMPLATES && !state.packages.contains_key(&e.manifest.id))
            .collect();
        if !results.is_empty() {
            let page = market.page.min((results.len() - 1) / 20);
            for entry in results.iter().skip(page * 20).take(20) {
                let meta = &entry.manifest;
                list = list
                    .push(crate::ui::widgets::divider())
                    .push(text(format!(
                        "{} · {} · v{}",
                        meta.name, meta.publisher, meta.version
                    )))
                    .push(text(if rust_i18n::locale().starts_with("fr") {
                        &meta.description_fr
                    } else {
                        &meta.description
                    }))
                    .push(text(t!("ext.isolated")).size(TEXT_SM))
                    .push(action(
                        t!("ext.add").into_owned(),
                        Action::Install(meta.id.clone()),
                    ));
            }
            if page > 0 {
                list = list.push(action(
                    t!("ext.previous").into_owned(),
                    Action::Page(page - 1),
                ));
            }
            if (page + 1) * 20 < results.len() {
                list = list.push(action(t!("ext.next").into_owned(), Action::Page(page + 1)));
            }
        }
    }
    list.into()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn opt_in_and_preserve_preferences() {
        let mut r = Registry::default();
        assert_eq!(r.tabs().collect::<Vec<_>>(), [Module::MyDay]);
        r.apply(Change::Install);
        r.favorite("one".into());
        r.used("one".into());
        r.apply(Change::Swap);
        assert_eq!(r.tabs().next(), Some(Module::Templates));
        r.apply(Change::Calendar(false));
        r.apply(Change::Enable(false));
        assert_eq!(r.tabs().count(), 0);
        r.apply(Change::Uninstall);
        r.apply(Change::Enable(true));
        assert!(!r.enabled());
        r.apply(Change::Install);
        let back: Registry =
            serde_json::from_str(&serde_json::to_string(&r).expect("valid fixture"))
                .expect("valid fixture");
        assert_eq!(back.favorites, ["one"]);
        assert_eq!(back.resolve(Module::MyDay), Module::Templates);
    }
}
