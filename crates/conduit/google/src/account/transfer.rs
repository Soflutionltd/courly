//! A long Gmail session that moves a whole mailbox.
//!
//! The counterpart of `conduit_imap::TransferSession` for an account reached
//! over the Gmail API: it lists labels, lists every message id, reads one
//! message's octets with its labels, files messages with `messages.import`,
//! creates missing labels, and looks a message up by its `Message-ID`.
//!
//! It registers its own rate limit, apart from the resident account's, so a
//! backup never starves the interactive traffic of its budget.

use std::collections::HashMap;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use bytes::Bytes;
use conduit_types::{AccountError, AccountOperation};

use super::GoogleAccountFactory;
use super::error::{GmailErrorContext, into_account_error};
use super::inventory::raw_bytes;
use super::mutation::is_not_found;
use crate::client::GmailClient;

/// Ids per `messages.list` page, the most Gmail returns.
const PAGE: u32 = 500;
const LABEL_UNREAD: &str = "UNREAD";

/// One label, as `labels.list` showed it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GmailTransferLabel {
    pub id: String,
    /// The full name; `/` separates nested labels.
    pub name: String,
    /// Made by the user, as opposed to one of Gmail's own.
    pub user: bool,
}

/// One message with its octets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GmailTransferMessage {
    pub raw: Bytes,
    pub label_ids: Vec<String>,
    /// When the message arrived, in unix seconds.
    pub received_at: Option<i64>,
}

/// A Gmail account opened for the length of a transfer.
pub struct GmailTransfer {
    client: GmailClient,
    /// The mailbox's labels by lowercase name, read on first use.
    labels: Option<HashMap<String, String>>,
}

impl GoogleAccountFactory {
    /// Open the account for a transfer. `account_id` names its rate limit.
    #[must_use]
    pub fn transfer(&self, account_id: &str) -> GmailTransfer {
        let scope = conduit_net::AccountId(format!("{account_id}#transfer"));
        GmailTransfer {
            client: self.client.for_account(scope),
            labels: None,
        }
    }
}

/// A query matching the message whose `Message-ID` is `message_id`, Spam and
/// Trash searched too when `anywhere`. `None` for an id Gmail's search cannot
/// express.
fn message_id_query(message_id: &str, anywhere: bool) -> Option<String> {
    let id = message_id
        .trim()
        .trim_start_matches('<')
        .trim_end_matches('>');
    let plain = !id.is_empty()
        && !id
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || matches!(c, '"' | '(' | ')' | '{' | '}'));
    let within = if anywhere { "" } else { " -in:trash -in:spam" };
    plain.then(|| format!("rfc822msgid:{id}{within}"))
}

impl GmailTransfer {
    /// Every label of the mailbox.
    ///
    /// # Errors
    ///
    /// The `labels.list` failure.
    pub async fn labels(&self) -> Result<Vec<GmailTransferLabel>, AccountError> {
        let labels = self
            .client
            .list_labels()
            .await
            .map_err(|error| into_account_error(error, GmailErrorContext::containers_list()))?;
        Ok(labels
            .into_iter()
            .map(|label| GmailTransferLabel {
                user: label.label_type.as_deref() == Some("user"),
                id: label.id,
                name: label.name,
            })
            .collect())
    }

    /// The id of every message of the mailbox, Spam and Trash included.
    ///
    /// # Errors
    ///
    /// The `messages.list` failure.
    pub async fn message_ids(&self) -> Result<Vec<String>, AccountError> {
        let mut ids = Vec::new();
        let mut token: Option<String> = None;
        loop {
            let (stubs, next, _) = self
                .client
                .list_messages(None, Some(PAGE), token.as_deref())
                .await
                .map_err(|error| into_account_error(error, GmailErrorContext::inventory()))?;
            ids.extend(stubs.into_iter().map(|stub| stub.id));
            match next {
                Some(next) if token.as_ref() != Some(&next) => token = Some(next),
                _ => return Ok(ids),
            }
        }
    }

