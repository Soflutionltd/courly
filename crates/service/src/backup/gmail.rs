//! The backup of an account read over the Gmail API.
//!
//! A Gmail message has labels and no folder, so each is archived once, in
//! the folder of its main label, with all its labels in the manifest. Ids
//! never change: what a backup still has to read is every id of the mailbox
//! that is in none of the earlier archives.

use std::collections::{HashMap, HashSet};
use std::future::Future;

use conduit_google::account::{GmailTransfer, GmailTransferLabel, GmailTransferMessage};
use conduit_types::AccountError;
use mail_files::Role;
use mail_files::archive::{Manifest, ManifestFolder, ManifestMessage};

use super::archive::{ArchiveWriter, FolderNames};

/// What the backup asks of Gmail, so the tests can stand in for it.
pub(super) trait GmailSource: Sync {
    fn labels(&self) -> impl Future<Output = Result<Vec<GmailTransferLabel>, AccountError>> + Send;
    fn message_ids(&self) -> impl Future<Output = Result<Vec<String>, AccountError>> + Send;
    fn message(
        &self,
        id: &str,
    ) -> impl Future<Output = Result<Option<GmailTransferMessage>, AccountError>> + Send;
}

impl GmailSource for GmailTransfer {
    fn labels(&self) -> impl Future<Output = Result<Vec<GmailTransferLabel>, AccountError>> + Send {
        Self::labels(self)
    }

    fn message_ids(&self) -> impl Future<Output = Result<Vec<String>, AccountError>> + Send {
        Self::message_ids(self)
    }

    fn message(
        &self,
        id: &str,
    ) -> impl Future<Output = Result<Option<GmailTransferMessage>, AccountError>> + Send {
        Self::message(self, id)
    }
}

/// Gmail's own labels that are folders elsewhere, the first a message has
/// being its folder.
const FOLDERS: [(&str, &str, Role); 5] = [
    ("TRASH", "Trash", Role::Trash),
    ("SPAM", "Spam", Role::Junk),
    ("DRAFT", "Drafts", Role::Drafts),
    ("INBOX", "INBOX", Role::Inbox),
    ("SENT", "Sent", Role::Sent),
];
/// The manifest says read or unread on its own.
const UNREAD: &str = "UNREAD";
/// An old Hangouts conversation, not mail.
const CHAT: &str = "CHAT";

/// The folder of a message carrying `labels`: Gmail's own by id, the user's
/// by name.
fn main_folder(labels: &[String], own: &HashSet<String>) -> ManifestFolder {
    for (id, name, role) in FOLDERS {
        if labels.iter().any(|label| label == id) {
            return ManifestFolder {
                path: vec![name.to_owned()],
                role: Some(role),
            };
        }
    }
    labels
        .iter()
        .find(|label| own.contains(*label))
        .map_or_else(
            || ManifestFolder {
                path: vec!["Archive".to_owned()],
                role: Some(Role::Archive),
            },
            |label| ManifestFolder {
                path: label.split('/').map(str::to_owned).collect(),
                role: None,
            },
        )
}

