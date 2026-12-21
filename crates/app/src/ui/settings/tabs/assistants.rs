//! Permissions and activity in Settings > AI.
//!
//! What agents connected to Courly's local server may do on each account
//! (a level, or one grant per capability), the actions they asked for that
//! wait for the user's approval, the latest decisions, and the log of every
//! call. The Service enforces all of it; see `service::mcp::policy`.

use std::borrow::Cow;

use iced::widget::{Space, button, column, container, row, scrollable, text};
use iced::{Alignment, Element, Length};
use rust_i18n::t;
use service_api::{
    AgentApprovalRow, AgentCapability, AgentGrant, AgentLevel, AgentLogRow, AgentPolicyRow,
    ApprovalStatus,
};

use crate::icon;
use crate::ui::layout::*;
use crate::ui::settings::row_widgets::*;
use crate::ui::settings::types::*;
use crate::ui::sidebar::format_relative_time;
use crate::ui::theme;
use crate::ui::widgets;

fn msg(message: AgentsMsg) -> SettingsMessage {
    SettingsMessage::Agents(message)
}

fn when(created_at_ms: i64) -> String {
    format_relative_time(created_at_ms / 1000)
}

pub(super) fn pending_approvals(state: &Settings) -> Option<Element<'_, SettingsMessage>> {
    let agents = &state.agents;
    if !agents.loaded {
        return None;
    }
    let waiting: Vec<RowBuilder<'_>> = agents
        .waiting()
        .map(|approval| approval_row(approval, agents.deciding))
        .collect();
    (!waiting.is_empty()).then(|| {
        section_with_subtitle(
            tr(t!("settings.assistants.waiting")),
            tr(t!("settings.assistants.waiting_description")),
            waiting,
        )
    })
}

pub(super) fn permissions_and_activity(state: &Settings) -> Element<'_, SettingsMessage> {
    let agents = &state.agents;
    let mut col = column![]
        .spacing(SPACE_LG)
        .width(Length::Fill.max(SETTINGS_CONTENT_MAX_WIDTH));

    col = col.push(
        column![
            text(t!("settings.assistants.title"))
                .size(TEXT_HEADING)
                .style(text::base)
                .font(crate::font::text_bold()),
            text(t!("settings.assistants.description"))
                .size(TEXT_SM)
                .style(theme::TextClass::Tertiary.style()),
        ]
        .spacing(SPACE_XXS),
    );

    let server_on = state
        .agent_server
        .as_ref()
        .is_some_and(|status| status.enabled);
    if !server_on {
        col = col.push(
            text(t!("settings.assistants.server_off"))
                .size(TEXT_SM)
                .style(theme::TextClass::Tertiary.style()),
        );
    }

    if let Some(ref error) = agents.error {
        col = col.push(
            text(t!("settings.assistants.failed", error = error))
                .size(TEXT_SM)
                .style(text::danger),
        );
    }

    if !agents.loaded {
        col = col.push(
            text(t!("settings.assistants.loading"))
                .size(TEXT_SM)
                .style(theme::TextClass::Tertiary.style()),
        );
        return col.into();
    }

    let mut rights: Vec<RowBuilder<'_>> = Vec::new();
    for policy in &agents.ack.policies {
        rights.push(level_row(policy, agents));
        let expanded = agents.expanded.as_deref() == Some(policy.account_id.as_str());
        rights.push(expand_row(policy, expanded));
        if expanded {
            for capability in AgentCapability::ALL {
                rights.push(grant_row(policy, capability, agents));
            }
        }
    }
    if rights.is_empty() {
        rights.push(static_text_row(tr(t!("settings.assistants.no_account"))));
    }
    col = col.push(section_with_subtitle(
        tr(t!("settings.assistants.rights")),
        tr(t!("settings.assistants.rights_description")),
        rights,
    ));

    let decided: Vec<RowBuilder<'_>> = agents.decided().map(decided_row).collect();
    if !decided.is_empty() {
        col = col.push(section(tr(t!("settings.assistants.history")), decided));
    }

    col.push(section_untitled(vec![action_row(
        Tab::AssistantLog.label(),
        None,
        Some(Tab::AssistantLog.icon()),
        ActionKind::InApp,
        SettingsMessage::SelectTab(Tab::AssistantLog),
    )]))
    .into()
}

