//! The mailbox messages are filed into: over IMAP, or over the Gmail API,
//! where a folder is a label.

use std::collections::HashSet;

use conduit_google::account::GmailTransfer;
use conduit_imap::{TransferMailbox, TransferProbe, TransferRole, TransferSession};
use conduit_types::AccountError;

use super::engine::{Candidate, TargetMailbox, is_transient};
use super::journal::MessageRecord;

pub(crate) enum Target {
    Imap(TransferSession),
    Gmail(GmailTarget),
}

impl Target {
    pub(crate) async fn close(self) {
        match self {
            Self::Imap(session) => session.close().await,
            Self::Gmail(target) => target.transfer.close(),
        }
    }
}

impl TargetMailbox for Target {
    async fn mailboxes(&mut self) -> Result<Vec<TransferMailbox>, AccountError> {
        match self {
            Self::Imap(session) => session.mailboxes().await,
            Self::Gmail(target) => Ok(target.mailboxes()),
        }
    }

    async fn ensure_mailbox(&mut self, path: &[String]) -> Result<String, AccountError> {
        match self {
            Self::Imap(session) => session.ensure_mailbox(path).await,
            Self::Gmail(target) => target.transfer.ensure_label(&label_name(path)).await,
        }
    }

    async fn append(
        &mut self,
        mailbox: &str,
        raw: &[u8],
        message: &MessageRecord,
    ) -> Result<(), AccountError> {
        match self {
            Self::Imap(session) => {
                session
                    .append(mailbox, raw, message.internal_date, message.seen)
                    .await
            }
            Self::Gmail(target) => target.append(mailbox, raw, message).await,
        }
    }

    async fn contains(
        &mut self,
        mailbox: &str,
        probe: &TransferProbe,
    ) -> Result<bool, AccountError> {
        match self {
            Self::Imap(session) => session.contains(mailbox, probe).await,
            Self::Gmail(target) => target.contains(probe, true).await,
        }
    }

    async fn message_count(&mut self, mailbox: &str) -> Result<u32, AccountError> {
        match self {
            Self::Imap(session) => session.message_count(mailbox).await,
            Self::Gmail(target) => {
                let label = (mailbox != ALL_MAIL).then_some(mailbox);
                target.transfer.message_count(label).await
            }
        }
    }

    async fn already_there(&mut self, candidates: &[Candidate]) -> Result<Vec<bool>, AccountError> {
        match self {
            Self::Imap(session) => imap_already_there(session, candidates).await,
            Self::Gmail(target) => {
                let mut found = Vec::with_capacity(candidates.len());
                for candidate in candidates {
                    found.push(
                        target
                            .contains(&candidate.probe, candidate.discarded)
                            .await?,
                    );
                }
                Ok(found)
            }
        }
    }
}

/// Which of `candidates` some folder of the mailbox holds. Its Trash and
/// Spam only count for messages that were discarded themselves.
async fn imap_already_there(
    session: &mut TransferSession,
    candidates: &[Candidate],
) -> Result<Vec<bool>, AccountError> {
    let mut kept = HashSet::new();
    let mut discarded = HashSet::new();
    for mailbox in session.mailboxes().await? {
        if !mailbox.selectable || mailbox.virtual_view {
            continue;
        }
        let inventory = match session.inventory(&mailbox.name).await {
            Ok(inventory) => inventory,
            Err(error) if is_transient(&error) => return Err(error),
            // A folder the server lists but will not open holds nothing a
            // message could be compared with.
            Err(error) => {
                log::warn!("a folder could not be compared with the import: {error}");
                continue;
            }
        };
        let held = if matches!(mailbox.role, Some(TransferRole::Trash | TransferRole::Junk)) {
            &mut discarded
        } else {
            &mut kept
        };
        held.extend(inventory.entries.into_iter().filter_map(|entry| {
            match (entry.message_id, entry.internal_date) {
                (Some(id), _) => Some(TransferProbe::MessageId(id)),
                (None, Some(internal_date)) => Some(TransferProbe::DateAndSize {
                    internal_date,
                    size: entry.size,
                }),
                (None, None) => None,
            }
        }));
    }
    Ok(candidates
        .iter()
        .map(|candidate| {
            kept.contains(&candidate.probe)
                || (candidate.discarded && discarded.contains(&candidate.probe))
        })
        .collect())
}

