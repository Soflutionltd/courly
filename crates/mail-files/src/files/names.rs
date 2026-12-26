//! What the names of files and directories mean to the mail programs that
//! chose them.

use std::path::Path;

/// `name` without its extension, when it is one of `extensions`.
pub(super) fn stem<'a>(name: &'a str, extensions: &[&str]) -> Option<&'a str> {
    let (stem, extension) = name.rsplit_once('.')?;
    (!stem.is_empty() && extensions.iter().any(|e| extension.eq_ignore_ascii_case(e)))
        .then_some(stem)
}

/// The mail folder the directory `name`, found in the mail folder `at`,
/// stands for: a folder of its own, the same one for a directory that is
/// only how a program arranges its files, `None` for one without mail.
pub(super) fn inside(path: &Path, name: &str, at: &[String]) -> Option<Vec<String>> {
    let mut folder = at.to_vec();
    if let Some(hidden) = name.strip_prefix('.') {
        // Maildir++ keeps "Clients/2024" in ".Clients.2024".
        if !path.join("cur").is_dir() {
            return None;
        }
        folder.extend(
            hidden
                .split('.')
                .filter(|part| !part.is_empty())
                .map(from_utf7),
        );
        return Some(folder);
    }
    if matches!(name, "tmp" | "Attachments") {
        return None;
    }
    let arranges = matches!(name, "cur" | "new" | "Messages" | "Data")
        || (!at.is_empty() && name.len() == 1 && name.bytes().all(|b| b.is_ascii_digit()))
        || is_uuid(name);
    if !arranges {
        folder.push(stem(name, &["mbox", "sbd"]).unwrap_or(name).to_owned());
    }
    Some(folder)
}

fn is_uuid(name: &str) -> bool {
    name.len() == 36
        && name.bytes().enumerate().all(|(at, byte)| match at {
            8 | 13 | 18 | 23 => byte == b'-',
            _ => byte.is_ascii_hexdigit(),
        })
}

/// A mail program's own index or settings, not mail.
pub(super) fn is_index(name: &str) -> bool {
    const NAMES: [&str; 3] = ["table_of_contents", "content_index", "mbox.skindex"];
    const EXTENSIONS: [&str; 10] = [
        "msf",
        "plist",
        "sqlite",
        "sqlite-wal",
        "sqlite-shm",
        "json",
        "dat",
        "wdseml",
        "isvalid",
        "html",
    ];
    let lower = name.to_ascii_lowercase();
    NAMES.contains(&lower.as_str())
        || lower.ends_with(".partial.emlx")
        || lower
            .rsplit_once('.')
            .is_some_and(|(_, extension)| EXTENSIONS.contains(&extension))
}

pub(super) fn in_maildir(path: &Path) -> bool {
    parent_name(path).is_some_and(|name| name == "cur" || name == "new")
}

fn parent_name(path: &Path) -> Option<&str> {
    path.parent()?.file_name()?.to_str()
}

/// Whether a Maildir message was read: `S` among the flags its name ends
/// with, never in `new`. `None` for a file that is not in a Maildir.
pub(super) fn maildir_seen(path: &Path) -> Option<bool> {
    let folder = parent_name(path)?;
    if folder == "new" {
        return Some(false);
    }
    let name = path.file_name()?.to_str()?;
    let flags = name.rsplit_once(":2,").or_else(|| name.rsplit_once(";2,"));
    match flags {
        Some((_, flags)) => Some(flags.contains('S')),
        None => (folder == "cur").then_some(false),
    }
}

/// The message in an Apple Mail `.emlx` (its length on a line, the message,
/// then a property list) and whether it was read.
pub(super) fn open_emlx(bytes: Vec<u8>) -> (Vec<u8>, Option<bool>) {
    let message = bytes.iter().position(|b| *b == b'\n').and_then(|line| {
        let len: usize = std::str::from_utf8(&bytes[..line])
            .ok()?
            .trim()
            .parse()
            .ok()?;
        let start = line + 1;
        Some(start..start.saturating_add(len).min(bytes.len()))
    });
    let Some(range) = message else {
        return (bytes, None);
    };
    let flags = || {
        let list = std::str::from_utf8(&bytes[range.end..]).ok()?;
        let after = list.split_once("<key>flags</key>")?.1;
        let value = after.split_once("<integer>")?.1.split_once('<')?.0;
        value.trim().parse::<u64>().ok()
    };
    let seen = flags().map(|flags| flags & 1 != 0);
    (bytes[range].to_vec(), seen)
}

/// A Maildir++ folder name, in IMAP's modified UTF-7.
fn from_utf7(name: &str) -> String {
    use base64::Engine as _;
    use base64::engine::{GeneralPurpose, GeneralPurposeConfig};
    const ENGINE: GeneralPurpose = GeneralPurpose::new(
        &base64::alphabet::IMAP_MUTF7,
        GeneralPurposeConfig::new()
            .with_decode_padding_mode(base64::engine::DecodePaddingMode::Indifferent)
            .with_decode_allow_trailing_bits(true),
    );
    let mut out = String::new();
    let mut rest = name;
    while let Some((plain, after)) = rest.split_once('&') {
        out.push_str(plain);
        let Some((coded, left)) = after.split_once('-') else {
            return name.to_owned();
        };
        if coded.is_empty() {
            out.push('&');
        } else {
            let Ok(bytes) = ENGINE.decode(coded) else {
                return name.to_owned();
            };
            let units: Vec<u16> = bytes
                .as_chunks::<2>()
                .0
                .iter()
                .map(|pair| u16::from_be_bytes(*pair))
                .collect();
            out.push_str(&String::from_utf16_lossy(&units));
        }
        rest = left;
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maildir_names_decode() {
        assert_eq!(from_utf7("Envoy&AOk-s"), "Envoy\u{e9}s");
        assert_eq!(from_utf7("R&-D"), "R&D");
        assert_eq!(from_utf7("a&b"), "a&b");
    }

    #[test]
    fn an_apple_message_loses_its_envelope_and_keeps_its_read_state() {
        let wrap = |flags: &str| {
            format!(
                "5\nabcd\n<plist><dict><key>flags</key><integer>{flags}</integer></dict></plist>"
            )
            .into_bytes()
        };
        assert_eq!(
            open_emlx(wrap("8590195713")),
            (b"abcd\n".to_vec(), Some(true))
        );
        assert_eq!(open_emlx(wrap("8590195712")).1, Some(false));
        assert_eq!(
            open_emlx(b"From: a\n".to_vec()),
            (b"From: a\n".to_vec(), None)
        );
    }
}
