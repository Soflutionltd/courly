//! Local mail archive parser for `.eml`, Apple Mail `.emlx` / `.mbox` bundles,
//! standard RFC 4155 `mbox` files, Thunderbird folder trees (`.sbd` + extensionless
//! mbox files), and Maildir (`cur/` / `new/`) directories.

use std::fs;
use std::path::Path;

use mail_parser::{HeaderValue, MessageParser};

/// One RFC 822 message extracted from a local archive, ready to file into
/// an account via `MessageImporter`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ParsedArchiveMessage {
    pub raw: Vec<u8>,
    pub message_id: Option<String>,
    pub received_at: Option<i64>,
    pub seen: bool,
}

/// Normalize a `Message-ID` header value for reliable duplicate detection.
pub(crate) fn normalize_message_id(raw: &str) -> String {
    raw.trim()
        .trim_start_matches('<')
        .trim_end_matches('>')
        .trim()
        .to_ascii_lowercase()
}

/// Extract all RFC 822 messages from a file or directory path.
pub(crate) fn extract_messages_from_path(path: &Path) -> Result<Vec<ParsedArchiveMessage>, String> {
    if !path.exists() {
        return Err(format!("path does not exist: {}", path.display()));
    }
    let mut out = Vec::new();
    collect_from_path(path, &mut out)?;
    Ok(out)
}

fn collect_from_path(path: &Path, out: &mut Vec<ParsedArchiveMessage>) -> Result<(), String> {
    if path.is_dir() {
        let mut entries: Vec<_> = fs::read_dir(path)
            .map_err(|e| format!("read directory {}: {e}", path.display()))?
            .filter_map(Result::ok)
            .collect();
        entries.sort_by_key(std::fs::DirEntry::file_name);
        for entry in entries {
            let child = entry.path();
            let name = entry.file_name();
            let name_str = name.to_string_lossy();
            if name_str.starts_with('.') {
                continue;
            }
            if child.is_dir() {
                // Skip Maildir tmp/ directory (unfinished deliveries).
                if name_str == "tmp" {
                    continue;
                }
                collect_from_path(&child, out)?;
            } else if child.is_file() {
                collect_from_file(&child, out)?;
            }
        }
        return Ok(());
    }
    collect_from_file(path, out)
}

fn collect_from_file(path: &Path, out: &mut Vec<ParsedArchiveMessage>) -> Result<(), String> {
    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    if is_ignored_metadata_file(&file_name) {
        return Ok(());
    }

    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();

    let bytes = fs::read(path).map_err(|e| format!("read {}: {e}", path.display()))?;
    if bytes.is_empty() {
        return Ok(());
    }

    let maildir_seen = is_maildir_seen_filename(&file_name);

    match ext.as_str() {
        "eml" => {
            if let Some(msg) = parse_rfc822_message(bytes, maildir_seen) {
                out.push(msg);
            }
        }
        "emlx" => {
            let rfc822 = strip_emlx_envelope(&bytes);
            if let Some(msg) = parse_rfc822_message(rfc822, maildir_seen) {
                out.push(msg);
            }
        }
        "mbox" | "mbx" => {
            for raw in split_mbox(&bytes) {
                if let Some(msg) = parse_rfc822_message(raw, None) {
                    out.push(msg);
                }
            }
        }
        "" => {
            // Thunderbird mbox files (e.g. `Inbox`, `Sent`, `Archives`), Apple Mail
            // `mbox` files inside `.mbox` bundles, or Maildir files inside `cur/`/`new/`.
            if looks_like_mbox(&bytes) {
                for raw in split_mbox(&bytes) {
                    if let Some(msg) = parse_rfc822_message(raw, None) {
                        out.push(msg);
                    }
                }
            } else if (is_inside_maildir(path) || looks_like_rfc822(&bytes))
                && let Some(msg) = parse_rfc822_message(bytes, maildir_seen)
            {
                out.push(msg);
            }
        }
        _ => {
            // Maildir filenames often contain dots (e.g. `1700000000.M123P456.host:2,S`).
            if is_inside_maildir(path)
                && looks_like_rfc822(&bytes)
                && let Some(msg) = parse_rfc822_message(bytes, maildir_seen)
            {
                out.push(msg);
            }
        }
    }

    Ok(())
}