/// Stands for no label at all: archived mail.
const ALL_MAIL: &str = "";

/// Gmail's own labels a filed message may carry, with their role.
const FOLDER_LABELS: [(&str, TransferRole); 5] = [
    ("INBOX", TransferRole::Inbox),
    ("SENT", TransferRole::Sent),
    ("TRASH", TransferRole::Trash),
    ("SPAM", TransferRole::Junk),
    (ALL_MAIL, TransferRole::Archive),
];
const MARKS: [&str; 7] = [
    "STARRED",
    "IMPORTANT",
    "CATEGORY_PERSONAL",
    "CATEGORY_SOCIAL",
    "CATEGORY_PROMOTIONS",
    "CATEGORY_UPDATES",
    "CATEGORY_FORUMS",
];

pub(crate) struct GmailTarget {
    transfer: GmailTransfer,
}

impl GmailTarget {
    pub(crate) fn new(transfer: GmailTransfer) -> Self {
        Self { transfer }
    }

    /// Gmail's own folders. The user's labels are found by name, or made,
    /// when a folder needs one.
    fn mailboxes(&self) -> Vec<TransferMailbox> {
        FOLDER_LABELS
            .iter()
            .map(|(id, role)| TransferMailbox {
                name: (*id).to_owned(),
                path: vec![(*id).to_owned()],
                role: Some(*role),
                selectable: true,
                virtual_view: false,
            })
            .collect()
    }

    /// File the message under its folder's label and, when it came from
    /// Gmail, under the others it had.
    async fn append(
        &mut self,
        mailbox: &str,
        raw: &[u8],
        message: &MessageRecord,
    ) -> Result<(), AccountError> {
        let mut labels: Vec<String> = Vec::new();
        if mailbox != ALL_MAIL {
            labels.push(mailbox.to_owned());
        }
        for label in &message.labels {
            let own =
                MARKS.contains(&label.as_str()) || FOLDER_LABELS.iter().any(|(id, _)| id == label);
            let id = if own {
                label.clone()
            } else if label == "DRAFT" {
                // Only Gmail makes drafts; its folder's label stands in.
                continue;
            } else {
                self.transfer.ensure_label(&free_name(label)).await?
            };
            if !labels.contains(&id) {
                labels.push(id);
            }
        }
        self.transfer.import(raw, &labels, message.seen).await
    }

    async fn contains(&self, probe: &TransferProbe, anywhere: bool) -> Result<bool, AccountError> {
        match probe {
            TransferProbe::MessageId(id) => self.transfer.contains(id, anywhere).await,
            // Gmail finds a message by its id only.
            TransferProbe::DateAndSize { .. } => Ok(false),
        }
    }
}

/// The label for the folder at `path`. What was inside the inbox stands on
/// its own: Gmail's inbox holds no folders.
fn label_name(path: &[String]) -> String {
    let path = match path {
        [first, rest @ ..] if !rest.is_empty() && first.eq_ignore_ascii_case("inbox") => rest,
        path => path,
    };
    free_name(
        &path
            .iter()
            .map(|part| part.replace('/', "-"))
            .collect::<Vec<_>>()
            .join("/"),
    )
}

/// `name`, or one like it when Gmail keeps that name for itself.
fn free_name(name: &str) -> String {
    const RESERVED: [&str; 16] = [
        "all mail",
        "archive",
        "bin",
        "chat",
        "chats",
        "draft",
        "drafts",
        "important",
        "inbox",
        "muted",
        "scheduled",
        "sent",
        "snoozed",
        "spam",
        "starred",
        "trash",
    ];
    if RESERVED.contains(&name.to_lowercase().as_str()) {
        format!("{name} (Courly)")
    } else {
        name.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_become_labels_gmail_accepts() {
        let label = |path: &[&str]| {
            let path: Vec<String> = path.iter().map(|part| (*part).to_owned()).collect();
            label_name(&path)
        };
        assert_eq!(label(&["INBOX", "Clients", "2026"]), "Clients/2026");
        assert_eq!(label(&["Q1/Q2"]), "Q1-Q2");
        assert_eq!(label(&["Drafts"]), "Drafts (Courly)");
        assert_eq!(label(&["Imported", "Drafts"]), "Imported/Drafts");
    }
}
