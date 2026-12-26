//! Courly's own backup archives: a zip with one `.eml` per message, every
//! entry encrypted with AES-256, and a [`Manifest`] saying what the message
//! files do not: each one's folder, arrival date, read state and labels.
//!
//! A restore point is a full archive and the incremental ones made after
//! it, up to the next full one. Together they hold every message the
//! mailbox had at the full backup or received since.
//!
//! Archives made before the manifest existed still open: the entry's name
//! gives the folder, the message's own header the date, and it counts as
//! read.

use std::collections::HashMap;
use std::fs::File;
use std::io::{BufReader, Read as _};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use zip::ZipArchive;
use zip::result::ZipError;

use crate::folder_names::role_of;
use crate::rfc822::{headers, with_crlf};
use crate::{MailSource, Octets, Role, SourceFolder, SourceMessage, stamp};

/// The manifest's name in the archive.
pub const MANIFEST: &str = "courly-backup.json";
const MANIFEST_VERSION: u32 = 1;
/// A manifest is read at most this large: ten million messages' worth.
const MAX_MANIFEST: u64 = 2 << 30;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestFolder {
    pub path: Vec<String>,
    pub role: Option<Role>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestMessage {
    /// The message's entry in the archive.
    pub entry: String,
    /// Its folder, by its place in the manifest's list.
    pub folder: usize,
    /// Unix seconds.
    pub received_at: Option<i64>,
    pub seen: bool,
    pub message_id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub labels: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    pub version: u32,
    pub folders: Vec<ManifestFolder>,
    pub messages: Vec<ManifestMessage>,
}

impl Default for Manifest {
    fn default() -> Self {
        Self {
            version: MANIFEST_VERSION,
            folders: Vec::new(),
            messages: Vec::new(),
        }
    }
}

/// Why archives do not open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpenError {
    WrongPassword,
    /// Missing, damaged, or not one of Courly's.
    Unreadable(String),
}

impl std::fmt::Display for OpenError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::WrongPassword => write!(f, "the password does not open the archive"),
            Self::Unreadable(detail) => write!(f, "{detail}"),
        }
    }
}

/// A full backup and the incremental ones that follow it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestorePoint {
    /// The folder the archives are in, named after the account.
    pub label: String,
    /// Oldest first.
    pub archives: Vec<PathBuf>,
    /// When the first archive and the last one were made, local time, as
    /// `YYYY-MM-DD HH:MM`.
    pub from: String,
    pub to: String,
    /// `false` when the full backup these ones follow is not there.
    pub complete: bool,
    pub bytes: u64,
}

/// When an archive was made and whether it is a full one, from its name:
/// `YYYY-MM-DD-HHMMSS-full.zip` or `-incremental.zip`.
fn parse_name(name: &str) -> Option<(String, bool)> {
    let name = name.strip_suffix(".zip")?;
    let (at, full) = name
        .strip_suffix("-full")
        .map(|at| (at, true))
        .or_else(|| name.strip_suffix("-incremental").map(|at| (at, false)))?;
    let shaped = at.len() == 17
        && at.bytes().enumerate().all(|(i, byte)| match i {
            4 | 7 | 10 => byte == b'-',
            _ => byte.is_ascii_digit(),
        });
    shaped.then(|| {
        (
            format!("{} {}:{}", &at[..10], &at[11..13], &at[13..15]),
            full,
        )
    })
}

/// The restore points in `dir` and in each folder right under it, newest
/// first.
///
/// # Errors
///
/// `dir` cannot be read.
pub fn restore_points(dir: &Path) -> Result<Vec<RestorePoint>, String> {
    let mut points = points_in(dir)?;
    let entries = std::fs::read_dir(dir).map_err(|e| format!("read {}: {e}", dir.display()))?;
    for entry in entries.flatten() {
        if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            points.extend(points_in(&entry.path()).unwrap_or_default());
        }
    }
    points.sort_by(|a, b| b.to.cmp(&a.to).then_with(|| a.label.cmp(&b.label)));
    Ok(points)
}

fn points_in(dir: &Path) -> Result<Vec<RestorePoint>, String> {
    let entries = std::fs::read_dir(dir).map_err(|e| format!("read {}: {e}", dir.display()))?;
    let mut archives: Vec<(PathBuf, String, bool, u64)> = entries
        .flatten()
        .filter_map(|entry| {
            let (at, full) = parse_name(entry.file_name().to_str()?)?;
            let about = entry.metadata().ok().filter(std::fs::Metadata::is_file)?;
            Some((entry.path(), at, full, about.len()))
        })
        .collect();
    archives.sort();
    let label = dir
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut points: Vec<RestorePoint> = Vec::new();
    for (path, at, full, bytes) in archives {
        match points.last_mut() {
            Some(point) if !full => {
                point.archives.push(path);
                point.to = at;
                point.bytes += bytes;
            }
            _ => points.push(RestorePoint {
                label: label.clone(),
                archives: vec![path],
                from: at.clone(),
                to: at,
                complete: full,
                bytes,
            }),
        }
    }
    Ok(points)
}

