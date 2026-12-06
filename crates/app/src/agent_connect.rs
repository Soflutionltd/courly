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
//! | McpHub | `~/.McpHub/config.json`, `servers.courly` |
//!
//! Each gets its own access first (`mcp.access`), whose token the Service
//! keeps in the keychain for the bridge started with that client's name.
//!
//! Connecting also writes Courly's skills into the assistant's skill folder
//! (see `agent_skills`).
//!
//! Being named in a configuration is not being loaded: an assistant reads
//! its server list when it starts. Settings says "Connected" only once the
//! assistant has started the bridge since Courly was added
//! (`service_api::agent_links`), and offers to restart the desktop apps.
//!
//! McpHub, a local MCP router, can carry Courly instead: Courly's bridge sits
//! in `~/.McpHub/config.json` and the assistant lists McpHub, not Courly.
//! Settings then shows the assistant as linked through McpHub, and
//! connecting it only writes the skills: a direct entry beside the hub would
//! load every Courly tool twice.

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
    McpHub,
}

impl AgentApp {
    pub const ALL: [Self; 5] = [
        Self::ClaudeDesktop,
        Self::ClaudeCode,
        Self::Cursor,
        Self::Codex,
        Self::McpHub,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::ClaudeDesktop => "Claude Desktop",
            Self::ClaudeCode => "Claude Code",
            Self::Cursor => "Cursor",
            Self::Codex => "Codex",
            Self::McpHub => "McpHub",
        }
    }

    /// The `--client` name of its bridge, which names its access. McpHub's
    /// does not start with "mcphub": McpHub skips any server with such an
    /// argument, taking it for itself.
    pub fn client_key(self) -> &'static str {
        match self {
            Self::ClaudeDesktop => "claude-desktop",
            Self::ClaudeCode => "claude-code",
            Self::Cursor => "cursor",
            Self::Codex => "codex",
            Self::McpHub => "hub",
        }
    }

    /// The macOS bundle of an assistant Courly can restart for the user:
    /// the desktop apps. The command-line ones pick Courly up in their next
    /// session.
    fn bundle_id(self) -> Option<&'static str> {
        match self {
            Self::ClaudeDesktop => Some("com.anthropic.claudefordesktop"),
            Self::Cursor => Some("com.todesktop.230313mzl4w4u92"),
            Self::ClaudeCode | Self::Codex | Self::McpHub => None,
        }
    }

    pub fn can_restart(self) -> bool {
        cfg!(target_os = "macos") && self.bundle_id().is_some()
    }
}

/// What Settings shows for one assistant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentLink {
    /// Nothing of the assistant on this machine.
    Missing,
    Available,
    /// Named in its configuration, not loaded yet: it needs a restart or a
    /// new session.
    Added,
    /// It started Courly since Courly was added.
    Connected,
    /// It lists McpHub, which carries Courly.
    ViaHub,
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
        AgentApp::McpHub => hub_config(),
    }
}

fn hub_config() -> Option<PathBuf> {
    home().map(|home| home.join(".McpHub").join("config.json"))
}

/// The key of the server list in a JSON configuration.
fn servers_key(app: AgentApp) -> &'static str {
    match app {
        AgentApp::McpHub => "servers",
        _ => "mcpServers",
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
        AgentApp::McpHub => home().map(|home| home.join(".McpHub")),
    };
    marker.is_some_and(|path| path.is_dir())
}

/// The state of every assistant, read from disk. Blocking: call off the UI
/// thread.
pub fn link_states() -> Vec<(AgentApp, AgentLink, bool)> {
    AgentApp::ALL
        .into_iter()
        .map(|app| (app, link_state(app), crate::agent_skills::installed(app)))
        .collect()
}

pub fn link_state(app: AgentApp) -> AgentLink {
    let config = config_file(app).and_then(|path| std::fs::read_to_string(path).ok());
    let connected = config.as_deref().is_some_and(|text| match app {
        AgentApp::Codex => toml_has_server(text),
        _ => json_has_server(text, servers_key(app)),
    });
    let lists_hub = config.as_deref().is_some_and(|text| match app {
        AgentApp::Codex => toml_lists_hub(text),
        _ => json_lists_hub(text),
    });
    if !connected && lists_hub && hub_carries_courly() {
        AgentLink::ViaHub
    } else if connected {
        let loaded = crate::APP_DATA_DIR.get().is_some_and(|data_dir| {
            service_api::agent_links::launched_since_added(data_dir, app.client_key())
        });
        if loaded {
            AgentLink::Connected
        } else {
            AgentLink::Added
        }
    } else if installed(app) {
        AgentLink::Available
    } else {
        AgentLink::Missing
    }
}

fn json_has_server(text: &str, key: &str) -> bool {
    serde_json::from_str::<Value>(text)
        .ok()
        .and_then(|value| value.get(key)?.get(SERVER_NAME).cloned())
        .is_some()
}

