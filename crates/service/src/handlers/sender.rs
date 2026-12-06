//! Blocked sender handlers: `sender.block` and `sender.unblock`.
//!
//! The blocked list lives in `blocked_senders`, and a block holds on every
//! account, whichever one it was made from. On each Microsoft (Graph)
//! account the block is also enforced server-side by an inbox rule that moves
//! the sender's mail to Junk Email, so it applies on every device even while
//! Courly is closed; each account's rule id is stored on its row so
//! unblocking can delete it. Other providers rely on the blocked sender sweep
//! alone: Gmail filters cannot target Spam, and IMAP and JMAP have no rule
//! Courly sets.
//!
//! Moving mail is not done here: the open thread goes to Spam through the
//! regular action pipeline and later mail through the sweep.

use std::sync::Arc;

use common::types::NamespaceAttribution;
use conduit_types::{
    AccountErrorKind, ContainerId, FilterAction, FilterCondition, FilterRuleCreate, FolderRole,
    ServerFilterCreate, ServerFilterId,
};
use serde_json::Value;
use service_api::{SenderBlockAck, SenderBlockParams, SenderUnblockAck, ServiceError};

use crate::boot::BootSharedState;
use crate::conduit::ConduitProviderKind;
use crate::conduit::resident::ResidentActionAccount;
use crate::conduit::server_filters::{ServerFilterError, ServerFilterSurface};
use crate::sync::SyncRuntime;
use service_state::WriteDbState;

pub(crate) async fn handle_block(
    boot_state: &Arc<BootSharedState>,
    params: SenderBlockParams,
) -> Result<Value, ServiceError> {
    let write_db = boot_state.write_db_state()?;
    let account_id = params.account_id.clone();
    let address = params.sender_address.clone();
    let newly_blocked = write_db
        .with_write(move |conn| db::db::queries_extra::block_sender(conn, &account_id, &address))
        .await
        .map_err(ServiceError::Internal)?;

    // A fresh block asks for its rules again, even when an earlier block of
    // the same address was tried in this run and then lifted.
    let normalized = db::db::queries_extra::normalize_sender_address(&params.sender_address);
    TRIED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .retain(|(_, tried)| *tried != normalized);
    // Mail already in any inbox from this sender goes to Spam at once.
    crate::blocked_sender_runner::queue_catch_up(&normalized);
    boot_state.notify_action_worker();
    // The local block already holds on every account: a server rule that
    // cannot be created leaves the sweep to send the mail to Spam while
    // Courly runs.
    if let Some(runtime) = boot_state.sync_runtime() {
        create_missing_junk_rules(&runtime, &write_db).await;
    }

    serde_json::to_value(SenderBlockAck { newly_blocked })
        .map_err(|e| ServiceError::Internal(e.to_string()))
}

pub(crate) async fn handle_unblock(
    boot_state: &Arc<BootSharedState>,
    params: SenderBlockParams,
) -> Result<Value, ServiceError> {
    let write_db = boot_state.write_db_state()?;
    let address = params.sender_address.clone();
    let rows = write_db
        .with_write(move |conn| db::db::queries_extra::blocked_sender_rows(conn, &address))
        .await
        .map_err(ServiceError::Internal)?;

    // The server rules go first: one left behind would keep sending the
    // sender's mail to Junk after the user unblocked them. A failure leaves
    // the block in place on every account so the user can retry.
    for row in &rows {
        let Some(rule_id) = row.provider_rule_id.clone() else {
            continue;
        };
        let reachable = match boot_state.sync_runtime() {
            Some(runtime) => graph_account(&runtime, &row.account_id).await,
            None => None,
        };
        let (_, filters) = reachable.ok_or_else(|| {
            ServiceError::Internal(
                "an account is not connected; its junk rule cannot be removed yet".into(),
            )
        })?;
        delete_junk_rule(&filters, &row.account_id, rule_id).await?;
    }

    let address = params.sender_address.clone();
    let removed = write_db
        .with_write(move |conn| db::db::queries_extra::unblock_sender(conn, &address))
        .await
        .map_err(ServiceError::Internal)?;
    serde_json::to_value(SenderUnblockAck {
        was_blocked: !removed.is_empty(),
    })
    .map_err(|e| ServiceError::Internal(e.to_string()))
}

