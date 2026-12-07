//! Settings > AI: the local MCP server that lets AI agents on this machine
//! work with the mailboxes. The server lives in the Service; these handlers
//! read its state, switch it, create and remove agents' accesses, and hand
//! the Service's answer to the Settings panel.

use iced::Task;
use rust_i18n::t;
use service_api::{McpAccessParams, McpServerState, McpStatusAck};

use crate::agent_connect::{self, AgentApp, AgentLink};
use crate::service_client::{ClientError, ServiceClient};
use crate::{Message, ReadyApp};

/// How long a reopened assistant gets to start its MCP servers before
/// Settings reads whether it loaded Courly.
const RELAUNCH_GRACE: std::time::Duration = std::time::Duration::from_secs(8);

/// Bring Courly's skills up to date where it wrote them, then read every
/// assistant's configuration, off the UI thread.
fn load_agent_links() -> Task<Message> {
    Task::perform(
        async {
            tokio::task::spawn_blocking(|| {
                crate::agent_skills::refresh_installed();
                agent_connect::link_states()
            })
            .await
            .unwrap_or_default()
        },
        Message::AgentLinksLoaded,
    )
}

impl ReadyApp {
    /// Ask the Service for the server's state. Silent when the Service is
    /// not up yet: the next boot notification asks again.
    pub(crate) fn load_agent_server_status(&self) -> Task<Message> {
        let links = load_agent_links();
        let Some(client) = self.service_client.clone() else {
            return links;
        };
        let client_ai = std::sync::Arc::clone(&client);
        Task::batch([
            Task::perform(
                async move { client.mcp_status().await.map_err(|e| e.to_string()) },
                Message::AgentServerStatus,
            ),
            Task::perform(
                async move { client_ai.ai_get_config().await.map_err(|e| e.to_string()) },
                Message::AiConfigLoaded,
            ),
            links,
        ])
    }

    /// Give one assistant its access, then write Courly into its
    /// configuration, off the UI thread. An assistant that reaches Courly
    /// through McpHub needs no access of its own: McpHub holds it.
    pub(crate) fn connect_agent(&mut self, agent: AgentApp) -> Task<Message> {
        let client = self.service_client.clone();
        Task::perform(
            async move {
                let link = tokio::task::spawn_blocking(move || agent_connect::link_state(agent))
                    .await
                    .map_err(|error| error.to_string())?;
                if link != AgentLink::ViaHub {
                    let client = client.ok_or_else(|| {
                        t!("main.side_panel.templates.service_unavailable").into_owned()
                    })?;
                    client
                        .mcp_access(McpAccessParams::Create {
                            name: agent.name().to_string(),
                            client: Some(agent.client_key().to_string()),
                        })
                        .await
                        .map_err(|error| error.to_string())?;
                }
                tokio::task::spawn_blocking(move || agent_connect::connect(agent))
                    .await
                    .unwrap_or_else(|error| Err(error.to_string()))
            },
            move |result| Message::AgentConnected(agent, result),
        )
    }

    /// Quit and reopen an assistant off the UI thread, then give it a few
    /// seconds to start Courly before reading the links again.
    pub(crate) fn restart_agent(&mut self, agent: AgentApp) -> Task<Message> {
        Task::perform(
            async move {
                let result = tokio::task::spawn_blocking(move || agent_connect::restart(agent))
                    .await
                    .unwrap_or_else(|error| Err(error.to_string()));
                if result.is_ok() {
                    tokio::time::sleep(RELAUNCH_GRACE).await;
                }
                result
            },
            move |result| Message::AgentRestarted(agent, result),
        )
    }

    pub(crate) fn handle_agent_restarted(
        &mut self,
        agent: AgentApp,
        result: Result<(), String>,
    ) -> Task<Message> {
        self.settings.connecting_agent = None;
        let note = match result {
            Ok(()) => t!("settings.ai.restart_done", app = agent.name()),
            Err(error) => {
                log::warn!("restarting {} failed: {error}", agent.name());
                t!(
                    "settings.ai.restart_failed",
                    app = agent.name(),
                    error = error
                )
            }
        };
        self.status_bar.show_confirmation(note.into_owned());
        load_agent_links()
    }

    pub(crate) fn handle_agent_connected(
        &mut self,
        agent: AgentApp,
        result: Result<(), String>,
    ) -> Task<Message> {
        self.settings.connecting_agent = None;
        let note = match result {
            Ok(()) if agent.can_restart() => {
                t!("settings.ai.connect_done_restart", app = agent.name())
            }
            Ok(()) => t!("settings.ai.connect_done", app = agent.name()),
            Err(error) => {
                log::warn!("connecting {} failed: {error}", agent.name());
                t!(
                    "settings.ai.connect_failed",
                    app = agent.name(),
                    error = error
                )
            }
        };
        self.status_bar.show_confirmation(note.into_owned());
        load_agent_links()
    }