pub(super) fn log_tab(state: &Settings) -> Element<'_, SettingsMessage> {
    let agents = &state.agents;
    let navigation = row![
        button(
            row![
                icon::arrow_left().size(ICON_XL),
                text(Tab::Ai.label()).size(TEXT_LG)
            ]
            .spacing(SPACE_XS)
            .align_y(Alignment::Center)
        )
        .on_press(SettingsMessage::SelectTab(Tab::Ai))
        .padding(PAD_BUTTON)
        .style(theme::ButtonClass::Ghost.style()),
        Space::new().width(Length::Fill),
        button(
            row![
                icon::refresh().size(ICON_XL),
                text(t!("settings.assistants.refresh")).size(TEXT_LG)
            ]
            .spacing(SPACE_XS)
            .align_y(Alignment::Center)
        )
        .on_press(msg(AgentsMsg::Refresh))
        .padding(PAD_BUTTON)
        .style(theme::ButtonClass::Ghost.style()),
    ]
    .align_y(Alignment::Center);

    let mut rows: Vec<_> = agents.ack.log.iter().map(log_row).collect();
    if rows.is_empty() && agents.error.is_none() {
        let note = if agents.loaded {
            t!("settings.assistants.log_empty")
        } else {
            t!("settings.assistants.loading")
        };
        rows.push(static_text_row(tr(note)));
    }

    column![
        navigation,
        column![
            text(Tab::AssistantLog.label())
                .size(TEXT_HEADING)
                .font(crate::font::text_bold()),
            text(t!("settings.assistants.log_description"))
                .size(TEXT_SM)
                .style(theme::TextClass::Tertiary.style()),
            agents.error.as_ref().map(|error| text(t!(
                "settings.assistants.failed",
                error = error
            ))
            .size(TEXT_SM)
            .wrapping(text::Wrapping::WordOrGlyph)
            .style(text::danger)),
        ]
        .spacing(SPACE_XXS),
        scrollable(
            container(section_untitled(rows))
                .padding(SPACE_XS)
                .width(Length::Fill)
        )
        .height(Length::Fill)
        .spacing(SCROLLBAR_SPACING),
    ]
    .padding(PAD_SETTINGS_CONTENT)
    .spacing(SPACE_MD)
    .width(Length::Fill)
    .height(Length::Fill)
    .into()
}

/// A line of text inside a section, where no control fits.
fn static_text_row<'a>(note: &'static str) -> RowBuilder<'a> {
    static_row(
        container(
            text(note)
                .size(TEXT_SM)
                .style(theme::TextClass::Tertiary.style()),
        )
        .padding(PAD_SETTINGS_ROW)
        .width(Length::Fill),
    )
}

// ── Labels ─────────────────────────────────────────────────

fn level_label(level: AgentLevel) -> &'static str {
    tr(match level {
        AgentLevel::Off => t!("settings.assistants.level_off"),
        AgentLevel::ReadOnly => t!("settings.assistants.level_read_only"),
        AgentLevel::Drafts => t!("settings.assistants.level_drafts"),
        AgentLevel::Organize => t!("settings.assistants.level_organize"),
        AgentLevel::Custom => t!("settings.assistants.level_custom"),
    })
}

fn level_description(level: AgentLevel) -> &'static str {
    tr(match level {
        AgentLevel::Off => t!("settings.assistants.level_off_description"),
        AgentLevel::ReadOnly => t!("settings.assistants.level_read_only_description"),
        AgentLevel::Drafts => t!("settings.assistants.level_drafts_description"),
        AgentLevel::Organize => t!("settings.assistants.level_organize_description"),
        AgentLevel::Custom => t!("settings.assistants.level_custom_description"),
    })
}

