//! Filing a message moved in from another account.
//!
//! Gmail and IMAP accounts import natively through the engine
//! (`messages.import`, `APPEND` with the internal date). A Microsoft account
//! is synced through Graph, which can only create drafts, so its message goes
//! in over Exchange's IMAP endpoint instead, into the IMAP mailbox that
//! matches the Graph folder's path.

use bytes::Bytes;
use conduit_types::{
    AccountError, AccountErrorKind, AccountId, Container, ContainerId, ContainerList, FolderRole,
};

use super::{ConduitProviderKind, ResidentEngine};

#[derive(Debug, thiserror::Error)]
pub(crate) enum ImportError {
    #[error("destination attach failed: {0}")]
    Attach(String),
    #[error("destination folder not found")]
    FolderNotFound,
    #[error("this kind of account cannot receive a moved message yet")]
    Unsupported,
    #[error("engine: {0}")]
    Engine(#[source] conduit_sync::Error),
    #[error("destination refused the message: {0}")]
    Account(#[source] AccountError),
    #[error("destination account: {0}")]
    Credentials(String),
}

/// What filing the message came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Imported {
    Filed,
    /// The Microsoft mailbox has not granted Courly IMAP access.
    NeedsMailboxAccess,
}

#[derive(Clone)]
pub(crate) struct MessageImporter {
    resident: ResidentEngine,
}

impl MessageImporter {
    pub(crate) fn new(resident: ResidentEngine) -> Self {
        Self { resident }
    }

    /// File `raw` into the folder stored as `folder_id` in `account_id`,
    /// dated `received_at` (unix seconds) and read when `seen`.
    pub(crate) async fn import(
        &self,
        account_id: &str,
        folder_id: &str,
        raw: Bytes,
        received_at: Option<i64>,
        seen: bool,
    ) -> Result<Imported, ImportError> {
        let action_account = self
            .resident
            .action_account(account_id)
            .await
            .map_err(ImportError::Attach)?;
        let native = match action_account.containers.native_for_storage_id(folder_id) {
            Some(native) => native.to_string(),
            None => action_account
                .refresh_containers()
                .await
                .map_err(ImportError::Attach)?
                .native_for_storage_id(folder_id)
                .map(str::to_string)
                .ok_or(ImportError::FolderNotFound)?,
        };
        let account = AccountId(account_id.to_string());
        match action_account.provider {
            ConduitProviderKind::Gmail | ConduitProviderKind::Imap => {
                action_account
                    .engine
                    .import_raw_message(&account, ContainerId(native), raw, received_at, seen)
                    .map_err(ImportError::Engine)?
                    .await
                    .map_err(ImportError::Account)?;
                Ok(Imported::Filed)
            }
            ConduitProviderKind::Graph => {
                let containers = action_account
                    .engine
                    .containers_list(&account)
                    .await
                    .map_err(ImportError::Engine)?;
                let path =
                    imap_path_for(&containers, &native).ok_or(ImportError::FolderNotFound)?;
                let access = match self.resident.exchange_imap_access(account_id).await {
                    Ok(access) => access,
                    Err(super::factory::ExchangeImapAccessError::NotGranted(detail)) => {
                        log::info!("[message.copy_to_account] no IMAP token: {detail}");
                        return Ok(Imported::NeedsMailboxAccess);
                    }
                    Err(error) => return Err(ImportError::Credentials(error.to_string())),
                };
                match conduit_imap::import_into_folder_path(
                    &access.config,
                    &access.credentials,
                    &path,
                    &raw,
                    received_at,
                    seen,
                )
                .await
                {
                    Ok(()) => Ok(Imported::Filed),
                    // A token was issued, yet Exchange turned the login down:
                    // IMAP is switched off for this mailbox.
                    Err(error) if matches!(error.kind(), AccountErrorKind::Authentication(_)) => {
                        log::info!("[message.copy_to_account] IMAP login refused: {error}");
                        Ok(Imported::NeedsMailboxAccess)
                    }
                    Err(error) => Err(ImportError::Account(error)),
                }
            }
            ConduitProviderKind::Jmap => Err(ImportError::Unsupported),
        }
    }
}

/// The IMAP path of the Graph folder `native`: its display name under each
/// ancestor's, from the top of the mailbox. Exchange shows the inbox as
/// `INBOX` over IMAP whatever its display name, so that segment is fixed.
fn imap_path_for(containers: &ContainerList, native: &str) -> Option<Vec<String>> {
    let segment = |container: &Container| {
        if container.role == Some(FolderRole::Inbox) {
            "INBOX".to_string()
        } else {
            container.name.clone()
        }
    };
    let mut current = containers
        .containers
        .iter()
        .find(|container| container.native_id == native)?;
    let mut path = vec![segment(current)];
    // A folder tree deeper than this is a cycle in the listing, not a mailbox.
    for _ in 0..64 {
        let Some(parent) = current.parent.as_ref() else {
            break;
        };
        let Some(next) = containers
            .containers
            .iter()
            .find(|container| &container.id == parent)
        else {
            break;
        };
        path.push(segment(next));
        current = next;
    }
    path.reverse();
    Some(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use conduit_types::{ContainerKind, ProtocolKind, Provenance};

    fn folder(id: &str, name: &str, parent: Option<&str>, role: Option<FolderRole>) -> Container {
        Container::new(
            ContainerId(id.to_string()),
            ContainerKind::Folder,
            role,
            Provenance {
                provider: ProtocolKind::Graph,
                kind: ContainerKind::Folder,
                native: id.to_string(),
            },
            name.to_string(),
            parent.map(|parent| ContainerId(parent.to_string())),
        )
    }

    #[test]
    fn a_graph_folder_maps_to_its_imap_path_with_the_inbox_as_inbox() {
        let containers = ContainerList::complete(vec![
            folder("inbox", "Boîte de réception", None, Some(FolderRole::Inbox)),
            folder("invoices", "Factures", Some("inbox"), None),
            folder("projects", "Projets", None, None),
            folder("y2026", "2026", Some("projects"), None),
        ]);

        assert_eq!(
            imap_path_for(&containers, "inbox"),
            Some(vec!["INBOX".to_string()])
        );
        assert_eq!(
            imap_path_for(&containers, "invoices"),
            Some(vec!["INBOX".to_string(), "Factures".to_string()])
        );
        assert_eq!(
            imap_path_for(&containers, "y2026"),
            Some(vec!["Projets".to_string(), "2026".to_string()])
        );
        assert_eq!(imap_path_for(&containers, "missing"), None);
    }
}
