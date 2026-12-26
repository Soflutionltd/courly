//! One backup archive: a zip whose every entry is encrypted with AES-256
//! (WinZip AE-2, a fresh random salt per entry), written on a blocking
//! thread fed through a channel so the IMAP reads never wait on the disk.
//!
//! The archive is written as `<name>.part` and renamed only once complete,
//! so a run cut short never leaves a truncated zip that looks finished.
//!
//! Entry names are `<folder>/<uid>.eml`. WinZip AES encrypts the contents,
//! not the names, so a name never carries a subject or an address. The last
//! entry is the manifest a restore reads: each message's folder, arrival
//! date, read state and labels.

use std::collections::HashSet;
use std::io::{BufWriter, Write as _};
use std::path::{Path, PathBuf};

use mail_files::archive::{MANIFEST, Manifest};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use zip::write::SimpleFileOptions;
use zip::{AesMode, CompressionMethod, DateTime, ZipWriter};

/// Messages queued between the IMAP reads and the disk.
const QUEUE: usize = 16;

/// What a finished archive holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Written {
    pub(crate) messages: u64,
    pub(crate) bytes: u64,
}

enum Entry {
    Message { name: String, raw: Vec<u8> },
    Manifest(Vec<u8>),
}

pub(crate) struct ArchiveWriter {
    tx: mpsc::Sender<Entry>,
    handle: JoinHandle<Result<u64, String>>,
    part: PathBuf,
    path: PathBuf,
}

impl ArchiveWriter {
    /// Start writing the archive that will end up at `path`.
    pub(crate) fn create(path: PathBuf, password: String, modified: DateTime) -> Self {
        let mut part = path.clone().into_os_string();
        part.push(".part");
        let part = PathBuf::from(part);
        let (tx, rx) = mpsc::channel(QUEUE);
        let target = part.clone();
        let handle = tokio::task::spawn_blocking(move || write(&target, &password, modified, rx));
        Self {
            tx,
            handle,
            part,
            path,
        }
    }

    /// Queue one message.
    pub(crate) async fn add(&self, name: String, raw: Vec<u8>) -> Result<(), String> {
        if self.tx.send(Entry::Message { name, raw }).await.is_ok() {
            return Ok(());
        }
        // The writer stopped: its own error says why.
        Err("the archive writer stopped".to_owned())
    }

    /// Close the archive with its `manifest`. With `keep_empty` false an archive holding no
    /// message is deleted and `None` comes back.
    pub(crate) async fn finish(
        self,
        keep_empty: bool,
        manifest: &Manifest,
    ) -> Result<Option<(PathBuf, Written)>, String> {
        let list = match serde_json::to_vec(manifest) {
            Ok(list) => list,
            Err(error) => {
                self.abandon().await;
                return Err(format!("list the messages: {error}"));
            }
        };
        // A writer that stopped says why below.
        let _ = self.tx.send(Entry::Manifest(list)).await;
        drop(self.tx);
        let outcome = self
            .handle
            .await
            .map_err(|error| format!("archive writer: {error}"))
            .and_then(|written| written);
        let messages = match outcome {
            Ok(messages) => messages,
            Err(error) => {
                remove_quietly(&self.part);
                return Err(error);
            }
        };
        if messages == 0 && !keep_empty {
            remove_quietly(&self.part);
            return Ok(None);
        }
        std::fs::rename(&self.part, &self.path)
            .map_err(|error| format!("rename {}: {error}", self.part.display()))?;
        let bytes = std::fs::metadata(&self.path)
            .map_err(|error| format!("read {}: {error}", self.path.display()))?
            .len();
        Ok(Some((self.path, Written { messages, bytes })))
    }

    /// Give up: stop the writer and delete what it wrote.
    pub(crate) async fn abandon(self) {
        drop(self.tx);
        let _ = self.handle.await;
        remove_quietly(&self.part);
    }
}

fn remove_quietly(path: &Path) {
    if let Err(error) = std::fs::remove_file(path)
        && error.kind() != std::io::ErrorKind::NotFound
    {
        tracing::warn!(path = %path.display(), %error, "remove unfinished backup archive");
    }
}

