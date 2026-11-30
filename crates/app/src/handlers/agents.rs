//! Settings > AI: the local MCP server that lets AI agents on this machine
//! work with the mailboxes. The server lives in the Service; these handlers
//! read its state, switch it and replace its token, and hand the Service's
//! answer to the Settings panel.

use iced::Task;
use rust_i18n::t;
use service_api::{McpServerState, McpStatusAck};

use crate::service_client::{ClientError, ServiceClient};
use crate::{Message, ReadyApp};

impl ReadyApp {
    /// Ask the Service for the server's state. Silent when the Service is
    /// not up yet: the next boot notification asks again.
    pub(crate) fn load_agent_server_status(&self) -> Task<Message> {
        let Some(client) = self.service_client.clone() else {
            return Task::none();
        };
        Task::perform(
            async move { client.mcp_status().await.map_err(|e| e.to_string()) },
            Message::AgentServerStatus,
        )
    }

    pub(crate) fn set_agent_server_enabled(&mut self, enabled: bool) -> Task<Message> {
        self.agent_server_request(
            move |client| async move { client.mcp_set_enabled(enabled).await },
        )
    }

    pub(crate) fn regenerate_agent_token(&mut self) -> Task<Message> {
        self.agent_server_request(|client| async move { client.mcp_regenerate_token().await })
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
                self.settings.agent_server = Some(status);
                Task::none()
            }
            Err(error) => {
                self.status_bar
                    .show_confirmation(t!("settings.ai.agents_failed", error = error).into_owned());
                // The switch was moved optimistically: read the real state back.
                self.load_agent_server_status()
            }
        }
    }
}
