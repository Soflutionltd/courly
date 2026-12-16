//! Files and folders dragged from the Finder onto a message being written:
//! the message is covered by the drop target while they hover, files are
//! attached (or switched to disk-backed cloud links when over 18 MiB), and
//! dropped folders are streamed into a temporary `<folder>.zip` archive up
//! to the 2 GiB cloud-link limit without buffering gigabytes in RAM.

use std::io::{Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use iced::Task;
use zip::CompressionMethod;
use zip::write::SimpleFileOptions;

use crate::pop_out::compose::{
    ATTACHED_BYTES_LIMIT, AttachmentData, CLOUD_LINK_MAX_BYTES, ComposeAttachment, ComposeMessage,
    DroppedFile, attachment_limit, encoded_size, mime_from_extension,
};
use crate::pop_out::{PopOutMessage, PopOutWindow};
use crate::{Message, ReadyApp};

const MAX_FOLDER_FILES: usize = 10_000;
const ZIP_COPY_BUF_BYTES: usize = 256 * 1024;

impl ReadyApp {
    /// The message being written in `window`: the compose window itself,
    /// or the reply written in the main window's reading pane.
    fn compose_in_window(&self, window: iced::window::Id) -> Option<iced::window::Id> {
        let is_compose = |id: &iced::window::Id| {
            matches!(self.pop_out_windows.get(id), Some(PopOutWindow::Compose(_)))
        };
        if is_compose(&window) {
            return Some(window);
        }
        if window == self.main_window_id && !self.side_panel.library_open {
            return self.inline_compose.filter(is_compose);
        }
        None
    }

    /// Files are dragged over `window` (`true`), or left it: the message
    /// written there shows the drop target, or hides it.
    pub(crate) fn handle_files_hovering(
        &mut self,
        window: iced::window::Id,
        hovering: bool,
    ) -> Task<Message> {
        let Some(compose) = self.compose_in_window(window) else {
            return Task::none();
        };
        let started = hovering.then(std::time::Instant::now);
        let update = self.update(Message::PopOut(
            compose,
            PopOutMessage::Compose(ComposeMessage::FileHover(started)),
        ));
        let Some(started) = started else {
            return update;
        };
        let expire = Task::perform(
            async {
                tokio::time::sleep(std::time::Duration::from_secs(5)).await;
            },
            move |_| {
                Message::PopOut(
                    compose,
                    PopOutMessage::Compose(ComposeMessage::HoverExpired(started)),
                )
            },
        );
        Task::batch([update, expire])
    }

    /// A file or folder was dropped on `window`: files are attached directly
    /// (or kept on disk as cloud links when > 18 MiB); folders are streamed
    /// into a temporary `.zip` archive in the background.
    pub(crate) fn handle_file_dropped(
        &mut self,
        window: iced::window::Id,
        path: PathBuf,
    ) -> Task<Message> {
        let Some(compose) = self.compose_in_window(window) else {
            return Task::none();
        };
        let provider = match self.pop_out_windows.get_mut(&compose) {
            Some(PopOutWindow::Compose(state)) => {
                // End hover before any I/O, including metadata on network volumes.
                state.begin_drop();
                state.from_account.as_ref().and_then(|from| {
                    self.sidebar
                        .accounts
                        .iter()
                        .find(|account| account.id == from.id)
                        .map(|account| account.provider.clone())
                })
            }
            _ => None,
        };
        let limit = attachment_limit(provider.as_deref().unwrap_or_default());
        let archive_dir = crate::APP_DATA_DIR
            .get()
            .map(|dir| crate::pop_out::session::folder_archive_dir(dir));
        Task::perform(read_dropped_file(path, limit, archive_dir), move |file| {
            Message::PopOut(
                compose,
                PopOutMessage::Compose(ComposeMessage::FileDropped { file, limit }),
            )
        })
    }
}

/// Inspect a dropped path: archive folders into `<name>.zip` in streaming
/// mode, keep large files (> 18 MiB) on disk for cloud links, and read small
/// files into memory.
async fn read_dropped_file(
    path: PathBuf,
    limit: usize,
    archive_dir: Option<PathBuf>,
) -> DroppedFile {
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string());
    let metadata = match tokio::fs::metadata(&path).await {
        Ok(metadata) => metadata,
        Err(error) => {
            return DroppedFile::Unreadable {
                name,
                error: error.to_string(),
            };
        }
    };
    if metadata.is_dir() {
        let Some(archive_dir) = archive_dir else {
            return DroppedFile::Unreadable {
                name,
                error: rust_i18n::t!("compose.drop_folder").into_owned(),
            };
        };
        return match tokio::task::spawn_blocking(move || {
            archive_dropped_folder(&path, &name, &archive_dir, limit, CLOUD_LINK_MAX_BYTES)
        })
        .await
        {
            Ok(dropped) => dropped,
            Err(error) => DroppedFile::Unreadable {
                name: "folder.zip".to_string(),
                error: error.to_string(),
            },
        };
    }
    let size = metadata.len();
    if size > CLOUD_LINK_MAX_BYTES {
        return DroppedFile::TooLarge { name, size };
    }
    let encoded = usize::try_from(size).map(encoded_size);
    let oversized_for_mail =
        size > ATTACHED_BYTES_LIMIT as u64 || encoded.is_err() || encoded.is_ok_and(|e| e > limit);
    if oversized_for_mail {
        // Keep oversized files on disk so multi-gigabyte cloud links never
        // allocate gigabytes of RAM in the compose UI.
        return DroppedFile::Read(ComposeAttachment {
            mime_type: mime_from_extension(&name),
            name,
            data: AttachmentData::File { path, size },
            delivery: service_api::AttachmentDelivery::CloudLink,
            cloud_host: service_api::CloudAttachmentHost::Auto,
        });
    }
    match tokio::fs::read(&path).await {
        Ok(data) => DroppedFile::Read(ComposeAttachment {
            mime_type: mime_from_extension(&name),
            name,
            data: AttachmentData::Memory(Arc::new(data)),
            delivery: service_api::AttachmentDelivery::Attached,
            cloud_host: service_api::CloudAttachmentHost::Auto,
        }),
        Err(error) => DroppedFile::Unreadable {
            name,
            error: error.to_string(),
        },
    }
}