fn capability_label(capability: AgentCapability) -> &'static str {
    tr(match capability {
        AgentCapability::Read => t!("settings.assistants.cap_read"),
        AgentCapability::Draft => t!("settings.assistants.cap_draft"),
        AgentCapability::Send => t!("settings.assistants.cap_send"),
        AgentCapability::Organize => t!("settings.assistants.cap_organize"),
        AgentCapability::Folders => t!("settings.assistants.cap_folders"),
        AgentCapability::SaveFiles => t!("settings.assistants.cap_save_files"),
        AgentCapability::Automate => t!("settings.assistants.cap_automate"),
        AgentCapability::Calendar => t!("settings.assistants.cap_calendar"),
    })
}

fn capability_description(capability: AgentCapability) -> &'static str {
    tr(match capability {
        AgentCapability::Read => t!("settings.assistants.cap_read_description"),
        AgentCapability::Draft => t!("settings.assistants.cap_draft_description"),
        AgentCapability::Send => t!("settings.assistants.cap_send_description"),
        AgentCapability::Organize => t!("settings.assistants.cap_organize_description"),
        AgentCapability::Folders => t!("settings.assistants.cap_folders_description"),
        AgentCapability::SaveFiles => t!("settings.assistants.cap_save_files_description"),
        AgentCapability::Automate => t!("settings.assistants.cap_automate_description"),
        AgentCapability::Calendar => t!("settings.assistants.cap_calendar_description"),
    })
}

fn grant_label(grant: AgentGrant) -> &'static str {
    tr(match grant {
        AgentGrant::Deny => t!("settings.assistants.grant_deny"),
        AgentGrant::Ask => t!("settings.assistants.grant_ask"),
        AgentGrant::Allow => t!("settings.assistants.grant_allow"),
    })
}

fn tool_label(tool: &str) -> Cow<'static, str> {
    match tool {
        "list_accounts" => t!("settings.assistants.tool_list_accounts"),
        "list_folders" => t!("settings.assistants.tool_list_folders"),
        "search_messages" => t!("settings.assistants.tool_search_messages"),
        "get_thread" => t!("settings.assistants.tool_get_thread"),
        "get_message" => t!("settings.assistants.tool_get_message"),
        "new_messages_since" => t!("settings.assistants.tool_new_messages_since"),
        "list_attachments" => t!("settings.assistants.tool_list_attachments"),
        "get_attachment_text" => t!("settings.assistants.tool_get_attachment_text"),
        "save_attachment" => t!("settings.assistants.tool_save_attachment"),
        "create_draft" => t!("settings.assistants.tool_create_draft"),
        "draft_reply" => t!("settings.assistants.tool_draft_reply"),
        "draft_forward" => t!("settings.assistants.tool_draft_forward"),
        "send_draft" => t!("settings.assistants.tool_send_draft"),
        "send_reply" => t!("settings.assistants.tool_send_reply"),
        "move_messages" => t!("settings.assistants.tool_move_messages"),
        "set_flags" => t!("settings.assistants.tool_set_flags"),
        "set_labels" => t!("settings.assistants.tool_set_labels"),
        "create_folder" => t!("settings.assistants.tool_create_folder"),
        "list_rules" => t!("settings.assistants.tool_list_rules"),
        "create_rule" => t!("settings.assistants.tool_create_rule"),
        "delete_rule" => t!("settings.assistants.tool_delete_rule"),
        "get_auto_reply" => t!("settings.assistants.tool_get_auto_reply"),
        "set_auto_reply" => t!("settings.assistants.tool_set_auto_reply"),
        "unsubscribe" => t!("settings.assistants.tool_unsubscribe"),
        "list_calendars" => t!("settings.assistants.tool_list_calendars"),
        "list_events" => t!("settings.assistants.tool_list_events"),
        "get_event" => t!("settings.assistants.tool_get_event"),
        "find_free_time" => t!("settings.assistants.tool_find_free_time"),
        "create_event" => t!("settings.assistants.tool_create_event"),
        "respond_to_invite" => t!("settings.assistants.tool_respond_to_invite"),
        "save_template" => t!("ext.save_tool"),
        "preview_template" => t!("ext.preview_tool"),
        "list_templates" => t!("settings.assistants.tool_list_templates"),
        "get_approval" => t!("settings.assistants.tool_get_approval"),
        other => Cow::Owned(other.to_string()),
    }
}