    pub(crate) fn set_agent_server_enabled(&mut self, enabled: bool) -> Task<Message> {
        self.agent_server_request(
            move |client| async move { client.mcp_set_enabled(enabled).await },
        )
    }

    /// An access made by hand, named after how many exist already. Its
    /// token comes back once and goes to the clipboard.
    pub(crate) fn create_agent_access(&mut self) -> Task<Message> {
        let count = self.settings.agent_server.as_ref().map_or(0, |status| {
            status
                .accesses
                .iter()
                .filter(|a| a.client.is_none())
                .count()
        });
        let name = t!("settings.ai.access_manual_name", number = count + 1).into_owned();
        self.agent_server_request(move |client| async move {
            client
                .mcp_access(McpAccessParams::Create { name, client: None })
                .await
        })
    }

    pub(crate) fn delete_agent_access(&mut self, id: String) -> Task<Message> {
        self.agent_server_request(move |client| async move {
            client.mcp_access(McpAccessParams::Delete { id }).await
        })
    }

    /// Before accesses, every agent shared one token. Once both the
    /// Service's answer and the assistants' configurations are known, give
    /// each assistant that names Courly its own access and retire the
    /// shared token. Runs once; an assistant connected later gets its access
    /// from Connect.
    pub(crate) fn migrate_agent_accesses(&mut self) -> Task<Message> {
        let shared = self
            .settings
            .agent_server
            .as_ref()
            .is_some_and(|status| status.shared_token);
        if !shared || self.settings.migrating_accesses || self.settings.agent_links.is_empty() {
            return Task::none();
        }
        let clients: Vec<(String, String)> = self
            .settings
            .agent_links
            .iter()
            .filter(|(_, link, _)| matches!(link, AgentLink::Added | AgentLink::Connected))
            .map(|(agent, _, _)| (agent.client_key().to_string(), agent.name().to_string()))
            .collect();
        self.settings.migrating_accesses = true;
        self.agent_server_request(move |client| async move {
            client
                .mcp_access(McpAccessParams::Migrate { clients })
                .await
        })
    }

    fn agent_server_request<F, Fut>(&mut self, request: F) -> Task<Message>
    where
        F: FnOnce(std::sync::Arc<ServiceClient>) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = Result<McpStatusAck, ClientError>> + Send + 'static,
    {
        let Some(client) = self.service_client.clone() else {
            self.status_bar.show_confirmation(
                t!(
                    "settings.ai.agents_failed",
                    error = t!("main.side_panel.templates.service_unavailable")
                )
                .into_owned(),
            );
            return self.load_agent_server_status();
        };
        Task::perform(
            async move { request(client).await.map_err(|e| e.to_string()) },
            Message::AgentServerStatus,
        )
    }

    pub(crate) fn handle_agent_server_status(
        &mut self,
        result: Result<McpStatusAck, String>,
    ) -> Task<Message> {
        match result {
            Ok(status) => {
                if status.enabled && status.state == McpServerState::PortInUse {
                    self.status_bar.show_confirmation(
                        t!("settings.ai.agents_port_in_use", port = status.port).into_owned(),
                    );
                }
                let copy = status.new_token.as_ref().map(|token| {
                    self.status_bar
                        .show_confirmation(t!("settings.ai.access_created").into_owned());
                    iced::clipboard::write(token.expose().to_string()).discard()
                });
                let migrated = !status.shared_token;
                self.settings.agent_server = Some(status);
                if migrated {
                    self.settings.migrating_accesses = false;
                }
                Task::batch([
                    copy.unwrap_or_else(Task::none),
                    self.migrate_agent_accesses(),
                ])
            }
            Err(error) => {
                // A failed migration stays marked as running, so the
                // status read below does not start it again in a loop: the
                // next launch retries it.
                self.status_bar
                    .show_confirmation(t!("settings.ai.agents_failed", error = error).into_owned());
                // The switch was moved optimistically: read the real state back.
                self.load_agent_server_status()
            }
        }
    }

    pub(crate) fn save_ai_config(
        &mut self,
        params: service_api::AiConfigUpdateParams,
    ) -> Task<Message> {
        let Some(client) = self.service_client.clone() else {
            self.settings.ai_saving = false;
            self.settings.ai_status_note = Some(t!("settings.ai.service_unavailable").into_owned());
            return Task::none();
        };
        Task::perform(
            async move {
                client
                    .ai_save_config(params)
                    .await
                    .map_err(|e| e.to_string())
            },
            Message::AiConfigLoaded,
        )
    }

