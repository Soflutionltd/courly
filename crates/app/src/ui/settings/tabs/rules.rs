//! Rules tab.
//!
//! The rules of each account in the order they run, and the editor sheet
//! that writes one: when (conditions, joined by all or any), unless
//! (exceptions), what (actions), and whether later rules still run. The
//! Service compiles and applies them to new inbox mail; see `sync::rules`.

use iced::widget::{Space, button, column, container, row, text, text_input};
use iced::{Alignment, Element, Length, Padding};
use rtsk::sync::rules::{Field, TextOp};
use rust_i18n::t;
use service_api::{RuleRow, RuleTarget};

use crate::icon;
use crate::ui::layout::*;
use crate::ui::settings::row_widgets::*;
use crate::ui::settings::types::*;
use crate::ui::theme;
use crate::ui::theme::RowPosition;
use crate::ui::widgets;

fn msg(message: RulesMsg) -> SettingsMessage {
    SettingsMessage::Rules(message)
}

pub(super) fn rules_tab(state: &Settings) -> Element<'_, SettingsMessage> {
    let rules = &state.rules;
    let mut col = column![]
        .spacing(SPACE_LG)
        .width(Length::Fill.max(SETTINGS_CONTENT_MAX_WIDTH));

    col = col.push(
        column![
            text(t!("settings.rules.title"))
                .size(TEXT_HEADING)
                .style(text::base)
                .font(crate::font::text_bold()),
            text(t!("settings.rules.description"))
                .size(TEXT_SM)
                .style(theme::TextClass::Tertiary.style()),
        ]
        .spacing(SPACE_XXS),
    );

    if let Some(ref error) = rules.error {
        col = col.push(
            text(t!("settings.rules.failed", error = error))
                .size(TEXT_SM)
                .style(text::danger),
        );
    }

    if !rules.loaded {
        col = col.push(
            text(t!("settings.rules.loading"))
                .size(TEXT_SM)
                .style(theme::TextClass::Tertiary.style()),
        );
        return col.into();
    }

    for account in &rules.accounts {
        let account_rules: Vec<&RuleRow> = rules
            .rules
            .iter()
            .filter(|row| row.account_id == account.id)
            .collect();
        if account_rules.is_empty() {
            continue;
        }
        let items: Vec<RowBuilder<'_>> = account_rules
            .into_iter()
            .map(|row| rule_row(row, rules.running.as_deref() == Some(row.id.as_str())))
            .collect();
        col = col.push(section(account.name.as_str(), items));
    }

    let add: RowBuilder<'_> = Box::new(add_rule_row);
    let empty = rules.rules.is_empty();
    col = col.push(if empty {
        section_with_subtitle(
            tr(t!("settings.rules.none")),
            tr(t!("settings.rules.none_description")),
            vec![add],
        )
    } else {
        section_untitled(vec![add])
    });

    col.into()
}

/// One rule: its name, whether it is on, and what it did. Click opens the
/// editor, where it is switched, moved, run or deleted.
fn rule_row(rule: &RuleRow, running: bool) -> RowBuilder<'_> {
    Box::new(move |position| {
        let state = if running {
            t!("settings.rules.running").into_owned()
        } else if !rule.is_enabled {
            t!("settings.rules.off").into_owned()
        } else if rule.hit_count > 0 {
            t!("settings.rules.hits", count = rule.hit_count).into_owned()
        } else {
            t!("settings.rules.on").into_owned()
        };
        let name_style: fn(&iced::Theme) -> text::Style = if rule.is_enabled {
            text::base
        } else {
            theme::TextClass::Tertiary.style()
        };
        let content = row![
            column![
                text(rule.name.as_str())
                    .size(TEXT_LG)
                    .style(name_style)
                    .wrapping(text::Wrapping::None),
                text(state)
                    .size(TEXT_SM)
                    .style(theme::TextClass::Tertiary.style()),
            ]
            .spacing(SPACE_XXXS)
            .width(Length::Fill),
            container(
                icon::chevron_right()
                    .size(ICON_SM)
                    .style(theme::TextClass::Tertiary.style()),
            )
            .align_y(Alignment::Center),
        ]
        .spacing(SPACE_SM)
        .align_y(Alignment::Center);
        button(
            container(content)
                .padding(PAD_SETTINGS_ROW)
                .width(Length::Fill),
        )
        .on_press(msg(RulesMsg::Open(Some(rule.id.clone()))))
        .padding(0)
        .style(settings_row_style(position))
        .width(Length::Fill)
        .into()
    })
}

