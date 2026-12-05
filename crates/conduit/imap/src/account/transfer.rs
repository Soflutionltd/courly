//! A long IMAP session that moves a whole mailbox.
//!
//! The mailbox migration reads every message of every folder from one server
//! and appends them to another, thousands of commands in a row. Opening a
//! connection per message (as the one-shot cross-account import does) would
//! cost a TLS handshake and a login each time and trip the connection limits
//! of hosted servers, so this session logs in once and keeps the connection:
//! it lists mailboxes, inventories a folder without reading bodies, reads one
//! message's octets, creates missing folders, appends, and looks a message up
//! by its `Message-ID` so a resumed migration never files a message twice.

use std::time::Duration;

use conduit_types::{AccountError, AccountOperation, TransmissionState};

use super::account_error_with;
use super::error::ImapErrorContext;
use super::pim::{append_received, imap_date_time, pim_malformed};
use crate::types::mailbox::SpecialUse;
use crate::types::{
    FetchAttr, FetchResponse, Flag, MailboxAttribute, MailboxInfo, SequenceSet, StatusItem,
};
use crate::{AuthPolicy, Credentials, ImapConfig, ImapConnection};

/// UIDs fetched per `UID FETCH` while inventorying a folder: small enough
/// to keep each response short, large enough that a 50,000-message folder
/// costs a hundred round trips.
const INVENTORY_CHUNK: usize = 500;

/// The role a folder plays, so the destination's own Sent or Trash receives
/// the source's, whatever either server calls it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransferRole {
    Inbox,
    Sent,
    Drafts,
    Trash,
    Junk,
    Archive,
}

/// One mailbox as `LIST` showed it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransferMailbox {
    /// The server's own name, as `SELECT` and `APPEND` take it.
    pub name: String,
    /// The name split on the hierarchy delimiter, from the top.
    pub path: Vec<String>,
    pub role: Option<TransferRole>,
    /// `false` for a `\Noselect` container that holds folders, not mail.
    pub selectable: bool,
    /// A view over mail filed elsewhere (`\All`, `\Flagged`, `\Important`):
    /// copying it would file every message a second time.
    pub virtual_view: bool,
}

/// What reading one message came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FetchedRaw {
    /// The message's octets.
    Message(Vec<u8>),
    /// The message was removed since the folder was inventoried.
    Gone,
    /// The folder's `UIDVALIDITY` changed: its UIDs now name other messages,
    /// so the folder has to be inventoried again.
    UidValidityChanged,
}

/// One message of an inventoried folder, read without its body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransferEntry {
    pub uid: u32,
    /// `INTERNALDATE` in unix seconds: when the message arrived.
    pub internal_date: Option<i64>,
    pub seen: bool,
    pub size: u64,
    /// The `Message-ID` header with its angle brackets.
    pub message_id: Option<String>,
}

/// Every message a folder holds, under the `UIDVALIDITY` its UIDs belong to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransferInventory {
    pub uid_validity: u32,
    pub entries: Vec<TransferEntry>,
}

/// The UIDs a folder holds above a given one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransferUids {
    pub uid_validity: u32,
    /// Ascending.
    pub uids: Vec<u32>,
}

/// How a message already filed at the destination is recognized.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TransferProbe {
    /// By its `Message-ID` header.
    MessageId(String),
    /// A message without one: by the day it arrived and its exact size.
    DateAndSize { internal_date: i64, size: u64 },
}

/// A logged-in IMAP connection kept for the length of a migration step.
pub struct TransferSession {
    conn: ImapConnection,
    timeout: Duration,
    selected: Option<String>,
}

fn context(operation: AccountOperation) -> ImapErrorContext {
    ImapErrorContext::operation(operation)
}