struct Opened {
    path: PathBuf,
    zip: ZipArchive<BufReader<File>>,
    len: u64,
}

fn entry_error(path: &Path, error: ZipError) -> OpenError {
    match error {
        ZipError::InvalidPassword => OpenError::WrongPassword,
        error => OpenError::Unreadable(format!("{}: {error}", path.display())),
    }
}

impl Opened {
    fn open(path: &Path, password: &str) -> Result<Self, OpenError> {
        let failed = |e: std::io::Error| OpenError::Unreadable(format!("{}: {e}", path.display()));
        let file = File::open(path).map_err(failed)?;
        let len = file.metadata().map_err(failed)?.len();
        let mut zip = ZipArchive::new(BufReader::new(file)).map_err(|e| entry_error(path, e))?;
        // The password is only checked for certain by reading an entry to
        // its end, so the smallest one is.
        let mut smallest: Option<(usize, u64)> = None;
        for index in 0..zip.len() {
            let size = zip
                .by_index_raw(index)
                .map_err(|e| entry_error(path, e))?
                .size();
            if smallest.is_none_or(|(_, least)| size < least) {
                smallest = Some((index, size));
            }
        }
        let mut opened = Self {
            path: path.to_owned(),
            zip,
            len,
        };
        if let Some((index, _)) = smallest {
            let mut entry = opened
                .zip
                .by_index_decrypt(index, password.as_bytes())
                .map_err(|e| entry_error(path, e))?;
            std::io::copy(&mut entry, &mut std::io::sink())
                .map_err(|_| OpenError::WrongPassword)?;
        }
        Ok(opened)
    }

    fn read(&mut self, index: usize, password: &str) -> Result<Vec<u8>, String> {
        let mut entry = self
            .zip
            .by_index_decrypt(index, password.as_bytes())
            .map_err(|error| error.to_string())?;
        let mut bytes = Vec::new();
        entry
            .read_to_end(&mut bytes)
            .map_err(|error| error.to_string())?;
        Ok(bytes)
    }

    fn manifest(&mut self, password: &str) -> Result<Option<Manifest>, OpenError> {
        let Some(index) = self.zip.index_for_name(MANIFEST) else {
            return Ok(None);
        };
        let failed = |detail: String| {
            OpenError::Unreadable(format!(
                "{}: its list of messages: {detail}",
                self.path.display()
            ))
        };
        let size = self
            .zip
            .by_index_raw(index)
            .map_err(|e| failed(e.to_string()))?
            .size();
        if size > MAX_MANIFEST {
            return Err(failed("too large".into()));
        }
        let bytes = self.read(index, password).map_err(|detail| {
            OpenError::Unreadable(format!(
                "{}: its list of messages: {detail}",
                self.path.display()
            ))
        })?;
        serde_json::from_slice(&bytes).map(Some).map_err(|error| {
            OpenError::Unreadable(format!(
                "{}: its list of messages: {error}",
                self.path.display()
            ))
        })
    }

    /// Every message entry: its index and name.
    fn messages(&self) -> Vec<(usize, String)> {
        (0..self.zip.len())
            .filter_map(|index| {
                let name = self.zip.name_for_index(index)?.ok()?.into_owned();
                name.ends_with(".eml").then_some((index, name))
            })
            .collect()
    }
}

/// One message of the archives.
struct Entry {
    archive: usize,
    index: usize,
    /// What the manifest says; `None` for an archive that has none.
    known: Option<SourceMessage>,
}

struct Folder {
    path: Vec<String>,
    role: Option<Role>,
    entries: Vec<Entry>,
}

/// The mailbox a restore point holds.
pub struct BackupArchives {
    archives: Vec<Opened>,
    password: String,
    folders: Vec<Folder>,
    stamp: u32,
}

