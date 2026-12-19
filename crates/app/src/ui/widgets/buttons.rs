#![allow(dead_code)]

use iced::widget::{button, container, row, text};
use iced::{Alignment, Element, Length, Theme};
use rust_i18n::t;

use cmdk::{BindingTable, CommandContext, CommandId, CommandRegistry};

use crate::Message;
use crate::icon;
use crate::ui::layout::{
    ICON_LG, ICON_MD, ICON_RAIL, ICON_XL, PAD_BUTTON, PAD_DROPDOWN, PAD_ICON_BTN, RAIL_BUTTON_SIZE,
    SPACE_XS, SPACE_XXS, TEXT_LG, TEXT_SM,
};
use crate::ui::theme;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ActionState {
    #[default]
    Idle,
    Confirmed,
    Failed,
}

pub type FeedbackChange = (std::time::Instant, ActionState);

/// An old clipboard response or timer must never change a newer button.
#[derive(Clone, Debug, Default)]
pub(crate) struct ButtonFeedback<Key>(Option<(Key, FeedbackChange)>);

impl<Key: PartialEq> ButtonFeedback<Key> {
    pub fn state(&self, key: &Key) -> ActionState {
        self.0
            .as_ref()
            .filter(|(current, _)| current == key)
            .map_or(ActionState::Idle, |(_, (_, state))| *state)
    }

    fn timeout(started: std::time::Instant) -> iced::Task<FeedbackChange> {
        iced::Task::perform(
            async { tokio::time::sleep(std::time::Duration::from_secs(2)).await },
            move |()| (started, ActionState::Idle),
        )
    }

    pub fn confirm(&mut self, key: Key) -> iced::Task<FeedbackChange> {
        let started = std::time::Instant::now();
        self.0 = Some((key, (started, ActionState::Confirmed)));
        Self::timeout(started)
    }

    pub fn update(&mut self, (started, state): FeedbackChange) {
        if let Some((_, (stamp, current))) = &mut self.0
            && *stamp == started
        {
            if state == ActionState::Idle {
                self.0 = None;
            } else {
                *current = state;
            }
        }
    }

    pub fn copy_code(&mut self, key: Key, code: String) -> iced::Task<FeedbackChange> {
        let started = std::time::Instant::now();
        self.0 = Some((key, (started, ActionState::Idle)));
        iced::clipboard::write(code)
            .map(move |outcome| {
                (
                    started,
                    if outcome.is_ok() {
                        ActionState::Confirmed
                    } else {
                        ActionState::Failed
                    },
                )
            })
            .chain(Self::timeout(started))
    }
}

/// Build a toolbar button for a registered command.
///
/// Pulls label (including toggle resolution like Star/Unstar),
/// availability, and keybinding hint from the registry and
/// binding table. Unavailable commands render as disabled buttons
/// with muted text. Keybinding hints appear as tooltips.
pub fn command_button<'a>(
    id: CommandId,
    registry: &CommandRegistry,
    binding_table: &BindingTable,
    ctx: &CommandContext,
) -> Element<'a, Message> {
    let desc = registry.get(id);
    let (label, available) = desc.map_or(("???", false), |d| {
        (d.resolved_label(ctx), (d.is_available)(ctx))
    });
    let keybinding = binding_table.display_binding(id);

    let label_style: fn(&Theme) -> text::Style = if available {
        text::secondary
    } else {
        theme::TextClass::Tertiary.style()
    };

    let label_text = text(label).size(TEXT_SM).style(label_style);
    let mut btn = button(container(label_text).align_y(Alignment::Center))
        .padding(PAD_ICON_BTN)
        .style(theme::ButtonClass::Action.style());

    if available {
        btn = btn.on_press(Message::ExecuteCommand(id));
    }

    let _ = keybinding;
    btn.into()
}

