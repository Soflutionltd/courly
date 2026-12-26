//! Mail kept in files, read as folders of RFC 822 messages.
//!
//! One trait, [`MailSource`], over every kind of file Courly imports: loose
//! messages, mbox, Apple Mail and Thunderbird folders, Maildir
//! ([`files`]), Outlook data files ([`outlook`]) and Courly's own backup
//! archives ([`archive`]). Folders are listed first, then each one is
//! scanned for what identifies its messages, then each message is read on
//! its own: nothing ever holds more than one message in memory, however
//! large the file is.
//!
//! Every message comes out with CRLF line ends, whatever the file had, as
//! mail servers want them. Nothing here writes to the files it reads.

pub mod archive;
pub mod files;
mod folder_names;
mod mime;
pub mod outlook;
mod rfc822;

use std::path::Path;

use serde::{Deserialize, Serialize};

/// What a folder is for, when it is one every mailbox has.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Inbox,
    Sent,
    Drafts,
    Trash,
    Junk,
    Archive,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceFolder {
    /// Names the folder in the other calls; the same at each opening.
    pub key: String,
    /// The folder's name and those of the folders holding it, topmost first.
    pub path: Vec<String>,
    pub role: Option<Role>,
    /// Changes when the folder's message ids may no longer mean the same
    /// messages.
    pub stamp: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceMessage {
    /// Names the message in its folder; the same at each opening while the
    /// folder's stamp is.
    pub id: u32,
    /// Unix seconds.
    pub received_at: Option<i64>,
    pub seen: bool,
    pub size: u64,
    /// With its angle brackets.
    pub message_id: Option<String>,
    /// The Gmail labels it carried, for a message backed up from Gmail.
    pub labels: Vec<String>,
}

/// A message's octets, or why there are none. Neither stops the import.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Octets {
    Message(Vec<u8>),
    /// Not in the file any more.
    Gone,
    /// There, but damaged.
    Unreadable(String),
}

/// Mail in files. Errors are for the whole source: a file that is gone or
/// not what it should be.
pub trait MailSource {
    fn folders(&mut self) -> Result<Vec<SourceFolder>, String>;
    fn scan(&mut self, key: &str) -> Result<Vec<SourceMessage>, String>;
    fn read(&mut self, key: &str, id: u32) -> Result<Octets, String>;
}

/// Open the mail at `path`: an Outlook data file, any other mail file, or a
/// folder of them.
///
/// # Errors
///
/// The path cannot be read or holds no kind of mail known here.
pub fn open(path: &Path) -> Result<Box<dyn MailSource>, String> {
    let outlook = path.is_file()
        && path.extension().is_some_and(|extension| {
            extension.eq_ignore_ascii_case("pst") || extension.eq_ignore_ascii_case("ost")
        });
    if outlook {
        Ok(Box::new(outlook::OutlookFile::open(path)?))
    } else {
        Ok(Box::new(files::MailFiles::open(path)?))
    }
}

/// The `Message-ID` of a message, with its angle brackets.
#[must_use]
pub fn message_id(raw: &[u8]) -> Option<String> {
    rfc822::headers(raw).message_id
}

/// The first four bytes of a hash, as a folder stamp. Never zero, which
/// IMAP does not allow for the value it stands in for.
fn stamp(hasher: &blake3::Hasher) -> u32 {
    let hash = hasher.finalize();
    let mut bytes = [0u8; 4];
    bytes.copy_from_slice(&hash.as_bytes()[..4]);
    u32::from_le_bytes(bytes).max(1)
}
