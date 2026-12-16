//! Generic mailbox app-data synchronization engine.
//!
//! Synchronizes signatures, email templates, mail rules, custom smart
//! folders and generic `extension_data` entries through the account's
//! hidden mailbox app-data store. Templates use a metadata-only index
//! and immutable per-entry documents. Other settings retain their v1 format.

mod delta;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{Read as _, Write as _};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use conduit_sync::SyncEngine;
use conduit_types::AccountId;
use db::db::ReadDbState;
use db::db::queries_extra::{
    ExtensionDataRow, GLOBAL_SCOPE, NS_EXTENSIONS, NS_FILTER_RULES, NS_SMART_FOLDERS, NS_TEMPLATES,
    SyncExtensionDataWrite, SyncRuleRow, SyncRuleWrite, SyncSmartFolderRow, SyncSmartFolderWrite,
    SyncTemplateRow, SyncTemplateWrite, apply_extension_data_sync_sync, apply_rule_sync_sync,
    apply_smart_folder_sync_sync, apply_template_sync_sync, explicit_template_vault_sync,
    extension_sync_key, is_vault_account_sync, sync_entry_hashes_sync,
    sync_extension_data_for_scope_sync, sync_rules_for_account_sync,
    sync_smart_folders_for_scope_sync, sync_templates_for_scope_sync, sync_tombstones_sync,
};
use flate2::Compression;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use service_state::WriteDbState;
use sha2::{Digest, Sha256};

use super::mailbox_signatures::{
    SIGNATURES_DOCUMENT_KEY, signatures_have_pending, sync_mailbox_signatures_with_stored,
};

const DOCUMENT_VERSION: u32 = 1;

/// Plain JSON payloads above this byte threshold are gzip-compressed and
/// base64-encoded with a `gz:` prefix so rich HTML templates and extension
/// stores stay far below Exchange's 2 MiB document limit.
const GZIP_THRESHOLD_BYTES: usize = 32 * 1024;
const GZIP_PREFIX: &str = "gz:";

const KEY_TEMPLATES: &str = "templates";
const KEY_GLOBAL_TEMPLATES: &str = "global.templates";
const KEY_FILTER_RULES: &str = "filter_rules";
const KEY_SMART_FOLDERS: &str = "smart_folders";
const KEY_GLOBAL_SMART_FOLDERS: &str = "global.smart_folders";
const KEY_EXTENSIONS: &str = "extensions";
const KEY_GLOBAL_EXTENSIONS: &str = "global.extensions";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct DocumentEnvelope<T> {
    version: u32,
    entries: Vec<T>,
}

/// Entry-level contract for generic 3-way merge across namespaces.
trait SyncEntry: Clone + PartialEq + Serialize + DeserializeOwned {
    fn sync_id(&self) -> String;
    fn content_hash(&self) -> String;
}

/// Local row + previously agreed hash for generic 3-way merge.
struct LocalItem<T> {
    entry: T,
    synced_hash: Option<String>,
}

struct GenericMerge<T> {
    document: Option<DocumentEnvelope<T>>,
    pulled: Vec<(T, String)>,
    marked: Vec<(String, String)>,
    deleted: Vec<String>,
    cleared_tombstones: Vec<String>,
}

impl<T> GenericMerge<T> {
    fn local_changed(&self) -> bool {
        !self.pulled.is_empty() || !self.deleted.is_empty()
    }

    fn has_db_writes(&self) -> bool {
        !self.pulled.is_empty()
            || !self.marked.is_empty()
            || !self.deleted.is_empty()
            || !self.cleared_tombstones.is_empty()
    }
}

fn has_local_pending<T: SyncEntry>(local: &[LocalItem<T>], tombstones: &[String]) -> bool {
    !tombstones.is_empty()
        || local
            .iter()
            .any(|item| item.synced_hash.as_deref() != Some(item.entry.content_hash().as_str()))
}

fn merge_entries<T: SyncEntry>(
    remote: Option<&DocumentEnvelope<T>>,
    local: &[LocalItem<T>],
    tombstones: &[String],
) -> GenericMerge<T> {
    merge_entries_with(remote, local, tombstones, |_, _| None)
}