fn is_ignored_metadata_file(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower == ".ds_store"
        || lower == "info.plist"
        || lower == "table_of_contents"
        || lower == "content_index"
        || lower == "mbox.skindex"
        || lower == "mbox.skindex.isvalid"
        || lower == "msgfilterrules.dat"
        || lower == "folderTree.json"
        || lower.ends_with(".msf")
        || lower.ends_with(".plist")
        || lower.ends_with(".sqlite")
        || lower.ends_with(".sqlite-wal")
        || lower.ends_with(".sqlite-shm")
        || lower.ends_with(".json")
        || lower.ends_with(".dat")
        || lower.ends_with(".wdseml")
        || lower.ends_with(".partial.emlx")
}

fn is_inside_maildir(path: &Path) -> bool {
    path.parent()
        .and_then(|p| p.file_name())
        .map(|n| n == "cur" || n == "new")
        .unwrap_or(false)
}

/// Maildir flag convention: `...:2,S` or `...;2,RS` has the `S` (Seen) flag.
fn is_maildir_seen_filename(name: &str) -> Option<bool> {
    let flags = name
        .rsplit_once(":2,")
        .or_else(|| name.rsplit_once(";2,"))
        .map(|(_, f)| f)?;
    Some(flags.contains('S'))
}

fn looks_like_mbox(bytes: &[u8]) -> bool {
    bytes.starts_with(b"From ")
}

fn looks_like_rfc822(bytes: &[u8]) -> bool {
    let prefix = &bytes[..bytes.len().min(2048)];
    let Ok(text) = std::str::from_utf8(prefix) else {
        // Check ASCII header lines even when body/headers carry Latin-1 bytes.
        return prefix.windows(6).any(|w| {
            w.eq_ignore_ascii_case(b"from: ")
                || w.eq_ignore_ascii_case(b"date: ")
                || w.eq_ignore_ascii_case(b"subj")
        });
    };
    text.lines().take(20).any(|line| {
        let lower = line.to_ascii_lowercase();
        lower.starts_with("from:")
            || lower.starts_with("subject:")
            || lower.starts_with("date:")
            || lower.starts_with("message-id:")
            || lower.starts_with("return-path:")
            || lower.starts_with("received:")
    })
}

/// Apple Mail `.emlx` format:
/// - Line 1: ASCII decimal byte count of the RFC 822 message
/// - Next `count` bytes: raw RFC 822 message
/// - Remainder: Apple XML plist metadata (stripped)
pub(crate) fn strip_emlx_envelope(bytes: &[u8]) -> Vec<u8> {
    let Some(nl_pos) = bytes.iter().position(|&b| b == b'\n') else {
        return bytes.to_vec();
    };
    let count_str = std::str::from_utf8(&bytes[..nl_pos])
        .ok()
        .map(str::trim)
        .unwrap_or("");
    let Ok(byte_len) = count_str.parse::<usize>() else {
        return bytes.to_vec();
    };
    let start = nl_pos + 1;
    let end = start.saturating_add(byte_len).min(bytes.len());
    bytes[start..end].to_vec()
}

/// Split an RFC 4155 `mbox` stream into individual RFC 822 messages, unescaping
/// `>From ` lines inside message bodies.
pub(crate) fn split_mbox(bytes: &[u8]) -> Vec<Vec<u8>> {
    let mut messages = Vec::new();
    let mut current: Option<Vec<u8>> = None;

    for raw_line in bytes.split_inclusive(|&b| b == b'\n') {
        if raw_line.starts_with(b"From ") && is_mbox_separator_line(raw_line) {
            if let Some(prev) = current.take() {
                let trimmed = trim_trailing_blank_line(prev);
                if !trimmed.is_empty() {
                    messages.push(trimmed);
                }
            }
            current = Some(Vec::new());
            continue;
        }
        if let Some(buf) = current.as_mut() {
            // Unescape mboxo/mboxrd `>From ` quoting (strip one leading `>`).
            if is_escaped_from_line(raw_line) {
                buf.extend_from_slice(&raw_line[1..]);
            } else {
                buf.extend_from_slice(raw_line);
            }
        }
    }

    if let Some(last) = current {
        let trimmed = trim_trailing_blank_line(last);
        if !trimmed.is_empty() {
            messages.push(trimmed);
        }
    }

    messages
}

