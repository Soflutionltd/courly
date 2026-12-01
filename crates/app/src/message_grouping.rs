//! Whether the mail list groups the messages of a folder into conversations
//! or shows one row per message, kept in the `message_grouping` setting.
//!
//! As in Outlook, the choice is made for every folder at once, and a folder
//! can be set apart from it. Sent is set apart until the reader decides
//! otherwise: what one sent is read one message at a time, each mail its
//! own row, not folded into the conversation it answered.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// Where the list shows conversations, and where one row per message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageGrouping {
    /// The choice for every folder not listed in `folders`.
    conversations: bool,
    /// Folders set apart, by folder id, with their own choice.
    #[serde(default)]
    folders: BTreeMap<String, bool>,
}

impl Default for MessageGrouping {
    fn default() -> Self {
        Self {
            conversations: true,
            folders: BTreeMap::from([("SENT".to_owned(), false)]),
        }
    }
}

impl MessageGrouping {
    /// Read the setting. Nothing stored, or a value that cannot be read, is
    /// the default.
    pub fn parse(stored: Option<&str>) -> Self {
        let Some(stored) = stored else {
            return Self::default();
        };
        serde_json::from_str(stored).unwrap_or_else(|error| {
            log::warn!("message_grouping: unreadable setting, using the default: {error}");
            Self::default()
        })
    }

    /// The value to store.
    pub fn to_setting(&self) -> String {
        serde_json::to_string(self).unwrap_or_else(|error| {
            log::error!("message_grouping: could not be written: {error}");
            String::new()
        })
    }

    /// The choice for every folder.
    pub fn conversations_everywhere(&self) -> bool {
        self.conversations
    }

    /// Whether the folder `folder_id` shows conversations.
    pub fn shows_conversations(&self, folder_id: &str) -> bool {
        self.folders
            .get(folder_id)
            .copied()
            .unwrap_or(self.conversations)
    }

    /// Make the choice for every folder, as Outlook's "All mailboxes" does:
    /// no folder stays set apart.
    pub fn set_everywhere(&mut self, conversations: bool) {
        self.conversations = conversations;
        self.folders.clear();
    }

    /// Make the choice for one folder. A folder that ends up with the same
    /// choice as every other is no longer set apart.
    pub fn set_for_folder(&mut self, folder_id: &str, conversations: bool) {
        if conversations == self.conversations {
            self.folders.remove(folder_id);
        } else {
            self.folders.insert(folder_id.to_owned(), conversations);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn by_default_sent_lists_messages_and_the_rest_conversations() {
        let grouping = MessageGrouping::parse(None);
        assert!(!grouping.shows_conversations("SENT"));
        assert!(grouping.shows_conversations("INBOX"));
        assert!(grouping.conversations_everywhere());
    }

    #[test]
    fn the_choice_for_every_folder_overrides_the_folders_set_apart() {
        let mut grouping = MessageGrouping::default();
        grouping.set_everywhere(true);
        assert!(grouping.shows_conversations("SENT"));

        grouping.set_for_folder("SENT", false);
        assert!(!grouping.shows_conversations("SENT"));
        assert!(grouping.shows_conversations("INBOX"));

        grouping.set_everywhere(false);
        assert!(!grouping.shows_conversations("INBOX"));
        // A folder set back to the choice of every folder is no longer apart.
        grouping.set_for_folder("INBOX", false);
        grouping.set_everywhere(true);
        assert!(grouping.shows_conversations("INBOX"));
    }

    #[test]
    fn the_setting_round_trips_and_survives_garbage() {
        let mut grouping = MessageGrouping::default();
        grouping.set_for_folder("g-devis", false);
        assert_eq!(
            MessageGrouping::parse(Some(&grouping.to_setting())),
            grouping
        );
        assert_eq!(
            MessageGrouping::parse(Some("not json")),
            MessageGrouping::default()
        );
    }
}
