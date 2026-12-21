//! The Courly engine, run inside the app process.
//!
//! On the desktop the Service is a child process the app talks to over
//! stdin and stdout. iOS forbids child processes, so here the very same
//! Service runs on a tokio runtime owned by this module and the two ends
//! are joined by in-memory pipes. The wire protocol is unchanged: every
//! request is a JSON-RPC line from `service-api`, so whatever the desktop
//! Service can do, the phone can ask for in the same words.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

use service_api::{
    BootReadyResponse, BoundedLineReader, HealthPingResponse, JsonRpcRequest, ParsedServiceMessage,
    RequestParams, ServiceResponse, parse_service_message, write_message,
};
use tokio::io::DuplexStream;
use tokio::sync::{Mutex, broadcast, oneshot};

/// Bytes buffered in each direction between the app and the Service.
const PIPE_CAPACITY: usize = 1024 * 1024;

struct Engine {
    data_dir: PathBuf,
    runtime: tokio::runtime::Runtime,
    to_service: Mutex<DuplexStream>,
    pending: std::sync::Mutex<HashMap<u64, oneshot::Sender<ServiceResponse>>>,
    next_id: AtomicU64,
    completions: broadcast::Sender<service_api::SyncCompleted>,
}

static ENGINE: OnceLock<Engine> = OnceLock::new();

/// What the engine reported once its boot sequence finished.
pub struct EngineReady {
    /// Highest schema version present after migrations ran.
    pub schema_version: u32,
    /// Migrations applied while booting (0 when the database was current).
    pub migrations_applied: u32,
    /// Problems the boot repaired on its own, in plain words.
    pub recovery_warnings: Vec<String>,
}

/// Start the engine on `data_dir` and wait until its boot sequence is done.
///
/// The encryption key is created on first launch. Calling this again once
/// the engine runs is an error rather than a second engine on the same
/// database.
pub fn start_engine(data_dir: String) -> Result<EngineReady, String> {
    let data_dir = PathBuf::from(data_dir);
    if !data_dir.is_dir() {
        return Err(format!(
            "data directory does not exist: {}",
            data_dir.display()
        ));
    }
    if ENGINE.get().is_some() {
        return Err("the engine is already running".to_owned());
    }
    crypto_key::load_or_create_encryption_key(&data_dir)
        .map_err(|error| format!("encryption key: {error}"))?;

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .thread_name("courly-engine")
        .build()
        .map_err(|error| format!("start runtime: {error}"))?;
    let (app_writer, service_reader) = tokio::io::duplex(PIPE_CAPACITY);
    let (service_writer, app_reader) = tokio::io::duplex(PIPE_CAPACITY);
    runtime.spawn(service::run_service_with_io(
        service_reader,
        service_writer,
        data_dir.clone(),
    ));

    let engine = Engine {
        data_dir,
        runtime,
        to_service: Mutex::new(app_writer),
        pending: std::sync::Mutex::new(HashMap::new()),
        next_id: AtomicU64::new(1),
        completions: broadcast::channel(128).0,
    };
    if ENGINE.set(engine).is_err() {
        return Err("the engine is already running".to_owned());
    }
    let engine = running_engine()?;
    engine.runtime.spawn(route_responses(BoundedLineReader::new(
        app_reader,
        service_api::MAX_FRAME_BYTES,
    )));

    let ready: BootReadyResponse = call(RequestParams::BootReady)?;
    if !ready.ready {
        return Err("the engine finished booting but reports it is not ready".to_owned());
    }
    Ok(EngineReady {
        schema_version: ready.schema_version,
        migrations_applied: ready.migrations_applied,
        recovery_warnings: ready.recovery_warnings,
    })
}

/// Round-trip a ping through the running engine; returns its uptime in
/// milliseconds.
pub fn engine_ping() -> Result<u64, String> {
    let response: HealthPingResponse = call(RequestParams::HealthPing)?;
    Ok(response.uptime_ms)
}