/// Whether a server entry launches McpHub: its command's file name starts
/// with `mcphub`, whatever the case.
fn launches_hub(command: Option<&str>) -> bool {
    command
        .and_then(|command| Path::new(command).file_name())
        .is_some_and(|name| name.to_string_lossy().to_lowercase().starts_with("mcphub"))
}

fn json_lists_hub(text: &str) -> bool {
    serde_json::from_str::<Value>(text)
        .ok()
        .and_then(|value| {
            let servers = value.get("mcpServers")?.as_object()?;
            Some(
                servers
                    .values()
                    .any(|entry| launches_hub(entry.get("command").and_then(Value::as_str))),
            )
        })
        .unwrap_or(false)
}

fn toml_lists_hub(text: &str) -> bool {
    text.parse::<toml_edit::DocumentMut>()
        .ok()
        .and_then(|doc| {
            let servers = doc.get("mcp_servers")?.as_table_like()?;
            Some(servers.iter().any(|(_, entry)| {
                launches_hub(entry.get("command").and_then(toml_edit::Item::as_str))
            }))
        })
        .unwrap_or(false)
}

/// Whether McpHub's configuration holds an enabled entry that runs this
/// binary's bridge.
fn hub_carries_courly() -> bool {
    let Some(config) = hub_config() else {
        return false;
    };
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let Some(exe_name) = exe.file_name() else {
        return false;
    };
    std::fs::read_to_string(config)
        .is_ok_and(|text| hub_config_runs(&text, &exe_name.to_string_lossy()))
}

fn hub_config_runs(text: &str, exe_name: &str) -> bool {
    let Ok(value) = serde_json::from_str::<Value>(text) else {
        return false;
    };
    let Some(servers) = value
        .get("servers")
        .or_else(|| value.get("mcpServers"))
        .and_then(Value::as_object)
    else {
        return false;
    };
    servers.values().any(|entry| {
        let enabled = entry.get("disabled").and_then(Value::as_bool) != Some(true);
        let runs_exe = entry
            .get("command")
            .and_then(Value::as_str)
            .and_then(|command| Path::new(command).file_name())
            .is_some_and(|name| name.to_string_lossy() == exe_name);
        let bridge = entry
            .get("args")
            .and_then(Value::as_array)
            .is_some_and(|args| args.iter().any(|arg| arg.as_str() == Some("--mcp-stdio")));
        enabled && runs_exe && bridge
    })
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

/// Write Courly into `app`'s configuration, and remember when, so Settings
/// waits for the assistant to load it, then put Courly's skills in its skill
/// folder. Blocking.
pub fn connect(app: AgentApp) -> Result<(), String> {
    if link_state(app) == AgentLink::ViaHub {
        return crate::agent_skills::install(app).map_err(|error| format!("skills: {error}"));
    }
    write_config(app)?;
    let data_dir = crate::APP_DATA_DIR
        .get()
        .ok_or("Courly's data folder is not known yet")?;
    service_api::agent_links::mark_added(data_dir, app.client_key())
        .map_err(|error| format!("{}: {error}", data_dir.display()))?;
    crate::agent_skills::install(app).map_err(|error| format!("skills: {error}"))
}

fn write_config(app: AgentApp) -> Result<(), String> {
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
        _ => merge_json(existing.as_deref(), &launch, servers_key(app)),
    }
    .map_err(|error| format!("{}: {error}", path.display()))?;
    write_with_backup(&path, existing.as_deref(), &merged)
}

