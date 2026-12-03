use iced::widget::{column, container, text};
use iced::{Element, Length};
use rust_i18n::t;

use crate::agent_connect::AgentLink;
use crate::ui::layout::*;
use crate::ui::settings::row_widgets::*;
use crate::ui::settings::types::*;
use crate::ui::theme;

/// A line of explanation inside a section, where no control fits.
fn note_row<'a>(note: &'a str) -> RowBuilder<'a> {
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

/// The local MCP server: one switch, and once it runs, the address agents
/// connect to and the bearer token to give them. The token is copied, never
/// shown.
fn agents_section(state: &Settings) -> Element<'_, SettingsMessage> {
    let enabled = state.agent_server.as_ref().is_some_and(|s| s.enabled);
    let mut rows = vec![toggle_row(
        tr(t!("settings.ai.agents_enable")),
        t!("settings.ai.agents_enable_description"),
        enabled,
        SettingsMessage::ToggleAgentServer,
    )];
    match state.agent_server.as_ref() {
        None => rows.push(note_row(tr(t!("settings.ai.agents_unavailable")))),
        Some(status) if !status.enabled => {}
        Some(status) => match (status.state, status.token.as_ref()) {
            (service_api::McpServerState::Running, Some(token)) => {
                rows.push(info_row(&t!("settings.ai.agents_address"), &status.url));
                rows.push(action_row(
                    tr(t!("settings.ai.agents_copy_token")),
                    Some(tr(t!("settings.ai.agents_copy_token_description"))),
                    None,
                    ActionKind::InApp,
                    SettingsMessage::CopyToClipboard(token.expose().to_string()),
                ));
                rows.push(action_row(
                    tr(t!("settings.ai.agents_new_token")),
                    Some(tr(t!("settings.ai.agents_new_token_description"))),
                    None,
                    ActionKind::InApp,
                    SettingsMessage::RegenerateAgentToken,
                ));
            }
            (service_api::McpServerState::PortInUse, _) => rows.push(note_row(tr(t!(
                "settings.ai.agents_port_in_use",
                port = status.port
            )))),
            _ => rows.push(note_row(tr(t!("settings.ai.agents_not_running")))),
        },
    }
    section_with_subtitle(
        tr(t!("settings.ai.agents")),
        tr(t!("settings.ai.agents_description")),
        rows,
    )
}

/// One click per assistant writes Courly into its configuration. Shown once
/// the server runs, since a connected assistant has nothing to reach before.
fn connect_section(state: &Settings) -> Option<Element<'_, SettingsMessage>> {
    let running = state.agent_server.as_ref().is_some_and(|status| {
        status.enabled && status.state == service_api::McpServerState::Running
    });
    if !running || state.agent_links.is_empty() {
        return None;
    }
    let rows = state
        .agent_links
        .iter()
        .map(|&(agent, link, skills)| {
            if state.connecting_agent == Some(agent) {
                return info_row(agent.name(), &t!("settings.ai.connect_running"));
            }
            // Connected before Courly shipped skills, or they were removed:
            // connecting again writes them.
            if !skills
                && matches!(
                    link,
                    AgentLink::Added | AgentLink::Connected | AgentLink::ViaHub
                )
            {
                return action_row(
                    agent.name(),
                    Some(tr(t!("settings.ai.connect_skills_missing"))),
                    None,
                    ActionKind::InApp,
                    SettingsMessage::ConnectAgent(agent),
                );
            }
            match link {
                AgentLink::Missing => info_row(agent.name(), &t!("settings.ai.connect_missing")),
                AgentLink::Available => action_row(
                    agent.name(),
                    Some(tr(t!("settings.ai.connect_available", app = agent.name()))),
                    None,
                    ActionKind::InApp,
                    SettingsMessage::ConnectAgent(agent),
                ),
                AgentLink::Added if agent.can_restart() => {
                    let note = if state.restart_armed == Some(agent) {
                        t!("settings.ai.connect_restart_confirm", app = agent.name())
                    } else {
                        t!("settings.ai.connect_restart", app = agent.name())
                    };
                    action_row(
                        agent.name(),
                        Some(tr(note)),
                        None,
                        ActionKind::InApp,
                        SettingsMessage::RestartAgent(agent),
                    )
                }
                AgentLink::Added => action_row(
                    agent.name(),
                    Some(tr(t!(
                        "settings.ai.connect_new_session",
                        app = agent.name()
                    ))),
                    None,
                    ActionKind::InApp,
                    SettingsMessage::ConnectAgent(agent),
                ),
                AgentLink::Connected => action_row(
                    agent.name(),
                    Some(tr(t!("settings.ai.connect_connected"))),
                    None,
                    ActionKind::InApp,
                    SettingsMessage::ConnectAgent(agent),
                ),
                // McpHub carries Courly: a direct entry would duplicate it.
                AgentLink::ViaHub => info_row(agent.name(), &t!("settings.ai.connect_via_hub")),
            }
        })
        .collect();
    Some(section_with_subtitle(
        tr(t!("settings.ai.connect")),
        tr(t!("settings.ai.connect_description")),
        rows,
    ))
}

pub(super) fn ai_tab(state: &Settings) -> Element<'_, SettingsMessage> {
    let mut col = column![]
        .spacing(SPACE_LG)
        .width(Length::Fill.max(SETTINGS_CONTENT_MAX_WIDTH));

    col = col.push(agents_section(state));
    if let Some(connect) = connect_section(state) {
        col = col.push(connect);
    }

    col.into()
}