/// The account's resident handle, with the server filter surface to change
/// its rules, when it is a Microsoft (Graph) account the engine can reach
/// now; `None` for other providers or an offline account.
async fn graph_account(
    runtime: &SyncRuntime,
    account_id: &str,
) -> Option<(ResidentActionAccount, ServerFilterSurface)> {
    match runtime.resident_action_account(account_id).await {
        Ok(account) if account.provider == ConduitProviderKind::Graph => {
            Some((account, runtime.server_filters()))
        }
        Ok(_) => None,
        Err(error) => {
            log::warn!("sender rule: account {account_id} not reachable: {error}");
            None
        }
    }
}

/// Blocks whose server rule was already asked for in this service run, as
/// (account id, normalized address).
static TRIED: std::sync::Mutex<Vec<(String, String)>> = std::sync::Mutex::new(Vec::new());

/// Give every block that no server rule enforces one more try at its rule.
///
/// A block whose rule could not be created, the account being offline or
/// the server refusing, is otherwise held by the sweep alone: the sender's
/// mail shows in the inbox until the sweep moves it, and reaches the other
/// devices untouched. Each block is tried once per service run, so a rule
/// the server keeps refusing is not asked for on every wakeup.
pub(crate) async fn create_missing_junk_rules(runtime: &SyncRuntime, write_db: &WriteDbState) {
    let pending = match write_db
        .with_write(db::db::queries_extra::blocked_senders_without_rule)
        .await
    {
        Ok(pending) => pending,
        Err(error) => {
            log::warn!("sender rule: blocks without a rule could not be read: {error}");
            return;
        }
    };
    for blocked in pending {
        let key = (blocked.account_id.clone(), blocked.sender_address.clone());
        let Some((account, filters)) = graph_account(runtime, &blocked.account_id).await else {
            // Another provider, or offline for now: an offline account is
            // tried again on a later wakeup.
            continue;
        };
        {
            let mut tried = TRIED
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if tried.contains(&key) {
                continue;
            }
            tried.push(key);
        }
        match create_junk_rule(
            &account,
            &filters,
            &blocked.account_id,
            &blocked.sender_address,
        )
        .await
        {
            Ok(rule_id) => {
                let account_id = blocked.account_id.clone();
                let address = blocked.sender_address.clone();
                let stored = write_db
                    .with_write(move |conn| {
                        db::db::queries_extra::set_blocked_sender_rule_id(
                            conn,
                            &account_id,
                            &address,
                            Some(&rule_id.0),
                        )
                    })
                    .await;
                match stored {
                    Ok(()) => log::info!(
                        "sender rule: junk rule created for a block that had none on account {}",
                        blocked.account_id
                    ),
                    Err(error) => log::warn!("sender rule: rule id not stored: {error}"),
                }
            }
            Err(error) => log::warn!(
                "sender rule: junk rule still not created on account {}: {error}",
                blocked.account_id
            ),
        }
    }
}

async fn create_junk_rule(
    account: &ResidentActionAccount,
    filters: &ServerFilterSurface,
    account_id: &str,
    sender_address: &str,
) -> Result<ServerFilterId, String> {
    let junk = account
        .containers
        .role_target(&NamespaceAttribution::Personal, FolderRole::Spam)
        .ok_or_else(|| "the account has no Junk Email folder".to_string())?
        .to_string();
    let rule = FilterRuleCreate {
        name: Some(format!(
            "Courly: {}",
            db::db::queries_extra::normalize_sender_address(sender_address)
        )),
        is_enabled: true,
        condition: FilterCondition::From(sender_address.trim().to_string()),
        actions: vec![FilterAction::MoveTo(ContainerId(junk))],
        stop_processing: true,
    };
    filters
        .create(account_id, ServerFilterCreate::Rule(rule))
        .await
        .map_err(|error| error.to_string())
}

async fn delete_junk_rule(
    filters: &ServerFilterSurface,
    account_id: &str,
    rule_id: String,
) -> Result<(), ServiceError> {
    match filters.delete(account_id, ServerFilterId(rule_id)).await {
        Ok(()) => Ok(()),
        // Removed by hand in Outlook already: nothing left to undo.
        Err(ServerFilterError::Engine(conduit_sync::Error::Account(error)))
            if matches!(error.kind(), AccountErrorKind::NotFound(_)) =>
        {
            Ok(())
        }
        Err(error) => Err(ServiceError::Internal(format!(
            "junk rule not removed: {error}"
        ))),
    }
}
