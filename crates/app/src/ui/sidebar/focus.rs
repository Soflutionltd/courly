use super::{Sidebar, SidebarMessage};
use crate::ui::{anchored_overlay::anchored_overlay, layout::*, theme, widgets};
use iced::widget::{button, checkbox, column, container, scrollable, text, tooltip};
use iced::{Element, Length, Vector};
use rust_i18n::t;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

#[derive(Debug, Copy, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Profile {
    Work,
    Personal,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct Focus {
    active: Option<Profile>,
    work_hidden: HashSet<String>,
    personal_hidden: HashSet<String>,
}

#[derive(Debug, Clone)]
pub enum Change {
    Select(Option<Profile>),
    Show(Profile, String, bool),
}

impl Focus {
    pub fn active(&self) -> bool {
        self.active.is_some()
    }

    pub fn allows(&self, id: &str) -> bool {
        match self.active {
            None => true,
            Some(Profile::Work) => !self.work_hidden.contains(id),
            Some(Profile::Personal) => !self.personal_hidden.contains(id),
        }
    }

    pub fn apply(&mut self, change: Change) {
        match change {
            Change::Select(profile) => self.active = profile,
            Change::Show(profile, id, visible) => {
                let hidden = match profile {
                    Profile::Work => &mut self.work_hidden,
                    Profile::Personal => &mut self.personal_hidden,
                };
                if visible {
                    hidden.remove(&id);
                } else {
                    hidden.insert(id);
                }
            }
        }
    }
}

pub(crate) fn control(sidebar: &Sidebar) -> Element<'_, SidebarMessage> {
    let focus = &sidebar.focus;
    let (glyph, label) = match focus.active {
        None => (crate::icon::globe(), t!("focus.title")),
        Some(Profile::Work) => (crate::icon::monitor(), t!("focus.work")),
        Some(Profile::Personal) => (crate::icon::user(), t!("focus.personal")),
    };
    let trigger = widgets::rail_button(
        glyph,
        sidebar.focus_open || focus.active(),
        SidebarMessage::ToggleFocus,
    );
    if !sidebar.focus_open {
        return tooltip(trigger, text(label).size(TEXT_MD), tooltip::Position::Right)
            .style(theme::ContainerClass::SelectMenu.style())
            .into();
    }

    let mut options = column![
        container(
            text(t!("focus.title"))
                .size(TEXT_LG)
                .font(crate::font::text_semibold())
        )
        .padding(PAD_ICON_BTN),
    ]
    .spacing(SPACE_XXS);
    for (profile, caption) in [
        (None, t!("focus.all")),
        (Some(Profile::Work), t!("focus.work")),
        (Some(Profile::Personal), t!("focus.personal")),
    ] {
        options = options.push(
            button(text(caption).size(TEXT_LG))
                .width(Length::Fill)
                .padding(PAD_ICON_BTN)
                .style(
                    theme::ButtonClass::Nav {
                        active: profile == focus.active,
                    }
                    .style(),
                )
                .on_press(SidebarMessage::Focus(Change::Select(profile))),
        );
    }
    if let Some(profile) = focus.active {
        let mut accounts = column![text(t!("focus.show")).size(TEXT_MD).style(text::secondary)]
            .spacing(SPACE_XS)
            .padding(PAD_ICON_BTN);
        for account in sidebar
            .accounts
            .iter()
            .filter(|account| !account.is_deleting)
        {
            accounts = accounts.push(
                checkbox(focus.allows(&account.id))
                    .size(ICON_XL)
                    .text_size(TEXT_MD)
                    .label(&account.email)
                    .on_toggle(move |show| {
                        SidebarMessage::Focus(Change::Show(profile, account.id.clone(), show))
                    }),
            );
        }
        options = options.push(widgets::divider()).push(accounts);
    }
    let menu = container(scrollable(options).height(Length::Shrink.max(AUTOCOMPLETE_MAX_HEIGHT)))
        .padding(SPACE_XS)
        .width(Length::Fill)
        .style(theme::ContainerClass::SelectMenu.style());
    anchored_overlay(trigger)
        .popup(menu)
        .popup_width(TOOLBAR_MENU_WIDTH)
        .anchor_offset(Vector::new(RAIL_BUTTON_SIZE + SPACE_XS, 0.0))
        .on_dismiss(SidebarMessage::ToggleFocus)
        .into()
}

#[test]
fn profiles_are_independent_and_survive_restart() {
    let mut focus = Focus::default();
    focus.apply(Change::Select(Some(Profile::Work)));
    focus.apply(Change::Show(Profile::Work, "home".into(), false));
    let mut restored: Focus =
        serde_json::from_str(&serde_json::to_string(&focus).expect("local test fixture"))
            .expect("local test fixture");
    assert!(!restored.allows("home"));
    assert!(restored.allows("office"));
    restored.apply(Change::Select(Some(Profile::Personal)));
    assert!(restored.allows("home"));
    restored.apply(Change::Select(None));
    assert!(restored.allows("home"));
}