impl TransferSession {
    /// Connect and log in.
    ///
    /// # Errors
    ///
    /// The connection or authentication failure.
    pub async fn open(
        config: &ImapConfig,
        credentials: &Credentials,
        policy: &AuthPolicy,
    ) -> Result<Self, AccountError> {
        let (conn, _) = config
            .connect_authenticated_metered(credentials, policy, None, None)
            .await
            .map_err(|error| {
                account_error_with(
                    error.with_attempt(TransmissionState::Unsent),
                    context(AccountOperation::ContainersList),
                )
            })?;
        Ok(Self {
            conn,
            timeout: config.command_timeout,
            selected: None,
        })
    }

    /// Every mailbox the account holds.
    ///
    /// # Errors
    ///
    /// The `LIST` failure.
    pub async fn mailboxes(&self) -> Result<Vec<TransferMailbox>, AccountError> {
        let listed = self
            .conn
            .list("", "*", self.timeout)
            .await
            .map_err(|error| {
                account_error_with(error, context(AccountOperation::ContainersList))
            })?;
        Ok(listed
            .iter()
            .filter(|info| {
                !info
                    .attributes
                    .iter()
                    .any(|attribute| matches!(attribute, MailboxAttribute::NonExistent))
            })
            .map(transfer_mailbox)
            .collect())
    }

    /// Every message of `mailbox`: UID, arrival date, read state, size and
    /// `Message-ID`, read in chunks and without any body. The folder is
    /// opened read-only, so inventorying it never changes a flag.
    ///
    /// # Errors
    ///
    /// The `EXAMINE`, `SEARCH` or `FETCH` failure, or a server that gives
    /// the folder no `UIDVALIDITY` (its UIDs could not be trusted later).
    pub async fn inventory(&mut self, mailbox: &str) -> Result<TransferInventory, AccountError> {
        let operation = AccountOperation::SyncInventory;
        let selected = self
            .conn
            .examine(mailbox, self.timeout)
            .await
            .map_err(|error| account_error_with(error, context(operation)))?;
        self.selected = None;
        let uid_validity = selected
            .uid_validity
            .ok_or_else(|| pim_malformed(operation, "the server gave the folder no UIDVALIDITY"))?;
        if selected.exists == 0 {
            return Ok(TransferInventory {
                uid_validity,
                entries: Vec::new(),
            });
        }
        let mut uids = self
            .conn
            .uid_search("ALL", self.timeout)
            .await
            .map_err(|error| account_error_with(error, context(operation)))?
            .ids;
        uids.sort_unstable();
        uids.dedup();
        let items = [
            FetchAttr::Uid,
            FetchAttr::Flags,
            FetchAttr::InternalDate,
            FetchAttr::Rfc822Size,
            FetchAttr::BodySection {
                peek: true,
                section: Some("HEADER.FIELDS (MESSAGE-ID)".to_owned()),
                partial: None,
            },
        ];
        let mut entries = Vec::with_capacity(uids.len());
        for chunk in uids.chunks(INVENTORY_CHUNK) {
            let set = uid_set(chunk).map_err(|detail| pim_malformed(operation, detail))?;
            let fetched = self
                .conn
                .uid_fetch(&set, &items, self.timeout)
                .await
                .map_err(|error| account_error_with(error, context(operation)))?;
            entries.extend(fetched.into_iter().filter_map(transfer_entry));
        }
        entries.sort_unstable_by_key(|entry| entry.uid);
        Ok(TransferInventory {
            uid_validity,
            entries,
        })
    }

