use iced::widget::{column, container, text};
use iced::{Element, Length};
use rust_i18n::t;

use crate::agent_connect::AgentLink;
use crate::ui::layout::*;
use crate::ui::settings::row_widgets::*;
use crate::ui::settings::types::*;
use crate::ui::theme;
use crate::ui::widgets;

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
        .map(|&(agent, link)| {
            if state.connecting_agent == Some(agent) {
                return info_row(agent.name(), &t!("settings.ai.connect_running"));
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
                AgentLink::Connected => action_row(
                    agent.name(),
                    Some(tr(t!("settings.ai.connect_connected"))),
                    None,
                    ActionKind::InApp,
                    SettingsMessage::ConnectAgent(agent),
                ),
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

    col = col.push(section(
        tr(t!("settings.ai.provider")),
        vec![setting_row(
            tr(t!("settings.ai.ai_provider")),
            widgets::select(
                &["Claude", "OpenAI", "Gemini", "Ollama", "Copilot"],
                &state.ai_provider,
                state.open_select == Some(SelectField::AiProvider),
                SettingsMessage::ToggleSelect(SelectField::AiProvider),
                SettingsMessage::AiProviderChanged,
            ),
            SettingsMessage::ToggleSelect(SelectField::AiProvider),
        )],
    ));

    if state.ai_provider == "Ollama" {
        col = col.push(section(
            tr(t!("settings.ai.local_server")),
            vec![
                input_row(
                    "ollama-url",
                    &t!("settings.ai.server_url"),
                    "http://localhost:11434",
                    state.ai_ollama_url.text(),
                    SettingsMessage::OllamaUrlChanged,
                    InputField::OllamaUrl,
                ),
                input_row(
                    "ollama-model",
                    &t!("settings.ai.model_name"),
                    &t!("settings.ai.model_name_placeholder"),
                    state.ai_ollama_model.text(),
                    SettingsMessage::OllamaModelChanged,
                    InputField::OllamaModel,
                ),
            ],
        ));
    } else {
        let key_label = match state.ai_provider.as_str() {
            "OpenAI" => t!("settings.ai.openai_api_key"),
            "Gemini" => t!("settings.ai.google_api_key"),
            "Copilot" => t!("settings.ai.github_token"),
            _ => t!("settings.ai.anthropic_api_key"),
        };

        let model_options: &[&str] = match state.ai_provider.as_str() {
            "OpenAI" => &["gpt-4o", "gpt-4o-mini", "o4-mini"],
            "Gemini" => &[
                "gemini-2.0-flash",
                "gemini-2.5-flash-preview-05-20",
                "gemini-2.5-pro",
            ],
            "Copilot" => &["openai/gpt-4o", "openai/gpt-4o-mini"],
            _ => &[
                "claude-haiku-4-5-20251001",
                "claude-sonnet-4-5",
                "claude-sonnet-4-6",
                "claude-opus-4-6",
            ],
        };

        col = col.push(section(
            tr(t!("settings.ai.api_key")),
            vec![
                input_row_secure(
                    "ai-api-key",
                    &key_label,
                    "",
                    state.ai_api_key.text(),
                    SettingsMessage::AiApiKeyChanged,
                    InputField::AiApiKey,
                ),
                setting_row(
                    tr(t!("settings.ai.model")),
                    widgets::select(
                        model_options,
                        &state.ai_model,
                        state.open_select == Some(SelectField::AiModel),
                        SettingsMessage::ToggleSelect(SelectField::AiModel),
                        SettingsMessage::AiModelChanged,
                    ),
                    SettingsMessage::ToggleSelect(SelectField::AiModel),
                ),
            ],
        ));
    }

    col = col.push(section_with_subtitle(
        tr(t!("settings.ai.features")),
        tr(t!("settings.ai.features_description")),
        vec![
            toggle_row(
                tr(t!("settings.ai.enable")),
                t!("settings.ai.enable_description"),
                state.ai_enabled,
                SettingsMessage::ToggleAiEnabled,
            ),
            toggle_row(
                tr(t!("settings.ai.auto_categorize")),
                t!("settings.ai.auto_categorize_description"),
                state.ai_auto_categorize,
                SettingsMessage::ToggleAiAutoCategorize,
            ),
            toggle_row(
                tr(t!("settings.ai.auto_summarize")),
                t!("settings.ai.auto_summarize_description"),
                state.ai_auto_summarize,
                SettingsMessage::ToggleAiAutoSummarize,
            ),
        ],
    ));

    col = col.push(section(
        tr(t!("settings.ai.auto_draft_replies")),
        vec![
            toggle_row(
                tr(t!("settings.ai.auto_draft")),
                t!("settings.ai.auto_draft_description"),
                state.ai_auto_draft,
                SettingsMessage::ToggleAiAutoDraft,
            ),
            toggle_row(
                tr(t!("settings.ai.writing_style")),
                t!("settings.ai.writing_style_description"),
                state.ai_writing_style,
                SettingsMessage::ToggleAiWritingStyle,
            ),
        ],
    ));

    col = col.push(section(
        tr(t!("settings.ai.auto_archive_categories")),
        vec![
            toggle_row(
                tr(t!("settings.common.category_updates")),
                t!("settings.ai.archive_updates_description"),
                state.ai_auto_archive_updates,
                SettingsMessage::ToggleAiAutoArchiveUpdates,
            ),
            toggle_row(
                tr(t!("settings.common.category_promotions")),
                t!("settings.ai.archive_promotions_description"),
                state.ai_auto_archive_promotions,
                SettingsMessage::ToggleAiAutoArchivePromotions,
            ),
            toggle_row(
                tr(t!("settings.common.category_social")),
                t!("settings.ai.archive_social_description"),
                state.ai_auto_archive_social,
                SettingsMessage::ToggleAiAutoArchiveSocial,
            ),
            toggle_row(
                tr(t!("settings.common.category_newsletters")),
                t!("settings.ai.archive_newsletters_description"),
                state.ai_auto_archive_newsletters,
                SettingsMessage::ToggleAiAutoArchiveNewsletters,
            ),
        ],
    ));

    col.into()
}
