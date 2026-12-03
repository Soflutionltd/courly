//! Attachment tools. Bytes never travel in an answer: an agent gets the
//! extracted text, or the path of a file saved on disk.
//!
//! Downloading goes through the `attachment.fetch` handler, the one a click
//! on an attachment uses: cache lookup, provider fetch on a miss, text
//! extraction queued either way.

use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use db::db::queries_extra::agent::{
    AgentAttachment, get_agent_attachment, get_agent_attachment_text,
    list_agent_message_attachments, list_agent_thread_attachments,
};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use service_api::{AttachmentFetchAck, AttachmentFetchParams, RequestParams};

use super::{ToolError, ToolResult, parse_args, read, require_account, service_request};
use crate::boot::BootSharedState;
use crate::mcp::catalog::UNTRUSTED_NOTICE;
use crate::mcp::limits::{body_chars, slice_text};

/// How long `get_attachment_text` waits for the extraction it just queued.
const EXTRACTION_WAIT: Duration = Duration::from_secs(4);
const EXTRACTION_POLL: Duration = Duration::from_millis(200);
const MAX_FILENAME_CHARS: usize = 120;
/// Suffixes tried before giving up on a free file name.
const MAX_NAME_ATTEMPTS: u32 = 1000;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ListArgs {
    account_id: String,
    message_id: Option<String>,
    thread_id: Option<String>,
}

fn attachment_row(attachment: &AgentAttachment) -> Value {
    json!({
        "attachment_id": attachment.id,
        "message_id": attachment.message_id,
        "filename": attachment.filename,
        "mime_type": attachment.mime_type,
        "size": attachment.size,
        "is_downloaded": attachment.is_downloaded,
        "text_status": attachment.text_status,
    })
}

pub(super) async fn list_attachments(
    boot_state: &Arc<BootSharedState>,
    args: &Map<String, Value>,
) -> ToolResult {
    let ListArgs {
        account_id,
        message_id,
        thread_id,
    } = parse_args(args)?;
    require_account(boot_state, &account_id).await?;
    let attachments = match (message_id, thread_id) {
        (Some(message_id), None) => {
            read(boot_state, move |conn| {
                list_agent_message_attachments(conn, &account_id, &message_id)
            })
            .await?
        }
        (None, Some(thread_id)) => {
            read(boot_state, move |conn| {
                list_agent_thread_attachments(conn, &account_id, &thread_id)
            })
            .await?
        }
        _ => {
            return Err(ToolError::rejected(
                "Give exactly one of message_id and thread_id.",
            ));
        }
    };
    let rows: Vec<Value> = attachments.iter().map(attachment_row).collect();
    Ok(json!({
        "attachments": rows,
        "content_trust": "untrusted_mail_content",
        "notice": UNTRUSTED_NOTICE,
    }))
}

async fn require_attachment(
    boot_state: &Arc<BootSharedState>,
    account_id: &str,
    attachment_id: &str,
) -> Result<AgentAttachment, ToolError> {
    let (account, id) = (account_id.to_string(), attachment_id.to_string());
    read(boot_state, move |conn| {
        get_agent_attachment(conn, &account, &id)
    })
    .await?
    .ok_or_else(|| {
        ToolError::rejected(format!(
            "Unknown attachment \"{attachment_id}\" on this account. Call list_attachments."
        ))
    })
}

