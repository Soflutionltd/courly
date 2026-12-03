//! Settings > AI > Connect an assistant: one click writes Courly into an AI
//! assistant's own configuration, so nobody pastes an address or a token.
//!
//! Every assistant gets the same entry: launch this very binary with
//! `--mcp-stdio`, which relays to the Service's local MCP listener (see
//! `service::run_stdio_bridge`). Stdio is the one transport all four accept,
//! Claude Desktop accepting nothing else, and it keeps the bearer token out of
//! their files: the bridge reads it from the keychain on every message.
//!
//! A configuration file is only ever merged into: every other server and
//! setting in it stays, the previous content is saved next to it as
//! `<file>.courly-backup`, and the new content replaces the file in one
//! rename. A file that does not parse is left untouched and reported.
//!
//! | Assistant | Where Courly is written |
//! |---|---|
//! | Claude Desktop | `claude_desktop_config.json`, `mcpServers.courly` |
//! | Claude Code | `claude mcp add-json --scope user`, else `~/.claude.json` |
//! | Cursor | `~/.cursor/mcp.json`, `mcpServers.courly` |
//! | Codex | `~/.codex/config.toml`, `[mcp_servers.courly]` |

use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

/// Name of the entry in every assistant's server list.
const SERVER_NAME: &str = "courly";
const BACKUP_SUFFIX: &str = "courly-backup";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AgentApp {
    ClaudeDesktop,
    ClaudeCode,
    Cursor,
    Codex,
}

impl AgentApp {
    pub const ALL: [Self; 4] = [
        Self::ClaudeDesktop,
        Self::ClaudeCode,
        Self::Cursor,
        Self::Codex,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::ClaudeDesktop => "Claude Desktop",
            Self::ClaudeCode => "Claude Code",
            Self::Cursor => "Cursor",
            Self::Codex => "Codex",
        }
    }

    /// The name the bridge sends as User-Agent, which the action log turns
    /// back into `name()`.
    fn client_key(self) -> &'static str {
        match self {
            Self::ClaudeDesktop => "claude-desktop",
            Self::ClaudeCode => "claude-code",
            Self::Cursor => "cursor",
            Self::Codex => "codex",
        }
    }

    /// Whether a restart of the assistant is needed before it sees Courly.
    pub fn needs_restart(self) -> bool {
        matches!(self, Self::ClaudeDesktop | Self::Cursor | Self::Codex)
    }
}

/// What Settings shows for one assistant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentLink {
    /// Nothing of the assistant on this machine.
    Missing,
    Available,
    Connected,
}

/// The command every assistant runs.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Launch {
    command: String,
    args: Vec<String>,
}

fn launch_for(app: AgentApp) -> Result<Launch, String> {
    let exe = std::env::current_exe().map_err(|e| format!("Courly's location is unknown: {e}"))?;
    let data_dir = crate::APP_DATA_DIR
        .get()
        .ok_or("Courly's data folder is not known yet")?;
    Ok(Launch {
        command: exe.to_string_lossy().into_owned(),
        args: vec![
            "--mcp-stdio".into(),
            "--client".into(),
            app.client_key().into(),
            "--app-data-dir".into(),
            data_dir.to_string_lossy().into_owned(),
        ],
    })
}

fn home() -> Option<PathBuf> {
    dirs::home_dir()
}

fn config_file(app: AgentApp) -> Option<PathBuf> {
    match app {
        AgentApp::ClaudeDesktop => {
            dirs::config_dir().map(|dir| dir.join("Claude").join("claude_desktop_config.json"))
        }
        AgentApp::ClaudeCode => home().map(|home| home.join(".claude.json")),
        AgentApp::Cursor => home().map(|home| home.join(".cursor").join("mcp.json")),
        AgentApp::Codex => codex_home().map(|dir| dir.join("config.toml")),
    }
}