fn merge_entries_with<T: SyncEntry>(
    remote: Option<&DocumentEnvelope<T>>,
    local: &[LocalItem<T>],
    tombstones: &[String],
    prefer_local: impl Fn(&T, &T) -> Option<bool>,
) -> GenericMerge<T> {
    let deleted_here: HashSet<&str> = tombstones.iter().map(String::as_str).collect();
    let local_by_id: HashMap<String, &LocalItem<T>> = local
        .iter()
        .map(|item| (item.entry.sync_id(), item))
        .collect();
    let remote_entries: &[T] = remote.map_or(&[], |doc| &doc.entries);
    let remote_ids: HashSet<String> = remote_entries.iter().map(SyncEntry::sync_id).collect();

    let mut entries: Vec<T> = Vec::new();
    for remote_entry in remote_entries {
        let id = remote_entry.sync_id();
        if deleted_here.contains(id.as_str()) {
            continue;
        }
        let remote_hash = remote_entry.content_hash();
        let kept = match local_by_id.get(&id) {
            // Edited locally since both sides last agreed, untouched remotely.
            Some(local_item)
                if local_item.entry != *remote_entry
                    && prefer_local(&local_item.entry, remote_entry).unwrap_or(
                        local_item.synced_hash.as_deref() == Some(remote_hash.as_str()),
                    ) =>
            {
                local_item.entry.clone()
            }
            _ => remote_entry.clone(),
        };
        entries.push(kept);
    }

    let mut deleted = Vec::new();
    for local_item in local {
        let id = local_item.entry.sync_id();
        if remote_ids.contains(&id) {
            continue;
        }
        // A row that previously synced and vanished from an existing remote
        // document was deleted on another workstation. When no remote document
        // exists at all (emptied store), local rows repopulate it instead.
        if remote.is_some() && local_item.synced_hash.is_some() {
            deleted.push(id);
        } else {
            entries.push(local_item.entry.clone());
        }
    }

    entries.sort_by_key(SyncEntry::sync_id);

    let mut pulled = Vec::new();
    let mut marked = Vec::new();
    for entry in &entries {
        let id = entry.sync_id();
        let hash = entry.content_hash();
        match local_by_id.get(&id) {
            Some(local_item) if local_item.entry == *entry => {
                if local_item.synced_hash.as_deref() != Some(hash.as_str()) {
                    marked.push((id, hash));
                }
            }
            _ => pulled.push((entry.clone(), hash)),
        }
    }

    let document = DocumentEnvelope {
        version: DOCUMENT_VERSION,
        entries,
    };
    let unchanged = match remote {
        Some(existing) => *existing == document,
        None => document.entries.is_empty(),
    };
    GenericMerge {
        document: (!unchanged).then_some(document),
        pulled,
        marked,
        deleted,
        cleared_tombstones: tombstones.to_vec(),
    }
}

fn encode_document<T: Serialize>(doc: &DocumentEnvelope<T>) -> Result<String, String> {
    let json = serde_json::to_string(doc).map_err(|e| format!("encode document: {e}"))?;
    if json.len() <= GZIP_THRESHOLD_BYTES {
        return Ok(json);
    }
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder
        .write_all(json.as_bytes())
        .map_err(|e| format!("compress document: {e}"))?;
    let compressed = encoder
        .finish()
        .map_err(|e| format!("finish compressed document: {e}"))?;
    Ok(format!("{GZIP_PREFIX}{}", BASE64.encode(compressed)))
}

fn decode_document<T: DeserializeOwned>(raw: &str) -> Result<DocumentEnvelope<T>, String> {
    let json = if let Some(encoded) = raw.strip_prefix(GZIP_PREFIX) {
        let compressed = BASE64
            .decode(encoded.trim())
            .map_err(|e| format!("decode compressed document base64: {e}"))?;
        let mut decoder = GzDecoder::new(compressed.as_slice()).take(16 * 1024 * 1024 + 1);
        let mut out = String::new();
        decoder
            .read_to_string(&mut out)
            .map_err(|e| format!("decompress document: {e}"))?;
        if out.len() > 16 * 1024 * 1024 {
            return Err("Expanded document too large".into());
        }
        out
    } else {
        raw.to_owned()
    };
    let doc: DocumentEnvelope<T> =
        serde_json::from_str(&json).map_err(|e| format!("parse document: {e}"))?;
    if doc.version != DOCUMENT_VERSION {
        return Err(format!(
            "document layout {} is newer than this build's {DOCUMENT_VERSION}",
            doc.version
        ));
    }
    Ok(doc)
}