fn outcome_label(outcome: &str) -> Cow<'static, str> {
    match outcome {
        "ok" => t!("settings.assistants.outcome_ok"),
        "error" => t!("settings.assistants.outcome_error"),
        "rate_limited" => t!("settings.assistants.outcome_rate_limited"),
        "rejected" => t!("settings.assistants.outcome_rejected"),
        "forbidden" => t!("settings.assistants.outcome_forbidden"),
        "pending" => t!("settings.assistants.outcome_pending"),
        other => Cow::Owned(other.to_string()),
    }
}

fn flag_label(change: &str) -> Cow<'static, str> {
    match change {
        "read" => t!("settings.assistants.flag_read"),
        "unread" => t!("settings.assistants.flag_unread"),
        "starred" => t!("settings.assistants.flag_starred"),
        "unstarred" => t!("settings.assistants.flag_unstarred"),
        "pinned" => t!("settings.assistants.flag_pinned"),
        "unpinned" => t!("settings.assistants.flag_unpinned"),
        other => Cow::Owned(other.to_string()),
    }
}

/// "3 conversations", "1 conversation", or plain "conversations" when the
/// Service could not count them.
fn conversations(count: Option<u32>) -> String {
    match count {
        None => t!("settings.assistants.conversations_some").into_owned(),
        Some(1) => t!("settings.assistants.conversations_one").into_owned(),
        Some(count) => t!("settings.assistants.conversations_other", count = count).into_owned(),
    }
}

/// What the held action will do, in one sentence.
fn approval_sentence(approval: &AgentApprovalRow) -> String {
    let target = approval.target.clone().unwrap_or_default();
    let threads = conversations(approval.count);
    match (approval.tool.as_str(), approval.variant.as_deref()) {
        ("move_messages", Some("archive")) => {
            t!("settings.assistants.do_archive", threads = threads)
        }
        ("move_messages", Some("trash")) => t!("settings.assistants.do_trash", threads = threads),
        ("move_messages", _) => t!(
            "settings.assistants.do_move",
            threads = threads,
            target = target
        ),
        ("set_flags", variant) => {
            let changes: Vec<String> = variant
                .unwrap_or_default()
                .split(',')
                .filter(|change| !change.is_empty())
                .map(|change| flag_label(change).into_owned())
                .collect();
            t!(
                "settings.assistants.do_flags",
                threads = threads,
                changes = changes.join(", ")
            )
        }
        ("set_labels", _) => t!(
            "settings.assistants.do_labels",
            threads = threads,
            target = target
        ),
        ("create_folder", _) => t!("settings.assistants.do_create_folder", target = target),
        ("save_attachment", _) if target.is_empty() => {
            t!("settings.assistants.do_save_downloads")
        }
        ("save_attachment", _) => t!("settings.assistants.do_save", target = target),
        ("create_draft", _) => t!("settings.assistants.do_draft", target = target),
        ("draft_reply", Some("reply_all")) => {
            t!("settings.assistants.do_reply_all", target = target)
        }
        ("draft_reply", _) => t!("settings.assistants.do_reply", target = target),
        ("draft_forward", _) => t!("settings.assistants.do_forward", target = target),
        ("send_draft", _) => t!("settings.assistants.do_send", target = target),
        ("send_reply", Some("reply_all")) => {
            t!("settings.assistants.do_send_reply_all", target = target)
        }
        ("send_reply", _) => t!("settings.assistants.do_send_reply", target = target),
        ("create_rule", _) => t!("settings.assistants.do_create_rule", target = target),
        ("delete_rule", _) => t!("settings.assistants.do_delete_rule", target = target),
        ("set_auto_reply", Some("on")) => {
            t!("settings.assistants.do_auto_reply_on", target = target)
        }
        ("set_auto_reply", _) => t!("settings.assistants.do_auto_reply_off"),
        ("unsubscribe", _) => t!("settings.assistants.do_unsubscribe", target = target),
        ("create_event", _) => t!("settings.assistants.do_create_event", target = target),
        ("respond_to_invite", Some("accept")) => {
            t!("settings.assistants.do_accept_invite", target = target)
        }
        ("respond_to_invite", Some("decline")) => {
            t!("settings.assistants.do_decline_invite", target = target)
        }
        ("respond_to_invite", _) => t!("settings.assistants.do_tentative_invite", target = target),
        (tool, _) => tool_label(tool),
    }
    .into_owned()
}