    /// The UIDs of `mailbox` above `after_uid`, under the folder's current
    /// `UIDVALIDITY`, with no other attribute: what a backup that already
    /// holds everything up to `after_uid` still has to read. The folder is
    /// opened read-only.
    ///
    /// # Errors
    ///
    /// The `EXAMINE` or `SEARCH` failure, or a server that gives the folder
    /// no `UIDVALIDITY`.
    pub async fn uids_after(
        &mut self,
        mailbox: &str,
        after_uid: u32,
    ) -> Result<TransferUids, AccountError> {
        let operation = AccountOperation::SyncInventory;
        let selected = self
            .conn
            .examine(mailbox, self.timeout)
            .await
            .map_err(|error| account_error_with(error, context(operation)))?;
        self.selected = Some(mailbox.to_owned());
        let uid_validity = selected
            .uid_validity
            .ok_or_else(|| pim_malformed(operation, "the server gave the folder no UIDVALIDITY"))?;
        if selected.exists == 0 {
            return Ok(TransferUids {
                uid_validity,
                uids: Vec::new(),
            });
        }
        // `UID n:*` always matches the highest UID, even below `n`: the
        // filter below drops it.
        let first = after_uid.saturating_add(1);
        let mut uids: Vec<u32> = self
            .conn
            .uid_search(&format!("UID {first}:*"), self.timeout)
            .await
            .map_err(|error| account_error_with(error, context(operation)))?
            .ids
            .into_iter()
            .filter(|uid| *uid > after_uid)
            .collect();
        uids.sort_unstable();
        uids.dedup();
        Ok(TransferUids { uid_validity, uids })
    }

    /// The whole message `uid` of `mailbox`, as the server stores it.
    ///
    /// # Errors
    ///
    /// The `EXAMINE` or `FETCH` failure.
    pub async fn fetch_raw(
        &mut self,
        mailbox: &str,
        uid_validity: u32,
        uid: u32,
    ) -> Result<FetchedRaw, AccountError> {
        let operation = AccountOperation::OpenRawRfc822;
        if self.selected.as_deref() != Some(mailbox) {
            let selected = self
                .conn
                .examine(mailbox, self.timeout)
                .await
                .map_err(|error| account_error_with(error, context(operation)))?;
            if selected.uid_validity != Some(uid_validity) {
                self.selected = None;
                return Ok(FetchedRaw::UidValidityChanged);
            }
            self.selected = Some(mailbox.to_owned());
        }
        let set = uid_set(&[uid]).map_err(|detail| pim_malformed(operation, detail))?;
        let fetched = self
            .conn
            .uid_fetch(
                &set,
                &[
                    FetchAttr::Uid,
                    FetchAttr::BodySection {
                        peek: true,
                        section: None,
                        partial: None,
                    },
                ],
                self.timeout,
            )
            .await
            .map_err(|error| account_error_with(error, context(operation)))?;
        Ok(fetched
            .into_iter()
            .find(|response| response.uid == Some(uid))
            .and_then(|response| {
                response
                    .body_sections
                    .into_iter()
                    .find_map(|section| section.data)
            })
            .map_or(FetchedRaw::Gone, FetchedRaw::Message))
    }

    /// The mailbox reached by `path`, created level by level when missing.
    /// Returns its server name.
    ///
    /// # Errors
    ///
    /// The `LIST` or `CREATE` failure, or an empty path.
    pub async fn ensure_mailbox(&mut self, path: &[String]) -> Result<String, AccountError> {
        let operation = AccountOperation::ContainerCreate;
        if path.is_empty() {
            return Err(pim_malformed(operation, "empty folder path"));
        }
        let infos = self
            .conn
            .list("", "*", self.timeout)
            .await
            .map_err(|error| account_error_with(error, context(operation)))?;
        let listed: Vec<TransferMailbox> = infos.iter().map(transfer_mailbox).collect();
        if let Some(found) = find_by_path(&listed, path) {
            return Ok(found.name.clone());
        }
        let delimiter = infos.iter().find_map(|info| info.delimiter).unwrap_or('/');
        let mut created = String::new();
        for depth in 1..=path.len() {
            let prefix = &path[..depth];
            if let Some(found) = find_by_path(&listed, prefix) {
                created.clone_from(&found.name);
                continue;
            }
            created = if created.is_empty() {
                prefix[depth - 1].clone()
            } else {
                format!("{created}{delimiter}{}", prefix[depth - 1])
            };
            self.conn
                .create(&created, self.timeout)
                .await
                .map_err(|error| account_error_with(error, context(operation)))?;
        }
        Ok(created)
    }