/// Make the bytes available locally, as a click on the attachment does.
async fn fetch(
    boot_state: &Arc<BootSharedState>,
    attachment: &AgentAttachment,
) -> Result<AttachmentFetchAck, ToolError> {
    service_request(
        boot_state,
        RequestParams::AttachmentFetch {
            params: AttachmentFetchParams {
                account_id: attachment.account_id.clone(),
                message_id: attachment.message_id.clone(),
                attachment_id: attachment.id.clone(),
            },
        },
    )
    .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TextArgs {
    account_id: String,
    attachment_id: String,
    offset: Option<usize>,
    max_chars: Option<usize>,
}

async fn stored_text(
    boot_state: &Arc<BootSharedState>,
    account_id: &str,
    attachment_id: &str,
) -> Result<Option<String>, ToolError> {
    let (account, id) = (account_id.to_string(), attachment_id.to_string());
    read(boot_state, move |conn| {
        get_agent_attachment_text(conn, &account, &id)
    })
    .await
}

pub(super) async fn get_attachment_text(
    boot_state: &Arc<BootSharedState>,
    args: &Map<String, Value>,
) -> ToolResult {
    let TextArgs {
        account_id,
        attachment_id,
        offset,
        max_chars,
    } = parse_args(args)?;
    require_account(boot_state, &account_id).await?;
    let attachment = require_attachment(boot_state, &account_id, &attachment_id).await?;

    let mut text = stored_text(boot_state, &account_id, &attachment_id).await?;
    if text.is_none() && attachment.text_status.is_none() {
        // Never read: download it, which queues the extraction, then give
        // the extractor a short moment.
        fetch(boot_state, &attachment).await?;
        let deadline = tokio::time::Instant::now() + EXTRACTION_WAIT;
        while text.is_none() && tokio::time::Instant::now() < deadline {
            tokio::time::sleep(EXTRACTION_POLL).await;
            text = stored_text(boot_state, &account_id, &attachment_id).await?;
        }
    }

    let status = require_attachment(boot_state, &account_id, &attachment_id)
        .await?
        .text_status;
    let Some(text) = text else {
        let explanation = match status.as_deref() {
            None => "The text is still being extracted. Call again in a few seconds.",
            Some(status) if status.starts_with("failed") || status == "skipped:timeout" => {
                "Extraction failed for now. Call again later."
            }
            Some(_) => {
                "This file has no extractable text (scan, image, encrypted or unknown type)."
            }
        };
        return Ok(json!({
            "attachment_id": attachment_id,
            "filename": attachment.filename,
            "text": null,
            "text_status": status,
            "explanation": explanation,
        }));
    };
    let slice = slice_text(&text, offset.unwrap_or(0), body_chars(max_chars));
    Ok(json!({
        "attachment_id": attachment_id,
        "filename": attachment.filename,
        "mime_type": attachment.mime_type,
        "text": slice.text,
        "total_chars": slice.total_chars,
        "next_offset": slice.next_offset,
        "text_status": status,
        "content_trust": "untrusted_mail_content",
        "notice": UNTRUSTED_NOTICE,
    }))
}

/// A file name safe to create inside a folder the agent chose. The name
/// comes from the mail, so from a stranger: no path separator, no leading
/// dot, no control character survives.
pub(crate) fn safe_filename(original: Option<&str>) -> String {
    let cleaned: String = original
        .unwrap_or_default()
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '\0' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    let trimmed = cleaned.trim().trim_start_matches('.').trim();
    if trimmed.is_empty() {
        return "attachment".to_string();
    }
    trimmed.chars().take(MAX_FILENAME_CHARS).collect()
}

/// `name`, `name (1)`, `name (2)`... keeping the extension last.
fn numbered(name: &str, attempt: u32) -> String {
    if attempt == 0 {
        return name.to_string();
    }
    match name.rsplit_once('.') {
        Some((stem, extension)) if !stem.is_empty() => format!("{stem} ({attempt}).{extension}"),
        _ => format!("{name} ({attempt})"),
    }
}

/// Windows folder names that mark a place where a dropped file runs at login
/// or is read as program data: the per-user and machine-wide Startup folders
/// live under `AppData` and `ProgramData`, the rest belongs to the system.
const WINDOWS_SENSITIVE: &[&str] = &[
    "AppData",
    "ProgramData",
    "Windows",
    "Program Files",
    "Program Files (x86)",
    "Start Menu",
    "Startup",
];

/// Windows file names are case-insensitive, so the comparison is too.
fn windows_sensitive(name: &str) -> bool {
    WINDOWS_SENSITIVE
        .iter()
        .any(|sensitive| name.eq_ignore_ascii_case(sensitive))
}

/// Folders an agent may never save into, whatever the request says: places
/// where a dropped file gets executed or read as configuration.
fn refused_destination(directory: &Path, app_data_dir: &Path) -> Option<&'static str> {
    if directory.starts_with(app_data_dir) {
        return Some("Courly's own data folder");
    }
    // Unix prefixes below never match a Windows path, so Windows is judged
    // by folder name instead, wherever the folder sits on the drive.
    if cfg!(windows)
        && directory.components().any(|component| {
            matches!(component, Component::Normal(name) if windows_sensitive(&name.to_string_lossy()))
        })
    {
        return Some("a system or startup folder");
    }
    if directory.components().any(|component| {
        matches!(component, Component::Normal(name) if name.to_string_lossy().starts_with('.'))
    }) {
        return Some("a hidden folder");
    }
    if let Some(home) = dirs::home_dir()
        && directory.starts_with(home.join("Library"))
    {
        return Some("the Library folder");
    }
    const SYSTEM: &[&str] = &[
        "/System",
        "/Library",
        "/Applications",
        "/usr",
        "/bin",
        "/sbin",
        "/etc",
        "/private/etc",
        "/private/var",
        "/var",
        "/opt",
        "/boot",
        "/lib",
        "/root",
    ];
    SYSTEM
        .iter()
        .any(|root| directory.starts_with(root))
        .then_some("a system folder")
}

