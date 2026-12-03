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
        Task::batch([
            Task::perform(
                async move { client.mcp_status().await.map_err(|e| e.to_string()) },
                Message::AgentServerStatus,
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
}
