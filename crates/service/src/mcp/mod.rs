//! Local MCP server: AI agents installed on this machine (Cursor, Claude
//! Code, Claude Desktop, Codex) read, search, draft and file mail through
//! the Service.
//!
//! It runs in the Service because the Service already owns the database
//! writer, the action journal, the search index and the provider engines.
//! Tools have no write path of their own: a mutation goes through
//! `handlers::dispatch` with the same `RequestParams` the app sends over
//! IPC, so an agent's action is journaled, synced and undoable exactly like
//! a click. Drafts go through the one `local_drafts` writer the draft WAL
//! drain uses.
//!
//! Off by default. Switched on from Settings (`mcp.set_enabled`), it listens
//! on 127.0.0.1 only; switched off, the listener task ends and the port is
//! free before the request is answered.
//!
//! | File | Role |
//! |---|---|
//! | `server.rs` | listener, Host and token gates, `rmcp::ServerHandler` |
//! | `token.rs` | bearer token: generation, keychain, constant-time check |
//! | `catalog.rs` | tools: schemas, annotations, risk level |
//! | `limits.rs` | rate limits and answer size bounds |
//! | `audit.rs` | `agent_actions` log |
//! | `policy.rs` | per-account grants, checked before every tool |
//! | `approvals.rs` | calls held for the user's approval, `agent.call` |
//! | `tools/` | one file per tool group |

mod approvals;
mod audit;
mod catalog;
mod limits;
mod policy;
mod server;
mod stdio_bridge;
mod token;
mod tools;

pub(crate) use approvals::{decide, overview, set_policy};
pub use stdio_bridge::run_stdio_bridge;
pub(crate) use tools::notify_mailbox_changed;

use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use service_api::{McpServerState, McpStatusAck, RedactedString, ServiceError};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use crate::boot::BootSharedState;
use limits::RateLimiter;
use token::TokenStore;

/// Port agents connect to unless `mcp_server_port` says otherwise.
pub(crate) const DEFAULT_PORT: u16 = 47831;
pub(crate) const MCP_PATH: &str = "/mcp";
/// File in the data directory holding the port the listener last bound, for
/// the stdio bridge (`stdio_bridge.rs`). Not a secret.
const PORT_FILE: &str = "mcp-port";
const SETTING_ENABLED: &str = "mcp_server_enabled";
const SETTING_PORT: &str = "mcp_server_port";

struct Listener {
    cancel: CancellationToken,
    task: JoinHandle<()>,
}

struct Inner {
    state: McpServerState,
    /// Port bound right now, or configured when nothing listens.
    port: u16,
    listener: Option<Listener>,
    /// Token the running listener checks; `None` while off.
    token: Option<String>,
    last_call: Option<(i64, String)>,
}

