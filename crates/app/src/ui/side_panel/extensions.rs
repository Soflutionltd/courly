//! Offline catalog. Only modules shipped in Courly's signed bundle can run.
//! Installation grants access to the named surfaces, never to arbitrary code.
use super::Module;
use crate::ui::{layout::*, settings::SettingsMessage, theme};
use iced::widget::{Space, button, column, row, text, toggler};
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
    pub templates: Status,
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
        match change {
            Change::Install => {
                self.templates = Status::Enabled;
                self.pinned = true;
                self.compose = true;
            }
            Change::Uninstall => {
                self.templates = Status::Absent;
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
pub fn settings(settings: &crate::ui::settings::Settings) -> Element<'_, SettingsMessage> {
    let state = &settings.extensions;
    let toggle =
        |label: std::borrow::Cow<'static, str>, value: bool, change: fn(bool) -> Change| {
            row![
                text(label),
                Space::new().width(Length::Fill),
                toggler(value).on_toggle(move |v| SettingsMessage::Extension(change(v)))
            ]
            .align_y(Alignment::Center)
        };
    let mut list = column![
        text(t!("ext.title"))
            .size(TEXT_LG)
            .font(crate::font::text_semibold()),
        toggle(t!("ext.calendar"), state.calendar, Change::Calendar),
        crate::ui::widgets::divider(),
        text(t!("ext.name"))
            .size(TEXT_LG)
            .font(crate::font::text_semibold()),
        text(t!("ext.description")),
        text(t!("ext.permissions")).size(TEXT_SM),
        text(t!("ext.version", version = env!("TEMPLATES_VERSION"))).size(TEXT_SM)
    ]
    .spacing(SPACE_MD)
    .width(Length::Fill);
    if settings.extension_save_failed {
        list = list.push(text(t!("ext.save_failed")));
    }
    if state.templates == Status::Absent {
        list = list.push(
            button(text(t!("ext.install")))
                .style(theme::ButtonClass::Primary.style())
                .on_press(SettingsMessage::Extension(Change::Install)),
        );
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
                    button(text(if state.templates_first {
                        t!("ext.last")
                    } else {
                        t!("ext.first")
                    }))
                    .on_press(SettingsMessage::Extension(Change::Swap)),
                );
            }
        }
        list = list.push(
            button(text(t!("ext.uninstall")))
                .on_press(SettingsMessage::Extension(Change::Uninstall)),
        );
    }
    list.push(
        button(text(settings.update_check_note.clone().unwrap_or_else(
            || t!("settings.reference.check_for_updates").into_owned(),
        )))
        .on_press(SettingsMessage::CheckForUpdates),
    )
    .into()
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
