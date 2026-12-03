//! `courly --mcp-stdio`: the stdio face of the local MCP server.
//!
//! Claude Desktop only launches stdio servers, and Cursor, Codex and Claude
//! Code all accept them, so Settings > AI writes this one command into every
//! client's configuration. The bridge reads newline-delimited JSON-RPC from
//! stdin, posts each message to `http://127.0.0.1:<port>/mcp` with the bearer
//! token, and writes each answer back on stdout.
//!
//! The token never lands in a client's configuration file: each client has
//! its own access (`access.rs`), whose token the Service keeps in the
//! keychain slot of `--client <name>`. The bridge reads it there on every
//! message, falling back to the token all agents shared before accesses
//! existed while that one remains, and reads the port from the `mcp-port`
//! file the Service writes when its listener starts. A moved port therefore
//! needs no reconnection, and a removed access stops the bridge at once.
//!
//! When Courly is closed or agents are switched off, a request gets a
//! JSON-RPC error that tells the agent what to do; notifications are dropped.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::sync::Mutex;

use super::token::{Slot, TokenStore};
use super::{DEFAULT_PORT, MCP_PATH, PORT_FILE};

/// JSON-RPC error code for "server unavailable" (implementation-defined range).
const UNAVAILABLE: i64 = -32000;

/// Arguments of the bridge: `--mcp-stdio [--client <name>] --app-data-dir <dir>`.
struct BridgeArgs {
    app_data_dir: PathBuf,
    client: String,
}

fn parse_args() -> Result<BridgeArgs, String> {
    let mut args = std::env::args_os();
    let mut app_data_dir = None;
    let mut client = None;
    while let Some(arg) = args.next() {
        if arg == "--app-data-dir" {
            app_data_dir = args.next().map(PathBuf::from);
        } else if arg == "--client" {
            client = args.next().and_then(|value| value.into_string().ok());
        }
    }
    let app_data_dir = app_data_dir.ok_or("--mcp-stdio needs --app-data-dir <dir>")?;
    Ok(BridgeArgs {
        app_data_dir,
        client: client.unwrap_or_else(|| "agent".to_string()),
    })
}

/// Run the bridge until stdin closes, then exit.
pub fn run_stdio_bridge() -> ! {
    let args = match parse_args() {
        Ok(args) => args,
        Err(error) => {
            eprintln!("courly: {error}");
            std::process::exit(2);
        }
    };
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("courly: cannot start the bridge runtime: {error}");
            std::process::exit(1);
        }
    };
    let code = runtime.block_on(bridge(args));
    std::process::exit(code);
}

async fn bridge(args: BridgeArgs) -> i32 {
    // Being started is the proof Settings waits for: the assistant loaded
    // Courly. A marker that cannot be written only leaves Settings asking
    // for a restart, so the bridge goes on.
    if let Err(error) = service_api::agent_links::mark_launched(&args.app_data_dir, &args.client) {
        eprintln!("courly: cannot record this launch for Settings: {error}");
    }
    let http = match reqwest::Client::builder().no_proxy().build() {
        Ok(client) => client,
        Err(error) => {
            eprintln!("courly: cannot build the HTTP client: {error}");
            return 1;
        }
    };
    let context = Arc::new(Context {
        http,
        tokens: TokenStore::new(&args.app_data_dir, false),
        app_data_dir: args.app_data_dir,
        user_agent: format!("{}/courly-bridge", args.client),
        client: args.client,
        stdout: Mutex::new(tokio::io::stdout()),
    });
    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    let mut in_flight = tokio::task::JoinSet::new();
    loop {
        match lines.next_line().await {
            Ok(Some(line)) => {
                if line.trim().is_empty() {
                    continue;
                }
                let context = Arc::clone(&context);
                in_flight.spawn(async move { context.forward(line).await });
            }
            Ok(None) => break,
            Err(error) => {
                eprintln!("courly: stdin read failed: {error}");
                break;
            }
        }
    }
    while in_flight.join_next().await.is_some() {}
    0
}

struct Context {
    http: reqwest::Client,
    tokens: TokenStore,
    app_data_dir: PathBuf,
    client: String,
    user_agent: String,
    stdout: Mutex<tokio::io::Stdout>,
}

impl Context {
    async fn forward(&self, line: String) {
        let id = request_id(&line);
        let answer = match self.post(&line).await {
            Ok(Some(body)) => Some(body),
            Ok(None) => None,
            Err(reason) => id.map(|id| error_answer(&id, &reason)),
        };
        if let Some(answer) = answer {
            self.write_line(&answer).await;
        }
    }