impl BackupArchives {
    /// Open `archives`, oldest first.
    ///
    /// # Errors
    ///
    /// One of them cannot be read or the password is not theirs.
    pub fn open(archives: &[PathBuf], password: &str) -> Result<Self, OpenError> {
        let mut opened = Vec::with_capacity(archives.len());
        let mut hasher = blake3::Hasher::new();
        for path in archives {
            let archive = Opened::open(path, password)?;
            hasher.update(path.file_name().unwrap_or_default().as_encoded_bytes());
            hasher.update(&archive.len.to_le_bytes());
            opened.push(archive);
        }
        let mut source = Self {
            archives: opened,
            password: password.to_owned(),
            folders: Vec::new(),
            stamp: stamp(&hasher),
        };
        for archive in 0..source.archives.len() {
            source.list(archive)?;
        }
        source.keep_last_places();
        Ok(source)
    }

    fn folder(&mut self, path: Vec<String>, role: Option<Role>) -> &mut Folder {
        let at = self
            .folders
            .iter()
            .position(|folder| folder.path == path)
            .unwrap_or_else(|| {
                self.folders.push(Folder {
                    path,
                    role,
                    entries: Vec::new(),
                });
                self.folders.len() - 1
            });
        &mut self.folders[at]
    }

    fn list(&mut self, archive: usize) -> Result<(), OpenError> {
        let password = self.password.clone();
        let opened = &mut self.archives[archive];
        let manifest = opened.manifest(&password)?;
        let entries = opened.messages();
        let mut sizes = HashMap::new();
        for (index, _) in &entries {
            let path = opened.path.clone();
            let entry = opened
                .zip
                .by_index_raw(*index)
                .map_err(|e| entry_error(&path, e))?;
            sizes.insert(*index, entry.size());
        }
        let mut known: HashMap<String, ManifestMessage> = HashMap::new();
        let mut folders = Vec::new();
        if let Some(manifest) = manifest {
            folders = manifest.folders;
            known.extend(manifest.messages.into_iter().map(|m| (m.entry.clone(), m)));
        }
        for (index, name) in entries {
            let noted = known.remove(&name);
            let place = noted
                .as_ref()
                .and_then(|message| folders.get(message.folder))
                .map(|folder| (folder.path.clone(), folder.role));
            let (path, role) = place.unwrap_or_else(|| {
                let mut path: Vec<String> = name.split('/').map(str::to_owned).collect();
                path.pop();
                let role = role_of(&path);
                (path, role)
            });
            let known = noted.map(|message| SourceMessage {
                id: 0,
                received_at: message.received_at,
                seen: message.seen,
                size: sizes.get(&index).copied().unwrap_or_default(),
                message_id: message.message_id,
                labels: message.labels,
            });
            self.folder(path, role).entries.push(Entry {
                archive,
                index,
                known,
            });
        }
        Ok(())
    }

    /// A message moved between two backups is in both, at its old place and
    /// at its new one: keep the last.
    fn keep_last_places(&mut self) {
        let mut last: HashMap<(String, u64), usize> = HashMap::new();
        let id = |entry: &Entry| {
            let known = entry.known.as_ref()?;
            Some((known.message_id.clone()?, known.size))
        };
        for entry in self.folders.iter().flat_map(|folder| &folder.entries) {
            if let Some(id) = id(entry) {
                let archive = last.entry(id).or_default();
                *archive = entry.archive.max(*archive);
            }
        }
        for folder in &mut self.folders {
            folder.entries.retain(|entry| {
                id(entry).is_none_or(|id| last.get(&id).is_none_or(|kept| *kept == entry.archive))
            });
        }
    }

    fn named(&self, key: &str) -> Result<usize, String> {
        key.parse::<usize>()
            .ok()
            .filter(|at| *at < self.folders.len())
            .ok_or_else(|| "a folder is no longer in the archives".to_owned())
    }

    /// How many messages the restore point holds.
    #[must_use]
    pub fn messages(&self) -> u64 {
        self.folders
            .iter()
            .map(|folder| folder.entries.len() as u64)
            .sum()
    }
}

impl MailSource for BackupArchives {
    fn folders(&mut self) -> Result<Vec<SourceFolder>, String> {
        Ok(self
            .folders
            .iter()
            .enumerate()
            .map(|(at, folder)| SourceFolder {
                key: at.to_string(),
                path: folder.path.clone(),
                role: folder.role,
                stamp: self.stamp,
            })
            .collect())
    }

    fn scan(&mut self, key: &str) -> Result<Vec<SourceMessage>, String> {
        let at = self.named(key)?;
        let mut messages = Vec::new();
        for (entry, id) in self.folders[at].entries.iter().zip(1u32..) {
            messages.push(match &entry.known {
                Some(known) => SourceMessage {
                    id,
                    ..known.clone()
                },
                None => {
                    let raw = self.archives[entry.archive]
                        .read(entry.index, &self.password)
                        .map(with_crlf)
                        .unwrap_or_default();
                    let found = headers(&raw);
                    SourceMessage {
                        id,
                        received_at: found.date,
                        seen: true,
                        size: raw.len() as u64,
                        message_id: found.message_id,
                        labels: Vec::new(),
                    }
                }
            });
        }
        Ok(messages)
    }