fn add_rule_row<'a>(position: RowPosition) -> Element<'a, SettingsMessage> {
    plus_row(
        t!("settings.rules.new"),
        msg(RulesMsg::Open(None)),
        position,
    )
}

/// A centred "+ label" row, the way every list here adds an item.
fn plus_row<'a>(
    label: std::borrow::Cow<'static, str>,
    on_press: SettingsMessage,
    position: RowPosition,
) -> Element<'a, SettingsMessage> {
    button(
        container(
            row![
                icon::plus().size(ICON_MD).style(text::base),
                text(label)
                    .size(TEXT_LG)
                    .style(text::base)
                    .font(crate::font::text_bold()),
            ]
            .spacing(SPACE_XS)
            .align_y(Alignment::Center),
        )
        .center_x(Length::Fill)
        .align_y(Alignment::Center),
    )
    .on_press(on_press)
    .padding(Padding::ZERO)
    .style(settings_row_style(position))
    .width(Length::Fill)
    .height(SETTINGS_ROW_HEIGHT)
    .into()
}

// ── Editor sheet ───────────────────────────────────────────

pub(super) fn rule_editor_sheet(state: &Settings) -> Element<'_, SettingsMessage> {
    let Some(ref editor) = state.rule_editor else {
        return column![].into();
    };
    let rules = &state.rules;
    let is_new = editor.id.is_none();

    let mut col = column![]
        .spacing(SPACE_LG)
        .width(Length::Fill.max(SETTINGS_CONTENT_MAX_WIDTH));

    col = col.push(
        column![
            text(if is_new {
                t!("settings.rules.new_title")
            } else {
                t!("settings.rules.edit_title")
            })
            .size(TEXT_HEADING)
            .style(text::base)
            .font(crate::font::text_bold()),
            text(t!("settings.rules.editor_description"))
                .size(TEXT_SM)
                .style(theme::TextClass::Tertiary.style()),
        ]
        .spacing(SPACE_XXS),
    );

    // ── General ──
    col = col.push(section(
        tr(t!("settings.rules.general")),
        vec![
            name_row(editor),
            account_row(editor, rules, is_new),
            toggle_row(
                tr(t!("settings.rules.enabled")),
                tr(t!("settings.rules.enabled_description")),
                editor.is_enabled,
                |enabled| msg(RulesMsg::Enabled(enabled)),
            ),
        ],
    ));

    // ── Conditions ──
    let mut conditions: Vec<RowBuilder<'_>> = vec![match_row(editor)];
    for (index, draft) in editor.conditions.iter().enumerate() {
        conditions.push(condition_row(editor, false, index, draft));
    }
    conditions.push(Box::new(|position| {
        plus_row(
            t!("settings.rules.add_condition"),
            msg(RulesMsg::AddCondition { exception: false }),
            position,
        )
    }));
    col = col.push(section_with_subtitle(
        tr(t!("settings.rules.conditions")),
        tr(t!("settings.rules.conditions_description")),
        conditions,
    ));

    // ── Exceptions ──
    let mut exceptions: Vec<RowBuilder<'_>> = editor
        .exceptions
        .iter()
        .enumerate()
        .map(|(index, draft)| condition_row(editor, true, index, draft))
        .collect();
    exceptions.push(Box::new(|position| {
        plus_row(
            t!("settings.rules.add_exception"),
            msg(RulesMsg::AddCondition { exception: true }),
            position,
        )
    }));
    col = col.push(section_with_subtitle(
        tr(t!("settings.rules.exceptions")),
        tr(t!("settings.rules.exceptions_description")),
        exceptions,
    ));

    // ── Actions ──
    let mut actions: Vec<RowBuilder<'_>> = editor
        .actions
        .iter()
        .enumerate()
        .map(|(index, draft)| action_draft_row(editor, rules, index, draft))
        .collect();
    actions.push(Box::new(|position| {
        plus_row(
            t!("settings.rules.add_action"),
            msg(RulesMsg::AddAction),
            position,
        )
    }));
    actions.push(toggle_row(
        tr(t!("settings.rules.stop")),
        tr(t!("settings.rules.stop_description")),
        editor.stop_processing,
        |stop| msg(RulesMsg::Stop(stop)),
    ));
    col = col.push(section(tr(t!("settings.rules.actions")), actions));

    // ── Stored rule: run and order ──
    if let Some(ref rule_id) = editor.id {
        let running = rules.running.as_deref() == Some(rule_id.as_str());
        let mut items = vec![action_row(
            tr(t!("settings.rules.run_now")),
            Some(if running {
                tr(t!("settings.rules.running"))
            } else {
                tr(t!("settings.rules.run_now_description"))
            }),
            None,
            ActionKind::InApp,
            msg(RulesMsg::RunNow(rule_id.clone())),
        )];
        items.push(action_row(
            tr(t!("settings.rules.move_up")),
            None,
            Some(icon::arrow_up()),
            ActionKind::InApp,
            msg(RulesMsg::Move {
                rule_id: rule_id.clone(),
                up: true,
            }),
        ));
        items.push(action_row(
            tr(t!("settings.rules.move_down")),
            None,
            Some(icon::arrow_down()),
            ActionKind::InApp,
            msg(RulesMsg::Move {
                rule_id: rule_id.clone(),
                up: false,
            }),
        ));
        col = col.push(section_with_subtitle(
            tr(t!("settings.rules.run")),
            tr(t!("settings.rules.run_description")),
            items,
        ));
    }

    col = col.push(editor_buttons(editor));

    if let Some(ref error) = editor.error {
        col = col.push(text(error.as_str()).size(TEXT_SM).style(text::danger));
    }

    col.into()
}