/// The server's state for one Service incarnation.
pub(crate) struct McpRuntime {
    token_store: Arc<TokenStore>,
    limiter: RateLimiter,
    inner: Mutex<Inner>,
    /// Serializes start, stop and token replacement, which each span awaits.
    transitions: tokio::sync::Mutex<()>,
    /// Read handles opened on first use, shared by every call after.
    search: Mutex<Option<search::SearchReadState>>,
    bodies: Mutex<Option<store::body_store::BodyStoreReadState>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl McpRuntime {
    pub(crate) fn new(app_data_dir: &Path, token_in_memory: bool) -> Self {
        Self {
            token_store: Arc::new(TokenStore::new(app_data_dir, token_in_memory)),
            limiter: RateLimiter::new(),
            inner: Mutex::new(Inner {
                state: McpServerState::Off,
                port: DEFAULT_PORT,
                listener: None,
                token: None,
                last_call: None,
            }),
            transitions: tokio::sync::Mutex::new(()),
            search: Mutex::new(None),
            bodies: Mutex::new(None),
        }
    }

    fn limiter(&self) -> &RateLimiter {
        &self.limiter
    }

    fn note_call(&self, client: &str) {
        lock(&self.inner).last_call =
            Some((jiff::Timestamp::now().as_millisecond(), client.to_string()));
    }

    /// The search index reader, reloaded so it sees the latest commit.
    fn search_read(&self, app_data_dir: &Path) -> Result<search::SearchReadState, String> {
        let mut slot = lock(&self.search);
        let state = match slot.as_ref() {
            Some(state) => state.clone(),
            None => {
                let state = search::SearchReadState::init(app_data_dir)?;
                *slot = Some(state.clone());
                state
            }
        };
        state.reload()?;
        Ok(state)
    }

    fn body_read(
        &self,
        app_data_dir: &Path,
    ) -> Result<store::body_store::BodyStoreReadState, String> {
        let mut slot = lock(&self.bodies);
        if let Some(state) = slot.as_ref() {
            return Ok(state.clone());
        }
        let state = store::body_store::BodyStoreReadState::init(app_data_dir)?;
        *slot = Some(state.clone());
        Ok(state)
    }

    fn snapshot(&self, enabled: bool) -> McpStatusAck {
        let inner = lock(&self.inner);
        McpStatusAck {
            enabled,
            state: inner.state,
            port: inner.port,
            url: format!("http://127.0.0.1:{}{MCP_PATH}", inner.port),
            token: inner.token.clone().map(RedactedString::new),
            last_call_at: inner.last_call.as_ref().map(|(at, _)| *at),
            last_client: inner.last_call.as_ref().map(|(_, client)| client.clone()),
        }
    }

    /// End the listener task and wait for it, so the port is free on return.
    async fn stop_listener(&self) {
        let listener = {
            let mut inner = lock(&self.inner);
            inner.state = McpServerState::Off;
            inner.token = None;
            inner.listener.take()
        };
        if let Some(Listener { cancel, task }) = listener {
            cancel.cancel();
            if let Err(error) = task.await
                && !error.is_cancelled()
            {
                log::warn!("mcp: listener task ended abnormally: {error}");
            }
            log::info!("mcp: listener stopped, port released");
        }
    }

    fn fail(&self, port: u16, state: McpServerState) {
        let mut inner = lock(&self.inner);
        inner.state = state;
        inner.port = port;
        inner.token = None;
    }
}

struct Stored {
    enabled: bool,
    port: u16,
}

async fn read_stored(boot_state: &Arc<BootSharedState>) -> Result<Stored, ServiceError> {
    let write_db = boot_state.write_db_state()?;
    write_db
        .with_read(|conn| {
            let enabled = db::db::queries::get_setting(conn, SETTING_ENABLED)?
                .is_some_and(|value| value == "true");
            let port = db::db::queries::get_setting(conn, SETTING_PORT)?
                .and_then(|value| value.parse::<u16>().ok())
                .unwrap_or(DEFAULT_PORT);
            Ok(Stored { enabled, port })
        })
        .await
        .map_err(ServiceError::Internal)
}

async fn write_stored(
    boot_state: &Arc<BootSharedState>,
    enabled: bool,
    port: Option<u16>,
) -> Result<(), ServiceError> {
    let write_db = boot_state.write_db_state()?;
    write_db
        .with_write(move |conn| {
            let flag = if enabled { "true" } else { "false" };
            db::db::queries::set_setting(conn, SETTING_ENABLED, flag)?;
            if let Some(port) = port {
                db::db::queries::set_setting(conn, SETTING_PORT, &port.to_string())?;
            }
            Ok(())
        })
        .await
        .map_err(ServiceError::Internal)
}

/// Bind and serve. Leaves the state at `Running`, `PortInUse` or `Failed`.
async fn start_listener(boot_state: &Arc<BootSharedState>, port: u16, fresh_token: bool) {
    let runtime = boot_state.mcp();
    let store = Arc::clone(&runtime.token_store);
    let loaded = tokio::task::spawn_blocking(move || {
        if fresh_token {
            store.replace()
        } else {
            store.load_or_create()
        }
    })
    .await
    .map_err(|e| format!("token task: {e}"))
    .and_then(|result| result);
    let token = match loaded {
        Ok(token) => token,
        Err(error) => {
            log::warn!("mcp: token unavailable: {error}");
            runtime.fail(port, McpServerState::Failed);
            return;
        }
    };
    let listener = match tokio::net::TcpListener::bind(("127.0.0.1", port)).await {
        Ok(listener) => listener,
        Err(error) => {
            let in_use = error.kind() == std::io::ErrorKind::AddrInUse;
            log::warn!("mcp: cannot listen on 127.0.0.1:{port}: {error}");
            runtime.fail(
                port,
                if in_use {
                    McpServerState::PortInUse
                } else {
                    McpServerState::Failed
                },
            );
            return;
        }
    };
    let bound_port = listener.local_addr().map_or(port, |address| address.port());
    let cancel = CancellationToken::new();
    let task = tokio::spawn(server::serve(
        listener,
        Arc::downgrade(boot_state),
        token.clone(),
        bound_port,
        cancel.clone(),
    ));
    {
        let mut inner = lock(&runtime.inner);
        inner.state = McpServerState::Running;
        inner.port = bound_port;
        inner.token = Some(token);
        inner.listener = Some(Listener { cancel, task });
    }
    log::info!("mcp: listening on 127.0.0.1:{bound_port}");
    let port_file = boot_state.app_data_dir().join(PORT_FILE);
    if let Err(error) = tokio::fs::write(&port_file, bound_port.to_string()).await {
        log::warn!("mcp: cannot record the port for the stdio bridge: {error}");
    }
    audit::prune(boot_state).await;
}

/// After `boot.ready`: start the listener when the user left it switched on.
pub(crate) async fn start_if_enabled(boot_state: &Arc<BootSharedState>) {
    let runtime = boot_state.mcp();
    let _transition = runtime.transitions.lock().await;
    let stored = match read_stored(boot_state).await {
        Ok(stored) => stored,
        Err(error) => {
            log::warn!("mcp: cannot read the stored switch: {error}");
            return;
        }
    };
    lock(&runtime.inner).port = stored.port;
    approvals::recover(boot_state).await;
    if stored.enabled && !boot_state.shutdown_token().is_cancelled() {
        start_listener(boot_state, stored.port, false).await;
    }
}

/// `mcp.status`.
pub(crate) async fn status(
    boot_state: &Arc<BootSharedState>,
) -> Result<McpStatusAck, ServiceError> {
    let stored = read_stored(boot_state).await?;
    Ok(boot_state.mcp().snapshot(stored.enabled))
}

/// `mcp.set_enabled`: store the choice, then start or stop the listener.
pub(crate) async fn set_enabled(
    boot_state: &Arc<BootSharedState>,
    enabled: bool,
    port: Option<u16>,
) -> Result<McpStatusAck, ServiceError> {
    let runtime = boot_state.mcp();
    let _transition = runtime.transitions.lock().await;
    write_stored(boot_state, enabled, port).await?;
    let stored = read_stored(boot_state).await?;
    runtime.stop_listener().await;
    lock(&runtime.inner).port = stored.port;
    if enabled {
        start_listener(boot_state, stored.port, false).await;
    }
    Ok(runtime.snapshot(enabled))
}

/// `mcp.regenerate_token`: a new token replaces the stored one. A running
/// listener restarts with it, which drops every agent holding the old one.
pub(crate) async fn regenerate_token(
    boot_state: &Arc<BootSharedState>,
) -> Result<McpStatusAck, ServiceError> {
    let runtime = boot_state.mcp();
    let _transition = runtime.transitions.lock().await;
    let stored = read_stored(boot_state).await?;
    if stored.enabled {
        runtime.stop_listener().await;
        lock(&runtime.inner).port = stored.port;
        start_listener(boot_state, stored.port, true).await;
    } else {
        let store = Arc::clone(&runtime.token_store);
        tokio::task::spawn_blocking(move || store.replace())
            .await
            .map_err(|e| ServiceError::Internal(format!("token task: {e}")))?
            .map_err(ServiceError::Internal)?;
    }
    Ok(runtime.snapshot(stored.enabled))
}

/// Shutdown drain: stop serving agents before the other runtimes go.
pub(crate) async fn shutdown(boot_state: &Arc<BootSharedState>) {
    let runtime = boot_state.mcp();
    let _transition = runtime.transitions.lock().await;
    runtime.stop_listener().await;
}