pub(crate) fn check_data_dir(data_dir: &str) -> Result<(), String> {
    if running_engine()?.data_dir != std::path::Path::new(data_dir) {
        return Err("contacts_invalid_directory".into());
    }
    Ok(())
}

fn running_engine() -> Result<&'static Engine, String> {
    ENGINE
        .get()
        .ok_or_else(|| "the engine is not running; call start_engine first".to_owned())
}

/// Run `future` to completion on the engine's runtime, from a thread that
/// is not one of its own (every bridge call is).
pub(crate) fn block_on<F: std::future::Future>(future: F) -> Result<F::Output, String> {
    Ok(running_engine()?.runtime.block_on(future))
}

/// Send one request and wait for its response, decoded as `T`.
pub(crate) fn call<T: serde::de::DeserializeOwned>(params: RequestParams) -> Result<T, String> {
    let engine = running_engine()?;
    engine.runtime.block_on(request(engine, params))
}

async fn request<T: serde::de::DeserializeOwned>(
    engine: &'static Engine,
    params: RequestParams,
) -> Result<T, String> {
    let id = engine.next_id.fetch_add(1, Ordering::Relaxed);
    let (reply_tx, reply_rx) = oneshot::channel();
    engine
        .pending
        .lock()
        .map_err(|_| "engine request table poisoned".to_owned())?
        .insert(id, reply_tx);
    let method = params.method_name();
    let exchange = async {
        // Finish a started frame even if the caller times out.
        engine
            .runtime
            .spawn(async move {
                let mut writer = engine.to_service.lock().await;
                if !engine
                    .pending
                    .lock()
                    .map_err(|_| "engine request table poisoned".to_owned())?
                    .contains_key(&id)
                {
                    return Ok::<(), String>(());
                }
                write_message(&JsonRpcRequest::new(id, &params), &mut *writer)
                    .await
                    .map_err(|error| format!("{method}: write request: {error}"))
            })
            .await
            .map_err(|error| error.to_string())??;
        reply_rx
            .await
            .map_err(|_| format!("{method}: the engine stopped before answering"))
    };
    let response = if method == "sync.start_account" {
        tokio::time::timeout(std::time::Duration::from_secs(5), exchange)
            .await
            .unwrap_or_else(|_| Err("sync_timeout".to_string()))
    } else {
        exchange.await
    };
    if response.is_err() {
        engine
            .pending
            .lock()
            .map_err(|_| "engine request table poisoned".to_owned())?
            .remove(&id);
    }
    let response = response?;
    match response {
        ServiceResponse::Success(value) => serde_json::from_value(value)
            .map_err(|error| format!("{method}: unexpected response: {error}")),
        ServiceResponse::Error(error) => Err(format!("{method}: {}", error.message)),
    }
}

/// Subscribe before starting the run: a fast account may finish before the ack.
/// The service coalesces requests and returns the existing run ID in that case.
pub async fn refresh_mailbox(account_id: String) -> Result<(), String> {
    let engine = running_engine()?;
    let completions = engine.completions.subscribe();
    engine
        .runtime
        .spawn(async move {
            let ack = request::<service_api::SyncStartAck>(
                engine,
                RequestParams::SyncStartAccount {
                    params: service_api::SyncStartAccountParams { account_id },
                },
            )
            .await?;
            tokio::time::timeout(
                std::time::Duration::from_secs(30),
                wait_for_sync(completions, ack),
            )
            .await
            .map_err(|_| "sync_timeout".to_string())?
        })
        .await
        .map_err(|error| error.to_string())?
}

async fn wait_for_sync(
    mut completions: broadcast::Receiver<service_api::SyncCompleted>,
    ack: service_api::SyncStartAck,
) -> Result<(), String> {
    loop {
        let completed = completions
            .recv()
            .await
            .map_err(|error| error.to_string())?;
        if completed.run_id != ack.run_id || completed.account_id != ack.account_id {
            continue;
        }
        return match completed.result {
            service_api::SyncResult::Completed => Ok(()),
            service_api::SyncResult::Failed(reason) => Err(reason),
            service_api::SyncResult::Cancelled => Err("sync_cancelled".into()),
        };
    }
}

