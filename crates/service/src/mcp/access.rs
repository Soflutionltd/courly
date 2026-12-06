//! Accesses: one bearer token per agent, so Settings can show who may reach
//! the mailboxes and remove one agent without cutting off the others.
//!
//! An access is a name, an optional bridge client, two dates and the hash of
//! its token. The list lives in the `settings` table under
//! `mcp_accesses` as JSON; the tokens themselves never do. A bridge access
//! keeps its token in the keychain slot of its client (`token.rs`), where
//! `courly --mcp-stdio --client <client>` reads it. An access made by hand
//! shows its token to the user once and keeps nothing of it but the hash.
//!
//! Before accesses existed every agent shared one token. While that token is
//! still in the keychain it keeps working, under no name, so agents already
//! connected stay connected until the app gives each bridge client its own
//! access and retires it (`migrate`).
//!
//! The listener checks requests against the in-memory index, so a removed
//! access stops working on the very next request.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde::{Deserialize, Serialize};
use service_api::{McpAccess, RedactedString, ServiceError};

use super::token::{self, Slot, TokenStore};
use crate::boot::BootSharedState;

const SETTING_ACCESSES: &str = "mcp_accesses";
/// How stale a stored "last used" date may get before a request rewrites it.
const LAST_USED_STEP_MS: i64 = 60_000;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Record {
    id: String,
    name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    client: Option<String>,
    created_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_used_at: Option<i64>,
    hash: String,
}

impl Record {
    fn public(&self) -> McpAccess {
        McpAccess {
            id: self.id.clone(),
            name: self.name.clone(),
            client: self.client.clone(),
            created_at: self.created_at,
            last_used_at: self.last_used_at,
        }
    }
}

/// Who a request came in as.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Holder {
    /// A named access.
    Access { id: String, name: String },
    /// The token agents shared before accesses existed.
    Shared,
}

#[derive(Default)]
struct State {
    records: Vec<Record>,
    /// Hash of the shared token while it is still in the keychain.
    shared_hash: Option<String>,
    loaded: bool,
}

/// The accesses and the token store behind them.
pub(crate) struct Registry {
    store: Arc<TokenStore>,
    state: Mutex<State>,
}

fn lock(state: &Mutex<State>) -> MutexGuard<'_, State> {
    state.lock().unwrap_or_else(PoisonError::into_inner)
}

fn now_ms() -> i64 {
    jiff::Timestamp::now().as_millisecond()
}

fn internal(error: impl std::fmt::Display) -> ServiceError {
    ServiceError::Internal(error.to_string())
}

fn invalid(message: impl Into<String>) -> ServiceError {
    ServiceError::InvalidParams {
        method: "mcp.access".into(),
        message: message.into(),
    }
}

async fn blocking<T: Send + 'static>(
    job: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, ServiceError> {
    tokio::task::spawn_blocking(job)
        .await
        .map_err(|e| internal(format!("token task: {e}")))?
        .map_err(ServiceError::Internal)
}

impl Registry {
    pub(crate) fn new(store: TokenStore) -> Self {
        Self {
            store: Arc::new(store),
            state: Mutex::new(State::default()),
        }
    }

    pub(crate) fn store(&self) -> Arc<TokenStore> {
        Arc::clone(&self.store)
    }

    /// Read the stored list and the shared token, once per Service.
    pub(crate) async fn load(&self, boot_state: &Arc<BootSharedState>) -> Result<(), ServiceError> {
        if lock(&self.state).loaded {
            return Ok(());
        }
        let records = read_records(boot_state).await?;
        let store = self.store();
        let shared = blocking(move || store.load(Slot::Shared)).await?;
        let mut state = lock(&self.state);
        state.records = records;
        state.shared_hash = shared.as_deref().map(token::hash);
        state.loaded = true;
        Ok(())
    }

    /// Every access, oldest first, and whether the shared token remains.
    pub(crate) fn list(&self) -> (Vec<McpAccess>, bool) {
        let state = lock(&self.state);
        (
            state.records.iter().map(Record::public).collect(),
            state.shared_hash.is_some(),
        )
    }

    /// Who holds `token`, if anyone. Also notes the use; the returned flag
    /// says the stored date is stale enough to be written back.
    pub(crate) fn check(&self, token: &str) -> Option<(Holder, bool)> {
        let hash = token::hash(token);
        let mut state = lock(&self.state);
        if let Some(record) = state.records.iter_mut().find(|record| record.hash == hash) {
            let now = now_ms();
            let stale = record
                .last_used_at
                .is_none_or(|last| now - last >= LAST_USED_STEP_MS);
            if stale {
                record.last_used_at = Some(now);
            }
            let holder = Holder::Access {
                id: record.id.clone(),
                name: record.name.clone(),
            };
            return Some((holder, stale));
        }
        (state.shared_hash.as_deref() == Some(hash.as_str())).then_some((Holder::Shared, false))
    }

    /// Write the list as it stands, last-used dates included.
    pub(crate) async fn persist(
        &self,
        boot_state: &Arc<BootSharedState>,
    ) -> Result<(), ServiceError> {
        let records = lock(&self.state).records.clone();
        write_records(boot_state, records).await
    }