    /// File `raw` into `mailbox` as received mail dated `received_at`.
    ///
    /// # Errors
    ///
    /// The `APPEND` failure.
    pub async fn append(
        &mut self,
        mailbox: &str,
        raw: &[u8],
        received_at: Option<i64>,
        seen: bool,
    ) -> Result<(), AccountError> {
        append_received(&self.conn, mailbox, raw, received_at, seen, self.timeout)
            .await
            .map_err(|error| account_error_with(error, context(AccountOperation::ImportMessage)))
    }

    /// Whether `mailbox` already holds the message `probe` describes.
    ///
    /// # Errors
    ///
    /// The `SELECT` or `SEARCH` failure.
    pub async fn contains(
        &mut self,
        mailbox: &str,
        probe: &TransferProbe,
    ) -> Result<bool, AccountError> {
        let operation = AccountOperation::SearchMessages;
        let Some(criteria) = search_criteria(probe) else {
            return Ok(false);
        };
        if self.selected.as_deref() != Some(mailbox) {
            self.conn
                .examine(mailbox, self.timeout)
                .await
                .map_err(|error| account_error_with(error, context(operation)))?;
            self.selected = Some(mailbox.to_owned());
        }
        let found = self
            .conn
            .uid_search(criteria, self.timeout)
            .await
            .map_err(|error| account_error_with(error, context(operation)))?;
        Ok(!found.ids.is_empty())
    }

    /// How many messages `mailbox` holds.
    ///
    /// # Errors
    ///
    /// The `STATUS` failure, or an answer without a count.
    pub async fn message_count(&mut self, mailbox: &str) -> Result<u32, AccountError> {
        let operation = AccountOperation::ContainersList;
        // RFC 3501 Section 6.3.10: STATUS on the selected mailbox is
        // discouraged, so leave it first.
        if self.selected.is_some() {
            let _ = self.conn.unselect(self.timeout).await;
            self.selected = None;
        }
        let status = self
            .conn
            .status(mailbox, "MESSAGES", self.timeout)
            .await
            .map_err(|error| account_error_with(error, context(operation)))?;
        status
            .items
            .iter()
            .find_map(|item| match item {
                StatusItem::Messages(count) => Some(*count),
                _ => None,
            })
            .ok_or_else(|| pim_malformed(operation, "STATUS gave no MESSAGES count"))
    }

    /// Log out. The session is over whatever the server answers.
    pub async fn close(self) {
        let _ = self.conn.logout().await;
    }
}

fn transfer_mailbox(info: &MailboxInfo) -> TransferMailbox {
    let name = info.name.as_str().to_owned();
    let path = match info.delimiter {
        Some(delimiter) => name.split(delimiter).map(str::to_owned).collect(),
        None => vec![name.clone()],
    };
    let role = if name.eq_ignore_ascii_case("INBOX") {
        Some(TransferRole::Inbox)
    } else {
        match info.special_use() {
            Some(SpecialUse::Inbox) => Some(TransferRole::Inbox),
            Some(SpecialUse::Sent) => Some(TransferRole::Sent),
            Some(SpecialUse::Drafts) => Some(TransferRole::Drafts),
            Some(SpecialUse::Trash) => Some(TransferRole::Trash),
            Some(SpecialUse::Junk) => Some(TransferRole::Junk),
            Some(SpecialUse::Archive) => Some(TransferRole::Archive),
            _ => None,
        }
    };
    let selectable = !info
        .attributes
        .iter()
        .any(|attribute| matches!(attribute, MailboxAttribute::NoSelect));
    let virtual_view = matches!(
        info.special_use(),
        Some(SpecialUse::All | SpecialUse::Flagged | SpecialUse::Important)
    );
    TransferMailbox {
        name,
        path,
        role,
        selectable,
        virtual_view,
    }
}