/// Quit `app` the way its Quit menu does, wait for it to close, and open it
/// again so it loads Courly. Its conversations in progress stop. Blocking.
pub fn restart(app: AgentApp) -> Result<(), String> {
    let bundle = app
        .bundle_id()
        .filter(|_| app.can_restart())
        .ok_or_else(|| format!("{} cannot be restarted from Courly", app.name()))?;
    let quit = std::process::Command::new("osascript")
        .arg("-e")
        .arg(format!("tell application id \"{bundle}\" to quit"))
        .output()
        .map_err(|e| format!("osascript: {e}"))?;
    if !quit.status.success() {
        return Err(format!(
            "{} did not quit: {}",
            app.name(),
            String::from_utf8_lossy(&quit.stderr).trim()
        ));
    }
    // An app asking to save something can hold its quit: give up after 30 s
    // rather than open a second copy beside it.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while is_running(bundle)? {
        if std::time::Instant::now() >= deadline {
            return Err(format!("{} is still open", app.name()));
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
    let open = std::process::Command::new("open")
        .args(["-b", bundle])
        .output()
        .map_err(|e| format!("open: {e}"))?;
    if open.status.success() {
        Ok(())
    } else {
        Err(format!(
            "{} did not reopen: {}",
            app.name(),
            String::from_utf8_lossy(&open.stderr).trim()
        ))
    }
}

fn is_running(bundle: &str) -> Result<bool, String> {
    let output = std::process::Command::new("osascript")
        .arg("-e")
        .arg(format!("application id \"{bundle}\" is running"))
        .output()
        .map_err(|e| format!("osascript: {e}"))?;
    Ok(String::from_utf8_lossy(&output.stdout).trim() == "true")
}

/// `<key>.courly = { command, args }`, every other key kept.
fn merge_json(existing: Option<&str>, launch: &Launch, key: &str) -> Result<String, String> {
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
    let servers = root.entry(key).or_insert_with(|| Value::Object(Map::new()));
    let Value::Object(servers) = servers else {
        return Err(format!("\"{key}\" is not an object, nothing was changed"));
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
        let merged = merge_json(Some(existing), &launch(), "mcpServers").expect("test step");
        let value: Value = serde_json::from_str(&merged).expect("test step");
        assert_eq!(value["theme"], "dark");
        assert_eq!(value["mcpServers"]["other"]["url"], "http://x");
        assert_eq!(
            value["mcpServers"]["courly"]["command"],
            "/Applications/Courly.app/Contents/MacOS/courly"
        );
        assert_eq!(value["mcpServers"]["courly"]["args"][0], "--mcp-stdio");
        assert!(json_has_server(&merged, "mcpServers"));
    }

    #[test]
    fn json_merge_starts_a_missing_or_empty_file() {
        for existing in [None, Some(""), Some("  \n")] {
            let merged = merge_json(existing, &launch(), "mcpServers").expect("test step");
            assert!(json_has_server(&merged, "mcpServers"));
        }
    }

    #[test]
    fn a_broken_file_is_refused_and_not_rewritten() {
        assert!(merge_json(Some("{ not json"), &launch(), "mcpServers").is_err());
        assert!(merge_json(Some("[1, 2]"), &launch(), "mcpServers").is_err());
        assert!(merge_json(Some(r#"{"mcpServers": 3}"#), &launch(), "mcpServers").is_err());
        assert!(merge_toml(Some("mcp_servers = 3"), &launch()).is_err());
        assert!(merge_toml(Some("[broken"), &launch()).is_err());
    }

    #[test]
    fn reconnecting_replaces_the_entry_instead_of_adding_one() {
        let once = merge_json(None, &launch(), "mcpServers").expect("test step");
        let mut moved = launch();
        moved.command = "/elsewhere/courly".into();
        let twice = merge_json(Some(&once), &moved, "mcpServers").expect("test step");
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
    fn mcphub_gets_courly_under_its_own_servers_key() {
        let existing = r#"{"servers":{"other":{"url":"http://x"}},"settings":{"mode":"discover"}}"#;
        let merged = merge_json(Some(existing), &launch(), servers_key(AgentApp::McpHub))
            .expect("test step");
        let value: Value = serde_json::from_str(&merged).expect("test step");
        assert_eq!(value["settings"]["mode"], "discover");
        assert_eq!(value["servers"]["other"]["url"], "http://x");
        assert!(value.get("mcpServers").is_none());
        assert!(json_has_server(&merged, "servers"));
        assert!(!AgentApp::McpHub.client_key().starts_with("mcphub"));
    }

    #[test]
    fn an_assistant_listing_mcphub_is_recognized() {
        let desktop = r#"{"mcpServers":{"McpHub":{"command":"/Users/x/.local/bin/McpHub","args":["client"]}}}"#;
        assert!(json_lists_hub(desktop));
        assert!(!json_has_server(desktop, "mcpServers"));
        assert!(!json_lists_hub(
            r#"{"mcpServers":{"other":{"command":"/bin/node"}}}"#
        ));
        assert!(!json_lists_hub(
            r#"{"mcpServers":{"remote":{"url":"http://x"}}}"#
        ));
        assert!(toml_lists_hub(
            "[mcp_servers.hub]\ncommand = \"/opt/bin/mcphub\"\nargs = [\"client\"]\n"
        ));
        assert!(!toml_lists_hub(
            "[mcp_servers.figma]\nurl = \"https://figma\"\n"
        ));
    }

    #[test]
    fn mcphub_carries_courly_only_through_an_enabled_bridge_entry() {
        let entry = |extra: &str| {
            format!(
                r#"{{"servers":{{"courly":{{"command":"/Applications/Courly.app/Contents/MacOS/courly","args":["--mcp-stdio","--client","hub"]{extra}}}}}}}"#
            )
        };
        assert!(hub_config_runs(&entry(""), "courly"));
        assert!(!hub_config_runs(&entry(r#","disabled":true"#), "courly"));
        assert!(!hub_config_runs(&entry(""), "other"));
        assert!(!hub_config_runs(
            r#"{"servers":{"courly":{"command":"/Applications/Courly.app/Contents/MacOS/courly","args":[]}}}"#,
            "courly"
        ));
        assert!(!hub_config_runs("not json", "courly"));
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