fn name_row(editor: &RuleEditorState) -> RowBuilder<'_> {
    Box::new(move |_position| {
        container(
            column![
                text(t!("settings.rules.name"))
                    .size(TEXT_SM)
                    .style(theme::TextClass::Tertiary.style()),
                text_input(tr(t!("settings.rules.name_placeholder")), &editor.name)
                    .id("rule-name")
                    .on_input(|name| msg(RulesMsg::Name(name)))
                    .size(TEXT_LG)
                    .padding(0)
                    .style(theme::TextInputClass::Inline.style()),
            ]
            .spacing(SPACE_XXXS),
        )
        .padding(PAD_SETTINGS_ROW)
        .width(Length::Fill)
        .into()
    })
}

fn account_row<'a>(
    editor: &'a RuleEditorState,
    rules: &'a RulesState,
    is_new: bool,
) -> RowBuilder<'a> {
    let options: Vec<widgets::SelectOption<'a>> = rules
        .accounts
        .iter()
        .map(|account| widgets::SelectOption {
            value: account.id.clone(),
            label: account.name.as_str(),
            icon: None,
        })
        .collect();
    let dropdown = widgets::select_with_icons(
        options,
        Some(editor.account_id.as_str()),
        editor.menu == Some(RuleMenu::Account),
        // A rule's folders and labels belong to its account: it keeps it.
        is_new,
        tr(t!("settings.rules.choose_account")),
        msg(RulesMsg::ToggleMenu(RuleMenu::Account)),
        |account_id| msg(RulesMsg::Account(account_id)),
    );
    setting_row_with_description(
        tr(t!("settings.rules.account")),
        Some(tr(t!("settings.rules.account_description"))),
        dropdown,
        msg(RulesMsg::ToggleMenu(RuleMenu::Account)),
    )
}

fn match_row(editor: &RuleEditorState) -> RowBuilder<'_> {
    let all = tr(t!("settings.rules.match_all"));
    let any = tr(t!("settings.rules.match_any"));
    let selected = if editor.match_all { all } else { any };
    let open = editor.menu == Some(RuleMenu::Match);
    let toggle = msg(RulesMsg::ToggleMenu(RuleMenu::Match));
    let dropdown = widgets::select(&[all, any], selected, open, toggle.clone(), move |shown| {
        msg(RulesMsg::MatchAll(shown == all))
    });
    setting_row(tr(t!("settings.rules.match")), dropdown, toggle)
}

fn field_label(field: Field) -> &'static str {
    tr(match field {
        Field::From => t!("settings.rules.field_from"),
        Field::SenderDomain => t!("settings.rules.field_sender_domain"),
        Field::To => t!("settings.rules.field_to"),
        Field::Cc => t!("settings.rules.field_cc"),
        Field::ToOrCc => t!("settings.rules.field_to_or_cc"),
        Field::Subject => t!("settings.rules.field_subject"),
        Field::Body => t!("settings.rules.field_body"),
        Field::SubjectOrBody => t!("settings.rules.field_subject_or_body"),
        Field::HasAttachment => t!("settings.rules.field_has_attachment"),
        Field::IsMailingList => t!("settings.rules.field_mailing_list"),
        Field::IsMeetingInvite => t!("settings.rules.field_meeting_invite"),
        Field::OnlyToMe => t!("settings.rules.field_only_to_me"),
        Field::NotToMe => t!("settings.rules.field_not_to_me"),
        Field::SizeOver => t!("settings.rules.field_size_over"),
        Field::SizeUnder => t!("settings.rules.field_size_under"),
    })
}