/// The listed mailbox whose path matches `path`, ignoring case
/// (`INBOX` per RFC 3501 Section 5.1, the rest as Exchange does).
fn find_by_path<'a>(listed: &'a [TransferMailbox], path: &[String]) -> Option<&'a TransferMailbox> {
    listed.iter().find(|mailbox| {
        mailbox.path.len() == path.len()
            && mailbox
                .path
                .iter()
                .zip(path)
                .all(|(listed, wanted)| listed.to_lowercase() == wanted.to_lowercase())
    })
}

fn uid_set(uids: &[u32]) -> Result<SequenceSet, String> {
    let joined = uids
        .iter()
        .map(u32::to_string)
        .collect::<Vec<_>>()
        .join(",");
    SequenceSet::new(joined).map_err(|error| error.to_string())
}

fn transfer_entry(response: FetchResponse) -> Option<TransferEntry> {
    let uid = response.uid?;
    let seen = response
        .flags
        .as_deref()
        .is_some_and(|flags| flags.iter().any(|flag| matches!(flag, Flag::Seen)));
    let message_id = response
        .body_sections
        .iter()
        .find_map(|section| section.data.as_deref())
        .and_then(message_id_from_header);
    Some(TransferEntry {
        uid,
        internal_date: response
            .internal_date
            .as_deref()
            .and_then(parse_internal_date),
        seen,
        size: response.rfc822_size.unwrap_or_default(),
        message_id,
    })
}

/// The `INTERNALDATE` form, `"17-Jul-1996 02:44:25 -0700"` (the day may be
/// space-padded), in unix seconds.
pub(crate) fn parse_internal_date(value: &str) -> Option<i64> {
    jiff::fmt::strtime::parse("%d-%b-%Y %H:%M:%S %z", value.trim())
        .ok()?
        .to_timestamp()
        .ok()
        .map(jiff::Timestamp::as_second)
}

/// The `Message-ID` of a `HEADER.FIELDS (MESSAGE-ID)` section, unfolded,
/// with its angle brackets. Anything that would not survive as a quoted
/// IMAP search string is treated as no Message-ID at all.
fn message_id_from_header(header: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(header);
    let mut value: Option<String> = None;
    for line in text.split("\r\n").flat_map(|line| line.split('\n')) {
        if let Some(current) = value.as_mut() {
            if line.starts_with([' ', '\t']) {
                current.push_str(line.trim());
                continue;
            }
            break;
        }
        let Some((name, rest)) = line.split_once(':') else {
            continue;
        };
        if name.trim().eq_ignore_ascii_case("message-id") {
            value = Some(rest.trim().to_owned());
        }
    }
    let value = value?;
    let start = value.find('<')?;
    let end = value[start..].find('>')? + start;
    let id = &value[start..=end];
    let printable = id
        .chars()
        .all(|character| character.is_ascii_graphic() && character != '"' && character != '\\');
    (id.len() > 2 && printable).then(|| id.to_owned())
}