    /// A new access. A bridge client that already has one keeps it, and its
    /// token is written back to the keychain if it went missing there.
    /// Returns the token only for an access made by hand.
    pub(crate) async fn create(
        &self,
        boot_state: &Arc<BootSharedState>,
        name: &str,
        client: Option<&str>,
    ) -> Result<Option<RedactedString>, ServiceError> {
        let name = name.trim();
        if name.is_empty() || name.chars().count() > 80 {
            return Err(invalid("an access needs a name of 1 to 80 characters"));
        }
        if let Some(client) = client
            && !token::valid_client(client)
        {
            return Err(invalid(format!(
                "\"{client}\" is not a valid bridge client name"
            )));
        }
        self.load(boot_state).await?;
        if let Some(client) = client {
            let store = self.store();
            let owned = client.to_string();
            let held = blocking(move || store.load(Slot::Client(&owned))).await?;
            let existing = lock(&self.state).records.iter().any(|record| {
                record.client.as_deref() == Some(client)
                    && held.as_deref().map(token::hash).as_deref() == Some(record.hash.as_str())
            });
            if existing {
                return Ok(None);
            }
        }
        let secret = token::generate().map_err(ServiceError::Internal)?;
        if let Some(client) = client {
            let store = self.store();
            let owned = client.to_string();
            let value = secret.clone();
            blocking(move || store.save(Slot::Client(&owned), &value)).await?;
        }
        let record = Record {
            id: token::generate()
                .map_err(ServiceError::Internal)?
                .chars()
                .take(16)
                .collect(),
            name: name.to_string(),
            client: client.map(str::to_string),
            created_at: now_ms(),
            last_used_at: None,
            hash: token::hash(&secret),
        };
        {
            let mut state = lock(&self.state);
            // A bridge client has one access: an older one whose token was
            // lost is replaced.
            if let Some(client) = client {
                state
                    .records
                    .retain(|existing| existing.client.as_deref() != Some(client));
            }
            state.records.push(record);
        }
        self.persist(boot_state).await?;
        Ok(client.is_none().then(|| RedactedString::new(secret)))
    }

    /// Remove an access; its token stops working at once.
    pub(crate) async fn delete(
        &self,
        boot_state: &Arc<BootSharedState>,
        id: &str,
    ) -> Result<(), ServiceError> {
        self.load(boot_state).await?;
        let removed = {
            let mut state = lock(&self.state);
            let position = state.records.iter().position(|record| record.id == id);
            position.map(|index| state.records.remove(index))
        };
        let Some(removed) = removed else {
            return Err(invalid(format!("no access {id}")));
        };
        self.persist(boot_state).await?;
        if let Some(client) = removed.client {
            let store = self.store();
            blocking(move || store.remove(Slot::Client(&client))).await?;
        }
        Ok(())
    }

    /// Give every listed bridge client its own access, then retire the
    /// shared token. Safe to repeat: clients that have an access keep it.
    pub(crate) async fn migrate(
        &self,
        boot_state: &Arc<BootSharedState>,
        clients: &[(String, String)],
    ) -> Result<(), ServiceError> {
        for (client, name) in clients {
            self.create(boot_state, name, Some(client)).await?;
        }
        let store = self.store();
        blocking(move || store.remove(Slot::Shared)).await?;
        lock(&self.state).shared_hash = None;
        Ok(())
    }
}

async fn read_records(boot_state: &Arc<BootSharedState>) -> Result<Vec<Record>, ServiceError> {
    let write_db = boot_state.write_db_state()?;
    let stored = write_db
        .with_read(|conn| db::db::queries::get_setting(conn, SETTING_ACCESSES))
        .await
        .map_err(ServiceError::Internal)?;
    match stored {
        None => Ok(Vec::new()),
        Some(text) => serde_json::from_str(&text)
            .map_err(|e| internal(format!("stored accesses are unreadable: {e}"))),
    }
}

async fn write_records(
    boot_state: &Arc<BootSharedState>,
    records: Vec<Record>,
) -> Result<(), ServiceError> {
    let text = serde_json::to_string(&records).map_err(internal)?;
    let write_db = boot_state.write_db_state()?;
    write_db
        .with_write(move |conn| db::db::queries::set_setting(conn, SETTING_ACCESSES, &text))
        .await
        .map_err(ServiceError::Internal)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn registry_with(records: Vec<Record>, shared: Option<&str>) -> Registry {
        let registry = Registry::new(TokenStore::new(std::path::Path::new("unused"), true));
        {
            let mut state = lock(&registry.state);
            state.records = records;
            state.shared_hash = shared.map(token::hash);
            state.loaded = true;
        }
        registry
    }

    fn record(id: &str, token: &str) -> Record {
        Record {
            id: id.into(),
            name: format!("Agent {id}"),
            client: None,
            created_at: 1,
            last_used_at: None,
            hash: token::hash(token),
        }
    }

    #[test]
    fn a_token_is_recognized_by_its_hash_and_its_use_noted_once_a_minute() {
        let token = "a".repeat(64);
        let registry = registry_with(vec![record("x1", &token)], None);
        let (holder, stale) = registry.check(&token).expect("known");
        assert_eq!(
            holder,
            Holder::Access {
                id: "x1".into(),
                name: "Agent x1".into()
            }
        );
        assert!(stale);
        let (_, stale_again) = registry.check(&token).expect("known");
        assert!(!stale_again);
        assert!(registry.list().0[0].last_used_at.is_some());
        assert!(registry.check(&"b".repeat(64)).is_none());
    }

    #[test]
    fn the_shared_token_works_only_while_it_remains() {
        let shared = "c".repeat(64);
        let registry = registry_with(Vec::new(), Some(&shared));
        assert_eq!(
            registry.check(&shared).map(|(holder, _)| holder),
            Some(Holder::Shared)
        );
        assert!(registry.list().1);
        lock(&registry.state).shared_hash = None;
        assert!(registry.check(&shared).is_none());
    }

    #[test]
    fn the_stored_list_never_holds_a_token() {
        let token = "d".repeat(64);
        let text = serde_json::to_string(&vec![record("x1", &token)]).expect("serialize");
        assert!(!text.contains(&token));
        let public = serde_json::to_string(&record("x1", &token).public()).expect("serialize");
        assert!(!public.contains("hash"));
    }
}