fn hash_bytes(parts: &[&[u8]]) -> String {
    let mut hasher = Sha256::new();
    for part in parts {
        hasher.update(u64::try_from(part.len()).unwrap_or(u64::MAX).to_le_bytes());
        hasher.update(part);
    }
    hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

// ── Concrete entry representations ─────────────────────────

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct TemplateEntry {
    id: String,
    name: String,
    subject: Option<String>,
    body_html: String,
}

impl SyncEntry for TemplateEntry {
    fn sync_id(&self) -> String {
        self.id.clone()
    }

    fn content_hash(&self) -> String {
        let subject_flag: &[u8] = if self.subject.is_some() { &[1] } else { &[0] };
        let subject_bytes = self.subject.as_deref().unwrap_or_default().as_bytes();
        hash_bytes(&[
            self.id.as_bytes(),
            self.name.as_bytes(),
            subject_flag,
            subject_bytes,
            self.body_html.as_bytes(),
        ])
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct RuleEntry {
    id: String,
    name: String,
    is_enabled: bool,
    criteria_json: String,
    actions_json: String,
    sort_order: i64,
}

impl SyncEntry for RuleEntry {
    fn sync_id(&self) -> String {
        self.id.clone()
    }

    fn content_hash(&self) -> String {
        let enabled = [u8::from(self.is_enabled)];
        let order = self.sort_order.to_le_bytes();
        hash_bytes(&[
            self.id.as_bytes(),
            self.name.as_bytes(),
            &enabled,
            self.criteria_json.as_bytes(),
            self.actions_json.as_bytes(),
            &order,
        ])
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct SmartFolderEntry {
    id: String,
    name: String,
    query: String,
    icon: String,
    color: Option<String>,
    sort_order: i64,
}

impl SyncEntry for SmartFolderEntry {
    fn sync_id(&self) -> String {
        self.id.clone()
    }

    fn content_hash(&self) -> String {
        let color_flag: &[u8] = if self.color.is_some() { &[1] } else { &[0] };
        let color_bytes = self.color.as_deref().unwrap_or_default().as_bytes();
        let order = self.sort_order.to_le_bytes();
        hash_bytes(&[
            self.id.as_bytes(),
            self.name.as_bytes(),
            self.query.as_bytes(),
            self.icon.as_bytes(),
            color_flag,
            color_bytes,
            &order,
        ])
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct ExtensionEntry {
    namespace: String,
    entry_id: String,
    payload_json: String,
}

impl SyncEntry for ExtensionEntry {
    fn sync_id(&self) -> String {
        extension_sync_key(&self.namespace, &self.entry_id)
    }

    fn content_hash(&self) -> String {
        hash_bytes(&[
            self.namespace.as_bytes(),
            self.entry_id.as_bytes(),
            self.payload_json.as_bytes(),
        ])
    }
}

// ── Account-level orchestrator ─────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct AppDataSyncOutcome {
    pub(crate) local_changed: bool,
}

struct AccountSnapshot {
    mailbox_state: HashMap<String, String>,
    personal_state: HashMap<String, String>,
    is_vault: bool,
    acct_templates: (Vec<LocalItem<TemplateEntry>>, Vec<String>),
    acct_rules: (Vec<LocalItem<RuleEntry>>, Vec<String>),
    acct_smart_folders: (Vec<LocalItem<SmartFolderEntry>>, Vec<String>),
    acct_extensions: (Vec<LocalItem<ExtensionEntry>>, Vec<String>),
    global_templates: Option<(Vec<LocalItem<TemplateEntry>>, Vec<String>)>,
    global_smart_folders: Option<(Vec<LocalItem<SmartFolderEntry>>, Vec<String>)>,
    global_extensions: Option<(Vec<LocalItem<ExtensionEntry>>, Vec<String>)>,
}

impl AccountSnapshot {
    fn templates_pending(&self) -> bool {
        has_local_pending(&self.acct_templates.0, &self.acct_templates.1)
            || self
                .global_templates
                .as_ref()
                .is_some_and(|(l, t)| has_local_pending(l, t))
    }

    fn settings_pending(&self) -> bool {
        has_local_pending(&self.acct_rules.0, &self.acct_rules.1)
            || has_local_pending(&self.acct_smart_folders.0, &self.acct_smart_folders.1)
            || self
                .global_smart_folders
                .as_ref()
                .is_some_and(|(l, t)| has_local_pending(l, t))
            || self
                .global_extensions
                .as_ref()
                .is_some_and(|(l, t)| has_local_pending(l, t))
    }
}

/// A legacy preference, an interrupted install or an absent package does
/// not enable mailbox processing. The UI verifies the signed content before
/// committing this pointer and before creating a webview.
pub(crate) async fn template_access(root: &std::path::Path, assistant: bool) -> bool {
    let Ok(bytes) = tokio::fs::read(root.join("window.json")).await else {
        return false;
    };
    let Ok(prefs) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
        return false;
    };
    let ext = &prefs["extensions"];
    let package = &ext["packages"]["org.soflution.templates"];
    if ext["templates"] != "enabled"
        || package["enabled"] != true
        || (assistant && ext["assistants"] != true)
        || package["current"]["manifest"]["id"] != "org.soflution.templates"
    {
        return false;
    }
    let Some(hash) = package["current"]["sha256"].as_str() else {
        return false;
    };
    let Some(expected) = package["file_sha256"].as_str() else {
        return false;
    };
    if hash.len() != 64 || !hash.bytes().all(|c| c.is_ascii_hexdigit()) {
        return false;
    }
    // Compare the entire file against the fingerprint committed by the
    // desktop after signature validation. The service never executes it.
    use tokio::io::AsyncReadExt as _;
    let path = root.join("extensions").join(format!("{hash}.json"));
    let Ok(file) = tokio::fs::File::open(path).await else {
        return false;
    };
    const LIMIT: usize = 4 * 1024 * 1024;
    let mut bytes = Vec::new();
    if file
        .take(LIMIT as u64 + 1)
        .read_to_end(&mut bytes)
        .await
        .is_err()
        || bytes.is_empty()
        || bytes.len() > LIMIT
    {
        return false;
    }
    Sha256::digest(&bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>()
        == expected
}

async fn read_snapshot(
    account_id: &str,
    read_db: &ReadDbState,
    templates: bool,
) -> Result<AccountSnapshot, String> {
    let aid = account_id.to_owned();
    read_db
        .with_read(move |conn| {
            let is_vault = is_vault_account_sync(conn, &aid)?;

            let acct_templates = if templates {
                (
                    sync_templates_for_scope_sync(conn, Some(&aid))?
                        .into_iter()
                        .map(|row| LocalItem {
                            entry: TemplateEntry {
                                id: row.id,
                                name: row.name,
                                subject: row.subject,
                                body_html: row.body_html,
                            },
                            synced_hash: row.synced_hash,
                        })
                        .collect(),
                    sync_tombstones_sync(conn, &aid, NS_TEMPLATES)?,
                )
            } else {
                Default::default()
            };
            let acct_rules = (
                sync_rules_for_account_sync(conn, &aid)?
                    .into_iter()
                    .map(|row| LocalItem {
                        entry: RuleEntry {
                            id: row.id,
                            name: row.name,
                            is_enabled: row.is_enabled,
                            criteria_json: row.criteria_json,
                            actions_json: row.actions_json,
                            sort_order: row.sort_order,
                        },
                        synced_hash: row.synced_hash,
                    })
                    .collect(),
                sync_tombstones_sync(conn, &aid, NS_FILTER_RULES)?,
            );
            let acct_smart_folders = (
                sync_smart_folders_for_scope_sync(conn, Some(&aid))?
                    .into_iter()
                    .map(|row| LocalItem {
                        entry: SmartFolderEntry {
                            id: row.id,
                            name: row.name,
                            query: row.query,
                            icon: row.icon,
                            color: row.color,
                            sort_order: row.sort_order,
                        },
                        synced_hash: row.synced_hash,
                    })
                    .collect(),
                sync_tombstones_sync(conn, &aid, NS_SMART_FOLDERS)?,
            );
            let acct_extensions = (
                sync_extension_data_for_scope_sync(conn, &aid)?
                    .into_iter()
                    .map(|row| LocalItem {
                        entry: ExtensionEntry {
                            namespace: row.namespace,
                            entry_id: row.entry_id,
                            payload_json: row.payload_json,
                        },
                        synced_hash: row.synced_hash,
                    })
                    .collect(),
                sync_tombstones_sync(conn, &aid, NS_EXTENSIONS)?,
            );

            let (global_templates, global_smart_folders, global_extensions) = if is_vault {
                let g_tpl = if templates && explicit_template_vault_sync(conn, &aid)? {
                    Some((
                        sync_templates_for_scope_sync(conn, None)?
                            .into_iter()
                            .map(|row| LocalItem {
                                entry: TemplateEntry {
                                    id: row.id,
                                    name: row.name,
                                    subject: row.subject,
                                    body_html: row.body_html,
                                },
                                synced_hash: row.synced_hash,
                            })
                            .collect(),
                        sync_tombstones_sync(conn, GLOBAL_SCOPE, NS_TEMPLATES)?,
                    ))
                } else {
                    None
                };
                let g_sf = (
                    sync_smart_folders_for_scope_sync(conn, None)?
                        .into_iter()
                        .map(|row| LocalItem {
                            entry: SmartFolderEntry {
                                id: row.id,
                                name: row.name,
                                query: row.query,
                                icon: row.icon,
                                color: row.color,
                                sort_order: row.sort_order,
                            },
                            synced_hash: row.synced_hash,
                        })
                        .collect(),
                    sync_tombstones_sync(conn, GLOBAL_SCOPE, NS_SMART_FOLDERS)?,
                );
                let g_ext = (
                    sync_extension_data_for_scope_sync(conn, GLOBAL_SCOPE)?
                        .into_iter()
                        .map(|row| LocalItem {
                            entry: ExtensionEntry {
                                namespace: row.namespace,
                                entry_id: row.entry_id,
                                payload_json: row.payload_json,
                            },
                            synced_hash: row.synced_hash,
                        })
                        .collect(),
                    sync_tombstones_sync(conn, GLOBAL_SCOPE, NS_EXTENSIONS)?,
                );
                (g_tpl, Some(g_sf), Some(g_ext))
            } else {
                (None, None, None)
            };

            Ok(AccountSnapshot {
                mailbox_state: if templates {
                    sync_entry_hashes_sync(conn, &aid, NS_TEMPLATES)?
                } else {
                    HashMap::new()
                },
                personal_state: if global_templates.is_some() {
                    sync_entry_hashes_sync(conn, GLOBAL_SCOPE, NS_TEMPLATES)?
                } else {
                    HashMap::new()
                },
                is_vault,
                acct_templates,
                acct_rules,
                acct_smart_folders,
                acct_extensions,
                global_templates,
                global_smart_folders,
                global_extensions,
            })
        })
        .await
}

struct SyncContext<'a> {
    engine: &'a SyncEngine,
    account: &'a AccountId,
    write_db: &'a WriteDbState,
    read_db: &'a ReadDbState,
}

/// Owned by one attached account, dropped on disconnect. Never reuse across mailboxes.
#[derive(Default, Debug, PartialEq, Eq)]
pub(crate) struct SignatureRevisions {
    signatures: Option<String>,
    extensions: Option<String>,
}

impl SignatureRevisions {
    fn changes_since(&self, seen: Option<&Self>) -> (bool, bool) {
        (
            seen.is_none_or(|old| old.signatures != self.signatures),
            seen.is_none_or(|old| old.extensions != self.extensions),
        )
    }

    fn from_index(index: &BTreeMap<String, String>) -> Self {
        Self {
            signatures: index.get(SIGNATURES_DOCUMENT_KEY).cloned(),
            extensions: index.get(KEY_EXTENSIONS).cloned(),
        }
    }
}

pub(crate) struct Poll {
    pub(crate) only_if_pending: bool,
    pub(crate) metadata: bool,
    pub(crate) templates: bool,
}

/// Signatures and their editable extension data share the template metadata poll.
pub(crate) async fn sync_account_app_data(
    engine: &SyncEngine,
    account_id: &str,
    read_db: &ReadDbState,
    write_db: &WriteDbState,
    poll: Poll,
    seen: &mut Option<SignatureRevisions>,
) -> Result<AppDataSyncOutcome, String> {
    let templates = poll.templates;
    let snapshot = read_snapshot(account_id, read_db, templates).await?;
    let settings = !poll.only_if_pending || snapshot.settings_pending();
    let extension_pending =
        has_local_pending(&snapshot.acct_extensions.0, &snapshot.acct_extensions.1);
    let pending = signatures_have_pending(account_id, read_db).await?;
    if !(settings
        || pending
        || extension_pending
        || poll.metadata
        || (templates && snapshot.templates_pending()))
    {
        return Ok(AppDataSyncOutcome::default());
    }

    let account = AccountId(account_id.to_owned());
    let ctx = SyncContext {
        engine,
        account: &account,
        write_db,
        read_db,
    };
    let index = engine
        .app_data_index(&account)
        .await
        .map_err(|e| format!("index mailbox documents: {e}"))?;
    let mut local_changed = templates
        && delta::sync(
            &ctx,
            Some(account_id),
            &index,
            &snapshot.acct_templates,
            &snapshot.mailbox_state,
        )
        .await?;
    if let Some(personal) = &snapshot.global_templates {
        local_changed |=
            delta::sync(&ctx, None, &index, personal, &snapshot.personal_state).await?;
    }
    let current = SignatureRevisions::from_index(&index);
    let (signature_changed, extension_changed) = current.changes_since(seen.as_ref());
    let signatures = pending || signature_changed;
    let extensions = extension_pending || extension_changed;
    if !settings && !signatures && !extensions {
        return Ok(AppDataSyncOutcome { local_changed });
    }

    let keys: Vec<String> = [
        SIGNATURES_DOCUMENT_KEY,
        KEY_FILTER_RULES,
        KEY_SMART_FOLDERS,
        KEY_EXTENSIONS,
        KEY_GLOBAL_SMART_FOLDERS,
        KEY_GLOBAL_EXTENSIONS,
    ]
    .into_iter()
    .filter(|key| {
        index.contains_key(*key)
            && match *key {
                SIGNATURES_DOCUMENT_KEY => signatures,
                KEY_EXTENSIONS => extensions,
                _ => settings && (snapshot.is_vault || !key.starts_with("global.")),
            }
    })
    .map(str::to_owned)
    .collect();
    let expected = keys.len();
    let remote_docs = engine
        .app_data_get_many(&account, keys)
        .await
        .map_err(|e| format!("read mailbox settings: {e}"))?;
    if remote_docs.len() != expected {
        return Err("Mailbox settings changed during sync".into());
    }

    if signatures {
        // Preserve the v1 signature document for existing installations.
        let sig_outcome = sync_mailbox_signatures_with_stored(
            engine,
            account_id,
            read_db,
            write_db,
            remote_docs.get(SIGNATURES_DOCUMENT_KEY).map(String::as_str),
            current.signatures.as_ref(),
        )
        .await?;
        local_changed |= sig_outcome.local_changed;
    }
    if extensions {
        // Editable designs stay in this mailbox's extension scope.
        local_changed |= sync_extensions_scope(
            &ctx,
            account_id,
            KEY_EXTENSIONS,
            index.get(KEY_EXTENSIONS),
            remote_docs.get(KEY_EXTENSIONS).map(String::as_str),
            &snapshot.acct_extensions.0,
            &snapshot.acct_extensions.1,
        )
        .await?;
    }
    *seen = Some(current);
    if !settings {
        return Ok(AppDataSyncOutcome { local_changed });
    }
    // 3. Mailbox-scoped mail rules.
    local_changed |= sync_rules_scope(
        &ctx,
        account_id,
        remote_docs.get(KEY_FILTER_RULES).map(String::as_str),
        &snapshot.acct_rules.0,
        &snapshot.acct_rules.1,
    )
    .await?;

    // 4. Mailbox-scoped custom smart folders.
    local_changed |= sync_smart_folders_scope(
        &ctx,
        Some(account_id),
        KEY_SMART_FOLDERS,
        remote_docs.get(KEY_SMART_FOLDERS).map(String::as_str),
        &snapshot.acct_smart_folders.0,
        &snapshot.acct_smart_folders.1,
    )
    .await?;

    // 6. Personal cross-account scopes (only when this account is the vault).
    if snapshot.is_vault {
        if let Some((local, tombstones)) = &snapshot.global_smart_folders {
            local_changed |= sync_smart_folders_scope(
                &ctx,
                None,
                KEY_GLOBAL_SMART_FOLDERS,
                remote_docs
                    .get(KEY_GLOBAL_SMART_FOLDERS)
                    .map(String::as_str),
                local,
                tombstones,
            )
            .await?;
        }
        if let Some((local, tombstones)) = &snapshot.global_extensions {
            local_changed |= sync_extensions_scope(
                &ctx,
                GLOBAL_SCOPE,
                KEY_GLOBAL_EXTENSIONS,
                index.get(KEY_GLOBAL_EXTENSIONS),
                remote_docs.get(KEY_GLOBAL_EXTENSIONS).map(String::as_str),
                local,
                tombstones,
            )
            .await?;
        }
    }

    Ok(AppDataSyncOutcome { local_changed })
}

async fn sync_rules_scope(
    ctx: &SyncContext<'_>,
    account_id: &str,
    stored: Option<&str>,
    local: &[LocalItem<RuleEntry>],
    tombstones: &[String],
) -> Result<bool, String> {
    let remote = stored.map(decode_document::<RuleEntry>).transpose()?;
    let merged = merge_entries(remote.as_ref(), local, tombstones);
    if let Some(doc) = &merged.document {
        let encoded = encode_document(doc)?;
        ctx.engine
            .app_data_set(ctx.account, KEY_FILTER_RULES.to_owned(), Some(encoded))
            .await
            .map_err(|e| format!("write {KEY_FILTER_RULES}: {e}"))?;
    }
    let changed = merged.local_changed();
    if merged.has_db_writes() {
        let aid = account_id.to_owned();
        let write = SyncRuleWrite {
            pulled: merged
                .pulled
                .into_iter()
                .map(|(entry, hash)| SyncRuleRow {
                    id: entry.id,
                    name: entry.name,
                    is_enabled: entry.is_enabled,
                    criteria_json: entry.criteria_json,
                    actions_json: entry.actions_json,
                    sort_order: entry.sort_order,
                    synced_hash: Some(hash),
                })
                .collect(),
            marked: merged.marked,
            deleted: merged.deleted,
            cleared_tombstones: merged.cleared_tombstones,
        };
        let now = jiff::Timestamp::now().as_second();
        ctx.write_db
            .with_write(move |conn| apply_rule_sync_sync(conn, &aid, &write, now))
            .await?;
    }
    Ok(changed)
}

async fn sync_smart_folders_scope(
    ctx: &SyncContext<'_>,
    account_id: Option<&str>,
    document_key: &str,
    stored: Option<&str>,
    local: &[LocalItem<SmartFolderEntry>],
    tombstones: &[String],
) -> Result<bool, String> {
    let remote = stored
        .map(decode_document::<SmartFolderEntry>)
        .transpose()?;
    let merged = merge_entries(remote.as_ref(), local, tombstones);
    if let Some(doc) = &merged.document {
        let encoded = encode_document(doc)?;
        ctx.engine
            .app_data_set(ctx.account, document_key.to_owned(), Some(encoded))
            .await
            .map_err(|e| format!("write {document_key}: {e}"))?;
    }
    let changed = merged.local_changed();
    if merged.has_db_writes() {
        let scope_owned = account_id.map(str::to_owned);
        let write = SyncSmartFolderWrite {
            pulled: merged
                .pulled
                .into_iter()
                .map(|(entry, hash)| SyncSmartFolderRow {
                    id: entry.id,
                    name: entry.name,
                    query: entry.query,
                    icon: entry.icon,
                    color: entry.color,
                    sort_order: entry.sort_order,
                    synced_hash: Some(hash),
                })
                .collect(),
            marked: merged.marked,
            deleted: merged.deleted,
            cleared_tombstones: merged.cleared_tombstones,
        };
        let now = jiff::Timestamp::now().as_second();
        ctx.write_db
            .with_write(move |conn| {
                apply_smart_folder_sync_sync(conn, scope_owned.as_deref(), &write, now)
            })
            .await?;
    }
    Ok(changed)
}

const SIGNATURE_DESIGNS: &str = "org.soflution.signatures";

// When two editors wrote the same slot, follow the HTML that won the mailbox
// merge, even if the two documents arrived in a different order.
fn prefer_matching_design(
    local: &ExtensionEntry,
    remote: &ExtensionEntry,
    active: &HashSet<String>,
) -> Option<bool> {
    if local.namespace != SIGNATURE_DESIGNS || active.is_empty() {
        return None;
    }
    let matches = |entry: &ExtensionEntry| {
        serde_json::from_str::<serde_json::Value>(&entry.payload_json)
            .ok()
            .is_some_and(|doc| {
                doc["fingerprint"]
                    .as_str()
                    .is_some_and(|id| active.contains(id))
            })
    };
    let here = matches(local);
    (here != matches(remote)).then_some(here)
}

async fn sync_extensions_scope(
    ctx: &SyncContext<'_>,
    scope_id: &str,
    document_key: &str,
    revision: Option<&String>,
    stored: Option<&str>,
    local: &[LocalItem<ExtensionEntry>],
    tombstones: &[String],
) -> Result<bool, String> {
    let remote = stored.map(decode_document::<ExtensionEntry>).transpose()?;
    let active = if document_key == KEY_EXTENSIONS
        && remote.is_some()
        && local
            .iter()
            .any(|item| item.entry.namespace == SIGNATURE_DESIGNS)
    {
        let scope = scope_id.to_owned();
        ctx.read_db
            .with_read(move |conn| {
                let signatures = db::db::queries_extra::mailbox_signature_rows_sync(conn, &scope)?;
                Ok(signatures
                    .iter()
                    .map(|row| {
                        Sha256::digest(row.body_html.as_bytes())
                            .iter()
                            .map(|byte| format!("{byte:02x}"))
                            .collect::<String>()
                    })
                    .collect::<HashSet<_>>())
            })
            .await?
    } else {
        HashSet::new()
    };
    let merged = merge_entries_with(remote.as_ref(), local, tombstones, |here, there| {
        prefer_matching_design(here, there, &active)
    });
    if let Some(doc) = &merged.document {
        let encoded = encode_document(doc)?;
        ctx.engine
            .app_data_replace(
                ctx.account,
                document_key.to_owned(),
                encoded,
                revision.cloned(),
            )
            .await
            .map_err(|e| format!("write {document_key}: {e}"))?;
    }
    let changed = merged.local_changed();
    if merged.has_db_writes() {
        let scope_owned = scope_id.to_owned();
        let now = jiff::Timestamp::now().as_second();
        let write = SyncExtensionDataWrite {
            pulled: merged
                .pulled
                .into_iter()
                .map(|(entry, hash)| ExtensionDataRow {
                    namespace: entry.namespace,
                    scope_id: scope_owned.clone(),
                    entry_id: entry.entry_id,
                    payload_json: entry.payload_json,
                    updated_at: now,
                    synced_hash: Some(hash),
                })
                .collect(),
            marked: merged.marked,
            deleted: merged.deleted,
            cleared_tombstones: merged.cleared_tombstones,
        };
        let baseline = local
            .iter()
            .map(|item| (item.entry.sync_id(), item.entry.content_hash()))
            .collect::<BTreeMap<_, _>>();
        let deleted = tombstones.to_vec();
        ctx.write_db
            .with_write(move |conn| {
                let read = conn.as_read();
                let current = sync_extension_data_for_scope_sync(&read, &scope_owned)?
                    .into_iter()
                    .map(|row| {
                        let entry = ExtensionEntry {
                            namespace: row.namespace,
                            entry_id: row.entry_id,
                            payload_json: row.payload_json,
                        };
                        (entry.sync_id(), entry.content_hash())
                    })
                    .collect::<BTreeMap<_, _>>();
                if current != baseline
                    || sync_tombstones_sync(&read, &scope_owned, NS_EXTENSIONS)? != deleted
                {
                    return Err("Extension data changed during mailbox sync".into());
                }
                apply_extension_data_sync_sync(conn, &scope_owned, &write, now)
            })
            .await?;
    }
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signature_fields_follow_the_winning_html_in_either_arrival_order() {
        let design = |fingerprint: &str| ExtensionEntry {
            namespace: SIGNATURE_DESIGNS.to_owned(),
            entry_id: "same-slot".into(),
            payload_json: serde_json::json!({"fingerprint":fingerprint}).to_string(),
        };
        let active = HashSet::from(["winner".to_owned()]);
        let choose = |here: &ExtensionEntry, there: &ExtensionEntry| {
            prefer_matching_design(here, there, &active)
        };
        let document = |name| DocumentEnvelope {
            version: 1,
            entries: vec![design(name)],
        };
        let here = merge_entries_with(
            Some(&document("other")),
            &[unsynced_item(design("winner"))],
            &[],
            choose,
        );
        assert!(here.pulled.is_empty());
        assert_eq!(
            here.document.expect("repair design").entries,
            [design("winner")]
        );
        let there = merge_entries_with(
            Some(&document("winner")),
            &[LocalItem {
                entry: design("other"),
                synced_hash: Some(design("winner").content_hash()),
            }],
            &[],
            choose,
        );
        assert!(there.document.is_none());
        assert_eq!(there.pulled[0].0, design("winner"));
    }

    #[test]
    fn signature_polls_compare_only_the_current_mailbox_and_changed_documents() {
        let mut index = BTreeMap::from([
            (SIGNATURES_DOCUMENT_KEY.to_owned(), "first".to_owned()),
            (KEY_EXTENSIONS.to_owned(), "design".to_owned()),
        ]);
        let original = SignatureRevisions::from_index(&index);
        let changes = |index: &BTreeMap<String, String>| {
            SignatureRevisions::from_index(index).changes_since(Some(&original))
        };
        assert_eq!(original.changes_since(None), (true, true));
        index.insert(KEY_TEMPLATES.to_owned(), "unrelated".to_owned());
        assert_eq!(changes(&index), (false, false));
        index.insert(SIGNATURES_DOCUMENT_KEY.to_owned(), "second".to_owned());
        assert_eq!(changes(&index), (true, false));
        index.insert(SIGNATURES_DOCUMENT_KEY.to_owned(), "first".to_owned());
        index.remove(KEY_EXTENSIONS);
        assert_eq!(changes(&index), (false, true));
        index.clear();
        assert_eq!(changes(&index), (true, true));
    }

    fn tpl(id: &str, name: &str, body: &str) -> TemplateEntry {
        TemplateEntry {
            id: id.to_owned(),
            name: name.to_owned(),
            subject: None,
            body_html: body.to_owned(),
        }
    }

    fn synced_item<T: SyncEntry>(entry: T) -> LocalItem<T> {
        let hash = entry.content_hash();
        LocalItem {
            entry,
            synced_hash: Some(hash),
        }
    }

    fn unsynced_item<T: SyncEntry>(entry: T) -> LocalItem<T> {
        LocalItem {
            entry,
            synced_hash: None,
        }
    }

    #[test]
    fn merge_pushes_local_templates_then_pulls_on_second_machine() {
        let local_a = [unsynced_item(tpl("t1", "Relance", "<p>Bonjour</p>"))];
        let merge_a = merge_entries(None, &local_a, &[]);
        let remote = merge_a.document.expect("first push creates remote doc");
        assert_eq!(remote.entries.len(), 1);
        assert_eq!(merge_a.marked.len(), 1);

        let merge_b = merge_entries(Some(&remote), &[], &[]);
        assert!(merge_b.document.is_none());
        assert_eq!(merge_b.pulled.len(), 1);
        assert_eq!(merge_b.pulled[0].0.name, "Relance");
    }

    #[test]
    fn merge_respects_local_edit_remote_edit_conflict_and_tombstone() {
        let base_a = tpl("a", "A", "<p>v1</p>");
        let base_b = tpl("b", "B", "<p>v1</p>");
        let base_c = tpl("c", "C", "<p>v1</p>");

        // Remote edited B, left A untouched, deleted nothing; local edited A,
        // edited B differently (conflict -> remote wins), and deleted C.
        let remote_b = tpl("b", "B", "<p>remote</p>");
        let remote_doc = DocumentEnvelope {
            version: DOCUMENT_VERSION,
            entries: vec![base_a.clone(), remote_b.clone(), base_c.clone()],
        };

        let mut local_a = synced_item(base_a);
        local_a.entry.body_html = "<p>local</p>".to_owned();
        let mut local_b = synced_item(base_b);
        local_b.entry.body_html = "<p>local-conflict</p>".to_owned();

        let merged = merge_entries(Some(&remote_doc), &[local_a, local_b], &["c".to_owned()]);
        let next_doc = merged.document.expect("remote doc updated");
        assert_eq!(next_doc.entries.len(), 2);
        assert_eq!(next_doc.entries[0].body_html, "<p>local</p>");
        assert_eq!(next_doc.entries[1].body_html, "<p>remote</p>");
        assert_eq!(merged.pulled.len(), 1);
        assert_eq!(merged.pulled[0].0.id, "b");
        assert_eq!(merged.cleared_tombstones, vec!["c".to_owned()]);
    }

    #[test]
    fn gzip_codec_stays_plain_when_small_and_compresses_large_documents() {
        let small = DocumentEnvelope {
            version: DOCUMENT_VERSION,
            entries: vec![tpl("t1", "Court", "<p>Salut</p>")],
        };
        let small_encoded = encode_document(&small).expect("encode small");
        assert!(!small_encoded.starts_with(GZIP_PREFIX));
        assert_eq!(
            decode_document::<TemplateEntry>(&small_encoded).expect("decode"),
            small
        );

        let large_body = "<p>Bonjour client, voici les informations demandees. </p>".repeat(900);
        let large = DocumentEnvelope {
            version: DOCUMENT_VERSION,
            entries: vec![tpl("t2", "Long", &large_body)],
        };
        let large_encoded = encode_document(&large).expect("encode large");
        assert!(large_encoded.starts_with(GZIP_PREFIX));
        assert!(large_encoded.len() < large_body.len() / 5);
        assert_eq!(
            decode_document::<TemplateEntry>(&large_encoded).expect("decode"),
            large
        );
    }

    #[test]
    fn extension_entries_from_multiple_namespaces_merge_without_collision() {
        let e1 = ExtensionEntry {
            namespace: "ext.crm".to_owned(),
            entry_id: "item-1".to_owned(),
            payload_json: r#"{"stage":"won"}"#.to_owned(),
        };
        let e2 = ExtensionEntry {
            namespace: "ext.notes".to_owned(),
            entry_id: "item-1".to_owned(),
            payload_json: r#"{"note":"VIP"}"#.to_owned(),
        };
        let merged = merge_entries(None, &[unsynced_item(e1), unsynced_item(e2)], &[]);
        let doc = merged.document.expect("pushed");
        assert_eq!(doc.entries.len(), 2);
    }
}

#[cfg(test)]
mod activation_tests {
    use super::template_access;
    #[tokio::test]
    async fn templates_require_installed_files_and_explicit_grants() {
        let dir = tempfile::tempdir().expect("profile");
        let root = dir.path();
        let id = "org.soflution.templates";
        let hash = "a".repeat(64);
        use sha2::{Digest, Sha256};
        let verified = Sha256::digest(b"fixture")
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        let set = |enabled: bool, assistant: bool| {
            let registry = serde_json::json!({"templates":if enabled {"enabled"}else{"disabled"},"assistants":assistant,
                "packages":{(id):{"enabled":enabled,"file_sha256":verified,"current":{"manifest":{"id":id},"sha256":hash}}}});
            std::fs::write(
                root.join("window.json"),
                serde_json::json!({"extensions":registry}).to_string(),
            )
            .expect("preferences");
        };
        assert!(!template_access(root, false).await);
        set(true, true);
        assert!(!template_access(root, false).await);
        std::fs::create_dir(root.join("extensions")).expect("packages");
        std::fs::write(
            root.join("extensions").join(format!("{hash}.json")),
            b"fixture",
        )
        .expect("package");
        set(false, true);
        assert!(!template_access(root, false).await);
        assert!(!template_access(root, true).await);
        set(true, false);
        assert!(template_access(root, false).await);
        assert!(!template_access(root, true).await);
        set(true, true);
        assert!(template_access(root, true).await);
        std::fs::write(
            root.join("extensions").join(format!("{hash}.json")),
            b"changed",
        )
        .expect("corrupt");
        assert!(!template_access(root, false).await);
        assert!(!template_access(root, true).await);
    }
}