    fn read(&mut self, key: &str, id: u32) -> Result<Octets, String> {
        let at = self.named(key)?;
        let entry = usize::try_from(id)
            .ok()
            .and_then(|id| id.checked_sub(1))
            .and_then(|index| self.folders[at].entries.get(index));
        let Some(entry) = entry else {
            return Ok(Octets::Gone);
        };
        Ok(
            match self.archives[entry.archive].read(entry.index, &self.password) {
                Ok(raw) => Octets::Message(with_crlf(raw)),
                Err(error) => Octets::Unreadable(error),
            },
        )
    }
}

/// What a check of archives found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Checked {
    /// Messages read to their end and found intact.
    pub intact: u64,
    /// Messages damaged, or listed and not there.
    pub damaged: u64,
}

/// Read every message of `archives` to its end: the zip's own checksums and
/// the encryption's seal say whether each is as it was written. `progress`
/// gets the messages read so far and their total, and stops the check by
/// returning `false`.
///
/// # Errors
///
/// One of the archives does not open at all.
pub fn check(
    archives: &[PathBuf],
    password: &str,
    progress: &mut dyn FnMut(u64, u64) -> bool,
) -> Result<Checked, OpenError> {
    let mut opened = Vec::with_capacity(archives.len());
    let mut total = 0u64;
    let mut checked = Checked::default();
    for path in archives {
        let mut archive = Opened::open(path, password)?;
        let entries = archive.messages();
        if let Some(manifest) = archive.manifest(password)? {
            let there: std::collections::HashSet<&str> =
                entries.iter().map(|(_, name)| name.as_str()).collect();
            let missing = manifest
                .messages
                .iter()
                .filter(|message| !there.contains(message.entry.as_str()))
                .count();
            checked.damaged += missing as u64;
        }
        total += entries.len() as u64;
        opened.push((archive, entries));
    }
    let mut done = 0u64;
    for (mut archive, entries) in opened {
        for (index, _) in entries {
            let intact = archive
                .zip
                .by_index_decrypt(index, password.as_bytes())
                .is_ok_and(|mut entry| std::io::copy(&mut entry, &mut std::io::sink()).is_ok());
            if intact {
                checked.intact += 1;
            } else {
                checked.damaged += 1;
            }
            done += 1;
            if !progress(done, total) {
                return Ok(checked);
            }
        }
    }
    Ok(checked)
}

#[cfg(test)]
mod tests {
    use std::io::Write as _;

    use zip::write::SimpleFileOptions;
    use zip::{AesMode, ZipWriter};

    use super::*;

    fn archive(path: &Path, entries: &[(&str, &str)], manifest: Option<&Manifest>) {
        std::fs::create_dir_all(path.parent().expect("parent")).expect("folder");
        let mut zip = ZipWriter::new(File::create(path).expect("create"));
        let options = || SimpleFileOptions::default().with_aes_encryption(AesMode::Aes256, "pw");
        let list = manifest.map(|manifest| serde_json::to_string(manifest).expect("manifest"));
        let list = list.as_deref().map(|list| (MANIFEST, list));
        for (name, text) in entries.iter().copied().chain(list) {
            zip.start_file(name, options()).expect("entry");
            zip.write_all(text.as_bytes()).expect("write");
        }
        zip.finish().expect("finish");
    }

    fn noted(entry: &str, folder: usize, id: &str) -> ManifestMessage {
        ManifestMessage {
            entry: entry.into(),
            folder,
            received_at: Some(1_700_000_000),
            seen: false,
            message_id: Some(id.into()),
            labels: Vec::new(),
        }
    }

    fn folder(name: &str, role: Option<Role>) -> ManifestFolder {
        ManifestFolder {
            path: name.split('/').map(str::to_owned).collect(),
            role,
        }
    }