fn status_text(approval: &AgentApprovalRow) -> String {
    match approval.status {
        ApprovalStatus::Pending => t!("settings.assistants.status_pending"),
        ApprovalStatus::Running => t!("settings.assistants.status_running"),
        ApprovalStatus::Done => t!("settings.assistants.status_done"),
        ApprovalStatus::Failed => match approval.error.as_deref() {
            Some(error) if !error.is_empty() => {
                t!("settings.assistants.status_failed", error = error)
            }
            _ => t!("settings.assistants.status_failed_plain"),
        },
        ApprovalStatus::Denied => t!("settings.assistants.status_denied"),
        ApprovalStatus::Expired => t!("settings.assistants.status_expired"),
    }
    .into_owned()
}

// ── Rows ───────────────────────────────────────────────────

/// Who asked, on which account, when, then what for, the subjects or names
/// it touches, and the two buttons.
fn approval_row(approval: &AgentApprovalRow, deciding: Option<i64>) -> RowBuilder<'_> {
    Box::new(move |_position| {
        let busy = deciding.is_some() || approval.status == ApprovalStatus::Running;
        let header = match approval.account_email.as_deref() {
            Some(email) => format!(
                "{}  {}  {}",
                approval.client,
                email,
                when(approval.created_at)
            ),
            None => format!("{}  {}", approval.client, when(approval.created_at)),
        };
        let mut body = column![
            text(header)
                .size(TEXT_SM)
                .style(theme::TextClass::Tertiary.style()),
            text(approval_sentence(approval))
                .size(TEXT_LG)
                .style(text::base),
        ]
        .spacing(SPACE_XXXS);
        for item in &approval.items {
            body = body.push(
                text(item.as_str())
                    .size(TEXT_SM)
                    .style(theme::TextClass::Tertiary.style())
                    .wrapping(text::Wrapping::WordOrGlyph),
            );
        }
        let decide = |approve| {
            (!busy).then_some(msg(AgentsMsg::Decide {
                approval_id: approval.id,
                approve,
            }))
        };
        let buttons = if approval.status == ApprovalStatus::Running {
            row![
                text(t!("settings.assistants.status_running"))
                    .size(TEXT_SM)
                    .style(theme::TextClass::Tertiary.style())
            ]
        } else {
            row![
                Space::new().width(Length::Fill),
                button(text(t!("settings.assistants.deny")).size(TEXT_LG))
                    .on_press_maybe(decide(false))
                    .padding(PAD_BUTTON)
                    .style(theme::ButtonClass::Ghost.style()),
                button(text(t!("settings.assistants.approve")).size(TEXT_LG))
                    .on_press_maybe(decide(true))
                    .padding(PAD_BUTTON)
                    .style(theme::ButtonClass::Primary.style()),
            ]
            .spacing(SPACE_SM)
            .align_y(Alignment::Center)
        };
        container(column![body, buttons].spacing(SPACE_SM))
            .padding(PAD_SETTINGS_ROW)
            .width(Length::Fill)
            .into()
    })
}

fn level_row<'a>(policy: &'a AgentPolicyRow, agents: &'a AgentsState) -> RowBuilder<'a> {
    let mut levels = AgentLevel::PRESETS.to_vec();
    // `Custom` is shown as the current state, never offered as a choice.
    if policy.level == AgentLevel::Custom {
        levels.push(AgentLevel::Custom);
    }
    let options: Vec<widgets::SelectOption<'a>> = levels
        .iter()
        .map(|level| widgets::SelectOption {
            value: level_key(*level).to_string(),
            label: level_label(*level),
            icon: None,
        })
        .collect();
    let menu = AgentMenu::Level(policy.account_id.clone());
    let account_id = policy.account_id.clone();
    let dropdown = widgets::select_with_icons(
        options,
        Some(level_key(policy.level)),
        agents.menu.as_ref() == Some(&menu),
        true,
        level_label(policy.level),
        msg(AgentsMsg::ToggleMenu(menu.clone())),
        move |key| {
            msg(AgentsMsg::SetLevel {
                account_id: account_id.clone(),
                level: level_of_key(&key),
            })
        },
    );
    setting_row_with_description(
        policy.email.as_str(),
        Some(level_description(policy.level)),
        dropdown,
        msg(AgentsMsg::ToggleMenu(menu)),
    )
}

