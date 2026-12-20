use iced::widget::{Space, button, column, container, row, text};
use iced::{Alignment, Element, Length};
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

/// One access: its name, when it was made and last used, and a click to
/// remove it, confirmed by a second click. The text is built per frame, so
/// the row owns it.
fn access_row<'a>(access: &service_api::McpAccess, armed: bool) -> RowBuilder<'a> {
    let label = access.name.clone();
    let created = crate::i18n::format_quote_date(access.created_at).unwrap_or_default();
    let mut description = match access.last_used_at.and_then(crate::i18n::format_quote_date) {
        Some(used) => t!("settings.ai.access_used", created = created, used = used),
        None => t!("settings.ai.access_unused", created = created),
    }
    .into_owned();
    if armed {
        description = t!("settings.ai.access_remove_confirm").into_owned();
    }
    let on_press = SettingsMessage::DeleteAgentAccess(access.id.clone());
    Box::new(move |position| {
        let label_style: fn(&iced::Theme) -> text::Style =
            if armed { text::danger } else { text::base };
        let content = column![
            row![
                container(
                    text(label)
                        .size(TEXT_LG)
                        .style(label_style)
                        .wrapping(text::Wrapping::None)
                )
                .align_y(Alignment::Center)
                .width(Length::Fill),
                container(crate::icon::trash().size(ICON_XL).style(text::danger))
                    .align_y(Alignment::Center),
            ]
            .align_y(Alignment::Center)
            .height(SETTINGS_LABEL_LINE_HEIGHT)
            .width(Length::Fill)
            .spacing(SPACE_SM),
            row![
                container(
                    text(description)
                        .size(TEXT_SM)
                        .style(theme::TextClass::Tertiary.style()),
                )
                .width(Length::FillPortion(4)),
                Space::new().width(Length::FillPortion(1)),
            ]
            .width(Length::Fill),
        ]
        .width(Length::Fill);
        button(content)
            .on_press(on_press)
            .padding(PAD_SETTINGS_ROW)
            .style(settings_row_style(position))
            .width(Length::Fill)
            .into()
    })
}