enum FolderArchiveError {
    Empty,
    TooManyFiles,
    TooLarge(u64),
    Io(String),
}

fn archive_dropped_folder(
    folder_path: &Path,
    folder_name: &str,
    archive_dir: &Path,
    mail_limit: usize,
    max_archive_bytes: u64,
) -> DroppedFile {
    let zip_name = format!("{folder_name}.zip");
    if let Err(error) = std::fs::create_dir_all(archive_dir) {
        return DroppedFile::Unreadable {
            name: zip_name,
            error: error.to_string(),
        };
    }

    let archive_path = archive_dir.join(format!("folder-{}.zip", uuid::Uuid::new_v4().simple()));
    match write_folder_zip(folder_path, folder_name, &archive_path, max_archive_bytes) {
        Ok(size) => {
            let encoded = usize::try_from(size).map(encoded_size);
            let oversized_for_mail = size > ATTACHED_BYTES_LIMIT as u64
                || encoded.is_err()
                || encoded.is_ok_and(|e| e > mail_limit);
            if oversized_for_mail {
                DroppedFile::Read(ComposeAttachment {
                    name: zip_name,
                    mime_type: "application/zip".to_string(),
                    data: AttachmentData::File {
                        path: archive_path,
                        size,
                    },
                    delivery: service_api::AttachmentDelivery::CloudLink,
                    cloud_host: service_api::CloudAttachmentHost::Auto,
                })
            } else {
                match std::fs::read(&archive_path) {
                    Ok(bytes) => {
                        let _ = std::fs::remove_file(&archive_path);
                        DroppedFile::Read(ComposeAttachment {
                            name: zip_name,
                            mime_type: "application/zip".to_string(),
                            data: AttachmentData::Memory(Arc::new(bytes)),
                            delivery: service_api::AttachmentDelivery::Attached,
                            cloud_host: service_api::CloudAttachmentHost::Auto,
                        })
                    }
                    Err(error) => {
                        let _ = std::fs::remove_file(&archive_path);
                        DroppedFile::Unreadable {
                            name: zip_name,
                            error: error.to_string(),
                        }
                    }
                }
            }
        }
        Err(err) => {
            let _ = std::fs::remove_file(&archive_path);
            match err {
                FolderArchiveError::Empty => DroppedFile::Unreadable {
                    name: folder_name.to_string(),
                    error: rust_i18n::t!("compose.drop_empty_folder").into_owned(),
                },
                FolderArchiveError::TooManyFiles => DroppedFile::Unreadable {
                    name: folder_name.to_string(),
                    error: rust_i18n::t!(
                        "compose.drop_folder_too_many_files",
                        max = MAX_FOLDER_FILES
                    )
                    .into_owned(),
                },
                FolderArchiveError::TooLarge(size) => DroppedFile::TooLarge {
                    name: zip_name,
                    size,
                },
                FolderArchiveError::Io(error) => DroppedFile::Unreadable {
                    name: zip_name,
                    error,
                },
            }
        }
    }
}

