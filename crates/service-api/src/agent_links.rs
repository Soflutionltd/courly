//! Marker files that tell Settings whether an AI assistant really loaded
//! Courly, not just that its configuration names it.
//!
//! An assistant reads its MCP server list when it starts (Claude Desktop,
//! Cursor) or when a session opens (Claude Code, Codex), so writing Courly
//! into its configuration is not enough to use it. Two markers settle it,
//! both in `<app data>/agent_links/`:
//!
//! - `<client>.added`, written by the app when it adds Courly to the
//!   assistant's configuration;
//! - `<client>.launched`, written by `courly --mcp-stdio` each time the
//!   assistant starts it.
//!
//! The assistant uses Courly once `launched` is not older than `added`. Each
//! file holds a Unix time in milliseconds, so the assistant rewriting its own
//! configuration file (Claude Desktop does it for its preferences) changes
//! nothing.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const DIR: &str = "agent_links";

/// The client names Courly writes into assistants' configurations. Only
/// these get a marker, so a `--client` argument never becomes a file path.
pub const CLIENTS: [&str; 5] = ["claude-desktop", "claude-code", "cursor", "codex", "hub"];

fn marker(app_data_dir: &Path, client: &str, kind: &str) -> Option<PathBuf> {
    CLIENTS
        .contains(&client)
        .then(|| app_data_dir.join(DIR).join(format!("{client}.{kind}")))
}

fn write_now(path: &Path) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis());
    std::fs::write(path, now.to_string())
}

fn read_time(path: &Path) -> Option<u128> {
    std::fs::read_to_string(path).ok()?.trim().parse().ok()
}

/// Record that Courly was just added to `client`'s configuration. An
/// unknown client is ignored.
pub fn mark_added(app_data_dir: &Path, client: &str) -> std::io::Result<()> {
    marker(app_data_dir, client, "added").map_or(Ok(()), |path| write_now(&path))
}

/// Record that `client` just started the stdio bridge. An unknown client is
/// ignored.
pub fn mark_launched(app_data_dir: &Path, client: &str) -> std::io::Result<()> {
    marker(app_data_dir, client, "launched").map_or(Ok(()), |path| write_now(&path))
}

/// Whether `client` started Courly since it was last added to its
/// configuration. With no `added` marker (added before markers existed), any
/// launch counts.
pub fn launched_since_added(app_data_dir: &Path, client: &str) -> bool {
    let (Some(added), Some(launched)) = (
        marker(app_data_dir, client, "added"),
        marker(app_data_dir, client, "launched"),
    ) else {
        return false;
    };
    match (read_time(&added), read_time(&launched)) {
        (_, None) => false,
        (None, Some(_)) => true,
        (Some(added), Some(launched)) => launched >= added,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_launch_counts_only_after_the_latest_addition() {
        let dir = tempfile::tempdir().expect("temp dir");
        let data = dir.path();
        assert!(!launched_since_added(data, "cursor"));

        mark_added(data, "cursor").expect("added");
        assert!(!launched_since_added(data, "cursor"));

        std::thread::sleep(std::time::Duration::from_millis(2));
        mark_launched(data, "cursor").expect("launched");
        assert!(launched_since_added(data, "cursor"));

        std::thread::sleep(std::time::Duration::from_millis(2));
        mark_added(data, "cursor").expect("added again");
        assert!(!launched_since_added(data, "cursor"));
    }

    #[test]
    fn a_launch_without_an_addition_marker_counts() {
        let dir = tempfile::tempdir().expect("temp dir");
        mark_launched(dir.path(), "claude-desktop").expect("launched");
        assert!(launched_since_added(dir.path(), "claude-desktop"));
    }

    #[test]
    fn an_unknown_client_never_becomes_a_file() {
        let dir = tempfile::tempdir().expect("temp dir");
        mark_launched(dir.path(), "../../escape").expect("ignored");
        mark_added(dir.path(), "agent").expect("ignored");
        assert!(!dir.path().join(DIR).exists());
        assert!(!launched_since_added(dir.path(), "../../escape"));
    }
}
