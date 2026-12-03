//! `mcp.status`, `mcp.set_enabled` and `mcp.access` handlers:
//! the Settings side of the local MCP server (`crate::mcp`).

use std::sync::Arc;

use serde_json::Value;
use service_api::{McpAccessParams, McpSetEnabledParams, McpStatusAck, ServiceError};

use crate::boot::BootSharedState;

fn ack(result: Result<McpStatusAck, ServiceError>) -> Result<Value, ServiceError> {
    serde_json::to_value(result?).map_err(|e| ServiceError::Internal(e.to_string()))
}

pub(crate) async fn handle_status(
    boot_state: &Arc<BootSharedState>,
) -> Result<Value, ServiceError> {
    ack(crate::mcp::status(boot_state).await)
}

pub(crate) async fn handle_set_enabled(
    boot_state: &Arc<BootSharedState>,
    params: McpSetEnabledParams,
) -> Result<Value, ServiceError> {
    ack(crate::mcp::set_enabled(boot_state, params.enabled, params.port).await)
}

pub(crate) async fn handle_access(
    boot_state: &Arc<BootSharedState>,
    params: McpAccessParams,
) -> Result<Value, ServiceError> {
    ack(crate::mcp::change_access(boot_state, params).await)
}