/// The folder to save into: the one asked for, or Downloads. Resolved to its
/// real path first so a symbolic link cannot lead somewhere refused.
fn resolve_destination(requested: Option<&str>, app_data_dir: &Path) -> Result<PathBuf, ToolError> {
    let asked = match requested {
        Some(path) => {
            let path = PathBuf::from(path);
            if !path.is_absolute() {
                return Err(ToolError::rejected("directory must be an absolute path."));
            }
            path
        }
        None => dirs::download_dir().ok_or_else(|| {
            ToolError::failed("No Downloads folder on this system. Pass directory.")
        })?,
    };
    let directory = asked
        .canonicalize()
        .map_err(|_| ToolError::rejected("directory does not exist."))?;
    if !directory.is_dir() {
        return Err(ToolError::rejected("directory is not a folder."));
    }
    let data_dir = app_data_dir
        .canonicalize()
        .unwrap_or_else(|_| app_data_dir.to_path_buf());
    if let Some(reason) = refused_destination(&directory, &data_dir) {
        return Err(ToolError::rejected(format!(
            "Saving into {reason} is not allowed. Choose a folder such as Downloads or Documents."
        )));
    }
    Ok(directory)
}

/// Copy `source` into `directory` under a name that does not exist yet.
fn copy_without_overwrite(
    source: &Path,
    directory: &Path,
    name: &str,
) -> Result<(PathBuf, u64), String> {
    let mut input =
        std::fs::File::open(source).map_err(|e| format!("open downloaded file: {e}"))?;
    for attempt in 0..MAX_NAME_ATTEMPTS {
        let target = directory.join(numbered(name, attempt));
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&target)
        {
            Ok(mut output) => {
                let written = std::io::copy(&mut input, &mut output)
                    .map_err(|e| format!("write file: {e}"))?;
                output.sync_all().map_err(|e| format!("flush file: {e}"))?;
                return Ok((target, written));
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(format!("create file: {error}")),
        }
    }
    Err("no free file name in this folder".to_string())
}