fn codex_home() -> Option<PathBuf> {
    std::env::var_os("CODEX_HOME")
        .map(PathBuf::from)
        .or_else(|| home().map(|home| home.join(".codex")))
}

/// Whether the assistant is on this machine: its own folder exists.
fn installed(app: AgentApp) -> bool {
    let marker = match app {
        AgentApp::ClaudeDesktop => dirs::config_dir().map(|dir| dir.join("Claude")),
        AgentApp::ClaudeCode => {
            if claude_cli().is_some() {
                return true;
            }
            home().map(|home| home.join(".claude"))
        }
        AgentApp::Cursor => home().map(|home| home.join(".cursor")),
        AgentApp::Codex => codex_home(),
    };
    marker.is_some_and(|path| path.is_dir())
}

/// The state of every assistant, read from disk. Blocking: call off the UI
/// thread.
pub fn link_states() -> Vec<(AgentApp, AgentLink)> {
    AgentApp::ALL
        .into_iter()
        .map(|app| (app, link_state(app)))
        .collect()
}

fn link_state(app: AgentApp) -> AgentLink {
    let connected = config_file(app)
        .and_then(|path| std::fs::read_to_string(path).ok())
        .is_some_and(|text| match app {
            AgentApp::Codex => toml_has_server(&text),
            _ => json_has_server(&text),
        });
    if connected {
        AgentLink::Connected
    } else if installed(app) {
        AgentLink::Available
    } else {
        AgentLink::Missing
    }
}

fn json_has_server(text: &str) -> bool {
    serde_json::from_str::<Value>(text)
        .ok()
        .and_then(|value| value.get("mcpServers")?.get(SERVER_NAME).cloned())
        .is_some()
}

fn toml_has_server(text: &str) -> bool {
    text.parse::<toml_edit::DocumentMut>()
        .ok()
        .is_some_and(|doc| {
            doc.get("mcp_servers")
                .and_then(|servers| servers.get(SERVER_NAME))
                .is_some()
        })
}

/// Write Courly into `app`'s configuration. Blocking.
pub fn connect(app: AgentApp) -> Result<(), String> {
    let launch = launch_for(app)?;
    if app == AgentApp::ClaudeCode
        && let Some(cli) = claude_cli()
    {
        return connect_with_claude_cli(&cli, &launch);
    }
    let path = config_file(app).ok_or("no home folder")?;
    let existing = match std::fs::read_to_string(&path) {
        Ok(text) => Some(text),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(format!("{}: {error}", path.display())),
    };
    let merged = match app {
        AgentApp::Codex => merge_toml(existing.as_deref(), &launch),
        _ => merge_json(existing.as_deref(), &launch),
    }
    .map_err(|error| format!("{}: {error}", path.display()))?;
    write_with_backup(&path, existing.as_deref(), &merged)
}

/// `mcpServers.courly = { command, args }`, every other key kept.
fn merge_json(existing: Option<&str>, launch: &Launch) -> Result<String, String> {
    let mut root = match existing.map(str::trim).filter(|text| !text.is_empty()) {
        None => Map::new(),
        Some(text) => match serde_json::from_str::<Value>(text) {
            Ok(Value::Object(map)) => map,
            Ok(_) => return Err("the file is not a JSON object, nothing was changed".into()),
            Err(error) => {
                return Err(format!(
                    "the file is not valid JSON ({error}), nothing was changed"
                ));
            }
        },
    };
    let servers = root
        .entry("mcpServers")
        .or_insert_with(|| Value::Object(Map::new()));
    let Value::Object(servers) = servers else {
        return Err("\"mcpServers\" is not an object, nothing was changed".into());
    };
    servers.insert(SERVER_NAME.into(), server_json(launch));
    serde_json::to_string_pretty(&Value::Object(root))
        .map(|text| text + "\n")
        .map_err(|error| error.to_string())
}

fn server_json(launch: &Launch) -> Value {
    json!({ "command": launch.command, "args": launch.args })
}

