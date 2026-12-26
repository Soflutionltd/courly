//! Loose messages and mail folders on disk: `.eml`, Apple Mail (`.emlx`,
//! `.mbox` bundles), mbox, Thunderbird (`.sbd` trees), Maildir and
//! Maildir++.

mod mbox;
mod names;

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::Read as _;
use std::path::{Path, PathBuf};

use crate::folder_names::role_of;
use crate::rfc822::{headers, with_crlf};
use crate::{MailSource, Octets, SourceFolder, SourceMessage, stamp};

/// Folders within folders followed at most.
const MAX_DEPTH: usize = 64;
/// Read from a file to tell what it is.
const SNIFFED: u64 = 2048;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Message,
    AppleMessage,
    Mbox,
}

struct Unit {
    path: PathBuf,
    kind: Kind,
    len: u64,
    modified: Option<std::time::SystemTime>,
}

/// Where one message is: a unit, and the part of it when it is an mbox.
#[derive(Clone, Copy)]
struct Place {
    unit: usize,
    span: Option<mbox::Span>,
}

#[derive(Default)]
struct Folder {
    units: Vec<Unit>,
    /// Every message's place, in id order; filled at the first use.
    places: Option<Vec<Place>>,
}

pub struct MailFiles {
    folders: BTreeMap<Vec<String>, Folder>,
}

fn key(path: &[String]) -> String {
    path.join("\u{1f}")
}

impl MailFiles {
    /// List the mail at `path`, one file or a folder of them.
    ///
    /// # Errors
    ///
    /// The path cannot be read.
    pub fn open(path: &Path) -> Result<Self, String> {
        let mut files = Self {
            folders: BTreeMap::new(),
        };
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let about = fs::metadata(path).map_err(|e| format!("read {}: {e}", path.display()))?;
        if about.is_dir() {
            let bundle = names::stem(&name, &["mbox"]);
            let start: Vec<String> = bundle.map(str::to_owned).into_iter().collect();
            files.walk(path, &start, 0)?;
        } else {
            files.add(path, &name, &[], &about)?;
        }
        Ok(files)
    }

    fn walk(&mut self, dir: &Path, at: &[String], depth: usize) -> Result<(), String> {
        if depth > MAX_DEPTH {
            return Ok(());
        }
        let failed = |e: std::io::Error| format!("read {}: {e}", dir.display());
        let mut entries = fs::read_dir(dir)
            .map_err(failed)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(failed)?;
        entries.sort_by_key(fs::DirEntry::file_name);
        for entry in entries {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            // A link could lead back up, so none is followed.
            let kind = entry.file_type().map_err(failed)?;
            if kind.is_dir() {
                if let Some(inner) = names::inside(&path, &name, at) {
                    self.walk(&path, &inner, depth + 1)?;
                }
            } else if kind.is_file() && !name.starts_with('.') {
                let about = entry.metadata().map_err(failed)?;
                self.add(&path, &name, at, &about)?;
            }
        }
        Ok(())
    }

    /// Take the file in, when it holds mail, as part of the folder `at` or,
    /// for an mbox, of the folder it is itself.
    fn add(
        &mut self,
        path: &Path,
        name: &str,
        at: &[String],
        about: &fs::Metadata,
    ) -> Result<(), String> {
        if about.len() == 0 || names::is_index(name) {
            return Ok(());
        }
        let extension = path
            .extension()
            .map(|extension| extension.to_string_lossy().to_ascii_lowercase());
        let kind = match extension.as_deref() {
            Some("eml") => Some(Kind::Message),
            Some("emlx") => Some(Kind::AppleMessage),
            Some("mbox" | "mbx") => Some(Kind::Mbox),
            other => {
                let start = sniff(path)?;
                if mbox::is_separator(start.split_inclusive(|b| *b == b'\n').next().unwrap_or(&[]))
                {
                    Some(Kind::Mbox)
                } else if (other.is_none() || names::in_maildir(path)) && has_mail_headers(&start) {
                    Some(Kind::Message)
                } else {
                    None
                }
            }
        };
        let Some(kind) = kind else {
            return Ok(());
        };
        let mut folder = at.to_vec();
        // The mbox inside an Apple Mail bundle is just called "mbox".
        if kind == Kind::Mbox && !(name == "mbox" && !at.is_empty()) {
            folder.push(
                names::stem(name, &["mbox", "mbx"])
                    .unwrap_or(name)
                    .to_owned(),
            );
        }
        self.folders.entry(folder).or_default().units.push(Unit {
            path: path.to_owned(),
            kind,
            len: about.len(),
            modified: about.modified().ok(),
        });
        Ok(())
    }