    /// Post one message. `Ok(None)` when the server has nothing to say back
    /// (a notification).
    async fn post(&self, line: &str) -> Result<Option<String>, String> {
        let port = read_port(&self.app_data_dir);
        // A keychain read takes about a millisecond: no blocking pool needed
        // on this single-threaded runtime.
        let token = self.token()?;
        let response = self
            .http
            .post(format!("http://127.0.0.1:{port}{MCP_PATH}"))
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .header(
                reqwest::header::ACCEPT,
                "application/json, text/event-stream",
            )
            .header(reqwest::header::AUTHORIZATION, format!("Bearer {token}"))
            .header(reqwest::header::USER_AGENT, &self.user_agent)
            .body(line.to_string())
            .send()
            .await
            .map_err(|_| NOT_RUNNING.to_string())?;
        let status = response.status();
        if status == reqwest::StatusCode::UNAUTHORIZED {
            return Err(NO_ACCESS.to_string());
        }
        let body = response
            .text()
            .await
            .map_err(|error| format!("Courly's answer could not be read: {error}"))?;
        if status == reqwest::StatusCode::ACCEPTED || body.trim().is_empty() {
            return Ok(None);
        }
        if !status.is_success() {
            return Err(format!("Courly refused the request (HTTP {status})."));
        }
        Ok(Some(event_stream_payload(&body).unwrap_or(body)))
    }

    /// This client's token, else the shared one while it remains. A keychain
    /// read takes about a millisecond: no blocking pool needed on this
    /// single-threaded runtime.
    fn token(&self) -> Result<String, String> {
        let unreadable = |error: String| format!("Courly's agent token cannot be read: {error}");
        if let Some(token) = self
            .tokens
            .load(Slot::Client(&self.client))
            .map_err(unreadable)?
        {
            return Ok(token);
        }
        self.tokens
            .load(Slot::Shared)
            .map_err(unreadable)?
            .ok_or_else(|| NO_ACCESS.to_string())
    }

    async fn write_line(&self, text: &str) {
        let mut stdout = self.stdout.lock().await;
        let mut bytes = text.trim().replace('\n', " ").into_bytes();
        bytes.push(b'\n');
        if stdout.write_all(&bytes).await.is_err() || stdout.flush().await.is_err() {
            eprintln!("courly: stdout closed");
        }
    }
}

const NO_ACCESS: &str = "This assistant has no access to Courly, or its access was removed. Ask \
     the user to connect it again in Courly, Settings > AI > Connect an assistant.";

const NOT_RUNNING: &str = "Courly is not open, or AI agents are switched off. Ask the user to open \
     Courly and turn on Settings > AI > Allow AI agents, then retry.";

/// The `id` of a request, `None` for a notification or unreadable input.
fn request_id(line: &str) -> Option<Value> {
    let message: Value = serde_json::from_str(line).ok()?;
    message.get("id").filter(|id| !id.is_null()).cloned()
}

fn error_answer(id: &Value, message: &str) -> String {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": { "code": UNAVAILABLE, "message": message },
    })
    .to_string()
}

/// The Service answers in plain JSON; should it ever stream, the bridge takes
/// the `data:` lines of the event stream.
fn event_stream_payload(body: &str) -> Option<String> {
    if !body.trim_start().starts_with("event:") && !body.trim_start().starts_with("data:") {
        return None;
    }
    let data: Vec<&str> = body
        .lines()
        .filter_map(|line| line.strip_prefix("data:"))
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    (!data.is_empty()).then(|| data.join("\n"))
}

/// The port the Service last listened on, or the default.
fn read_port(app_data_dir: &Path) -> u16 {
    std::fs::read_to_string(app_data_dir.join(PORT_FILE))
        .ok()
        .and_then(|text| text.trim().parse().ok())
        .unwrap_or(DEFAULT_PORT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_carry_their_id_and_notifications_none() {
        assert_eq!(
            request_id(r#"{"jsonrpc":"2.0","id":7,"method":"tools/list"}"#),
            Some(json!(7))
        );
        assert_eq!(
            request_id(r#"{"jsonrpc":"2.0","id":"a","method":"ping"}"#),
            Some(json!("a"))
        );
        assert_eq!(
            request_id(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#),
            None
        );
        assert_eq!(request_id("not json"), None);
    }

    #[test]
    fn an_unreachable_server_answers_the_request_with_its_id() {
        let answer: Value =
            serde_json::from_str(&error_answer(&json!(3), NOT_RUNNING)).expect("test step");
        assert_eq!(answer["id"], json!(3));
        assert_eq!(answer["error"]["code"], json!(UNAVAILABLE));
    }

    #[test]
    fn an_event_stream_answer_is_unwrapped() {
        let body = "event: message\ndata: {\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{}}\n\n";
        assert_eq!(
            event_stream_payload(body).as_deref(),
            Some(r#"{"jsonrpc":"2.0","id":1,"result":{}}"#)
        );
        assert_eq!(event_stream_payload(r#"{"id":1}"#), None);
    }

    #[test]
    fn the_port_file_wins_over_the_default() {
        let dir = tempfile::tempdir().expect("test step");
        assert_eq!(read_port(dir.path()), DEFAULT_PORT);
        std::fs::write(dir.path().join(PORT_FILE), "48000\n").expect("test step");
        assert_eq!(read_port(dir.path()), 48000);
        std::fs::write(dir.path().join(PORT_FILE), "nope").expect("test step");
        assert_eq!(read_port(dir.path()), DEFAULT_PORT);
    }
}