    #[test]
    fn a_restore_point_holds_each_message_once_where_it_was_last() {
        let dir = tempfile::tempdir().expect("tempdir");
        let full = dir.path().join("2026-12-01-090000-full.zip");
        let next = dir.path().join("2026-12-02-090000-incremental.zip");
        archive(
            &full,
            &[("INBOX/1.eml", "one\r\n"), ("INBOX/2.eml", "two\r\n")],
            Some(&Manifest {
                folders: vec![folder("INBOX", Some(Role::Inbox))],
                messages: vec![
                    noted("INBOX/1.eml", 0, "<1@x>"),
                    noted("INBOX/2.eml", 0, "<2@x>"),
                ],
                ..Manifest::default()
            }),
        );
        archive(
            &next,
            &[("Clients/7.eml", "two\r\n")],
            Some(&Manifest {
                folders: vec![folder("Clients", None)],
                messages: vec![noted("Clients/7.eml", 0, "<2@x>")],
                ..Manifest::default()
            }),
        );
        let paths = [full, next];
        assert!(matches!(
            BackupArchives::open(&paths, "wrong"),
            Err(OpenError::WrongPassword)
        ));
        let mut source = BackupArchives::open(&paths, "pw").expect("open");
        assert_eq!(source.messages(), 2);
        let folders = source.folders().expect("folders");
        assert_eq!(folders[0].role, Some(Role::Inbox));
        let inbox = source.scan(&folders[0].key).expect("scan");
        assert_eq!(inbox.len(), 1);
        assert_eq!(inbox[0].message_id.as_deref(), Some("<1@x>"));
        assert_eq!(inbox[0].received_at, Some(1_700_000_000));
        assert!(!inbox[0].seen);
        assert_eq!(
            source.read(&folders[1].key, 1).expect("read"),
            Octets::Message(b"two\r\n".to_vec())
        );
    }

    #[test]
    fn an_archive_without_a_manifest_opens_from_its_names_and_headers() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("2026-12-01-090000-full.zip");
        let text = "Message-ID: <1@x>\r\nDate: Mon, 02 Dec 2024 10:00:00 +0000\r\n\r\nbody";
        archive(&path, &[("Clients/2026/5.eml", text)], None);
        let mut source = BackupArchives::open(&[path], "pw").expect("open");
        let folders = source.folders().expect("folders");
        assert_eq!(folders[0].path, ["Clients", "2026"]);
        let found = source.scan(&folders[0].key).expect("scan");
        assert_eq!(found[0].message_id.as_deref(), Some("<1@x>"));
        assert_eq!(found[0].received_at, Some(1_733_133_600));
        assert!(found[0].seen);
    }

    #[test]
    fn restore_points_group_each_full_backup_with_what_follows_it() {
        let dir = tempfile::tempdir().expect("tempdir");
        let account = dir.path().join("me@example.com");
        std::fs::create_dir_all(&account).expect("folder");
        for name in [
            "2026-10-30-090000-incremental.zip",
            "2026-11-01-090000-full.zip",
            "2026-11-02-090000-incremental.zip",
            "2026-12-01-091500-full.zip",
            "2026-12-02-090000-incremental.zip.part",
            "holiday.zip",
        ] {
            std::fs::write(account.join(name), "x").expect("write");
        }
        let points = restore_points(dir.path()).expect("points");
        let shown: Vec<(&str, &str, usize, bool)> = points
            .iter()
            .map(|p| (p.from.as_str(), p.to.as_str(), p.archives.len(), p.complete))
            .collect();
        assert_eq!(
            shown,
            [
                ("2026-12-01 09:15", "2026-12-01 09:15", 1, true),
                ("2026-11-01 09:00", "2026-11-02 09:00", 2, true),
                ("2026-10-30 09:00", "2026-10-30 09:00", 1, false),
            ]
        );
        assert_eq!(points[0].label, "me@example.com");
        assert_eq!(restore_points(&account).expect("points").len(), 3);
    }

    #[test]
    fn a_check_counts_the_damaged_messages() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("2026-12-01-090000-full.zip");
        let text = "A body long enough to be damaged somewhere in its middle.";
        archive(
            &path,
            &[("INBOX/1.eml", text), ("INBOX/2.eml", text), ("s.eml", "s")],
            Some(&Manifest {
                folders: vec![folder("INBOX", None)],
                messages: vec![noted("INBOX/9.eml", 0, "<9@x>")],
                ..Manifest::default()
            }),
        );
        let paths = [path.clone()];
        let mut last = (0, 0);
        let mut progress = |done, total| {
            last = (done, total);
            true
        };
        let checked = check(&paths, "pw", &mut progress).expect("check");
        assert_eq!(
            checked,
            Checked {
                intact: 3,
                damaged: 1
            }
        );
        assert_eq!(last, (3, 3));

        let mut bytes = std::fs::read(&path).expect("read");
        // Past the local header, the salt and the password check.
        bytes[90] ^= 0xff;
        std::fs::write(&path, bytes).expect("write");
        let checked = check(&paths, "pw", &mut |_, _| true).expect("check");
        assert_eq!(
            checked,
            Checked {
                intact: 2,
                damaged: 2
            }
        );
    }
}