fn op_label(op: TextOp) -> &'static str {
    tr(match op {
        TextOp::Contains => t!("settings.rules.op_contains"),
        TextOp::Is => t!("settings.rules.op_is"),
    })
}

fn choice_label(choice: ActionChoice) -> &'static str {
    tr(match choice {
        ActionChoice::Move => t!("settings.rules.action_move"),
        ActionChoice::Label => t!("settings.rules.action_label"),
        ActionChoice::Archive => t!("settings.rules.action_archive"),
        ActionChoice::Trash => t!("settings.rules.action_trash"),
        ActionChoice::MarkRead => t!("settings.rules.action_mark_read"),
        ActionChoice::Star => t!("settings.rules.action_star"),
        ActionChoice::Pin => t!("settings.rules.action_pin"),
        ActionChoice::Mute => t!("settings.rules.action_mute"),
        ActionChoice::Spam => t!("settings.rules.action_spam"),
    })
}

/// A remove button at the end of a draft row.
fn remove_button<'a>(on_press: SettingsMessage) -> Element<'a, SettingsMessage> {
    button(
        container(
            icon::x()
                .size(ICON_MD)
                .style(theme::TextClass::Tertiary.style()),
        )
        .align_x(Alignment::Center)
        .align_y(Alignment::Center),
    )
    .on_press(on_press)
    .padding(PAD_ICON_BTN)
    .style(theme::ButtonClass::BareIcon.style())
    .into()
}

fn draft_row_container<'a>(content: Element<'a, SettingsMessage>) -> Element<'a, SettingsMessage> {
    container(content)
        .padding(PAD_SETTINGS_ROW)
        .width(Length::Fill)
        .align_y(Alignment::Center)
        .into()
}

fn condition_row<'a>(
    editor: &'a RuleEditorState,
    exception: bool,
    index: usize,
    draft: &'a ConditionDraft,
) -> RowBuilder<'a> {
    Box::new(move |_position| {
        let field_menu = RuleMenu::Field { exception, index };
        let fields: Vec<&'static str> = Field::ALL.iter().map(|f| field_label(*f)).collect();
        let field_select = widgets::select(
            &fields,
            field_label(draft.field),
            editor.menu == Some(field_menu),
            msg(RulesMsg::ToggleMenu(field_menu)),
            move |shown| {
                let field = Field::ALL
                    .into_iter()
                    .find(|f| field_label(*f) == shown)
                    .unwrap_or(Field::From);
                msg(RulesMsg::ConditionField {
                    exception,
                    index,
                    field,
                })
            },
        );
        let mut line = row![container(field_select).width(Length::Fill)]
            .spacing(SPACE_SM)
            .align_y(Alignment::Center);

        if draft.field.takes_words() {
            let op_menu = RuleMenu::Op { exception, index };
            let ops = [op_label(TextOp::Contains), op_label(TextOp::Is)];
            line = line.push(widgets::select(
                &ops,
                op_label(draft.op),
                editor.menu == Some(op_menu),
                msg(RulesMsg::ToggleMenu(op_menu)),
                move |shown| {
                    let op = if shown == op_label(TextOp::Is) {
                        TextOp::Is
                    } else {
                        TextOp::Contains
                    };
                    msg(RulesMsg::ConditionOp {
                        exception,
                        index,
                        op,
                    })
                },
            ));
        }
        line = line.push(remove_button(msg(RulesMsg::RemoveCondition {
            exception,
            index,
        })));

        let mut body = column![line].spacing(SPACE_XS);
        if draft.field.takes_words() || draft.field.takes_size() {
            let placeholder = tr(if draft.field.takes_size() {
                t!("settings.rules.size_placeholder")
            } else {
                t!("settings.rules.words_placeholder")
            });
            body = body.push(
                text_input(placeholder, &draft.value)
                    .on_input(move |value| {
                        msg(RulesMsg::ConditionValue {
                            exception,
                            index,
                            value,
                        })
                    })
                    .size(TEXT_LG)
                    .padding(PAD_INPUT)
                    .style(theme::TextInputClass::Settings.style()),
            );
        }
        draft_row_container(body.into())
    })
}