/// The local MCP server: one switch, and once it runs, the address agents
/// connect to and the accesses: one per agent, each removable, plus one made
/// by hand on request, whose token goes to the clipboard once.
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
        Some(status) => match status.state {
            service_api::McpServerState::Running => {
                rows.push(info_row(&t!("settings.ai.agents_address"), &status.url));
                rows.push(action_row(
                    tr(t!("settings.ai.access_create")),
                    Some(tr(t!("settings.ai.access_create_description"))),
                    None,
                    ActionKind::InApp,
                    SettingsMessage::CreateAgentAccess,
                ));
            }
            service_api::McpServerState::PortInUse => rows.push(note_row(tr(t!(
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

/// Who may reach the mailboxes: every access, oldest first.
fn accesses_section(state: &Settings) -> Option<Element<'_, SettingsMessage>> {
    let status = state.agent_server.as_ref()?;
    if !status.enabled {
        return None;
    }
    let mut rows: Vec<RowBuilder<'_>> = status
        .accesses
        .iter()
        .map(|access| {
            access_row(
                access,
                state.delete_access_armed.as_deref() == Some(access.id.as_str()),
            )
        })
        .collect();
    if status.shared_token {
        rows.push(note_row(tr(t!("settings.ai.access_shared"))));
    }
    if rows.is_empty() {
        rows.push(note_row(tr(t!("settings.ai.access_none"))));
    }
    Some(section_with_subtitle(
        tr(t!("settings.ai.accesses")),
        tr(t!("settings.ai.accesses_description")),
        rows,
    ))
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
            // Its access was removed while its configuration still names
            // Courly: connecting again gives it a new one.
            let has_access = status_has_access(state, agent.client_key());
            if !has_access && matches!(link, AgentLink::Added | AgentLink::Connected) {
                return action_row(
                    agent.name(),
                    Some(tr(t!("settings.ai.connect_access_missing"))),
                    None,
                    ActionKind::InApp,
                    SettingsMessage::ConnectAgent(agent),
                );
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

/// Whether a bridge client can reach Courly: it has an access, or the
/// shared token it falls back on still exists.
fn status_has_access(state: &Settings, client: &str) -> bool {
    state.agent_server.as_ref().is_some_and(|status| {
        status.shared_token
            || status
                .accesses
                .iter()
                .any(|access| access.client.as_deref() == Some(client))
    })
}

pub(super) fn ai_tab(state: &Settings) -> Element<'_, SettingsMessage> {
    let mut col = column![]
        .spacing(SPACE_LG)
        .width(Length::Fill.max(SETTINGS_CONTENT_MAX_WIDTH));

    if let Some(waiting) = super::assistants::pending_approvals(state) {
        col = col.push(waiting);
    }
    col = col.push(assistant_section(state));
    col = col.push(agents_section(state));
    if let Some(accesses) = accesses_section(state) {
        col = col.push(accesses);
    }
    if let Some(connect) = connect_section(state) {
        col = col.push(connect);
    }

    col.push(super::assistants::permissions_and_activity(state))
        .into()
}

fn assistant_section(state: &Settings) -> Element<'_, SettingsMessage> {
    let mut rows: Vec<RowBuilder<'_>> = vec![toggle_row(
        tr(t!("settings.ai.assistant_enable")),
        t!("settings.ai.assistant_enable_description"),
        state.ai_enabled,
        SettingsMessage::ToggleAiEnabled,
    )];

    if state.ai_enabled {
        let providers: [(&str, String); 4] = [
            ("ollama", t!("settings.ai.provider_ollama").into_owned()),
            ("openai", "OpenAI".to_string()),
            ("claude", "Claude".to_string()),
            ("gemini", "Gemini".to_string()),
        ];
        let mut provider_row = row![].spacing(SPACE_XS).align_y(Alignment::Center);
        for (id, label) in providers {
            let active = state.ai_provider == id;
            provider_row = provider_row.push(
                button(text(label).size(TEXT_SM))
                    .on_press(SettingsMessage::SetAiProvider(id.to_string()))
                    .padding(PAD_CHIP)
                    .style(theme::ButtonClass::Chip { active }.style()),
            );
        }
        rows.push(setting_row(
            tr(t!("settings.ai.provider_label")),
            provider_row.into(),
            SettingsMessage::Noop,
        ));

        rows.push(input_row(
            "settings-ai-model",
            &t!("settings.ai.model_label"),
            &t!("settings.ai.model_placeholder"),
            &state.ai_model,
            SettingsMessage::SetAiModel,
            InputField::AiModel,
        ));

        if state.ai_provider == "ollama" {
            rows.push(input_row(
                "settings-ai-server-url",
                &t!("settings.ai.server_url_label"),
                "http://localhost:11434",
                &state.ai_server_url,
                SettingsMessage::SetAiServerUrl,
                InputField::AiServerUrl,
            ));
        } else {
            let key_placeholder = if state.ai_has_api_key {
                t!("settings.ai.api_key_saved_placeholder")
            } else {
                t!("settings.ai.api_key_placeholder")
            };
            rows.push(input_row_secure(
                "settings-ai-api-key",
                &t!("settings.ai.api_key_label"),
                &key_placeholder,
                &state.ai_api_key_input,
                SettingsMessage::SetAiApiKey,
                InputField::AiApiKey,
            ));
        }

        let save_label = if state.ai_saving {
            t!("settings.ai.saving")
        } else {
            t!("settings.ai.save_config")
        };
        rows.push(action_row(
            tr(save_label),
            state.ai_status_note.as_deref(),
            None,
            ActionKind::InApp,
            SettingsMessage::SaveAiConfig,
        ));
    }

    section_with_subtitle(
        tr(t!("settings.ai.assistant_title")),
        tr(t!("settings.ai.assistant_description")),
        rows,
    )
}