/// Read every message whose id is not in `archived` into `writer`, and
/// return the ids the archives then hold, with the list of what went in.
pub(super) async fn archive_account<S: GmailSource>(
    source: &S,
    archived: &HashSet<String>,
    writer: &ArchiveWriter,
) -> Result<(HashSet<String>, Manifest), String> {
    let names: HashMap<String, String> = source
        .labels()
        .await
        .map_err(|error| error.to_string())?
        .into_iter()
        .filter(|label| label.user)
        .map(|label| (label.id, label.name))
        .collect();
    let own: HashSet<String> = names.values().cloned().collect();
    let ids = source
        .message_ids()
        .await
        .map_err(|error| error.to_string())?;
    let mut manifest = Manifest::default();
    let mut entry_names = FolderNames::default();
    // Each folder's place in the manifest and its name in the archive.
    let mut places: HashMap<Vec<String>, (usize, String)> = HashMap::new();
    for id in ids.iter().filter(|id| !archived.contains(*id)) {
        let Some(message) = source
            .message(id)
            .await
            .map_err(|error| error.to_string())?
        else {
            continue;
        };
        if message.label_ids.iter().any(|label| label == CHAT) {
            continue;
        }
        let seen = !message.label_ids.iter().any(|label| label == UNREAD);
        let labels: Vec<String> = message
            .label_ids
            .into_iter()
            .filter(|label| label != UNREAD)
            .map(|label| names.get(&label).cloned().unwrap_or(label))
            .collect();
        let folder = main_folder(&labels, &own);
        let (place, name) = places
            .entry(folder.path.clone())
            .or_insert_with(|| {
                let name = entry_names.name(&folder.path);
                manifest.folders.push(folder);
                (manifest.folders.len() - 1, name)
            })
            .clone();
        let entry = format!("{name}/{id}.eml");
        let raw = message.raw.to_vec();
        let message_id = mail_files::message_id(&raw);
        writer.add(entry.clone(), raw).await?;
        manifest.messages.push(ManifestMessage {
            entry,
            folder: place,
            received_at: message.received_at,
            seen,
            message_id,
            labels,
        });
    }
    Ok((ids.into_iter().collect(), manifest))
}

#[cfg(test)]
mod tests {
    use mail_files::MailSource as _;
    use mail_files::archive::BackupArchives;

    use super::*;

    struct FakeGmail(Vec<(&'static str, &'static [&'static str])>);

    impl GmailSource for FakeGmail {
        async fn labels(&self) -> Result<Vec<GmailTransferLabel>, AccountError> {
            Ok(vec![GmailTransferLabel {
                id: "Label_1".into(),
                name: "Clients/2026".into(),
                user: true,
            }])
        }

        async fn message_ids(&self) -> Result<Vec<String>, AccountError> {
            Ok(self.0.iter().map(|(id, _)| (*id).to_owned()).collect())
        }

        async fn message(&self, id: &str) -> Result<Option<GmailTransferMessage>, AccountError> {
            Ok(self
                .0
                .iter()
                .find(|(known, _)| *known == id)
                .map(|(_, labels)| GmailTransferMessage {
                    raw: format!("Message-ID: <{id}@x>\r\n\r\nbody").into(),
                    label_ids: labels.iter().map(|label| (*label).to_owned()).collect(),
                    received_at: Some(1000),
                }))
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn each_message_is_archived_once_under_its_main_label_with_all_of_them() {
        let dir = tempfile::tempdir().expect("tempdir");
        let gmail = FakeGmail(vec![
            ("a", &["INBOX", "Label_1", "UNREAD", "STARRED"]),
            ("b", &["Label_1"]),
            ("c", &[]),
            ("d", &["CHAT"]),
            ("old", &["INBOX"]),
        ]);
        let path = dir.path().join("a.zip");
        let writer = ArchiveWriter::create(path.clone(), "pw".into(), zip::DateTime::default());
        let archived = HashSet::from(["old".to_owned(), "deleted".to_owned()]);
        let (ids, manifest) = archive_account(&gmail, &archived, &writer)
            .await
            .expect("archive");
        let (_, written) = writer
            .finish(false, &manifest)
            .await
            .expect("finish")
            .expect("kept");
        assert_eq!(written.messages, 3);
        assert_eq!(ids.len(), 5, "what is in the mailbox now, not what was");

        let mut restored = BackupArchives::open(&[path], "pw").expect("open");
        let folders = restored.folders().expect("folders");
        let paths: Vec<String> = folders.iter().map(|f| f.path.join("/")).collect();
        assert_eq!(paths, ["INBOX", "Clients/2026", "Archive"]);
        let inbox = restored.scan(&folders[0].key).expect("scan");
        assert!(!inbox[0].seen);
        assert_eq!(inbox[0].labels, ["INBOX", "Clients/2026", "STARRED"]);
        assert_eq!(inbox[0].message_id.as_deref(), Some("<a@x>"));
    }
}
