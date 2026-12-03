//! The skills Courly hands to AI assistants: `courly` (how to work with the
//! tools) and `courly-securite` (prompt injection, what always needs the
//! user). They ship inside the binary and are written into each assistant's
//! own skill folder when Settings connects it, because an assistant loads a
//! skill only from that folder: the MCP server's `instructions` reach every
//! client, Claude Desktop included, but carry the essentials only.
//!
//! | Assistant | Skill folder |
//! |---|---|
//! | Claude Code | `~/.claude/skills` (`$CLAUDE_CONFIG_DIR/skills` when set) |
//! | Cursor | `~/.cursor/skills` |
//! | Codex | `~/.codex/skills` (`$CODEX_HOME/skills` when set) |
//! | Claude Desktop | none: it takes uploaded archives only |
//! | McpHub | none: it relays to assistants that have their own |
//!
//! A skill Courly wrote carries a `.courly-skill` marker. Only marked
//! folders are refreshed, each time Settings reads the assistants (at start
//! and when the AI tab opens), so a copy never lags behind the tools. A
//! folder of the same name that Courly did not write is moved aside to
//! `<skills>-backup/courly-<stamp>/` before Courly writes its own, never
//! overwritten or deleted.

use std::path::{Path, PathBuf};

use crate::agent_connect::AgentApp;

/// Every bundled skill: its folder name, which is also its `name`, and its
/// `SKILL.md`.
const SKILLS: [(&str, &str); 2] = [
    ("courly", include_str!("../../../skills/courly/SKILL.md")),
    (
        "courly-securite",
        include_str!("../../../skills/courly-securite/SKILL.md"),
    ),
];

const SKILL_FILE: &str = "SKILL.md";
/// Present in a skill folder Courly wrote.
const MARKER: &str = ".courly-skill";

fn home() -> Option<PathBuf> {
    dirs::home_dir()
}

/// Where `app` loads user skills from, or `None` when it has no such folder.
pub fn skills_dir(app: AgentApp) -> Option<PathBuf> {
    match app {
        AgentApp::ClaudeCode => std::env::var_os("CLAUDE_CONFIG_DIR")
            .map(PathBuf::from)
            .or_else(|| home().map(|home| home.join(".claude")))
            .map(|dir| dir.join("skills")),
        AgentApp::Cursor => home().map(|home| home.join(".cursor").join("skills")),
        AgentApp::Codex => std::env::var_os("CODEX_HOME")
            .map(PathBuf::from)
            .or_else(|| home().map(|home| home.join(".codex")))
            .map(|dir| dir.join("skills")),
        AgentApp::ClaudeDesktop | AgentApp::McpHub => None,
    }
}

/// Whether every bundled skill sits in `root` as Courly wrote it. True for
/// an assistant without a skill folder: there is nothing to install.
pub fn installed(app: AgentApp) -> bool {
    skills_dir(app).is_none_or(|root| up_to_date(&root))
}

fn up_to_date(root: &Path) -> bool {
    SKILLS.iter().all(|(name, content)| {
        let folder = root.join(name);
        folder.join(MARKER).is_file()
            && std::fs::read_to_string(folder.join(SKILL_FILE)).is_ok_and(|text| text == *content)
    })
}

/// Write the bundled skills into `app`'s skill folder. Blocking.
pub fn install(app: AgentApp) -> Result<(), String> {
    match skills_dir(app) {
        Some(root) => install_into(&root, &stamp()),
        None => Ok(()),
    }
}

/// Bring every copy Courly wrote back in line with the bundled text, for
/// every assistant. A copy the user removed stays removed. Blocking.
pub fn refresh_installed() {
    for app in AgentApp::ALL {
        let Some(root) = skills_dir(app) else {
            continue;
        };
        let ours = SKILLS
            .iter()
            .any(|(name, _)| root.join(name).join(MARKER).is_file());
        if ours
            && !up_to_date(&root)
            && let Err(error) = install_into(&root, &stamp())
        {
            log::warn!(
                "updating the Courly skills for {} failed: {error}",
                app.name()
            );
        }
    }
}

fn stamp() -> String {
    jiff::Zoned::now().strftime("%Y%m%d-%H%M%S").to_string()
}

fn io_error(path: &Path, error: &std::io::Error) -> String {
    format!("{}: {error}", path.display())
}