fn level_key(level: AgentLevel) -> &'static str {
    match level {
        AgentLevel::Off => "off",
        AgentLevel::ReadOnly => "read_only",
        AgentLevel::Drafts => "drafts",
        AgentLevel::Organize => "organize",
        AgentLevel::Custom => "custom",
    }
}

fn level_of_key(key: &str) -> AgentLevel {
    match key {
        "off" => AgentLevel::Off,
        "read_only" => AgentLevel::ReadOnly,
        "organize" => AgentLevel::Organize,
        "custom" => AgentLevel::Custom,
        _ => AgentLevel::Drafts,
    }
}

fn expand_row(policy: &AgentPolicyRow, expanded: bool) -> RowBuilder<'_> {
    action_row(
        tr(if expanded {
            t!("settings.assistants.customize_hide")
        } else {
            t!("settings.assistants.customize")
        }),
        None,
        Some(if expanded {
            icon::chevron_down()
        } else {
            icon::chevron_right()
        }),
        ActionKind::InApp,
        msg(AgentsMsg::Expand(policy.account_id.clone())),
    )
}

fn grant_key(grant: AgentGrant) -> &'static str {
    match grant {
        AgentGrant::Deny => "deny",
        AgentGrant::Ask => "ask",
        AgentGrant::Allow => "allow",
    }
}

fn grant_of_key(key: &str) -> AgentGrant {
    match key {
        "allow" => AgentGrant::Allow,
        "ask" => AgentGrant::Ask,
        _ => AgentGrant::Deny,
    }
}

fn grant_row<'a>(
    policy: &'a AgentPolicyRow,
    capability: AgentCapability,
    agents: &'a AgentsState,
) -> RowBuilder<'a> {
    // Reading never waits for approval: an assistant reads dozens of times
    // per task. The Service treats a stored "ask" on reading as "allow".
    let grants: &[AgentGrant] = if capability == AgentCapability::Read {
        &[AgentGrant::Deny, AgentGrant::Allow]
    } else {
        &[AgentGrant::Deny, AgentGrant::Ask, AgentGrant::Allow]
    };
    let options: Vec<widgets::SelectOption<'a>> = grants
        .iter()
        .map(|grant| widgets::SelectOption {
            value: grant_key(*grant).to_string(),
            label: grant_label(*grant),
            icon: None,
        })
        .collect();
    let current = policy.rights.get(capability);
    let menu = AgentMenu::Grant(policy.account_id.clone(), capability);
    let account_id = policy.account_id.clone();
    // Nothing but reading can be granted on an account agents cannot read.
    let enabled = capability == AgentCapability::Read || policy.rights.read != AgentGrant::Deny;
    let dropdown = widgets::select_with_icons(
        options,
        Some(grant_key(current)),
        agents.menu.as_ref() == Some(&menu),
        enabled,
        grant_label(current),
        msg(AgentsMsg::ToggleMenu(menu.clone())),
        move |key| {
            msg(AgentsMsg::SetGrant {
                account_id: account_id.clone(),
                capability,
                grant: grant_of_key(&key),
            })
        },
    );
    setting_row_with_description(
        capability_label(capability),
        Some(capability_description(capability)),
        dropdown,
        msg(AgentsMsg::ToggleMenu(menu)),
    )
}

fn decided_row(approval: &AgentApprovalRow) -> RowBuilder<'_> {
    Box::new(move |_position| {
        let detail = format!(
            "{}  {}  {}",
            approval.client,
            status_text(approval),
            when(approval.decided_at.unwrap_or(approval.created_at))
        );
        container(
            column![
                text(approval_sentence(approval))
                    .size(TEXT_LG)
                    .style(text::base),
                text(detail)
                    .size(TEXT_SM)
                    .style(theme::TextClass::Tertiary.style()),
            ]
            .spacing(SPACE_XXXS),
        )
        .padding(PAD_SETTINGS_ROW)
        .width(Length::Fill)
        .into()
    })
}