fn is_mbox_separator_line(line: &[u8]) -> bool {
    // Format: `From <sender> <timestamp>` (at least 3 whitespace-separated tokens).
    let trimmed = line
        .strip_suffix(b"\r\n")
        .or_else(|| line.strip_suffix(b"\n"))
        .unwrap_or(line);
    let Ok(s) = std::str::from_utf8(trimmed) else {
        return false;
    };
    s.starts_with("From ") && s.split_whitespace().count() >= 3
}

fn is_escaped_from_line(line: &[u8]) -> bool {
    let mut rest = line;
    let mut saw_gt = false;
    while let Some(next) = rest.strip_prefix(b">") {
        saw_gt = true;
        rest = next;
    }
    saw_gt && rest.starts_with(b"From ")
}

fn trim_trailing_blank_line(mut raw: Vec<u8>) -> Vec<u8> {
    while raw.ends_with(b"\r\n\r\n") {
        raw.truncate(raw.len() - 2);
    }
    while raw.ends_with(b"\n\n") {
        raw.pop();
    }
    raw
}

fn parse_rfc822_message(raw: Vec<u8>, maildir_seen: Option<bool>) -> Option<ParsedArchiveMessage> {
    if raw.iter().all(u8::is_ascii_whitespace) {
        return None;
    }
    let parser = MessageParser::default();
    let parsed = parser.parse(&raw);
    let (message_id, received_at, header_seen) = match parsed {
        Some(msg) => {
            let mid = msg
                .message_id()
                .map(normalize_message_id)
                .filter(|s| !s.is_empty());
            let ts = msg.date().map(mail_parser::DateTime::to_timestamp);
            let seen = detect_seen_from_headers(&msg);
            (mid, ts, seen)
        }
        None => (None, None, None),
    };
    let seen = maildir_seen.or(header_seen).unwrap_or(true);
    Some(ParsedArchiveMessage {
        raw,
        message_id,
        received_at,
        seen,
    })
}

