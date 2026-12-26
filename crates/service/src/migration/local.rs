//! Mail in files as a source to file into an account: a backup's archives
//! to restore, or another program's mail to import.
//!
//! The files are read on a thread of their own, one message at a time:
//! reading them blocks, and the reader of Outlook files cannot move between
//! threads. The thread ends when the source is dropped.

use std::path::{Path, PathBuf};
use std::sync::mpsc;

use conduit_imap::{TransferMailbox, TransferRole};
use mail_files::archive::{BackupArchives, OpenError};
use mail_files::{MailSource, Octets, Role, SourceFolder, SourceMessage};
use serde::{Deserialize, Serialize};
use service_api::ImportRefusal;
use tokio::sync::oneshot;

use super::engine::{Fetched, SourceInventory, SourceMailbox, StepError};
use super::journal::InventoriedMessage;

/// Which files, and where their folders go. Kept with the migration, sealed
/// with the app's key since it may hold a password.
#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct ImportSpec {
    pub(crate) files: ImportFiles,
    /// What the status screen calls it.
    pub(crate) label: String,
    /// The folder everything goes under; `None` to use the folders the
    /// files name.
    pub(crate) under: Option<String>,
}

#[derive(Clone, Serialize, Deserialize)]
pub(crate) enum ImportFiles {
    Mail(PathBuf),
    Backup {
        archives: Vec<PathBuf>,
        password: String,
    },
}

type Reply<T> = oneshot::Sender<Result<T, String>>;

enum Call {
    Folders(Reply<Vec<SourceFolder>>),
    Scan(String, Reply<Vec<SourceMessage>>),
    Read(String, u32, Reply<Octets>),
}

pub(crate) struct LocalMailbox {
    calls: mpsc::Sender<Call>,
    folders: Vec<SourceFolder>,
    under: Option<String>,
}

fn open_files(files: &ImportFiles) -> Result<Box<dyn MailSource>, ImportRefusal> {
    match files {
        ImportFiles::Mail(path) => {
            mail_files::open(Path::new(path)).map_err(ImportRefusal::Unreadable)
        }
        ImportFiles::Backup { archives, password } => BackupArchives::open(archives, password)
            .map(|source| Box::new(source) as Box<dyn MailSource>)
            .map_err(|error| match error {
                OpenError::WrongPassword => ImportRefusal::WrongPassword,
                OpenError::Unreadable(detail) => ImportRefusal::Unreadable(detail),
            }),
    }
}

/// Answer `calls` until nobody can make any more.
fn serve(source: &mut dyn MailSource, calls: &mpsc::Receiver<Call>) {
    while let Ok(call) = calls.recv() {
        // Whoever asked may be gone: the migration was paused.
        match call {
            Call::Folders(reply) => drop(reply.send(source.folders())),
            Call::Scan(key, reply) => drop(reply.send(source.scan(&key))),
            Call::Read(key, id, reply) => drop(reply.send(source.read(&key, id))),
        }
    }
}

fn transfer_role(role: Role) -> TransferRole {
    match role {
        Role::Inbox => TransferRole::Inbox,
        Role::Sent => TransferRole::Sent,
        Role::Drafts => TransferRole::Drafts,
        Role::Trash => TransferRole::Trash,
        Role::Junk => TransferRole::Junk,
        Role::Archive => TransferRole::Archive,
    }
}

impl LocalMailbox {
    /// Open the files `spec` names.
    pub(crate) async fn open(spec: &ImportSpec) -> Result<Self, ImportRefusal> {
        let (calls, received) = mpsc::channel();
        let (opened, open) = oneshot::channel();
        let files = spec.files.clone();
        std::thread::Builder::new()
            .name("mail-files".into())
            .spawn(move || match open_files(&files) {
                Ok(mut source) => {
                    if opened.send(Ok(())).is_ok() {
                        serve(source.as_mut(), &received);
                    }
                }
                Err(refusal) => drop(opened.send(Err(refusal))),
            })
            .map_err(|error| ImportRefusal::Unreadable(error.to_string()))?;
        open.await
            .map_err(|_| stopped())
            .map_err(ImportRefusal::Unreadable)??;
        let mut source = Self {
            calls,
            folders: Vec::new(),
            under: spec.under.clone(),
        };
        source.folders = source
            .ask(Call::Folders)
            .await
            .map_err(ImportRefusal::Unreadable)?;
        if source.folders.is_empty() {
            return Err(ImportRefusal::NoMail);
        }
        Ok(source)
    }

    async fn ask<T>(&self, call: impl FnOnce(Reply<T>) -> Call) -> Result<T, String> {
        let (reply, answer) = oneshot::channel();
        self.calls.send(call(reply)).map_err(|_| stopped())?;
        answer.await.map_err(|_| stopped())?
    }

    fn stamp(&self, key: &str) -> Option<u32> {
        self.folders
            .iter()
            .find(|folder| folder.key == key)
            .map(|folder| folder.stamp)
    }

