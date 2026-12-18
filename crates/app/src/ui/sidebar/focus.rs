use super::{Sidebar, SidebarMessage};
use crate::ui::{layout::*, theme};
use iced::widget::{button, checkbox, column, row, scrollable, text};
use iced::{Alignment, Element, Length};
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

pub(super) fn control(sidebar: &Sidebar) -> Element<'_, SidebarMessage> {
    let focus = &sidebar.focus;
    let label = match focus.active {
        None => t!("focus.title"),
        Some(Profile::Work) => t!("focus.work"),
        Some(Profile::Personal) => t!("focus.personal"),
    };
    let mut content = column![
        button(
            row![crate::icon::filter().size(14), text(label).size(13)]
                .spacing(SPACE_XS)
                .align_y(Alignment::Center)
        )
        .width(Length::Fill)
        .on_press(SidebarMessage::ToggleFocus)
        .style(
            theme::ButtonClass::Chip {
                active: focus.active()
            }
            .style()
        )
    ]
    .spacing(SPACE_XXS);
    if sidebar.focus_open {
        let mut options = column![].spacing(SPACE_XXS);
        for (profile, caption) in [
            (None, t!("focus.all")),
            (Some(Profile::Work), t!("focus.work")),
            (Some(Profile::Personal), t!("focus.personal")),
        ] {
            options = options.push(
                button(text(caption).size(13))
                    .width(Length::Fill)
                    .style(
                        theme::ButtonClass::Chip {
                            active: profile == focus.active,
                        }
                        .style(),
                    )
                    .on_press(SidebarMessage::Focus(Change::Select(profile))),
            );
        }
        if let Some(profile) = focus.active {
            options = options.push(text(t!("focus.show")).size(12));
            for account in sidebar
                .accounts
                .iter()
                .filter(|account| !account.is_deleting)
            {
                options = options.push(
                    checkbox(focus.allows(&account.id))
                        .size(14)
                        .text_size(12)
                        .label(&account.email)
                        .on_toggle(move |show| {
                            SidebarMessage::Focus(Change::Show(profile, account.id.clone(), show))
                        }),
                );
            }
        }
        content = content.push(scrollable(options).height(if focus.active() { 184 } else { 100 }));
    }
    content.into()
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