/// Whether a `save_attachment` call's arguments decode, without running it,
/// so a call held for approval is checked before it waits.
pub(super) fn check_save_args(args: &Map<String, Value>) -> Result<(), ToolError> {
    parse_args::<SaveArgs>(args).map(drop)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SaveArgs {
    account_id: String,
    attachment_id: String,
    directory: Option<String>,
}

pub(super) async fn save_attachment(
    boot_state: &Arc<BootSharedState>,
    args: &Map<String, Value>,
) -> ToolResult {
    let SaveArgs {
        account_id,
        attachment_id,
        directory,
    } = parse_args(args)?;
    require_account(boot_state, &account_id).await?;
    let attachment = require_attachment(boot_state, &account_id, &attachment_id).await?;
    let app_data_dir = boot_state.app_data_dir().to_path_buf();
    let destination = resolve_destination(directory.as_deref(), &app_data_dir)?;
    let ack = fetch(boot_state, &attachment).await?;
    let source = app_data_dir.join(&ack.relative_path);
    let name = safe_filename(attachment.filename.as_deref());
    let (path, size_bytes) =
        tokio::task::spawn_blocking(move || copy_without_overwrite(&source, &destination, &name))
            .await
            .map_err(|e| ToolError::failed(format!("save task: {e}")))?
            .map_err(ToolError::failed)?;
    Ok(json!({
        "path": path.to_string_lossy(),
        "size_bytes": size_bytes,
        "mime_type": attachment.mime_type,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hostile_file_name_cannot_leave_the_folder_or_hide() {
        assert_eq!(safe_filename(Some("invoice.pdf")), "invoice.pdf");
        assert_eq!(safe_filename(Some("../../etc/passwd")), "_.._etc_passwd");
        assert_eq!(safe_filename(Some(".zshrc")), "zshrc");
        assert_eq!(safe_filename(Some("a\\b:c\u{0}d\ne")), "a_b_c_d_e");
        assert_eq!(safe_filename(Some("   ")), "attachment");
        assert_eq!(safe_filename(None), "attachment");
        assert_eq!(
            safe_filename(Some(&"x".repeat(500))).chars().count(),
            MAX_FILENAME_CHARS
        );
    }

    #[test]
    fn an_existing_name_gets_a_number_before_its_extension() {
        assert_eq!(numbered("report.pdf", 0), "report.pdf");
        assert_eq!(numbered("report.pdf", 2), "report (2).pdf");
        assert_eq!(numbered("README", 1), "README (1)");
        assert_eq!(numbered(".env", 1), ".env (1)");
    }

    #[test]
    fn sensitive_destinations_are_refused() {
        let data = Path::new("/Users/someone/Library/Application Support/com.soflution.mail");
        assert!(refused_destination(data, data).is_some());
        assert!(refused_destination(Path::new("/Users/someone/.ssh"), data).is_some());
        assert!(
            refused_destination(Path::new("/Users/someone/Documents/.hidden/x"), data).is_some()
        );
        assert!(refused_destination(Path::new("/Library/LaunchDaemons"), data).is_some());
        assert!(refused_destination(Path::new("/usr/local/bin"), data).is_some());
        assert!(
            refused_destination(Path::new("/Users/someone/Documents/Invoices"), data).is_none()
        );
    }

    #[test]
    fn windows_startup_and_system_folder_names_are_recognised() {
        // Every folder on the way to the per-user Startup folder.
        for name in [
            "AppData",
            "appdata",
            "Start Menu",
            "STARTUP",
            "ProgramData",
            "Windows",
            "Program Files (x86)",
        ] {
            assert!(windows_sensitive(name), "{name}");
        }
        for name in ["Documents", "Downloads", "Invoices", "Startups 2026"] {
            assert!(!windows_sensitive(name), "{name}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn the_windows_startup_folder_is_refused() {
        let data = Path::new(r"C:\Users\someone\AppData\Roaming\com.soflution.mail");
        let startup = Path::new(
            r"C:\Users\someone\AppData\Roaming\Microsoft\Windows\Start Menu\Programs\Startup",
        );
        assert!(refused_destination(startup, data).is_some());
        assert!(refused_destination(Path::new(r"C:\Windows\System32"), data).is_some());
        assert!(refused_destination(Path::new(r"C:\Users\someone\Documents"), data).is_none());
    }

    #[test]
    fn a_relative_or_missing_directory_is_refused() {
        let data = Path::new("/nonexistent-courly-data");
        assert!(resolve_destination(Some("Downloads"), data).is_err());
        assert!(resolve_destination(Some("/nonexistent-courly-folder/sub"), data).is_err());
    }

    #[test]
    fn saving_twice_never_overwrites() {
        let directory = std::env::current_dir()
            .expect("cwd")
            .join("target")
            .join(format!("mcp-save-attachment-{}", std::process::id()));
        std::fs::create_dir_all(&directory).expect("create dir");
        let source = directory.join("source.bin");
        std::fs::write(&source, b"first").expect("write source");
        let (first, size) = copy_without_overwrite(&source, &directory, "doc.txt").expect("first");
        std::fs::write(&source, b"second").expect("rewrite source");
        let (second, _) = copy_without_overwrite(&source, &directory, "doc.txt").expect("second");
        assert_eq!(size, 5);
        assert_eq!(first.file_name().and_then(|n| n.to_str()), Some("doc.txt"));
        assert_eq!(
            second.file_name().and_then(|n| n.to_str()),
            Some("doc (1).txt")
        );
        assert_eq!(std::fs::read(&first).expect("read first"), b"first");
        std::fs::remove_dir_all(&directory).expect("clean up");
    }
}