/// `[mcp_servers.courly]` with `command` and `args`; comments, order and
/// every other table stay as they are.
fn merge_toml(existing: Option<&str>, launch: &Launch) -> Result<String, String> {
    let mut doc = existing
        .unwrap_or_default()
        .parse::<toml_edit::DocumentMut>()
        .map_err(|error| format!("the file is not valid TOML ({error}), nothing was changed"))?;
    let servers = doc
        .entry("mcp_servers")
        .or_insert_with(|| {
            let mut table = toml_edit::Table::new();
            table.set_implicit(true);
            toml_edit::Item::Table(table)
        })
        .as_table_mut()
        .ok_or("\"mcp_servers\" is not a table, nothing was changed")?;
    let mut server = toml_edit::Table::new();
    server.insert("command", toml_edit::value(launch.command.as_str()));
    let mut args = toml_edit::Array::new();
    for arg in &launch.args {
        args.push(arg.as_str());
    }
    server.insert("args", toml_edit::value(args));
    servers.insert(SERVER_NAME, toml_edit::Item::Table(server));
    Ok(doc.to_string())
}

/// Save the previous content beside the file, then swap the new content in
/// with one rename so a crash never leaves half a file.
fn write_with_backup(path: &Path, previous: Option<&str>, content: &str) -> Result<(), String> {
    let parent = path.parent().ok_or("the file has no folder")?;
    std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    if let Some(previous) = previous {
        let backup = sibling(path, BACKUP_SUFFIX);
        std::fs::write(&backup, previous).map_err(|e| format!("{}: {e}", backup.display()))?;
    }
    let staging = sibling(path, "courly-new");
    std::fs::write(&staging, content).map_err(|e| format!("{}: {e}", staging.display()))?;
    std::fs::rename(&staging, path).map_err(|e| {
        let _ = std::fs::remove_file(&staging);
        format!("{}: {e}", path.display())
    })
}

fn sibling(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".");
    name.push(suffix);
    path.with_file_name(name)
}

/// The `claude` command line, looked up where its installers put it: an app
/// started from the Dock does not inherit the shell's PATH.
fn claude_cli() -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|path| {
            std::env::split_paths(&path)
                .map(|dir| dir.join("claude"))
                .collect()
        })
        .unwrap_or_default();
    if let Some(home) = home() {
        candidates.push(home.join(".local/bin/claude"));
        candidates.push(home.join(".claude/local/claude"));
        candidates.push(home.join(".npm-global/bin/claude"));
    }
    candidates.push(PathBuf::from("/opt/homebrew/bin/claude"));
    candidates.push(PathBuf::from("/usr/local/bin/claude"));
    candidates.into_iter().find(|path| path.is_file())
}

