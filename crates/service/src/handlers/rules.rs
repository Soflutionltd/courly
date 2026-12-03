//! Mail rules handler: `rules.call`.
//!
//! Every operation answers with the whole rule list, so Settings replaces
//! its copy instead of patching it. A rule is checked against the engine
//! (`sync::rules::RuleSpec`) before it is stored: a rule the sweep could not
//! compile never reaches the table.

use std::sync::Arc;

use db::db::queries_extra::agent;
use db::db::queries_extra::rules::{self as store, RuleWrite, StoredRule};
use serde_json::Value;
use service_api::{RuleRow, RuleTarget, RulesAck, RulesParams, ServiceError};
use sync::rules::RuleSpec;

use crate::boot::BootSharedState;

pub(crate) async fn handle_call(
    boot_state: &Arc<BootSharedState>,
    params: RulesParams,
) -> Result<Value, ServiceError> {
    let write_db = boot_state.write_db_state()?;
    let mut saved_id = None;
    let mut acted = None;
    match params {
        RulesParams::List => {}
        RulesParams::Save {
            id,
            account_id,
            name,
            is_enabled,
            criteria_json,
            actions_json,
        } => {
            let name = name.trim().to_string();
            if name.is_empty() {
                return Err(invalid("a rule needs a name".into()));
            }
            let spec = RuleSpec::from_json(&criteria_json, &actions_json).map_err(invalid)?;
            spec.validate().map_err(invalid)?;
            // Store the engine's own rendering, so what is read back is
            // exactly what was checked.
            let (criteria_json, actions_json) = spec.to_json();
            let rule = RuleWrite {
                id,
                account_id,
                name,
                is_enabled,
                criteria_json,
                actions_json,
            };
            let id = write_db
                .with_write(move |conn| store::save_rule(conn, &rule))
                .await
                .map_err(ServiceError::Internal)?;
            saved_id = Some(id);
        }
        RulesParams::SetEnabled { rule_id, enabled } => {
            write_db
                .with_write(move |conn| store::set_rule_enabled(conn, &rule_id, enabled))
                .await
                .map_err(ServiceError::Internal)?;
        }
        RulesParams::Delete { rule_id } => {
            write_db
                .with_write(move |conn| store::delete_rule(conn, &rule_id))
                .await
                .map_err(ServiceError::Internal)?;
        }
        RulesParams::Reorder {
            account_id,
            rule_ids,
        } => {
            write_db
                .with_write(move |conn| store::reorder_rules(conn, &account_id, &rule_ids))
                .await
                .map_err(ServiceError::Internal)?;
        }
        RulesParams::RunNow { rule_id, folder_id } => {
            let ctx = crate::actions::worker::build_action_context(
                write_db.clone(),
                boot_state
                    .read_db_state()
                    .ok_or_else(|| ServiceError::Internal("read DB is not initialized".into()))?,
                boot_state
                    .encryption_key()
                    .ok_or_else(|| ServiceError::Internal("encryption key is not loaded".into()))?,
                boot_state.app_data_dir(),
            )
            .map_err(ServiceError::Internal)?;
            let runtime = boot_state.sync_runtime();
            let count = crate::rules_runner::run_rule_on_folder(
                &ctx,
                runtime.as_deref(),
                rule_id,
                folder_id,
            )
            .await
            .map_err(ServiceError::Internal)?;
            acted = Some(u64::try_from(count).map_err(|e| ServiceError::Internal(e.to_string()))?);
        }
    }

    let (rules, accounts, folders, labels) = write_db
        .with_write(|conn| {
            let read = conn.as_read();
            let rules = store::list_rules(&read)?;
            let accounts = agent::list_agent_accounts(&read)?;
            let folders = agent::list_agent_folders(&read, None)?;
            let labels = agent::list_agent_labels(&read, None)?;
            Ok((rules, accounts, folders, labels))
        })
        .await
        .map_err(ServiceError::Internal)?;
    serde_json::to_value(RulesAck {
        rules: rules.into_iter().map(row_of).collect(),
        accounts: accounts
            .into_iter()
            .filter(|account| account.is_active)
            .map(|account| RuleTarget {
                account_id: account.id.clone(),
                id: account.id,
                name: account.email,
            })
            .collect(),
        folders: folders
            .into_iter()
            .map(|folder| RuleTarget {
                account_id: folder.account_id,
                id: folder.id,
                name: folder.name,
            })
            .collect(),
        labels: labels
            .into_iter()
            .map(|label| RuleTarget {
                account_id: label.account_id,
                id: label.id,
                name: label.name,
            })
            .collect(),
        saved_id,
        acted,
    })
    .map_err(|e| ServiceError::Internal(e.to_string()))
}

fn invalid(message: String) -> ServiceError {
    ServiceError::InvalidParams {
        method: "rules.call".into(),
        message,
    }
}

fn row_of(rule: StoredRule) -> RuleRow {
    RuleRow {
        id: rule.id,
        account_id: rule.account_id,
        name: rule.name,
        is_enabled: rule.is_enabled,
        criteria_json: rule.criteria_json,
        actions_json: rule.actions_json,
        hit_count: rule.hit_count,
        last_hit_at: rule.last_hit_at,
    }
}