    /// Where `folder` goes in the account, and as what.
    fn placed(&self, folder: &SourceFolder) -> (Vec<String>, Option<TransferRole>) {
        let Some(under) = self.under.as_ref() else {
            return (folder.path.clone(), folder.role.map(transfer_role));
        };
        let mut path = vec![under.clone()];
        // Loose messages alone need no folder within it.
        if self.folders.len() > 1 || folder.role != Some(Role::Inbox) {
            path.extend(folder.path.iter().cloned());
        }
        (path, None)
    }
}

fn stopped() -> String {
    "the reader of the files stopped".to_owned()
}

impl SourceMailbox for LocalMailbox {
    async fn mailboxes(&mut self) -> Result<Vec<TransferMailbox>, StepError> {
        Ok(self
            .folders
            .iter()
            .map(|folder| {
                let (path, role) = self.placed(folder);
                TransferMailbox {
                    name: folder.key.clone(),
                    path,
                    role,
                    selectable: true,
                    virtual_view: false,
                }
            })
            .collect())
    }

    async fn inventory(&mut self, mailbox: &str) -> Result<SourceInventory, StepError> {
        let messages = self
            .ask(|reply| Call::Scan(mailbox.to_owned(), reply))
            .await
            .map_err(StepError::Files)?;
        let keeps_labels = self.under.is_none();
        Ok(SourceInventory {
            uid_validity: self.stamp(mailbox).unwrap_or(1),
            messages: messages
                .into_iter()
                .map(|message| InventoriedMessage {
                    uid: message.id,
                    internal_date: message.received_at,
                    seen: message.seen,
                    size: message.size,
                    message_id: message.message_id,
                    labels: if keeps_labels {
                        message.labels
                    } else {
                        Vec::new()
                    },
                })
                .collect(),
        })
    }

    async fn fetch_raw(
        &mut self,
        mailbox: &str,
        uid_validity: u32,
        uid: u32,
    ) -> Result<Fetched, StepError> {
        // The ids may now be other messages': stop rather than file those.
        if self.stamp(mailbox) != Some(uid_validity) {
            return Err(StepError::Files(
                "the files changed since the import began; delete this import and start it \
                 again: messages already filed are not filed twice"
                    .into(),
            ));
        }
        let read = self
            .ask(|reply| Call::Read(mailbox.to_owned(), uid, reply))
            .await
            .map_err(StepError::Files)?;
        Ok(match read {
            Octets::Message(raw) => Fetched::Message(raw),
            Octets::Gone => Fetched::Gone,
            Octets::Unreadable(detail) => Fetched::Unreadable(detail),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(path: &Path, under: Option<&str>) -> ImportSpec {
        ImportSpec {
            files: ImportFiles::Mail(path.to_owned()),
            label: "mail".into(),
            under: under.map(str::to_owned),
        }
    }

    #[tokio::test]
    async fn files_are_listed_scanned_and_read_until_they_change() {
        let dir = tempfile::tempdir().expect("tempdir");
        let file = dir.path().join("Sent.mbox");
        let text = "From a@x Mon Dec  2 10:00:00 2024\nMessage-ID: <1@x>\n\nhello\n";
        std::fs::write(&file, text).expect("write");

        let mut kept = LocalMailbox::open(&spec(&file, None)).await.expect("open");
        let folder = kept.mailboxes().await.expect("folders").remove(0);
        assert_eq!(folder.role, Some(TransferRole::Sent));
        let found = kept.inventory(&folder.name).await.expect("scan");
        assert_eq!(found.messages[0].message_id.as_deref(), Some("<1@x>"));
        let uid = found.messages[0].uid;
        let read = kept
            .fetch_raw(&folder.name, found.uid_validity, uid)
            .await
            .expect("read");
        assert!(matches!(read, Fetched::Message(raw) if raw.ends_with(b"hello\r\n")));

        let mut apart = LocalMailbox::open(&spec(&file, Some("Imported")))
            .await
            .expect("open");
        let placed = apart.mailboxes().await.expect("folders").remove(0);
        assert_eq!(placed.path, ["Imported", "Sent"]);
        assert_eq!(placed.role, None);

        std::fs::write(&file, format!("{text}\n{text}")).expect("grow");
        let mut changed = LocalMailbox::open(&spec(&file, None)).await.expect("open");
        let refused = changed
            .fetch_raw(&folder.name, found.uid_validity, uid)
            .await;
        assert!(matches!(refused, Err(StepError::Files(_))));
    }

    #[tokio::test]
    async fn a_folder_without_mail_is_refused_before_anything_starts() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(dir.path().join("notes.txt"), "nothing").expect("write");
        assert!(LocalMailbox::open(&spec(dir.path(), None)).await.is_err());
        let missing = dir.path().join("gone.pst");
        assert!(matches!(
            LocalMailbox::open(&spec(&missing, None)).await,
            Err(ImportRefusal::Unreadable(_))
        ));
    }
}