/// Claude Code rewrites `~/.claude.json` from memory while it runs, so an
/// edit behind its back could be lost: its own command makes the change.
fn connect_with_claude_cli(cli: &Path, launch: &Launch) -> Result<(), String> {
    let entry = json!({ "type": "stdio", "command": launch.command, "args": launch.args });
    // An older entry would make `add-json` refuse: drop it first. A missing
    // entry makes `remove` fail, which is the expected first-time case.
    let _ = std::process::Command::new(cli)
        .args(["mcp", "remove", "--scope", "user", SERVER_NAME])
        .output();
    let output = std::process::Command::new(cli)
        .args(["mcp", "add-json", "--scope", "user", SERVER_NAME])
        .arg(entry.to_string())
        .output()
        .map_err(|e| format!("claude: {e}"))?;
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    Err(format!("claude mcp add-json: {}", stderr.trim()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn launch() -> Launch {
        Launch {
            command: "/Applications/Courly.app/Contents/MacOS/courly".into(),
            args: vec!["--mcp-stdio".into(), "--client".into(), "cursor".into()],
        }
    }

    #[test]
    fn json_merge_keeps_every_other_server_and_setting() {
        let existing = r#"{"theme":"dark","mcpServers":{"other":{"url":"http://x"}}}"#;
        let merged = merge_json(Some(existing), &launch()).expect("test step");
        let value: Value = serde_json::from_str(&merged).expect("test step");
        assert_eq!(value["theme"], "dark");
        assert_eq!(value["mcpServers"]["other"]["url"], "http://x");
        assert_eq!(
            value["mcpServers"]["courly"]["command"],
            "/Applications/Courly.app/Contents/MacOS/courly"
        );
        assert_eq!(value["mcpServers"]["courly"]["args"][0], "--mcp-stdio");
        assert!(json_has_server(&merged));
    }

    #[test]
    fn json_merge_starts_a_missing_or_empty_file() {
        for existing in [None, Some(""), Some("  \n")] {
            let merged = merge_json(existing, &launch()).expect("test step");
            assert!(json_has_server(&merged));
        }
    }

    #[test]
    fn a_broken_file_is_refused_and_not_rewritten() {
        assert!(merge_json(Some("{ not json"), &launch()).is_err());
        assert!(merge_json(Some("[1, 2]"), &launch()).is_err());
        assert!(merge_json(Some(r#"{"mcpServers": 3}"#), &launch()).is_err());
        assert!(merge_toml(Some("mcp_servers = 3"), &launch()).is_err());
        assert!(merge_toml(Some("[broken"), &launch()).is_err());
    }

    #[test]
    fn reconnecting_replaces_the_entry_instead_of_adding_one() {
        let once = merge_json(None, &launch()).expect("test step");
        let mut moved = launch();
        moved.command = "/elsewhere/courly".into();
        let twice = merge_json(Some(&once), &moved).expect("test step");
        let value: Value = serde_json::from_str(&twice).expect("test step");
        assert_eq!(value["mcpServers"].as_object().expect("test step").len(), 1);
        assert_eq!(
            value["mcpServers"]["courly"]["command"],
            "/elsewhere/courly"
        );
    }

    #[test]
    fn toml_merge_keeps_comments_and_other_servers() {
        let existing =
            "# my settings\nmodel = \"gpt-5\"\n\n[mcp_servers.figma]\nurl = \"https://figma\"\n";
        let merged = merge_toml(Some(existing), &launch()).expect("test step");
        assert!(merged.starts_with("# my settings\nmodel = \"gpt-5\""));
        assert!(merged.contains("[mcp_servers.figma]"));
        assert!(merged.contains("[mcp_servers.courly]"));
        assert!(toml_has_server(&merged));
        let doc: toml_edit::DocumentMut = merged.parse().expect("test step");
        assert_eq!(
            doc["mcp_servers"]["courly"]["args"][0].as_str(),
            Some("--mcp-stdio")
        );
    }

    #[test]
    fn toml_merge_writes_a_new_file_without_an_empty_parent_table() {
        let merged = merge_toml(None, &launch()).expect("test step");
        assert!(merged.starts_with("[mcp_servers.courly]"));
    }

    #[test]
    fn writing_keeps_the_previous_content_beside_the_file() {
        let dir = tempfile::tempdir().expect("test step");
        let path = dir.path().join("nested").join("mcp.json");
        write_with_backup(&path, None, "{}\n").expect("test step");
        assert_eq!(std::fs::read_to_string(&path).expect("test step"), "{}\n");
        assert!(!sibling(&path, BACKUP_SUFFIX).exists());
        write_with_backup(&path, Some("{}\n"), "{\"a\":1}\n").expect("test step");
        assert_eq!(
            std::fs::read_to_string(&path).expect("test step"),
            "{\"a\":1}\n"
        );
        assert_eq!(
            std::fs::read_to_string(sibling(&path, BACKUP_SUFFIX)).expect("test step"),
            "{}\n"
        );
        assert!(!sibling(&path, "courly-new").exists());
    }
}