async fn route_responses(mut reader: BoundedLineReader<DuplexStream>) {
    loop {
        let line = match reader.next_line().await {
            Ok(Some(line)) => line,
            Ok(None) => return,
            Err(error) => {
                log::warn!("engine: reading the service output failed: {error}");
                return;
            }
        };
        let Some(engine) = ENGINE.get() else {
            return;
        };
        let (id, response) = match parse_service_message(&line) {
            Ok(ParsedServiceMessage::Notification(service_api::Notification::SyncCompleted(
                completed,
            ))) => {
                let _ = engine.completions.send(completed);
                continue;
            }
            Ok(ParsedServiceMessage::Response {
                id: Some(id),
                response,
            }) => (id, response),
            _ => continue,
        };
        let waiter = match engine.pending.lock() {
            Ok(mut pending) => pending.remove(&id),
            Err(_) => return,
        };
        if let Some(waiter) = waiter {
            // The caller may have given up; nothing left to deliver to then.
            let _ = waiter.send(response);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refresh_waits_for_matching_account_and_run_and_propagates_failure() {
        use service_api::{SyncCompleted, SyncResult, SyncRunId, SyncStartAck};
        let (events, receiver) = broadcast::channel(4);
        let run_id = SyncRunId::new_v7();
        for (account, run, result) in [
            ("other", run_id, SyncResult::Completed),
            ("a", SyncRunId::new_v7(), SyncResult::Completed),
            ("a", run_id, SyncResult::Failed("offline".into())),
        ] {
            events
                .send(SyncCompleted {
                    account_id: account.into(),
                    run_id: run,
                    result,
                    service_generation: 0,
                })
                .unwrap();
        }
        drop(events);
        let ack = SyncStartAck {
            account_id: "a".into(),
            run_id,
            already_in_flight: true,
        };
        assert_eq!(
            tokio::runtime::Runtime::new()
                .unwrap()
                .block_on(wait_for_sync(receiver, ack)),
            Err("offline".into())
        );
    }

    /// One test only: the engine is process-wide, like the app's.
    #[test]
    fn the_engine_boots_in_process_answers_and_refuses_a_second_start() {
        assert!(engine_ping().is_err(), "nothing runs before start_engine");

        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().to_string_lossy().into_owned();
        let ready = start_engine(path.clone()).expect("engine boots");
        assert!(ready.schema_version >= 100);
        assert!(
            ready.migrations_applied > 0,
            "a fresh directory is migrated"
        );
        assert!(
            dir.path().join("courly.key").is_file(),
            "the key is created"
        );

        engine_ping().expect("the running engine answers a ping");
        assert!(
            rtsk::search::active_search_index_dir(dir.path())
                .join("meta.json")
                .is_file(),
            "mobile engine provides the desktop index before the first search"
        );
        let conn = rusqlite::Connection::open(dir.path().join(db::db::DB_FILE_NAME)).expect("db");
        conn.execute("INSERT INTO accounts (id,email,provider,oauth_provider) VALUES ('first','first@example.test','graph','microsoft_graph')", []).expect("account");
        let denied =
            crate::api::contacts::mailbox_contacts(path.clone(), "first".into(), String::new());
        assert_eq!(denied.err().as_deref(), Some("contacts_reconnect_required"));
        conn.execute("INSERT INTO accounts (id,email,provider) VALUES ('offline','offline@example.test','test-provider')", []).unwrap();
        let failure = block_on(refresh_mailbox("offline".into()))
            .unwrap()
            .unwrap_err();
        assert!(
            failure.contains("unsupported sync provider"),
            "unexpected sync error: {failure}"
        );
        assert!(check_data_dir("other").is_err());
        assert!(start_engine(path).is_err(), "a second engine is refused");
    }
}