fn detect_seen_from_headers(msg: &mail_parser::Message<'_>) -> Option<bool> {
    for header in msg.headers() {
        let name = header.name();
        if name.eq_ignore_ascii_case("status") {
            if let HeaderValue::Text(val) = header.value() {
                return Some(val.contains('R'));
            }
        } else if name.eq_ignore_ascii_case("x-mozilla-status")
            && let HeaderValue::Text(val) = header.value()
            && let Ok(bits) = u32::from_str_radix(val.trim(), 16)
        {
            // Thunderbird MSG_FLAG_READ = 0x0001.
            return Some((bits & 0x0001) != 0);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_single_eml_with_metadata() {
        let dir = tempfile::tempdir().expect("tempdir");
        let eml = dir.path().join("invoice.eml");
        fs::write(
            &eml,
            b"From: Alice <alice@example.com>\r\n\
              To: Bob <bob@example.com>\r\n\
              Subject: Invoice\r\n\
              Date: Mon, 02 Dec 2024 10:00:00 +0000\r\n\
              Message-ID: <INV-001@Example.COM>\r\n\
              Status: RO\r\n\
              \r\n\
              Hello Bob!\r\n",
        )
        .expect("write eml");

        let msgs = extract_messages_from_path(&eml).expect("extract eml");
        assert_eq!(msgs.len(), 1);
        assert_eq!(msgs[0].message_id.as_deref(), Some("inv-001@example.com"));
        assert!(msgs[0].received_at.is_some());
        assert!(msgs[0].seen);
    }

    #[test]
    fn splits_mbox_and_unescapes_from_lines() {
        let mbox = b"From alice@example.com Mon Dec  2 10:00:00 2024\n\
From: alice@example.com\n\
Subject: First\n\
Message-ID: <m1@example.com>\n\
\n\
Hello!\n\
>From the desk of Alice\n\
>>From nested quote\n\
\n\
From bob@example.com Tue Dec  3 11:00:00 2024\n\
From: bob@example.com\n\
Subject: Second\n\
Message-ID: <m2@example.com>\n\
X-Mozilla-Status: 0000\n\
\n\
Second body\n";

        let chunks = split_mbox(mbox);
        assert_eq!(chunks.len(), 2);
        let first_text = String::from_utf8_lossy(&chunks[0]);
        assert!(first_text.contains("From the desk of Alice"));
        assert!(first_text.contains(">From nested quote"));

        let parsed = parse_rfc822_message(chunks[1].clone(), None).expect("parse second chunk");
        assert_eq!(parsed.message_id.as_deref(), Some("m2@example.com"));
        assert!(!parsed.seen, "X-Mozilla-Status: 0000 means unread");
    }

    #[test]
    fn strips_apple_mail_emlx_envelope_and_plist() {
        let rfc822 =
            b"From: a@example.com\nSubject: Apple\nMessage-ID: <apple-1@example.com>\n\nHi\n";
        let mut emlx = format!("{}\n", rfc822.len()).into_bytes();
        emlx.extend_from_slice(rfc822);
        emlx.extend_from_slice(b"<?xml version=\"1.0\"?><plist><dict/></plist>");

        let stripped = strip_emlx_envelope(&emlx);
        assert_eq!(stripped, rfc822);
    }

    #[test]
    fn walks_apple_mail_bundle_thunderbird_sbd_and_maildir() {
        let dir = tempfile::tempdir().expect("tempdir");

        // Apple Mail .mbox bundle with Messages/*.emlx + Info.plist
        let apple_msgs = dir.path().join("Archive.mbox").join("Messages");
        fs::create_dir_all(&apple_msgs).expect("create apple dir");
        fs::write(
            dir.path().join("Archive.mbox").join("Info.plist"),
            b"<plist/>",
        )
        .expect("write plist");
        let raw_apple = b"From: a@example.com\nSubject: Apple\nMessage-ID: <a1@ex.com>\n\nBody\n";
        let mut emlx = format!("{}\n", raw_apple.len()).into_bytes();
        emlx.extend_from_slice(raw_apple);
        emlx.extend_from_slice(b"<plist/>");
        fs::write(apple_msgs.join("101.emlx"), emlx).expect("write emlx");

        // Thunderbird .sbd folder with extensionless mbox + .msf index
        let tb = dir.path().join("Inbox.sbd");
        fs::create_dir_all(&tb).expect("create tb dir");
        fs::write(tb.join("Projects.msf"), b"// mork index").expect("write msf");
        fs::write(
            tb.join("Projects"),
            b"From x@ex.com Mon Dec  2 10:00:00 2024\nFrom: x@ex.com\nSubject: TB\nMessage-ID: <tb1@ex.com>\n\nHi\n",
        )
        .expect("write tb mbox");

        // Maildir cur/ with unread filename
        let maildir_cur = dir.path().join("Maildir").join("cur");
        fs::create_dir_all(&maildir_cur).expect("create maildir");
        fs::write(
            maildir_cur.join("1700000000.M1P1.host:2,"),
            b"From: m@ex.com\nSubject: MD\nMessage-ID: <md1@ex.com>\n\nUnread\n",
        )
        .expect("write maildir msg");

        let extracted = extract_messages_from_path(dir.path()).expect("extract tree");
        assert_eq!(extracted.len(), 3);
        let ids: Vec<_> = extracted
            .iter()
            .filter_map(|m| m.message_id.as_deref())
            .collect();
        assert!(ids.contains(&"a1@ex.com"));
        assert!(ids.contains(&"tb1@ex.com"));
        assert!(ids.contains(&"md1@ex.com"));
        let md = extracted
            .iter()
            .find(|m| m.message_id.as_deref() == Some("md1@ex.com"))
            .expect("find maildir msg");
        assert!(!md.seen);
    }
}