    /// One message's octets, labels and arrival date; `None` when it was
    /// deleted since it was listed.
    ///
    /// # Errors
    ///
    /// The `messages.get` failure.
    pub async fn message(&self, id: &str) -> Result<Option<GmailTransferMessage>, AccountError> {
        let context = || GmailErrorContext::open_raw_rfc822(id);
        let message = match self.client.get_message(id, "raw").await {
            Ok(message) => message,
            Err(error) if is_not_found(&error) => return Ok(None),
            Err(error) => return Err(into_account_error(error, context())),
        };
        let raw = raw_bytes(&message).map_err(|error| into_account_error(error, context()))?;
        Ok(Some(GmailTransferMessage {
            raw,
            received_at: message
                .internal_date
                .as_deref()
                .and_then(|millis| millis.parse::<i64>().ok())
                .map(|millis| millis.div_euclid(1000)),
            label_ids: message.label_ids,
        }))
    }

    /// The id of the user label called `name`, created when missing.
    ///
    /// # Errors
    ///
    /// The `labels.list` or `labels.create` failure.
    pub async fn ensure_label(&mut self, name: &str) -> Result<String, AccountError> {
        if self.labels.is_none() {
            let known = self
                .labels()
                .await?
                .into_iter()
                .map(|label| (label.name.to_lowercase(), label.id))
                .collect();
            self.labels = Some(known);
        }
        let key = name.to_lowercase();
        if let Some(id) = self.labels.as_ref().and_then(|known| known.get(&key)) {
            return Ok(id.clone());
        }
        let label = self
            .client
            .create_label(name, None)
            .await
            .map_err(|error| {
                into_account_error(
                    error,
                    GmailErrorContext::container(AccountOperation::ContainerCreate),
                )
            })?;
        if let Some(known) = self.labels.as_mut() {
            known.insert(key, label.id.clone());
        }
        Ok(label.id)
    }

    /// File `raw` under `label_ids`, unread unless `seen`. Gmail dates it
    /// from its own `Date` header.
    ///
    /// # Errors
    ///
    /// The `messages.import` failure.
    pub async fn import(
        &self,
        raw: &[u8],
        label_ids: &[String],
        seen: bool,
    ) -> Result<(), AccountError> {
        let mut labels = label_ids.to_vec();
        if !seen {
            labels.push(LABEL_UNREAD.to_owned());
        }
        self.client
            .import_message(&URL_SAFE_NO_PAD.encode(raw), &labels)
            .await
            .map(|_| ())
            .map_err(|error| {
                into_account_error(
                    error,
                    GmailErrorContext::mutation(AccountOperation::ImportMessage),
                )
            })
    }

    /// Whether the mailbox holds a message with this `Message-ID`, looking
    /// into Spam and Trash too when `anywhere`.
    ///
    /// # Errors
    ///
    /// The `messages.list` failure.
    pub async fn contains(
        &self,
        message_id: &str,
        anywhere: bool,
    ) -> Result<bool, AccountError> {
        let Some(query) = message_id_query(message_id, anywhere) else {
            return Ok(false);
        };
        let (found, _, _) = self
            .client
            .list_messages(Some(&query), Some(1), None)
            .await
            .map_err(|error| into_account_error(error, GmailErrorContext::search_messages()))?;
        Ok(!found.is_empty())
    }

    /// How many messages carry the label, or the whole mailbox holds when
    /// `label_id` is `None`.
    ///
    /// # Errors
    ///
    /// The `labels.get` or `getProfile` failure.
    pub async fn message_count(&self, label_id: Option<&str>) -> Result<u32, AccountError> {
        self.client
            .message_total(label_id)
            .await
            .map_err(|error| into_account_error(error, GmailErrorContext::containers_list()))
    }

    /// Release the rate limit this session registered.
    pub fn close(self) {
        self.client.detach_account();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_plain_message_id_is_searched() {
        assert_eq!(
            message_id_query(" <a.b@c> ", true).as_deref(),
            Some("rfc822msgid:a.b@c")
        );
        assert_eq!(
            message_id_query("a.b@c", false).as_deref(),
            Some("rfc822msgid:a.b@c -in:trash -in:spam")
        );
        for refused in ["<>", "<a b@c>", "<a@c> OR in:anywhere", "a\")@c"] {
            assert_eq!(message_id_query(refused, true), None);
        }
    }
}