    pub(crate) fn handle_ai_config_loaded(
        &mut self,
        result: Result<service_api::AiConfigSummary, String>,
    ) -> Task<Message> {
        let was_saving = self.settings.ai_saving;
        match result {
            Ok(summary) => {
                let enabled = summary.enabled;
                self.settings.apply_ai_config(summary);
                self.reading_pane.ai_enabled = enabled;
                for window in self.pop_out_windows.values_mut() {
                    if let crate::pop_out::PopOutWindow::Compose(compose) = window {
                        compose.ai_enabled = enabled;
                    }
                }
                if was_saving {
                    self.settings.ai_status_note =
                        Some(t!("settings.ai.config_saved").into_owned());
                }
            }
            Err(error) => {
                self.settings.ai_saving = false;
                if was_saving {
                    self.settings.ai_status_note = Some(error);
                } else {
                    log::warn!("AI config not loaded: {error}");
                }
            }
        }
        Task::none()
    }

    pub(crate) fn handle_summarize_current_thread(&mut self) -> Task<Message> {
        let Some(thread_id) = self.reading_pane.current_thread_id().map(str::to_string) else {
            return Task::none();
        };
        let Some(client) = self.service_client.clone() else {
            self.reading_pane.apply_ai_summary(
                &thread_id,
                Err(t!("settings.ai.service_unavailable").into_owned()),
            );
            return Task::none();
        };

        let items: Vec<service_api::AiMessageItem> = self
            .reading_pane
            .thread_messages
            .iter()
            .map(|m| service_api::AiMessageItem {
                from_name: m.from_name.clone(),
                from_address: m.from_address.clone(),
                subject: m.subject.clone(),
                date: m.date.unwrap_or(0),
                body_text: m.body_text.clone(),
                snippet: m.snippet.clone(),
            })
            .collect();

        let client_replies = std::sync::Arc::clone(&client);
        let items_replies = items.clone();
        let tid_summary = thread_id.clone();
        let tid_replies = thread_id;

        Task::batch([
            Task::perform(
                async move {
                    client
                        .ai_summarize_thread(items)
                        .await
                        .map(|r| r.text)
                        .map_err(|e| e.to_string())
                },
                move |result| Message::AiThreadSummaryLoaded {
                    thread_id: tid_summary,
                    result,
                },
            ),
            Task::perform(
                async move {
                    client_replies
                        .ai_suggest_replies(items_replies)
                        .await
                        .map(|r| r.replies)
                        .map_err(|e| e.to_string())
                },
                move |result| Message::AiSuggestedRepliesLoaded {
                    thread_id: tid_replies,
                    result,
                },
            ),
        ])
    }

    pub(crate) fn handle_reply_with_suggested_text(&mut self, reply_text: &str) -> Task<Message> {
        let Some(last_idx) = self.reading_pane.thread_messages.len().checked_sub(1) else {
            return Task::none();
        };
        let task = self.handle_reading_pane_compose(
            last_idx,
            crate::pop_out::compose::ComposeMode::Reply {
                original_subject: self.current_subject(),
            },
        );
        if let Some(id) = self.inline_compose
            && let Some(crate::pop_out::PopOutWindow::Compose(state)) =
                self.pop_out_windows.get_mut(&id)
        {
            state.body.replace_with_translation(reply_text, false);
        }
        task
    }

    pub(crate) fn handle_compose_ai_transform(
        &mut self,
        window_id: iced::window::Id,
        kind: service_api::AiTransformKind,
    ) -> Task<Message> {
        let Some(crate::pop_out::PopOutWindow::Compose(state)) =
            self.pop_out_windows.get_mut(&window_id)
        else {
            return Task::none();
        };
        let text = state.body.document.flattened_text();
        if text.trim().is_empty() {
            state.ai_error = Some(t!("compose.ai.empty_body").into_owned());
            return Task::none();
        }
        let Some(client) = self.service_client.clone() else {
            state.ai_error = Some(t!("settings.ai.service_unavailable").into_owned());
            return Task::none();
        };
        state.ai_busy = true;
        state.ai_error = None;
        Task::perform(
            async move {
                client
                    .ai_transform_text(text, kind)
                    .await
                    .map(|r| r.text)
                    .map_err(|e| e.to_string())
            },
            move |result| Message::AiComposeTransformDone { window_id, result },
        )
    }

    pub(crate) fn handle_compose_ai_transform_done(
        &mut self,
        window_id: iced::window::Id,
        result: Result<String, String>,
    ) -> Task<Message> {
        let Some(crate::pop_out::PopOutWindow::Compose(state)) =
            self.pop_out_windows.get_mut(&window_id)
        else {
            return Task::none();
        };
        state.ai_busy = false;
        match result {
            Ok(rewritten) => {
                state.body.replace_with_translation(&rewritten, false);
                state.ai_error = None;
                state.draft_dirty = true;
            }
            Err(err) => {
                state.ai_error = Some(err);
            }
        }
        Task::none()
    }
}