    fn folder(&mut self, wanted: &str) -> Result<&mut Folder, String> {
        let folder = self
            .folders
            .iter_mut()
            .find(|(path, _)| key(path) == wanted)
            .map(|(_, folder)| folder)
            .ok_or_else(|| "a mail folder is no longer in the files".to_owned())?;
        if folder.places.is_none() {
            let mut places = Vec::new();
            for (unit, file) in folder.units.iter().enumerate() {
                if file.kind == Kind::Mbox {
                    let spans = mbox::spans(&file.path)
                        .map_err(|e| format!("read {}: {e}", file.path.display()))?;
                    places.extend(spans.into_iter().map(|span| Place {
                        unit,
                        span: Some(span),
                    }));
                } else {
                    places.push(Place { unit, span: None });
                }
            }
            folder.places = Some(places);
        }
        Ok(folder)
    }
}

fn sniff(path: &Path) -> Result<Vec<u8>, String> {
    let mut start = Vec::new();
    File::open(path)
        .and_then(|file| file.take(SNIFFED).read_to_end(&mut start))
        .map_err(|e| format!("read {}: {e}", path.display()))?;
    Ok(start)
}

fn has_mail_headers(start: &[u8]) -> bool {
    const NAMES: [&[u8]; 6] = [
        b"from:",
        b"subject:",
        b"date:",
        b"message-id:",
        b"return-path:",
        b"received:",
    ];
    start.split(|b| *b == b'\n').take(20).any(|line| {
        NAMES
            .iter()
            .any(|name| line.len() >= name.len() && line[..name.len()].eq_ignore_ascii_case(name))
    })
}

/// One message as its file has it, and whether the file says it was read.
fn load(unit: &Unit, place: Place) -> std::io::Result<(Vec<u8>, Option<bool>)> {
    if let Some(span) = place.span {
        return Ok((mbox::read(&unit.path, span)?, None));
    }
    let bytes = fs::read(&unit.path)?;
    Ok(match unit.kind {
        Kind::AppleMessage => names::open_emlx(bytes),
        _ => (bytes, names::maildir_seen(&unit.path)),
    })
}

fn is_blank(raw: &[u8]) -> bool {
    raw.iter().all(u8::is_ascii_whitespace)
}

impl MailSource for MailFiles {
    fn folders(&mut self) -> Result<Vec<SourceFolder>, String> {
        Ok(self
            .folders
            .iter()
            .map(|(path, folder)| {
                let mut hasher = blake3::Hasher::new();
                for unit in &folder.units {
                    hasher.update(unit.path.to_string_lossy().as_bytes());
                    hasher.update(&unit.len.to_le_bytes());
                    let modified = unit
                        .modified
                        .and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok())
                        .unwrap_or_default();
                    hasher.update(&modified.as_nanos().to_le_bytes());
                }
                // Loose messages with no folder of their own.
                let shown = if path.is_empty() {
                    vec!["INBOX".to_owned()]
                } else {
                    path.clone()
                };
                SourceFolder {
                    key: key(path),
                    role: role_of(&shown),
                    path: shown,
                    stamp: stamp(&hasher),
                }
            })
            .collect())
    }

    fn scan(&mut self, key: &str) -> Result<Vec<SourceMessage>, String> {
        let folder = self.folder(key)?;
        let places = folder.places.as_deref().unwrap_or_default();
        let mut messages = Vec::with_capacity(places.len());
        for (place, id) in places.iter().zip(1u32..) {
            // One that cannot be read now is listed all the same: reading
            // it again to file it says why, and counts it.
            let (raw, noted) = load(&folder.units[place.unit], *place).unwrap_or_default();
            let listed = !raw.is_empty();
            if listed && is_blank(&raw) {
                continue;
            }
            let raw = with_crlf(raw);
            let found = headers(&raw);
            messages.push(SourceMessage {
                id,
                received_at: found.date,
                seen: noted.or(found.seen).unwrap_or(true),
                size: raw.len() as u64,
                message_id: found.message_id,
                labels: Vec::new(),
            });
        }
        Ok(messages)
    }

    fn read(&mut self, key: &str, id: u32) -> Result<Octets, String> {
        let folder = self.folder(key)?;
        let place = usize::try_from(id)
            .ok()
            .and_then(|id| id.checked_sub(1))
            .and_then(|at| folder.places.as_deref()?.get(at).copied());
        let Some(place) = place else {
            return Ok(Octets::Gone);
        };
        Ok(match load(&folder.units[place.unit], place) {
            Ok((raw, _)) if is_blank(&raw) => Octets::Unreadable("the message is empty".into()),
            Ok((raw, _)) => Octets::Message(with_crlf(raw)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Octets::Gone,
            Err(error) => Octets::Unreadable(error.to_string()),
        })
    }
}

#[cfg(test)]
mod tests;