fn log_row(entry: &AgentLogRow) -> RowBuilder<'_> {
    Box::new(move |_position| {
        let outcome_style: fn(&iced::Theme) -> text::Style = match entry.outcome.as_str() {
            "ok" | "pending" => theme::TextClass::Tertiary.style(),
            _ => text::danger,
        };
        let mut detail = format!("{}  {}", entry.client, when(entry.created_at));
        if !entry.summary.is_empty() {
            detail.push_str("  ");
            detail.push_str(&entry.summary);
        }
        let heading = row![
            text(tool_label(&entry.tool))
                .size(TEXT_LG)
                .width(Length::Fill)
                .wrapping(text::Wrapping::WordOrGlyph)
                .style(text::base),
            text(outcome_label(&entry.outcome))
                .size(TEXT_SM)
                .style(outcome_style),
            entry.can_undo.then(
                || button(text(t!("settings.assistants.undo")).size(TEXT_MD))
                    .on_press(msg(AgentsMsg::Undo(entry.id)))
                    .padding([SPACE_XXXS, SPACE_XS])
                    .style(theme::ButtonClass::Ghost.style())
            ),
        ]
        .spacing(SPACE_SM)
        .align_y(Alignment::Center);
        container(
            column![
                heading,
                text(detail)
                    .size(TEXT_SM)
                    .width(Length::Fill)
                    .style(theme::TextClass::Tertiary.style())
                    .wrapping(text::Wrapping::WordOrGlyph),
            ]
            .spacing(SPACE_XXXS)
            .width(Length::Fill),
        )
        .padding(PAD_SETTINGS_ROW)
        .width(Length::Fill)
        .into()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn held(tool: &str, variant: Option<&str>, count: u32, target: &str) -> AgentApprovalRow {
        AgentApprovalRow {
            id: 1,
            created_at: 0,
            client: "Cursor".into(),
            tool: tool.into(),
            account_email: None,
            count: Some(count),
            target: Some(target.into()),
            items: Vec::new(),
            variant: variant.map(str::to_string),
            status: ApprovalStatus::Pending,
            decided_at: None,
            error: None,
        }
    }

    #[test]
    fn ai_adds_a_section_only_while_an_approval_is_waiting() {
        let sections = |state: &Settings| {
            let mut tab = super::super::ai::ai_tab(state);
            let mut tree = iced::advanced::widget::Tree::new(tab.as_widget());
            tab.as_widget_mut().diff(&mut tree);
            tree.children.len()
        };
        let mut settings = Settings::default();
        settings.agents.apply(service_api::AgentAck::default());
        let baseline = sections(&settings);
        settings
            .agents
            .ack
            .approvals
            .push(held("send_draft", None, 1, ""));
        assert_eq!(sections(&settings), baseline + 1);
        settings.agents.ack.approvals[0].status = ApprovalStatus::Running;
        assert_eq!(sections(&settings), baseline + 1);
        settings.agents.ack.approvals[0].status = ApprovalStatus::Done;
        assert_eq!(sections(&settings), baseline);
    }

    #[test]
    fn a_held_action_reads_as_one_sentence_naming_its_target() {
        let sentence = approval_sentence(&held("move_messages", Some("move"), 3, "Projects"));
        assert!(sentence.contains("Projects"), "{sentence}");
        assert!(sentence.contains('3'), "{sentence}");
        let single = approval_sentence(&held("move_messages", Some("trash"), 1, ""));
        assert!(
            !single.contains('1'),
            "one conversation is said in words: {single}"
        );
        let unknown = approval_sentence(&held("send_later", None, 0, ""));
        assert_eq!(unknown, "send_later");
    }

    #[test]
    fn keys_round_trip_for_every_level_and_grant() {
        for level in AgentLevel::PRESETS {
            assert_eq!(level_of_key(level_key(level)), level);
        }
        for grant in [AgentGrant::Deny, AgentGrant::Ask, AgentGrant::Allow] {
            assert_eq!(grant_of_key(grant_key(grant)), grant);
        }
    }
}
