//! Wire types for mail rules (`rules.call`).
//!
//! One request carries every operation Settings needs on the rule list; the
//! answer is always the whole list after the operation, so the UI never has
//! to patch its copy. A rule's conditions and actions travel as the two JSON
//! documents the Service stores (`sync::rules::RuleSpec::to_json`), which
//! keeps this crate free of the rules engine.

use serde::{Deserialize, Serialize};

/// What to do with the rule list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum RulesParams {
    List,
    /// Create (`id: None`) or replace a rule. The Service checks the
    /// documents parse into a valid rule before storing them.
    Save {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
        account_id: String,
        name: String,
        is_enabled: bool,
        criteria_json: String,
        actions_json: String,
    },
    SetEnabled {
        rule_id: String,
        enabled: bool,
    },
    Delete {
        rule_id: String,
    },
    /// The account's rules in their new order.
    Reorder {
        account_id: String,
        rule_ids: Vec<String>,
    },
    /// Run one rule now over a folder's newest messages.
    RunNow {
        rule_id: String,
        folder_id: String,
    },
}

/// One rule as Settings shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuleRow {
    pub id: String,
    pub account_id: String,
    pub name: String,
    pub is_enabled: bool,
    pub criteria_json: String,
    pub actions_json: String,
    /// Messages the rule has acted on.
    pub hit_count: i64,
    /// Unix milliseconds of its last action.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_hit_at: Option<i64>,
}

/// An account, folder or label a rule can name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuleTarget {
    pub account_id: String,
    pub id: String,
    pub name: String,
}

/// Answer to every `rules.call`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RulesAck {
    pub rules: Vec<RuleRow>,
    /// Accounts a rule can be written for (`account_id` and `id` are both
    /// the account id, `name` its address).
    #[serde(default)]
    pub accounts: Vec<RuleTarget>,
    /// Folders a rule can move mail to.
    #[serde(default)]
    pub folders: Vec<RuleTarget>,
    /// Labels a rule can put on mail.
    #[serde(default)]
    pub labels: Vec<RuleTarget>,
    /// The id of the rule a `Save` stored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub saved_id: Option<String>,
    /// How many messages a `RunNow` acted on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub acted: Option<u64>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn operations_travel_tagged_by_name() {
        let params = RulesParams::RunNow {
            rule_id: "r1".into(),
            folder_id: "INBOX".into(),
        };
        let json = serde_json::to_value(&params).expect("serialize");
        assert_eq!(json["op"], "run_now");
        let back: RulesParams = serde_json::from_value(json).expect("deserialize");
        assert_eq!(back, params);
        let list: RulesParams =
            serde_json::from_value(serde_json::json!({ "op": "list" })).expect("list");
        assert_eq!(list, RulesParams::List);
    }
}
