//! `agent.call`: Settings reads and changes what AI agents may do. Every
//! answer carries the whole picture (policies, approvals, recent log), so
//! the screen never patches its copy.

use std::sync::Arc;

use serde_json::Value;
use service_api::{AgentParams, ServiceError};

use crate::boot::BootSharedState;
use crate::mcp;

pub(crate) async fn handle_call(
    boot_state: &Arc<BootSharedState>,
    params: AgentParams,
) -> Result<Value, ServiceError> {
    let decided = match params {
        AgentParams::Overview => None,
        AgentParams::Undo { action_id } => {
            mcp::undo::apply(boot_state, action_id)
                .await
                .map_err(|message| ServiceError::InvalidParams {
                    method: "agent.call".into(),
                    message,
                })?;
            None
        }
        AgentParams::SetPolicy { account_id, rights } => {
            mcp::set_policy(boot_state, account_id, mcp::PolicyChange::Default(rights)).await?;
            None
        }
        AgentParams::SetAssistantPolicy {
            account_id,
            access_id,
            policy,
        } => {
            mcp::set_policy(
                boot_state,
                account_id,
                mcp::PolicyChange::Individual(access_id, policy),
            )
            .await?;
            None
        }
        AgentParams::Decide {
            approval_id,
            approve,
        } => Some(mcp::decide(boot_state, approval_id, approve).await?),
    };
    let mut ack = mcp::overview(boot_state).await?;
    ack.decided = decided;
    serde_json::to_value(ack).map_err(|error| ServiceError::Internal(error.to_string()))
}