fn install_into(root: &Path, stamp: &str) -> Result<(), String> {
    std::fs::create_dir_all(root).map_err(|error| io_error(root, &error))?;
    for (name, content) in SKILLS {
        let folder = root.join(name);
        if folder.exists() && !folder.join(MARKER).is_file() {
            move_aside(root, &folder, name, stamp)?;
        }
        std::fs::create_dir_all(&folder).map_err(|error| io_error(&folder, &error))?;
        let file = folder.join(SKILL_FILE);
        // Through a temporary file, so an assistant never reads half a skill.
        let partial = folder.join(format!("{SKILL_FILE}.courly-new"));
        std::fs::write(&partial, content).map_err(|error| io_error(&partial, &error))?;
        std::fs::rename(&partial, &file).map_err(|error| {
            let _ = std::fs::remove_file(&partial);
            io_error(&file, &error)
        })?;
        let marker = folder.join(MARKER);
        std::fs::write(
            &marker,
            "Written by Courly, which keeps this skill up to date.\n",
        )
        .map_err(|error| io_error(&marker, &error))?;
    }
    Ok(())
}

/// Move a folder Courly did not write out of the skills root, so the
/// assistant stops loading it and nothing of it is lost.
fn move_aside(root: &Path, folder: &Path, name: &str, stamp: &str) -> Result<(), String> {
    let root_name = root
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "skills".to_string());
    let backup_root = root
        .parent()
        .ok_or_else(|| format!("{} has no parent folder", root.display()))?
        .join(format!("{root_name}-backup"))
        .join(format!("courly-{stamp}"));
    std::fs::create_dir_all(&backup_root).map_err(|error| io_error(&backup_root, &error))?;
    let backup = backup_root.join(name);
    if backup.exists() {
        return Err(format!(
            "{} already exists, {} was left in place",
            backup.display(),
            folder.display()
        ));
    }
    std::fs::rename(folder, &backup).map_err(|error| io_error(folder, &error))?;
    log::info!("moved {} to {}", folder.display(), backup.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frontmatter_name(content: &str) -> Option<&str> {
        content
            .strip_prefix("---\n")?
            .lines()
            .take_while(|line| *line != "---")
            .find_map(|line| line.strip_prefix("name: "))
    }

    #[test]
    fn every_skill_is_named_after_its_folder_and_has_a_description() {
        for (name, content) in SKILLS {
            assert_eq!(frontmatter_name(content), Some(name));
            assert!(content.contains("\ndescription: "), "{name}");
        }
    }

    #[test]
    fn the_skills_name_only_tools_the_server_offers() {
        let courly = SKILLS[0].1;
        for tool in [
            "list_accounts",
            "search_messages",
            "draft_reply",
            "send_draft",
            "move_messages",
            "list_events",
            "respond_to_invite",
            "get_approval",
        ] {
            assert!(courly.contains(tool), "{tool}");
        }
        assert!(courly.contains("courly-securite"));
    }

    #[test]
    fn installing_writes_marked_skills_and_moves_a_foreign_folder_aside() {
        let home = tempfile::tempdir().expect("test step");
        let root = home.path().join(".claude").join("skills");
        let foreign = root.join("courly");
        std::fs::create_dir_all(&foreign).expect("test step");
        std::fs::write(foreign.join(SKILL_FILE), "mine").expect("test step");

        install_into(&root, "20261203-120000").expect("test step");
        assert!(up_to_date(&root));
        let backup = home
            .path()
            .join(".claude")
            .join("skills-backup")
            .join("courly-20261203-120000")
            .join("courly")
            .join(SKILL_FILE);
        assert_eq!(std::fs::read_to_string(backup).expect("test step"), "mine");
        assert!(!root.join("courly").join("SKILL.md.courly-new").exists());

        // A second run finds Courly's own folders and moves nothing.
        std::fs::write(root.join("courly").join(SKILL_FILE), "stale").expect("test step");
        assert!(!up_to_date(&root));
        install_into(&root, "20261203-130000").expect("test step");
        assert!(up_to_date(&root));
        assert!(
            !home
                .path()
                .join(".claude")
                .join("skills-backup")
                .join("courly-20261203-130000")
                .exists()
        );
    }

    #[test]
    fn claude_desktop_has_no_skill_folder_and_needs_nothing() {
        assert!(skills_dir(AgentApp::ClaudeDesktop).is_none());
        assert!(installed(AgentApp::ClaudeDesktop));
        assert!(install(AgentApp::ClaudeDesktop).is_ok());
    }
}