pub(crate) fn action_label<'a>(
    ico: iced::widget::Text<'a>,
    label: &str,
    compact: bool,
) -> Element<'a, Message> {
    let icon = ico.size(ICON_MD);
    if compact {
        return icon.into();
    }
    row![
        icon,
        text(label.to_owned())
            .size(TEXT_SM)
            .wrapping(text::Wrapping::None)
    ]
    .spacing(SPACE_XXS)
    .align_y(Alignment::Center)
    .into()
}

pub(crate) fn action_hint<'a>(
    action: Element<'a, Message>,
    label: std::borrow::Cow<'static, str>,
    compact: bool,
) -> Element<'a, Message> {
    if !compact {
        return action;
    }
    iced::widget::tooltip(
        action,
        container(text(label).size(TEXT_SM))
            .padding(PAD_ICON_BTN)
            .style(theme::ContainerClass::MessageCard.style()),
        iced::widget::tooltip::Position::Bottom,
    )
    .into()
}

/// Build a toolbar button for a registered command, with an icon.
///
/// Same as [`command_button`] but prepends an icon glyph before the label.
pub fn command_icon_button<'a>(
    id: CommandId,
    ico: iced::widget::Text<'a>,
    registry: &CommandRegistry,
    binding_table: &BindingTable,
    ctx: &CommandContext,
    compact: bool,
) -> Element<'a, Message> {
    let desc = registry.get(id);
    let (label, available) = desc.map_or(("???", false), |d| {
        (d.resolved_label(ctx), (d.is_available)(ctx))
    });
    let keybinding = binding_table.display_binding(id);

    let label_style: fn(&Theme) -> text::Style = if available {
        text::secondary
    } else {
        theme::TextClass::Tertiary.style()
    };
    let label = crate::i18n::command(label);
    let content = action_label(ico.style(label_style), &label, compact);
    let mut btn = button(content)
        .padding(PAD_ICON_BTN)
        .style(theme::ButtonClass::Action.style());

    if available {
        btn = btn.on_press(Message::ExecuteCommand(id));
    }

    let _ = keybinding;
    action_hint(btn.into(), label, compact)
}

pub fn action_icon_button<'a, M: Clone + 'a>(
    ico: iced::widget::Text<'a>,
    label: &'a str,
    on_press: M,
) -> Element<'a, M> {
    button(
        row![
            container(ico.size(ICON_MD).style(text::secondary)).align_y(Alignment::Center),
            container(text(label).size(TEXT_SM).style(text::secondary)).align_y(Alignment::Center),
        ]
        .spacing(SPACE_XXS)
        .align_y(Alignment::Center),
    )
    .on_press(on_press)
    .padding(PAD_ICON_BTN)
    .style(theme::ButtonClass::Action.style())
    .into()
}

pub fn compose_button<'a, M: Clone + 'a>(on_press: M) -> Element<'a, M> {
    button(
        container(
            row![
                container(icon::pencil().size(ICON_LG).color(theme::ON_AVATAR))
                    .align_y(Alignment::Center),
                container(
                    text(t!("main.sidebar.compose"))
                        .size(TEXT_LG)
                        .color(theme::ON_AVATAR)
                )
                .align_y(Alignment::Center),
            ]
            .spacing(SPACE_XXS)
            .align_y(Alignment::Center),
        )
        .center_x(Length::Fill)
        .center_y(Length::Fill),
    )
    .on_press(on_press)
    .padding(PAD_BUTTON)
    .style(theme::ButtonClass::Primary.style())
    .width(Length::Fill)
    .into()
}

/// Filled brand-colored button with an icon and a label, sized to content
/// (the ribbon's "New mail").
pub fn primary_icon_button<'a, M: Clone + 'a>(
    ico: iced::widget::Text<'a>,
    label: impl text::IntoFragment<'a>,
    on_press: M,
) -> Element<'a, M> {
    button(
        row![
            container(ico.size(ICON_LG).color(theme::ON_AVATAR)).align_y(Alignment::Center),
            container(text(label).size(TEXT_LG).color(theme::ON_AVATAR)).align_y(Alignment::Center),
        ]
        .spacing(SPACE_XS)
        .align_y(Alignment::Center),
    )
    .on_press(on_press)
    .padding(PAD_BUTTON)
    .style(theme::ButtonClass::Primary.style())
    .into()
}

