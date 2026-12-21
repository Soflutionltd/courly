use iced::widget::{Space, button, column, container, row, text};
use iced::{Alignment, Element, Length};
use rust_i18n::t;

use crate::agent_connect::{AgentApp, AgentLink};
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
    let mut rows: Vec<RowBuilder<'_>> = Vec::new();
    for &(agent, link, skills) in &state.agent_links {
        let connect = SettingsMessage::ConnectAgent(agent);
        let owner = if link == AgentLink::ViaHub {
            AgentApp::McpHub
        } else {
            agent
        };
        let installed = status_has_access(state, owner.client_key());
        let access_missing = !installed
            && matches!(
                link,
                AgentLink::Added | AgentLink::Connected | AgentLink::ViaHub
            );
        let (detail, action) = match link {
            _ if state.connecting_agent == Some(agent) => (t!("settings.ai.connect_running"), None),
            AgentLink::Missing => (t!("settings.ai.connect_missing"), None),
            AgentLink::Available => (
                t!("settings.ai.connect_available", app = agent.name()),
                Some((t!("settings.assistants.connect"), connect)),
            ),
            _ if access_missing => (
                t!("settings.ai.connect_access_missing"),
                Some((
                    t!("settings.assistants.reconnect"),
                    SettingsMessage::ConnectAgent(owner),
                )),
            ),
            _ if !skills => (
                t!("settings.ai.connect_skills_missing"),
                Some((t!("settings.assistants.install"), connect)),
            ),
            AgentLink::ViaHub => (t!("settings.ai.connect_via_hub"), None),
            AgentLink::Added if agent.can_restart() => {
                let armed = state.restart_armed == Some(agent);
                let note = if armed {
                    t!("settings.ai.connect_restart_confirm", app = agent.name())
                } else {
                    t!("settings.ai.connect_restart", app = agent.name())
                };
                let label = if armed {
                    t!("settings.assistants.restart_now")
                } else {
                    t!("settings.assistants.restart")
                };
                (note, Some((label, SettingsMessage::RestartAgent(agent))))
            }
            AgentLink::Added => (
                t!("settings.ai.connect_new_session", app = agent.name()),
                Some((t!("settings.assistants.reconnect"), connect)),
            ),
            AgentLink::Connected => (
                t!("settings.assistants.connected"),
                Some((t!("settings.assistants.reconnect"), connect)),
            ),
        };
        let tint = theme::avatar_color(agent.name());
        let icon = match agent {
            AgentApp::ClaudeDesktop => crate::icon::sparkles(),
            AgentApp::ClaudeCode => crate::icon::zap(),
            AgentApp::Codex => crate::icon::globe(),
            AgentApp::Cursor => crate::icon::edit(),
            AgentApp::McpHub => crate::icon::link(),
        };
        let ready = matches!(link, AgentLink::Connected | AgentLink::ViaHub)
            && skills
            && !access_missing
            && state.connecting_agent != Some(agent);
        let badge = container(icon.size(ICON_XL).color(tint))
            .padding(SPACE_XS)
            .style(move |_| container::Style {
                background: Some(iced::Background::Color(iced::Color { a: 0.11, ..tint })),
                border: iced::Border::default().rounded(SPACE_XS),
                ..Default::default()
            });
        let mut line = row![
            badge,
            column![
                text(agent.name())
                    .size(TEXT_LG)
                    .font(crate::font::text_bold()),
                text(detail.into_owned()).size(TEXT_MD).style(if ready {
                    text::success
                } else {
                    theme::TextClass::Tertiary.style()
                })
            ]
            .spacing(SPACE_XXS)
            .width(Length::Fill)
        ]
        .spacing(SPACE_SM)
        .align_y(Alignment::Center);
        if let Some((label, press)) = action {
            line = line.push(
                button(text(label.into_owned()).size(TEXT_MD))
                    .padding(PAD_BUTTON)
                    .style(
                        if ready {
                            theme::ButtonClass::Secondary
                        } else {
                            theme::ButtonClass::Primary
                        }
                        .style(),
                    )
                    .on_press_maybe(state.connecting_agent.is_none().then_some(press)),
            );
        }
        rows.push(static_row(
            container(line)
                .padding(PAD_SETTINGS_ROW)
                .width(Length::Fill),
        ));
    }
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
    let mut sections = column![]
        .spacing(SPACE_LG)
        .width(Length::Fill.max(SETTINGS_CONTENT_MAX_WIDTH + 120));
    if state.agents.page != AssistantPage::Requests && state.agents.waiting().next().is_some() {
        sections = sections.push(section_untitled(vec![action_row(
            tr(t!("settings.assistants.waiting")),
            Some(tr(t!("settings.assistants.waiting_description"))),
            Some(crate::icon::clock()),
            ActionKind::InApp,
            SettingsMessage::Agents(AgentsMsg::Page(AssistantPage::Requests)),
        )]));
    }
    sections
        .push(super::assistants::permissions_and_activity(state))
        .push(assistant_section(state))
        .into()
}

pub(super) fn connections(state: &Settings) -> Element<'_, SettingsMessage> {
    let mut col = column![].spacing(SPACE_MD);
    if let Some(connect) = connect_section(state) {
        col = col.push(connect);
    }
    col = col.push(agents_section(state));
    if let Some(accesses) = accesses_section(state) {
        col = col.push(accesses);
    }
    col.into()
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