/// `File` wrapper that refuses writes past `max_bytes` so an oversized
/// dropped folder stops immediately instead of filling the disk.
struct BoundedFile {
    inner: std::fs::File,
    max_bytes: u64,
    high_water: u64,
}

impl BoundedFile {
    fn new(inner: std::fs::File, max_bytes: u64) -> Self {
        Self {
            inner,
            max_bytes,
            high_water: 0,
        }
    }
}

impl Write for BoundedFile {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let pos = self.inner.stream_position()?;
        let next = pos.saturating_add(buf.len() as u64);
        if next > self.max_bytes {
            self.high_water = next;
            return Err(std::io::Error::new(
                std::io::ErrorKind::FileTooLarge,
                format!("archive exceeded {} bytes", self.max_bytes),
            ));
        }
        let n = self.inner.write(buf)?;
        self.high_water = self.high_water.max(pos.saturating_add(n as u64));
        Ok(n)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

impl Seek for BoundedFile {
    fn seek(&mut self, pos: std::io::SeekFrom) -> std::io::Result<u64> {
        self.inner.seek(pos)
    }
}

/// Stream `folder_path` into a `.zip` archive at `archive_path` under a top-level
/// `<root_name>/` directory, stopping immediately if the archive exceeds
/// `max_archive_bytes` or `MAX_FOLDER_FILES`.
fn write_folder_zip(
    folder_path: &Path,
    root_name: &str,
    archive_path: &Path,
    max_archive_bytes: u64,
) -> Result<u64, FolderArchiveError> {
    let mut entries = Vec::new();
    let mut stored_bytes = 0u64;
    let mut total_source_bytes = 0u64;
    collect_folder_files(
        folder_path,
        Path::new(root_name),
        &mut entries,
        &mut stored_bytes,
        &mut total_source_bytes,
    )?;
    if entries.is_empty() {
        return Err(FolderArchiveError::Empty);
    }
    // Fail fast before writing any bytes when already-compressed files alone
    // exceed the archive cap (e.g. a 50 GB video folder dropped by mistake).
    if stored_bytes > max_archive_bytes {
        return Err(FolderArchiveError::TooLarge(total_source_bytes));
    }

    let file =
        std::fs::File::create(archive_path).map_err(|e| FolderArchiveError::Io(e.to_string()))?;
    let mut zip_writer = zip::ZipWriter::new(BoundedFile::new(file, max_archive_bytes));
    let mut buf = vec![0u8; ZIP_COPY_BUF_BYTES];

    let reported_oversize = total_source_bytes.max(max_archive_bytes.saturating_add(1));
    let map_zip_err = |e: zip::result::ZipError| -> FolderArchiveError {
        if let zip::result::ZipError::Io(ref io_err) = e
            && io_err.kind() == std::io::ErrorKind::FileTooLarge
        {
            return FolderArchiveError::TooLarge(reported_oversize);
        }
        FolderArchiveError::Io(e.to_string())
    };
    let map_io_err = |e: std::io::Error| -> FolderArchiveError {
        if e.kind() == std::io::ErrorKind::FileTooLarge {
            FolderArchiveError::TooLarge(reported_oversize)
        } else {
            FolderArchiveError::Io(e.to_string())
        }
    };

    for (src_path, rel_zip_path) in entries {
        let method = compression_method_for(&src_path);
        let options = SimpleFileOptions::default().compression_method(method);
        zip_writer
            .start_file(rel_zip_path, options)
            .map_err(map_zip_err)?;

        let mut reader = std::fs::File::open(&src_path)
            .map_err(|e| FolderArchiveError::Io(format!("{}: {e}", src_path.display())))?;
        loop {
            let n = reader
                .read(&mut buf)
                .map_err(|e| FolderArchiveError::Io(format!("{}: {e}", src_path.display())))?;
            if n == 0 {
                break;
            }
            zip_writer.write_all(&buf[..n]).map_err(map_io_err)?;
        }
    }

    let mut finished = zip_writer.finish().map_err(map_zip_err)?;
    finished.flush().map_err(map_io_err)?;
    let final_size = finished
        .inner
        .metadata()
        .map_err(|e| FolderArchiveError::Io(e.to_string()))?
        .len();
    if final_size > max_archive_bytes {
        return Err(FolderArchiveError::TooLarge(final_size));
    }
    Ok(final_size)
}

fn collect_folder_files(
    dir: &Path,
    zip_prefix: &Path,
    out: &mut Vec<(PathBuf, String)>,
    stored_bytes: &mut u64,
    total_source_bytes: &mut u64,
) -> Result<(), FolderArchiveError> {
    let read_dir = std::fs::read_dir(dir)
        .map_err(|e| FolderArchiveError::Io(format!("{}: {e}", dir.display())))?;
    let mut children: Vec<PathBuf> = Vec::new();
    for entry in read_dir {
        let entry = entry.map_err(|e| FolderArchiveError::Io(e.to_string()))?;
        children.push(entry.path());
    }
    children.sort();

    for path in children {
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if is_ignored_os_junk(name) {
            continue;
        }
        // Never follow symlinks: prevents directory cycles and escaping the dropped folder.
        let meta = std::fs::symlink_metadata(&path)
            .map_err(|e| FolderArchiveError::Io(format!("{}: {e}", path.display())))?;
        if meta.file_type().is_symlink() {
            continue;
        }
        let rel = zip_prefix.join(name);
        if meta.is_dir() {
            collect_folder_files(&path, &rel, out, stored_bytes, total_source_bytes)?;
        } else if meta.is_file() {
            if out.len() >= MAX_FOLDER_FILES {
                return Err(FolderArchiveError::TooManyFiles);
            }
            let file_len = meta.len();
            *total_source_bytes = total_source_bytes.saturating_add(file_len);
            if compression_method_for(&path) == CompressionMethod::Stored {
                *stored_bytes = stored_bytes.saturating_add(file_len);
            }
            let posix = rel
                .components()
                .map(|c| c.as_os_str().to_string_lossy())
                .collect::<Vec<_>>()
                .join("/");
            out.push((path, posix));
        }
    }
    Ok(())
}

fn is_ignored_os_junk(name: &str) -> bool {
    matches!(name, ".DS_Store" | "Thumbs.db" | "desktop.ini")
}

/// Skip CPU-heavy deflate on already-compressed media, archives, PDFs and
/// modern office containers so gigabyte video/photo folders archive at full
/// SSD speed.
fn compression_method_for(path: &Path) -> CompressionMethod {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    match ext.as_deref() {
        Some(
            "mp4" | "mov" | "m4v" | "mkv" | "avi" | "webm" | "wmv" | "mp3" | "m4a" | "aac" | "flac"
            | "ogg" | "opus" | "jpg" | "jpeg" | "png" | "webp" | "heic" | "heif" | "gif" | "avif"
            | "pdf" | "zip" | "gz" | "bz2" | "xz" | "zst" | "7z" | "rar" | "dmg" | "pkg" | "docx"
            | "xlsx" | "pptx" | "pages" | "numbers" | "key" | "epub",
        ) => CompressionMethod::Stored,
        _ => CompressionMethod::Deflated,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn archives_nested_folder_skips_os_junk_and_picks_compression() {
        let dir = tempfile::tempdir().expect("tempdir");
        let src = dir.path().join("Projet");
        let sub = src.join("Media");
        std::fs::create_dir_all(&sub).expect("mkdir");
        std::fs::write(src.join("notes.txt"), "bonjour ".repeat(200)).expect("write txt");
        std::fs::write(sub.join("clip.mp4"), b"MP4BYTES").expect("write mp4");
        std::fs::write(src.join(".DS_Store"), b"junk").expect("write ds_store");

        let archive_dir = dir.path().join("compose-attachments");
        let dropped = archive_dropped_folder(
            &src,
            "Projet",
            &archive_dir,
            35 * 1024 * 1024,
            CLOUD_LINK_MAX_BYTES,
        );
        let DroppedFile::Read(att) = dropped else {
            panic!("expected folder to archive cleanly");
        };
        assert_eq!(att.name, "Projet.zip");
        assert_eq!(att.mime_type, "application/zip");
        assert_eq!(att.delivery, service_api::AttachmentDelivery::Attached);
        let bytes = att.data.as_bytes().expect("small zip stored in memory");

        let mut reader = zip::ZipArchive::new(std::io::Cursor::new(bytes)).expect("valid zip");
        assert_eq!(reader.len(), 2);
        {
            let mp4 = reader.by_name("Projet/Media/clip.mp4").expect("mp4 entry");
            assert_eq!(mp4.compression(), CompressionMethod::Stored);
        }
        {
            let txt = reader.by_name("Projet/notes.txt").expect("txt entry");
            assert_eq!(txt.compression(), CompressionMethod::Deflated);
        }
        assert!(reader.by_name("Projet/.DS_Store").is_err());
    }

    #[test]
    fn rejects_empty_folder_cleanly() {
        let dir = tempfile::tempdir().expect("tempdir");
        let src = dir.path().join("Vide");
        std::fs::create_dir_all(&src).expect("mkdir");
        std::fs::write(src.join(".DS_Store"), b"junk").expect("write ds_store");

        let archive_dir = dir.path().join("compose-attachments");
        let dropped = archive_dropped_folder(
            &src,
            "Vide",
            &archive_dir,
            35 * 1024 * 1024,
            CLOUD_LINK_MAX_BYTES,
        );
        assert!(matches!(dropped, DroppedFile::Unreadable { .. }));
        assert_eq!(std::fs::read_dir(&archive_dir).expect("dir").count(), 0);
    }

    #[test]
    fn oversized_folder_stops_early_and_removes_partial_archive() {
        let dir = tempfile::tempdir().expect("tempdir");
        let src = dir.path().join("Lourd");
        std::fs::create_dir_all(&src).expect("mkdir");
        // Stored .mp4 ensures the written zip exceeds our small test cap immediately.
        std::fs::write(src.join("big.mp4"), vec![0x42u8; 512 * 1024]).expect("write mp4");

        let archive_dir = dir.path().join("compose-attachments");
        let dropped =
            archive_dropped_folder(&src, "Lourd", &archive_dir, 35 * 1024 * 1024, 64 * 1024);
        assert!(matches!(dropped, DroppedFile::TooLarge { .. }));
        assert_eq!(std::fs::read_dir(&archive_dir).expect("dir").count(), 0);
    }

    #[test]
    fn archive_over_mail_limit_stays_disk_backed_as_cloud_link() {
        let dir = tempfile::tempdir().expect("tempdir");
        let src = dir.path().join("Photos");
        std::fs::create_dir_all(&src).expect("mkdir");
        std::fs::write(src.join("a.jpg"), vec![0xFFu8; 4096]).expect("write jpg");

        let archive_dir = dir.path().join("compose-attachments");
        // Tiny mail limit (1 KiB) forces the archive onto the disk-backed cloud-link path.
        let dropped =
            archive_dropped_folder(&src, "Photos", &archive_dir, 1024, CLOUD_LINK_MAX_BYTES);
        let DroppedFile::Read(att) = dropped else {
            panic!("expected disk-backed cloud link archive");
        };
        assert_eq!(att.name, "Photos.zip");
        assert_eq!(att.delivery, service_api::AttachmentDelivery::CloudLink);
        assert!(att.is_disk_backed());
        let path = att.data.file_path().expect("disk path");
        assert!(path.is_file());
        assert!(crate::pop_out::session::is_owned_temp_archive(path));
    }
}