fn write(
    path: &Path,
    password: &str,
    modified: DateTime,
    mut rx: mpsc::Receiver<Entry>,
) -> Result<u64, String> {
    let file = std::fs::File::create(path)
        .map_err(|error| format!("create {}: {error}", path.display()))?;
    let mut zip = ZipWriter::new(BufWriter::new(file));
    let mut messages = 0u64;
    while let Some(entry) = rx.blocking_recv() {
        let (name, raw, counted) = match entry {
            Entry::Message { name, raw } => (name, raw, 1),
            Entry::Manifest(list) => (MANIFEST.to_owned(), list, 0),
        };
        let large = u64::try_from(raw.len()).unwrap_or(u64::MAX) >= u64::from(u32::MAX);
        let options = SimpleFileOptions::default()
            .compression_method(CompressionMethod::Deflated)
            .last_modified_time(modified)
            .large_file(large)
            .with_aes_encryption(AesMode::Aes256, password);
        zip.start_file(name.as_str(), options)
            .map_err(|error| format!("archive entry {name}: {error}"))?;
        zip.write_all(&raw)
            .map_err(|error| format!("archive entry {name}: {error}"))?;
        messages += counted;
    }
    let file = zip
        .finish()
        .map_err(|error| format!("close {}: {error}", path.display()))?
        .into_inner()
        .map_err(|error| format!("flush {}: {}", path.display(), error.error()))?;
    file.sync_all()
        .map_err(|error| format!("sync {}: {error}", path.display()))?;
    Ok(messages)
}

/// One path segment safe in a zip on every system: no separator, no `.` or
/// `..`, no character Windows refuses.
fn safe_segment(segment: &str) -> String {
    let cleaned: String = segment
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() || trimmed == "." || trimmed == ".." {
        "_".to_owned()
    } else {
        trimmed.to_owned()
    }
}

/// A file or folder name for the account's address.
pub(crate) fn safe_name(label: &str) -> String {
    safe_segment(label)
}

/// The folder part of each entry name: the folder's path segments joined
/// by `/`, made unique within one archive (two server folders can clean up
/// to the same name).
#[derive(Default)]
pub(crate) struct FolderNames {
    used: HashSet<String>,
}

impl FolderNames {
    pub(crate) fn name(&mut self, path: &[String]) -> String {
        let base = if path.is_empty() {
            "_".to_owned()
        } else {
            path.iter()
                .map(|segment| safe_segment(segment))
                .collect::<Vec<_>>()
                .join("/")
        };
        let mut candidate = base.clone();
        let mut n = 2;
        while !self.used.insert(candidate.to_lowercase()) {
            candidate = format!("{base} ({n})");
            n += 1;
        }
        candidate
    }
}

#[cfg(test)]
mod tests {
    use std::io::Read as _;

    use super::*;

    #[test]
    fn folder_names_never_escape_and_never_collide() {
        let mut names = FolderNames::default();
        assert_eq!(names.name(&["INBOX".into()]), "INBOX");
        assert_eq!(names.name(&["..".into(), "a/b".into()]), "_/a_b");
        assert_eq!(names.name(&["a/b".into()]), "a_b");
        assert_eq!(names.name(&["a:b".into()]), "a_b (2)");
        assert_eq!(names.name(&["inbox".into()]), "inbox (2)");
        assert_eq!(names.name(&[]), "_");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn an_archive_opens_only_with_its_password() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("a.zip");
        let writer = ArchiveWriter::create(path.clone(), "right".into(), DateTime::default());
        writer
            .add("INBOX/1.eml".into(), b"Subject: hi\r\n\r\nbody".to_vec())
            .await
            .expect("add");
        let (written_path, written) = writer
            .finish(false, &Manifest::default())
            .await
            .expect("finish")
            .expect("kept");
        assert_eq!(written_path, path);
        assert_eq!(written.messages, 1);
        assert!(!dir.path().join("a.zip.part").exists());

        let mut archive =
            zip::ZipArchive::new(std::fs::File::open(&path).expect("open")).expect("zip");
        assert!(archive.by_name_decrypt("INBOX/1.eml", b"wrong").is_err());
        let mut entry = archive
            .by_name_decrypt("INBOX/1.eml", b"right")
            .expect("decrypt");
        let mut body = String::new();
        entry.read_to_string(&mut body).expect("read");
        assert_eq!(body, "Subject: hi\r\n\r\nbody");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn an_empty_archive_is_not_kept_unless_asked() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("a.zip");
        let writer = ArchiveWriter::create(path.clone(), "p".into(), DateTime::default());
        assert_eq!(
            writer
                .finish(false, &Manifest::default())
                .await
                .expect("finish"),
            None
        );
        assert!(!path.exists());
        assert!(!dir.path().join("a.zip.part").exists());
    }
}
