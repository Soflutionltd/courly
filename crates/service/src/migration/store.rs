//! The migration backup on disk: one file per message, compressed then
//! sealed with the app's AES-256-GCM key.
//!
//! Each file is bound to its place (`migration / folder / uid`) as
//! authenticated data, so a file copied over another one fails to open
//! instead of restoring the wrong message into a folder. Writes go to a
//! temporary file that is synced and renamed, so a crash leaves either the
//! whole message or nothing.

use std::io::{Read, Write};
use std::path::PathBuf;

use flate2::Compression;
use flate2::read::DeflateDecoder;
use flate2::write::DeflateEncoder;

#[derive(Clone)]
pub(crate) struct BackupStore {
    root: PathBuf,
    key: [u8; 32],
}

impl BackupStore {
    /// The store under `root`, one directory per migration.
    pub(crate) fn new(root: PathBuf, key: [u8; 32]) -> Self {
        Self { root, key }
    }

    fn migration_dir(&self, migration_id: &str) -> PathBuf {
        self.root.join(migration_id)
    }

    fn message_path(&self, migration_id: &str, folder_index: i64, uid: u32) -> PathBuf {
        self.migration_dir(migration_id)
            .join(folder_index.to_string())
            .join(format!("{uid}.msg"))
    }

    fn context(migration_id: &str, folder_index: i64, uid: u32) -> Vec<u8> {
        format!("courly-migration/{migration_id}/{folder_index}/{uid}").into_bytes()
    }

    /// Store one message.
    pub(crate) fn write(
        &self,
        migration_id: &str,
        folder_index: i64,
        uid: u32,
        raw: &[u8],
    ) -> Result<(), String> {
        let mut encoder = DeflateEncoder::new(Vec::new(), Compression::default());
        encoder
            .write_all(raw)
            .map_err(|error| format!("compress message: {error}"))?;
        let compressed = encoder
            .finish()
            .map_err(|error| format!("compress message: {error}"))?;
        let sealed = common::crypto::encrypt_bytes(
            &self.key,
            &compressed,
            &Self::context(migration_id, folder_index, uid),
        )?;
        let path = self.message_path(migration_id, folder_index, uid);
        let directory = path
            .parent()
            .ok_or_else(|| "backup path has no parent".to_string())?;
        std::fs::create_dir_all(directory)
            .map_err(|error| format!("create backup folder: {error}"))?;
        let temporary = path.with_extension("tmp");
        {
            let mut file = std::fs::File::create(&temporary)
                .map_err(|error| format!("write backup file: {error}"))?;
            file.write_all(&sealed)
                .map_err(|error| format!("write backup file: {error}"))?;
            file.sync_all()
                .map_err(|error| format!("sync backup file: {error}"))?;
        }
        std::fs::rename(&temporary, &path).map_err(|error| format!("store backup file: {error}"))
    }

    /// Read one message back.
    pub(crate) fn read(
        &self,
        migration_id: &str,
        folder_index: i64,
        uid: u32,
    ) -> Result<Vec<u8>, String> {
        let path = self.message_path(migration_id, folder_index, uid);
        let sealed = std::fs::read(&path).map_err(|error| format!("read backup file: {error}"))?;
        let compressed = common::crypto::decrypt_bytes(
            &self.key,
            &sealed,
            &Self::context(migration_id, folder_index, uid),
        )?;
        let mut raw = Vec::new();
        DeflateDecoder::new(compressed.as_slice())
            .read_to_end(&mut raw)
            .map_err(|error| format!("decompress message: {error}"))?;
        Ok(raw)
    }

    /// Drop one message's file; a file already gone is not an error.
    pub(crate) fn remove(
        &self,
        migration_id: &str,
        folder_index: i64,
        uid: u32,
    ) -> Result<(), String> {
        match std::fs::remove_file(self.message_path(migration_id, folder_index, uid)) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(format!("remove backup file: {error}")),
        }
    }

    /// Drop a whole migration's backup.
    pub(crate) fn remove_migration(&self, migration_id: &str) -> Result<(), String> {
        match std::fs::remove_dir_all(self.migration_dir(migration_id)) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(format!("remove backup: {error}")),
        }
    }

    /// Free space on the disk holding the backup.
    pub(crate) fn free_bytes(&self) -> Result<u64, String> {
        std::fs::create_dir_all(&self.root)
            .map_err(|error| format!("create backup folder: {error}"))?;
        fs2::available_space(&self.root).map_err(|error| format!("read free space: {error}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_round_trips_and_only_opens_in_its_own_place() {
        let directory = tempfile::tempdir().expect("tempdir");
        let store = BackupStore::new(directory.path().to_path_buf(), [3u8; 32]);
        let raw = b"From: a@example.test\r\nSubject: hi\r\n\r\nbody body body body\r\n".repeat(20);
        store.write("m", 0, 42, &raw).expect("write");
        assert_eq!(store.read("m", 0, 42).expect("read"), raw);

        let file = directory.path().join("m").join("0").join("42.msg");
        let stored = std::fs::read(&file).expect("stored file");
        assert!(stored.len() < raw.len(), "the backup is compressed");
        assert!(
            !stored.windows(7).any(|window| window == b"Subject"),
            "the backup is not readable in clear"
        );

        std::fs::copy(&file, directory.path().join("m").join("0").join("43.msg")).expect("copy");
        assert!(
            store.read("m", 0, 43).is_err(),
            "a moved file does not open"
        );

        store.remove("m", 0, 42).expect("remove");
        store.remove("m", 0, 42).expect("remove twice");
        assert!(store.read("m", 0, 42).is_err());
        store.remove_migration("m").expect("remove migration");
        assert!(!directory.path().join("m").exists());
        assert!(store.free_bytes().expect("free space") > 0);
    }
}