/// Square icon button for the vertical app rail (Mail, Calendar, Settings).
pub fn rail_button<'a, M: Clone + 'a>(
    ico: iced::widget::Text<'a>,
    active: bool,
    on_press: M,
) -> Element<'a, M> {
    let icon_style: fn(&Theme) -> text::Style = if active {
        theme::TextClass::Accent.style()
    } else {
        text::secondary
    };
    button(
        container(ico.size(ICON_RAIL).style(icon_style))
            .align_x(Alignment::Center)
            .align_y(Alignment::Center)
            .width(Length::Fill)
            .height(Length::Fill),
    )
    .on_press(on_press)
    .padding(0)
    .style(theme::ButtonClass::Nav { active }.style())
    .width(RAIL_BUTTON_SIZE)
    .height(RAIL_BUTTON_SIZE)
    .into()
}

/// Icon-only button; `active` marks the current choice among sibling
/// buttons.
pub fn nav_icon_button<'a, M: Clone + 'a>(
    ico: iced::widget::Text<'a>,
    active: bool,
    on_press: M,
) -> Element<'a, M> {
    let icon_style: fn(&Theme) -> text::Style = if active {
        theme::TextClass::Accent.style()
    } else {
        text::secondary
    };
    button(ico.size(ICON_XL).style(icon_style))
        .on_press(on_press)
        .padding(PAD_ICON_BTN)
        .style(theme::ButtonClass::Nav { active }.style())
        .into()
}

/// Icon-only "+" with the same vertical padding as the compose button,
/// so the two line up in a row.
pub fn add_button<'a, M: Clone + 'a>(on_press: M) -> Element<'a, M> {
    button(
        container(icon::plus().size(ICON_XL).style(text::primary))
            .align_x(Alignment::Center)
            .align_y(Alignment::Center),
    )
    .on_press(on_press)
    .padding(PAD_DROPDOWN)
    .style(theme::ButtonClass::Action.style())
    .into()
}

pub fn settings_button<'a, M: Clone + 'a>(on_press: M) -> Element<'a, M> {
    button(
        container(
            row![
                container(icon::settings().size(ICON_LG).style(text::primary))
                    .align_y(Alignment::Center),
                container(
                    text(t!("main.sidebar.settings"))
                        .size(TEXT_LG)
                        .style(text::primary)
                )
                .align_y(Alignment::Center),
            ]
            .spacing(SPACE_XXS)
            .align_y(Alignment::Center),
        )
        .center_x(Length::Fill),
    )
    .on_press(on_press)
    .style(theme::ButtonClass::Experiment { variant: 10 }.style())
    .padding(PAD_BUTTON)
    .width(Length::Fill)
    .into()
}

#[test]
fn feedback_follows_the_clicked_item_and_expires_only_for_the_latest_action() {
    let mut feedback = ButtonFeedback::default();
    let _copy = feedback.copy_code("first", "123456".to_owned());
    let (_, (first, _)) = feedback.0.expect("pending copy");
    assert_eq!(feedback.state(&"first"), ActionState::Idle);
    feedback.update((first, ActionState::Failed));
    assert_eq!(feedback.state(&"first"), ActionState::Failed);
    let _timer = feedback.confirm("second");
    let (_, (second, _)) = feedback.0.expect("new confirmation");
    feedback.update((first, ActionState::Idle));
    assert_eq!(feedback.state(&"first"), ActionState::Idle);
    assert_eq!(feedback.state(&"second"), ActionState::Confirmed);
    feedback.update((second, ActionState::Idle));
    assert_eq!(feedback.state(&"second"), ActionState::Idle);
}