fn action_draft_row<'a>(
    editor: &'a RuleEditorState,
    rules: &'a RulesState,
    index: usize,
    draft: &'a ActionDraft,
) -> RowBuilder<'a> {
    Box::new(move |_position| {
        let choices: Vec<&'static str> = ActionChoice::ALL
            .iter()
            .map(|choice| choice_label(*choice))
            .collect();
        let choice_select = widgets::select(
            &choices,
            choice_label(draft.choice),
            editor.menu == Some(RuleMenu::Action(index)),
            msg(RulesMsg::ToggleMenu(RuleMenu::Action(index))),
            move |shown| {
                let choice = ActionChoice::ALL
                    .into_iter()
                    .find(|c| choice_label(*c) == shown)
                    .unwrap_or(ActionChoice::MarkRead);
                msg(RulesMsg::ActionChoice { index, choice })
            },
        );
        let mut line = row![container(choice_select).width(Length::Fill)]
            .spacing(SPACE_SM)
            .align_y(Alignment::Center);

        if draft.choice.takes_target() {
            let pool: &'a [RuleTarget] = if draft.choice == ActionChoice::Move {
                &rules.folders
            } else {
                &rules.labels
            };
            let options: Vec<widgets::SelectOption<'a>> = pool
                .iter()
                .filter(|target| target.account_id == editor.account_id)
                .map(|target| widgets::SelectOption {
                    value: target.id.clone(),
                    label: target.name.as_str(),
                    icon: None,
                })
                .collect();
            let placeholder = if draft.choice == ActionChoice::Move {
                tr(t!("settings.rules.choose_folder"))
            } else {
                tr(t!("settings.rules.choose_label"))
            };
            line = line.push(widgets::select_with_icons(
                options,
                (!draft.target.is_empty()).then_some(draft.target.as_str()),
                editor.menu == Some(RuleMenu::Target(index)),
                true,
                placeholder,
                msg(RulesMsg::ToggleMenu(RuleMenu::Target(index))),
                move |target| msg(RulesMsg::ActionTarget { index, target }),
            ));
        }
        line = line.push(remove_button(msg(RulesMsg::RemoveAction(index))));
        draft_row_container(line.into())
    })
}

fn editor_buttons(editor: &RuleEditorState) -> Element<'_, SettingsMessage> {
    let mut buttons = row![].spacing(SPACE_SM).align_y(Alignment::Center);

    if editor.id.is_some() {
        if editor.show_delete_confirmation {
            buttons = buttons.push(
                button(
                    text(t!("settings.rules.confirm_delete"))
                        .size(TEXT_LG)
                        .style(text::danger),
                )
                .on_press_maybe((!editor.pending).then_some(msg(RulesMsg::Delete)))
                .padding(PAD_BUTTON)
                .style(theme::ButtonClass::Action.style()),
            );
            buttons = buttons.push(
                button(text(t!("settings.rules.cancel")).size(TEXT_LG))
                    .on_press(msg(RulesMsg::CancelDelete))
                    .padding(PAD_BUTTON)
                    .style(theme::ButtonClass::Ghost.style()),
            );
        } else {
            buttons = buttons.push(
                button(
                    text(t!("settings.rules.delete"))
                        .size(TEXT_LG)
                        .style(text::danger),
                )
                .on_press(msg(RulesMsg::AskDelete))
                .padding(PAD_BUTTON)
                .style(theme::ButtonClass::Action.style()),
            );
        }
    }

    buttons = buttons.push(Space::new().width(Length::Fill));
    buttons = buttons.push(
        button(text(t!("settings.rules.cancel")).size(TEXT_LG))
            .on_press(SettingsMessage::CloseSheet)
            .padding(PAD_BUTTON)
            .style(theme::ButtonClass::Ghost.style()),
    );

    let label = if editor.id.is_none() {
        t!("settings.rules.create")
    } else {
        t!("settings.rules.save")
    };
    let can_save = (editor.id.is_none() || editor.dirty) && !editor.pending;
    let mut save = button(container(text(label).size(TEXT_LG)).center_x(Length::Fill))
        .padding(PAD_BUTTON)
        .style(theme::ButtonClass::Primary.style())
        .width(Length::Fixed(EDITOR_BUTTON_WIDTH));
    if can_save {
        save = save.on_press(msg(RulesMsg::Save));
    }
    buttons.push(save).into()
}
