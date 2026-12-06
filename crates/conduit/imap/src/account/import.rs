//! One-shot import into a mailbox this crate does not sync.
//!
//! A Microsoft 365 mailbox is synced through Graph, which cannot file a
//! message as received mail with its original date: Graph creates every
//! message it is handed as a draft. Exchange's IMAP endpoint can, through
//! `APPEND` with an internal date, so a cross-account move into such a
//! mailbox opens a short IMAP session here, finds the destination by the
//! folder path the Graph side knows, appends, and logs out.

use conduit_types::{AccountError, AccountOperation, TransmissionState};

use super::account_error_with;
use super::error::ImapErrorContext;
use super::pim::{append_received, pim_malformed};
use crate::types::MailboxInfo;
use crate::{AuthPolicy, Credentials, ImapConfig};

/// File `raw` into the mailbox reached by `folder_path` (display names from
/// the top of the mailbox, `INBOX` for the inbox), as received mail dated
/// `received_at` (unix seconds), read when `seen`.
///
/// # Errors
///
/// Returns the connection or authentication failure (an account whose IMAP
/// access is switched off fails here), a malformed-request error when no
/// mailbox matches `folder_path`, or the `APPEND` failure.
pub async fn import_into_folder_path(
    config: &ImapConfig,
    credentials: &Credentials,
    folder_path: &[String],
    raw: &[u8],
    received_at: Option<i64>,
    seen: bool,
) -> Result<(), AccountError> {
    let operation = AccountOperation::ImportMessage;
    let unsent = |error: crate::Error| {
        account_error_with(
            error.with_attempt(TransmissionState::Unsent),
            ImapErrorContext::operation(operation),
        )
    };
    let (conn, _) = config
        .connect_authenticated_metered(credentials, &AuthPolicy::default(), None, None)
        .await
        .map_err(unsent)?;
    let outcome = async {
        let folders = conn
            .list("", "*", config.command_timeout)
            .await
            .map_err(unsent)?;
        let mailbox = mailbox_for_path(&folders, folder_path).ok_or_else(|| {
            pim_malformed(
                operation,
                format!(
                    "no IMAP mailbox matches the destination folder path ({} segments)",
                    folder_path.len()
                ),
            )
        })?;
        append_received(
            &conn,
            &mailbox,
            raw,
            received_at,
            seen,
            config.command_timeout,
        )
        .await
        .map_err(|error| account_error_with(error, ImapErrorContext::operation(operation)))
    }
    .await;
    // The message is filed or not by now; a failed LOGOUT changes neither.
    let _ = conn.logout().await;
    outcome
}

/// The listed mailbox whose hierarchy matches `path` segment by segment.
/// `INBOX` matches case-insensitively (RFC 3501 Section 5.1); other names
/// match ignoring case too, since Exchange treats folder names that way.
fn mailbox_for_path(folders: &[MailboxInfo], path: &[String]) -> Option<String> {
    if path.is_empty() {
        return None;
    }
    folders
        .iter()
        .find(|info| {
            let name = info.name.as_str();
            let segments: Vec<&str> = match info.delimiter {
                Some(delimiter) => name.split(delimiter).collect(),
                None => vec![name],
            };
            segments.len() == path.len()
                && segments
                    .iter()
                    .zip(path)
                    .all(|(listed, wanted)| listed.to_lowercase() == wanted.to_lowercase())
        })
        .map(|info| info.name.as_str().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::MailboxName;

    fn listed(name: &str) -> MailboxInfo {
        MailboxInfo {
            name: MailboxName::new(name.to_owned()).expect("valid mailbox name"),
            delimiter: Some('/'),
            ..MailboxInfo::default()
        }
    }

    #[test]
    fn a_folder_path_finds_its_mailbox_whatever_the_case() {
        let folders = vec![
            listed("INBOX"),
            listed("INBOX/Factures"),
            listed("Archives"),
            listed("Archives/2026"),
        ];
        let path = |segments: &[&str]| -> Vec<String> {
            segments
                .iter()
                .map(|segment| (*segment).to_owned())
                .collect()
        };

        assert_eq!(
            mailbox_for_path(&folders, &path(&["INBOX"])).as_deref(),
            Some("INBOX")
        );
        assert_eq!(
            mailbox_for_path(&folders, &path(&["Inbox", "factures"])).as_deref(),
            Some("INBOX/Factures")
        );
        assert_eq!(
            mailbox_for_path(&folders, &path(&["Archives", "2026"])).as_deref(),
            Some("Archives/2026")
        );
        assert_eq!(mailbox_for_path(&folders, &path(&["2026"])), None);
        assert_eq!(mailbox_for_path(&folders, &[]), None);
    }
}