fn search_criteria(probe: &TransferProbe) -> Option<String> {
    match probe {
        TransferProbe::MessageId(id) => {
            let printable = id.chars().all(|character| {
                character.is_ascii_graphic() && character != '"' && character != '\\'
            });
            printable.then(|| format!("HEADER Message-ID \"{id}\""))
        }
        TransferProbe::DateAndSize {
            internal_date,
            size,
        } => {
            // `ON` compares the internal date's day; `imap_date_time` gives
            // `"07-Jul-1996 02:44:25 +0000"`, whose first word is that day.
            let stamp = imap_date_time(*internal_date);
            let day = stamp.split(' ').next()?.to_owned();
            Some(format!(
                "ON {day} LARGER {} SMALLER {}",
                size.saturating_sub(1),
                size.saturating_add(1)
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::MailboxName;

    fn listed(name: &str, attributes: Vec<MailboxAttribute>) -> MailboxInfo {
        MailboxInfo {
            name: MailboxName::new(name.to_owned()).expect("valid mailbox name"),
            delimiter: Some('/'),
            attributes,
            ..MailboxInfo::default()
        }
    }

    #[test]
    fn a_listed_mailbox_carries_its_path_role_and_selectability() {
        let inbox = transfer_mailbox(&listed("INBOX", Vec::new()));
        assert_eq!(inbox.role, Some(TransferRole::Inbox));
        assert_eq!(inbox.path, vec!["INBOX".to_owned()]);

        let sent = transfer_mailbox(&listed("Envoyés", vec![MailboxAttribute::Sent]));
        assert_eq!(sent.role, Some(TransferRole::Sent));

        let nested = transfer_mailbox(&listed("Clients/2026", Vec::new()));
        assert_eq!(nested.path, vec!["Clients".to_owned(), "2026".to_owned()]);
        assert_eq!(nested.role, None);
        assert!(nested.selectable);

        let container = transfer_mailbox(&listed("Clients", vec![MailboxAttribute::NoSelect]));
        assert!(!container.selectable);

        let all_mail = transfer_mailbox(&listed("[Gmail]/All Mail", vec![MailboxAttribute::All]));
        assert!(all_mail.virtual_view);
        assert!(!nested.virtual_view);
    }

    #[test]
    fn a_path_finds_its_mailbox_whatever_the_case() {
        let mailboxes = vec![
            transfer_mailbox(&listed("INBOX", Vec::new())),
            transfer_mailbox(&listed("Clients/Factures", Vec::new())),
        ];
        let path = |segments: &[&str]| -> Vec<String> {
            segments
                .iter()
                .map(|segment| (*segment).to_owned())
                .collect()
        };
        assert_eq!(
            find_by_path(&mailboxes, &path(&["inbox"])).map(|found| found.name.as_str()),
            Some("INBOX")
        );
        assert_eq!(
            find_by_path(&mailboxes, &path(&["clients", "factures"]))
                .map(|found| found.name.as_str()),
            Some("Clients/Factures")
        );
        assert!(find_by_path(&mailboxes, &path(&["Factures"])).is_none());
    }

    #[test]
    fn an_internal_date_reads_as_unix_seconds() {
        assert_eq!(
            parse_internal_date("17-Jul-1996 02:44:25 -0700"),
            Some(837_596_665)
        );
        assert_eq!(
            parse_internal_date(" 7-Jul-1996 02:44:25 +0000"),
            Some(836_707_465)
        );
        assert_eq!(parse_internal_date("not a date"), None);
    }

    #[test]
    fn the_message_id_comes_out_of_a_folded_header() {
        assert_eq!(
            message_id_from_header(b"Message-ID: <abc@example.test>\r\n\r\n"),
            Some("<abc@example.test>".to_owned())
        );
        assert_eq!(
            message_id_from_header(b"message-id:\r\n <folded@example.test>\r\n\r\n"),
            Some("<folded@example.test>".to_owned())
        );
        assert_eq!(message_id_from_header(b"\r\n"), None);
        assert_eq!(
            message_id_from_header(b"Message-ID: <bad\"quote@example.test>\r\n"),
            None
        );
    }

    #[test]
    fn a_probe_turns_into_search_criteria() {
        assert_eq!(
            search_criteria(&TransferProbe::MessageId("<a@b.test>".to_owned())),
            Some("HEADER Message-ID \"<a@b.test>\"".to_owned())
        );
        assert_eq!(
            search_criteria(&TransferProbe::DateAndSize {
                internal_date: 836_707_465,
                size: 2048,
            }),
            Some("ON 07-Jul-1996 LARGER 2047 SMALLER 2049".to_owned())
        );
    }

    #[test]
    fn a_uid_list_becomes_a_sequence_set() {
        assert_eq!(
            uid_set(&[3, 4, 9]).map(SequenceSet::into_inner),
            Ok("3,4,9".to_owned())
        );
    }
}
