//! Per-thread UI state wire types.
//!
//! Service owns writes to the `thread_ui_state` table, keyed on
//! `(account_id, thread_id)`. Today's only field is `attachments_collapsed`; the
//! IPC carries the full row so future thread-scoped UI flags get a
//! wire-shape they can extend.

use serde::{Deserialize, Serialize};

/// `thread_ui_state.set` request body.
///
/// `attachments_collapsed` is `Option<bool>` so the IPC can be extended
/// to carry partial updates if more fields land here later (today's
/// only caller always sets the field, but future fields can be `None`
/// to leave-as-is). The Service-side handler treats `Some(value)` as
/// "set to value" and `None` as "leave existing row column unchanged."
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThreadUiStateSetParams {
    pub account_id: String,
    pub thread_id: String,
    pub attachments_collapsed: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card: Option<(String, bool)>,
}

/// `thread_ui_state.set` ack. Empty struct; failure surfaces through
/// `ServiceResponse::Error`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThreadUiStateSetAck;

/// Only hashes and explicit user choices go into the private mailbox document.
/// Absence means use the normal reading order. An explicit close is a tombstone.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CardStates {
    entries: std::collections::BTreeMap<String, (u64, bool)>,
}

pub fn card_store(account: &str) -> String {
    format!("courly.cards.v1.{}", blake3::hash(account.as_bytes()))
}

fn card_key(id: &str, header: Option<&str>) -> String {
    let identity = header
        .map(str::trim)
        .map(|value| {
            value
                .strip_prefix('<')
                .and_then(|inner| inner.strip_suffix('>'))
                .unwrap_or(value)
        })
        .filter(|value| !value.is_empty())
        .unwrap_or(id);
    blake3::hash(identity.as_bytes()).to_hex().to_string()
}

impl CardStates {
    pub fn parse(raw: Option<&str>) -> Result<Self, String> {
        let Some(raw) = raw else {
            return Ok(Self::default());
        };
        let state: Self = serde_json::from_str(raw).map_err(|_| "invalid card state")?;
        if state.entries.len() > 8192
            || state.entries.iter().any(|(key, (time, _))| {
                key.len() != 64
                    || !key.bytes().all(|byte| byte.is_ascii_hexdigit())
                    || *time > 253402300799999
            })
        {
            return Err("invalid card state entries".into());
        }
        Ok(state)
    }

    pub fn latest(&self, id: &str, header: Option<&str>) -> Option<(u64,bool)> {
        self.entries.get(&card_key(id,header)).copied()
    }

    pub fn get(&self, id: &str, header: Option<&str>) -> Option<bool> {
        self.entries
            .get(&card_key(id, header))
            .map(|(_, open)| *open)
    }

    pub fn set(&mut self, id: &str, header: Option<&str>, open: bool, now: u64) {
        let key = card_key(id, header);
        let time = self
            .entries
            .get(&key)
            .map_or(now, |(previous, _)| now.max(previous.saturating_add(1)));
        self.entries.insert(key, (time, open));
        self.compact();
    }

    pub fn merge(&mut self, other: &Self) {
        for (key, value) in &other.entries {
            let current = self.entries.entry(key.clone()).or_insert(*value);
            *current = (*current).max(*value);
        }
        self.compact();
    }

    fn compact(&mut self) {
        if self.entries.len() <= 8192 {
            return;
        }
        let mut order: Vec<_> = self
            .entries
            .iter()
            .map(|(key, (time, _))| (*time, key.clone()))
            .collect();
        order.sort_unstable();
        for (_, key) in order.into_iter().take(self.entries.len() - 8192) {
            self.entries.remove(&key);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thread_ui_state_set_params_round_trips_through_serde() {
        let params = ThreadUiStateSetParams {
            card: None,
            account_id: "acc-1".into(),
            thread_id: "thread-7".into(),
            attachments_collapsed: Some(true),
        };
        let json = serde_json::to_value(&params).expect("serialize");
        let recovered: ThreadUiStateSetParams = serde_json::from_value(json).expect("deserialize");
        assert_eq!(params, recovered);
    }

    #[test]
    fn thread_ui_state_set_params_round_trips_with_none() {
        let params = ThreadUiStateSetParams {
            card: None,
            account_id: "acc-1".into(),
            thread_id: "thread-7".into(),
            attachments_collapsed: None,
        };
        let json = serde_json::to_value(&params).expect("serialize");
        let recovered: ThreadUiStateSetParams = serde_json::from_value(json).expect("deserialize");
        assert_eq!(params, recovered);
    }

    #[test]
    fn thread_ui_state_set_ack_round_trips_through_serde() {
        let ack = ThreadUiStateSetAck;
        let json = serde_json::to_value(&ack).expect("serialize");
        let _recovered: ThreadUiStateSetAck = serde_json::from_value(json).expect("deserialize");
    }
}

#[test]
fn card_choices_converge_across_local_ids_and_preserve_explicit_closes() {
    let mut left = CardStates::default();
    left.set("a", Some("<one>"), true, 10);
    let mut right = left.clone();
    right.set("b", Some("<one>"), false, 10);
    left.set("c", Some("<two>"), true, 20);
    let original = left.clone();
    left.merge(&right);
    right.merge(&original);
    assert_eq!(left, right);
    assert_eq!(right.get("d", Some("<one>")), Some(false));
    assert_eq!(right.get("d", Some("one")), Some(false));
    assert_eq!(right.get("d", Some("<two>")), Some(true));
    assert_ne!(card_store("a"), card_store("b"));
    let encoded = serde_json::to_string(&left).expect("serialize merged card states");
    assert!(!encoded.contains("<one>"));
    assert_eq!(
        CardStates::parse(Some(&encoded)).expect("parse merged card states"),
        left
    );
}
