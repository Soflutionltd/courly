//! Outlook data files (`.pst`, `.ost`): the mail in them, each message
//! written as it would have been sent. Contacts, calendar entries, tasks
//! and notes are not mail and are left out.

mod item;

use std::collections::HashSet;
use std::path::Path;
use std::rc::Rc;

use pst::{Message, NodeId, Properties, PropertyValue, PstFile, PstStore};

use crate::folder_names::role_of;
use crate::{MailSource, Octets, Role, SourceFolder, SourceMessage, stamp};

/// Folders within folders followed at most.
const MAX_DEPTH: usize = 64;

/// Properties of the store and of folders, naming the special ones.
const DELETED_ITEMS: u16 = 0x35E3;
const SENT_ITEMS: u16 = 0x35E4;
const RECORD_KEY: u16 = 0x0FF9;

struct Folder {
    node: NodeId,
    path: Vec<String>,
    role: Option<Role>,
}

pub struct OutlookFile {
    store: Rc<PstStore>,
    folders: Vec<Folder>,
    stamp: u32,
}

/// The node an entry id names: its last four bytes.
fn node_named(properties: &Properties, id: u16) -> Option<NodeId> {
    let Some(PropertyValue::Binary(entry)) = properties.get(id) else {
        return None;
    };
    let bytes: [u8; 4] = entry.buffer().get(20..24)?.try_into().ok()?;
    Some(NodeId::from_le_bytes(bytes))
}

impl OutlookFile {
    /// # Errors
    ///
    /// The file cannot be read or is not an Outlook data file.
    pub fn open(path: &Path) -> Result<Self, String> {
        let failed = |e: std::io::Error| format!("{}: {e}", path.display());
        let file = Rc::new(PstFile::open(path).map_err(failed)?);
        let store = PstStore::read(file).map_err(failed)?;
        let top = store.ipm_subtree().map_err(failed)?;
        // Message nodes keep their number for good, so the ids hold as long
        // as it is the same mailbox, even when Outlook wrote to it since.
        let mut hasher = blake3::Hasher::new();
        if let Some(PropertyValue::Binary(key)) = store.properties().get(RECORD_KEY) {
            hasher.update(key.buffer());
        }
        let mut outlook = Self {
            store,
            folders: Vec::new(),
            stamp: stamp(&hasher),
        };
        outlook.list(top, None, &mut HashSet::new());
        Ok(outlook)
    }

    /// Take in the folder `node` and those inside it. `parent` is `None` for
    /// the topmost one, which only holds the others.
    fn list(&mut self, node: NodeId, parent: Option<&[String]>, seen: &mut HashSet<NodeId>) {
        if parent.is_some_and(|path| path.len() > MAX_DEPTH) || !seen.insert(node) {
            return;
        }
        let folder = match self.store.open_folder(node) {
            Ok(folder) => folder,
            Err(error) => {
                log::warn!("an Outlook folder could not be read: {error}");
                return;
            }
        };
        let mut path = parent.unwrap_or_default().to_vec();
        if parent.is_some() {
            let name = folder.properties().display_name().unwrap_or_default();
            path.push(if name.trim().is_empty() {
                "_".into()
            } else {
                name
            });
            let role = self.role(node, &path);
            if role == Some(Role::Inbox) {
                path = vec!["INBOX".into()];
            }
            self.folders.push(Folder {
                node,
                path: path.clone(),
                role,
            });
        }
        if let Some(children) = folder.hierarchy_table() {
            let children: Vec<NodeId> = children.rows_matrix().map(pst::Row::id).collect();
            for child in children {
                self.list(child, Some(&path), seen);
            }
        }
    }

    fn role(&self, node: NodeId, path: &[String]) -> Option<Role> {
        let store = self.store.properties();
        if node_named(store, SENT_ITEMS) == Some(node) {
            Some(Role::Sent)
        } else if node_named(store, DELETED_ITEMS) == Some(node) {
            Some(Role::Trash)
        } else {
            role_of(path)
        }
    }

    fn folder(&self, key: &str) -> Result<&Folder, String> {
        self.folders
            .iter()
            .find(|folder| folder.node.to_string() == key)
            .ok_or_else(|| "a folder is no longer in the Outlook file".to_owned())
    }
}

impl MailSource for OutlookFile {
    fn folders(&mut self) -> Result<Vec<SourceFolder>, String> {
        Ok(self
            .folders
            .iter()
            .map(|folder| SourceFolder {
                key: folder.node.to_string(),
                path: folder.path.clone(),
                role: folder.role,
                stamp: self.stamp,
            })
            .collect())
    }

    fn scan(&mut self, key: &str) -> Result<Vec<SourceMessage>, String> {
        let folder = self.folder(key)?;
        let named = |error: std::io::Error| format!("folder {}: {error}", folder.path.join("/"));
        let table = self
            .store
            .open_folder(folder.node)
            .and_then(|opened| opened.read_contents_table())
            .map_err(named)?;
        let Some(table) = table else {
            return Ok(Vec::new());
        };
        let mut messages = Vec::new();
        for row in table.rows_matrix() {
            let id = row.id();
            match self.store.message_properties(id, &item::SCANNED) {
                Ok(properties) => {
                    if item::is_mail(&properties) {
                        messages.push(item::summary(id, &properties));
                    }
                }
                // Listed all the same: reading it to file it says why it
                // cannot be, and counts it.
                Err(_) => messages.push(SourceMessage {
                    id,
                    received_at: None,
                    seen: true,
                    size: 0,
                    message_id: None,
                    labels: Vec::new(),
                }),
            }
        }
        Ok(messages)
    }

    fn read(&mut self, key: &str, id: u32) -> Result<Octets, String> {
        self.folder(key)?;
        Ok(match Message::read(Rc::clone(&self.store), id) {
            Ok(message) => Octets::Message(item::write(&message, id)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Octets::Gone,
            Err(error) => Octets::Unreadable(error.to_string()),
        })
    }
}

#[cfg(test)]
mod tests;
