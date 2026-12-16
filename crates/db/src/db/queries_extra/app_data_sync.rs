//! Persistence helpers for mailbox app-data synchronization across
//! templates, mail rules, custom smart folders and extension data.
//!
//! Each synchronized namespace tracks its 3-way merge baseline in
//! `sync_entry_state` and local deletions in `sync_tombstones`, keyed by
//! `(scope_id, namespace, entry_id)` where `scope_id == ""` represents
//! personal cross-account data (synced through the user's vault account)
//! and any non-empty `scope_id` represents one mailbox `account_id`.

use std::collections::HashMap;

use rusqlite::{OptionalExtension as _, params};

use crate::db::{ReadConn, ReadError, WriteTarget, WriteTransactionTarget};

fn read_optional<T>(result: Result<T, ReadError>) -> Result<Option<T>, String> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(ReadError::Sql(rusqlite::Error::QueryReturnedNoRows)) => Ok(None),
        Err(error) => Err(error.to_string()),
    }
}

/// Scope id representing personal / cross-account data (`account_id IS NULL`).
pub const GLOBAL_SCOPE: &str = "";

/// Namespace constants persisted in `sync_entry_state` / `sync_tombstones`.
pub const NS_TEMPLATES: &str = "templates";
pub const NS_FILTER_RULES: &str = "filter_rules";
pub const NS_SMART_FOLDERS: &str = "smart_folders";
pub const NS_EXTENSIONS: &str = "extensions";

/// Settings key choosing which `app_data`-capable account hosts personal
/// (`GLOBAL_SCOPE`) synced documents. `"none"` disables personal vault sync;
/// absent falls back to the first active Graph/app-data account by sort order.
pub const SYNC_VAULT_ACCOUNT_SETTING: &str = "sync_vault_account_id";

/// Sentinel stored in `SYNC_VAULT_ACCOUNT_SETTING` to disable personal sync.
pub const SYNC_VAULT_DISABLED: &str = "none";

#[must_use]
pub fn scope_id_of(account_id: Option<&str>) -> &str {
    account_id.unwrap_or(GLOBAL_SCOPE)
}

/// Record a deletion tombstone for `(scope_id, namespace, entry_id)` when
/// that entry had previously synced with the remote store, and drop its
/// `sync_entry_state` row so it is never treated as still present.
pub fn record_sync_tombstone_if_synced(
    conn: &impl WriteTarget,
    scope_id: &str,
    namespace: &str,
    entry_id: &str,
) -> Result<(), String> {
    let was_synced: Option<String> = conn
        .query_row(
            "SELECT synced_hash FROM sync_entry_state \
             WHERE scope_id = ?1 AND namespace = ?2 AND entry_id = ?3",
            params![scope_id, namespace, entry_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    // An initial template upload can be in flight before its first mark.
    if was_synced.is_some() || namespace == NS_TEMPLATES {
        conn.execute(
            "INSERT OR IGNORE INTO sync_tombstones (scope_id, namespace, entry_id) \
             VALUES (?1, ?2, ?3)",
            params![scope_id, namespace, entry_id],
        )
        .map_err(|e| e.to_string())?;
        // Preserve the last agreed digest to detect remote edits made
        // during an offline deletion. It is cleared on acknowledgement.
        if namespace == NS_TEMPLATES {
            return Ok(());
        }
        conn.execute(
            "DELETE FROM sync_entry_state \
             WHERE scope_id = ?1 AND namespace = ?2 AND entry_id = ?3",
            params![scope_id, namespace, entry_id],
        )
        .map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Every `entry_id -> synced_hash` recorded for `(scope_id, namespace)`.
pub fn sync_entry_hashes_sync(
    conn: &ReadConn<'_>,
    scope_id: &str,
    namespace: &str,
) -> Result<HashMap<String, String>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT entry_id, synced_hash FROM sync_entry_state \
             WHERE scope_id = ?1 AND namespace = ?2",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(params![scope_id, namespace], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(|e| e.to_string())?;
    let mut map = HashMap::new();
    for item in rows {
        let (id, hash) = item.map_err(|e| e.to_string())?;
        map.insert(id, hash);
    }
    Ok(map)
}

/// Every entry id deleted locally in `(scope_id, namespace)` awaiting push.
pub fn sync_tombstones_sync(
    conn: &ReadConn<'_>,
    scope_id: &str,
    namespace: &str,
) -> Result<Vec<String>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT entry_id FROM sync_tombstones \
             WHERE scope_id = ?1 AND namespace = ?2",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(params![scope_id, namespace], |row| row.get::<_, String>(0))
        .map_err(|e| e.to_string())?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())
}

fn apply_sync_bookkeeping(
    tx: &impl WriteTarget,
    scope_id: &str,
    namespace: &str,
    marks: &[(String, String)],
    deleted_ids: &[String],
    cleared_tombstones: &[String],
    now: i64,
) -> Result<(), String> {
    for (entry_id, synced_hash) in marks {
        tx.execute(
            "INSERT INTO sync_entry_state (scope_id, namespace, entry_id, synced_hash, updated_at) \
             VALUES (?1, ?2, ?3, ?4, ?5) \
             ON CONFLICT(scope_id, namespace, entry_id) DO UPDATE SET \
               synced_hash = excluded.synced_hash, \
               updated_at = excluded.updated_at",
            params![scope_id, namespace, entry_id, synced_hash, now],
        )
        .map_err(|e| e.to_string())?;
    }
    for entry_id in deleted_ids {
        tx.execute(
            "DELETE FROM sync_entry_state \
             WHERE scope_id = ?1 AND namespace = ?2 AND entry_id = ?3",
            params![scope_id, namespace, entry_id],
        )
        .map_err(|e| e.to_string())?;
    }
    for entry_id in cleared_tombstones {
        tx.execute(
            "DELETE FROM sync_tombstones \
             WHERE scope_id = ?1 AND namespace = ?2 AND entry_id = ?3",
            params![scope_id, namespace, entry_id],
        )
        .map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Drop sync-state hashes for a scope so every local row in that scope is
/// treated as unsynced on the next pass (used when switching the personal
/// sync vault account so local personal rows union cleanly onto the new vault).
pub fn clear_sync_entry_state_for_scope_sync(
    tx: &impl WriteTarget,
    scope_id: &str,
) -> Result<(), String> {
    tx.execute(
        "DELETE FROM sync_entry_state WHERE scope_id = ?1",
        params![scope_id],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

// ── Vault account resolution ───────────────────────────────

/// Automatic vault selection must not publish personal templates to a team mailbox.
pub fn explicit_template_vault_sync(conn: &ReadConn<'_>, account_id: &str) -> Result<bool, String> {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM settings WHERE key=?1 AND value=?2)",
        params![SYNC_VAULT_ACCOUNT_SETTING, account_id],
        |row| row.get(0),
    )
    .map_err(|e| e.to_string())
}

/// Decide whether `account_id` is currently the user's personal vault account.
///
/// If `sync_vault_account_id` is set to `"none"`, returns `false`.
/// If set to a specific active Graph/app-data account id, returns `true` only
/// for that account. Otherwise, deterministically picks the first active
/// Graph account ordered by `sort_order, created_at, id` so every workstation
/// sharing the same accounts converges on the same vault without manual setup.
pub fn is_vault_account_sync(conn: &ReadConn<'_>, account_id: &str) -> Result<bool, String> {
    let configured: Option<String> = read_optional(conn.query_row(
        "SELECT value FROM settings WHERE key = ?1",
        params![SYNC_VAULT_ACCOUNT_SETTING],
        |row| row.get(0),
    ))?;
    if let Some(raw) = configured {
        let trimmed = raw.trim();
        if trimmed == SYNC_VAULT_DISABLED {
            return Ok(false);
        }
        if !trimmed.is_empty() {
            // Confirm the configured account is still active and Graph-backed.
            let active: Option<String> = read_optional(conn.query_row(
                "SELECT id FROM accounts \
                 WHERE id = ?1 AND is_active = 1 AND is_deleting = 0 AND provider = 'graph'",
                params![trimmed],
                |row| row.get(0),
            ))?;
            if let Some(valid_id) = active {
                return Ok(valid_id == account_id);
            }
        }
    }
    let default_vault: Option<String> = read_optional(conn.query_row(
        "SELECT id FROM accounts \
         WHERE is_active = 1 AND is_deleting = 0 AND provider = 'graph' \
         ORDER BY sort_order, created_at, id LIMIT 1",
        [],
        |row| row.get(0),
    ))?;
    Ok(default_vault.as_deref() == Some(account_id))
}

// ── Templates sync rows ────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncTemplateRow {
    pub id: String,
    pub account_id: Option<String>,
    pub name: String,
    pub subject: Option<String>,
    pub body_html: String,
    pub synced_hash: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SyncTemplateWrite {
    /// Snapshot observed before the network round trip.
    pub expected: Vec<SyncTemplateRow>,
    pub expected_deletions: Vec<String>,
    pub pulled: Vec<SyncTemplateRow>,
    pub marked: Vec<(String, String)>,
    pub deleted: Vec<String>,
    pub cleared_tombstones: Vec<String>,
}

impl SyncTemplateWrite {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.pulled.is_empty()
            && self.marked.is_empty()
            && self.deleted.is_empty()
            && self.cleared_tombstones.is_empty()
    }
}

pub fn sync_templates_for_scope_sync(
    conn: &ReadConn<'_>,
    account_id: Option<&str>,
) -> Result<Vec<SyncTemplateRow>, String> {
    let scope = scope_id_of(account_id);
    let hashes = sync_entry_hashes_sync(conn, scope, NS_TEMPLATES)?;
    let mut rows = Vec::new();
    match account_id {
        Some(aid) => {
            let mut stmt = conn
                .prepare(
                    "SELECT id, account_id, name, subject, body_html FROM templates \
                     WHERE account_id = ?1 ORDER BY id",
                )
                .map_err(|e| e.to_string())?;
            let iter = stmt
                .query_map(params![aid], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, Option<String>>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, Option<String>>(3)?,
                        row.get::<_, String>(4)?,
                    ))
                })
                .map_err(|e| e.to_string())?;
            for item in iter {
                let (id, acct, name, subject, body_html) = item.map_err(|e| e.to_string())?;
                let synced_hash = hashes.get(&id).cloned();
                rows.push(SyncTemplateRow {
                    id,
                    account_id: acct,
                    name,
                    subject,
                    body_html,
                    synced_hash,
                });
            }
        }
        None => {
            let mut stmt = conn
                .prepare(
                    "SELECT id, account_id, name, subject, body_html FROM templates \
                     WHERE account_id IS NULL ORDER BY id",
                )
                .map_err(|e| e.to_string())?;
            let iter = stmt
                .query_map([], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, Option<String>>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, Option<String>>(3)?,
                        row.get::<_, String>(4)?,
                    ))
                })
                .map_err(|e| e.to_string())?;
            for item in iter {
                let (id, acct, name, subject, body_html) = item.map_err(|e| e.to_string())?;
                let synced_hash = hashes.get(&id).cloned();
                rows.push(SyncTemplateRow {
                    id,
                    account_id: acct,
                    name,
                    subject,
                    body_html,
                    synced_hash,
                });
            }
        }
    }
    Ok(rows)
}

pub fn apply_template_sync_sync(
    conn: &impl WriteTransactionTarget,
    account_id: Option<&str>,
    write: &SyncTemplateWrite,
    now: i64,
) -> Result<(), String> {
    let scope = scope_id_of(account_id);
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    let read = tx.as_read();
    let mut pending = sync_tombstones_sync(&read, scope, NS_TEMPLATES)?;
    pending.sort();
    if pending != write.expected_deletions
        || sync_templates_for_scope_sync(&read, account_id)? != write.expected
    {
        return Err("Templates changed during sync; retry with a fresh snapshot".into());
    }
    let mut marks = write.marked.clone();
    for row in &write.pulled {
        let affected = tx.execute(
            "INSERT INTO templates (id, account_id, name, subject, body_html, created_at, updated_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6) \
             ON CONFLICT(id) DO UPDATE SET \
               account_id = excluded.account_id, \
               name = excluded.name, \
               subject = excluded.subject, \
               body_html = excluded.body_html, \
               updated_at = excluded.updated_at WHERE templates.account_id IS excluded.account_id",
            params![row.id, account_id, row.name, row.subject, row.body_html, now],
        )
        .map_err(|e| e.to_string())?;
        if affected == 0 {
            // Do not let a conflicting id in one scope block unrelated rows.
            continue;
        }
        if let Some(hash) = &row.synced_hash {
            marks.push((row.id.clone(), hash.clone()));
        }
    }
    for id in &write.deleted {
        match account_id {
            Some(aid) => {
                tx.execute(
                    "DELETE FROM templates WHERE id = ?1 AND account_id = ?2",
                    params![id, aid],
                )
                .map_err(|e| e.to_string())?;
            }
            None => {
                tx.execute(
                    "DELETE FROM templates WHERE id = ?1 AND account_id IS NULL",
                    params![id],
                )
                .map_err(|e| e.to_string())?;
            }
        }
    }
    apply_sync_bookkeeping(
        &tx,
        scope,
        NS_TEMPLATES,
        &marks,
        &[
            write.deleted.as_slice(),
            write.cleared_tombstones.as_slice(),
        ]
        .concat(),
        &write.cleared_tombstones,
        now,
    )?;
    tx.commit().map_err(|e| e.to_string())
}

// ── Filter rules sync rows ─────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncRuleRow {
    pub id: String,
    pub name: String,
    pub is_enabled: bool,
    pub criteria_json: String,
    pub actions_json: String,
    pub sort_order: i64,
    pub synced_hash: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SyncRuleWrite {
    pub pulled: Vec<SyncRuleRow>,
    pub marked: Vec<(String, String)>,
    pub deleted: Vec<String>,
    pub cleared_tombstones: Vec<String>,
}

impl SyncRuleWrite {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.pulled.is_empty()
            && self.marked.is_empty()
            && self.deleted.is_empty()
            && self.cleared_tombstones.is_empty()
    }
}

pub fn sync_rules_for_account_sync(
    conn: &ReadConn<'_>,
    account_id: &str,
) -> Result<Vec<SyncRuleRow>, String> {
    let hashes = sync_entry_hashes_sync(conn, account_id, NS_FILTER_RULES)?;
    let mut stmt = conn
        .prepare(
            "SELECT id, name, COALESCE(is_enabled, 1), criteria_json, actions_json, \
                    COALESCE(sort_order, 0) \
             FROM filter_rules WHERE account_id = ?1 \
             ORDER BY COALESCE(sort_order, 0), id",
        )
        .map_err(|e| e.to_string())?;
    let iter = stmt
        .query_map(params![account_id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)? != 0,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, i64>(5)?,
            ))
        })
        .map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for item in iter {
        let (id, name, is_enabled, criteria_json, actions_json, sort_order) =
            item.map_err(|e| e.to_string())?;
        let synced_hash = hashes.get(&id).cloned();
        out.push(SyncRuleRow {
            id,
            name,
            is_enabled,
            criteria_json,
            actions_json,
            sort_order,
            synced_hash,
        });
    }
    Ok(out)
}

pub fn apply_rule_sync_sync(
    conn: &impl WriteTransactionTarget,
    account_id: &str,
    write: &SyncRuleWrite,
    now: i64,
) -> Result<(), String> {
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    let mut marks = write.marked.clone();
    for row in &write.pulled {
        tx.execute(
            "INSERT INTO filter_rules \
               (id, account_id, name, is_enabled, criteria_json, actions_json, sort_order, created_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8) \
             ON CONFLICT(id) DO UPDATE SET \
               account_id = excluded.account_id, \
               name = excluded.name, \
               is_enabled = excluded.is_enabled, \
               criteria_json = excluded.criteria_json, \
               actions_json = excluded.actions_json, \
               sort_order = excluded.sort_order",
            params![
                row.id,
                account_id,
                row.name,
                row.is_enabled,
                row.criteria_json,
                row.actions_json,
                row.sort_order,
                now
            ],
        )
        .map_err(|e| e.to_string())?;
        if let Some(hash) = &row.synced_hash {
            marks.push((row.id.clone(), hash.clone()));
        }
    }
    for id in &write.deleted {
        tx.execute(
            "DELETE FROM filter_rules WHERE id = ?1 AND account_id = ?2",
            params![id, account_id],
        )
        .map_err(|e| e.to_string())?;
    }
    apply_sync_bookkeeping(
        &tx,
        account_id,
        NS_FILTER_RULES,
        &marks,
        &write.deleted,
        &write.cleared_tombstones,
        now,
    )?;
    tx.commit().map_err(|e| e.to_string())
}

// ── Smart folders sync rows ────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncSmartFolderRow {
    pub id: String,
    pub name: String,
    pub query: String,
    pub icon: String,
    pub color: Option<String>,
    pub sort_order: i64,
    pub synced_hash: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SyncSmartFolderWrite {
    pub pulled: Vec<SyncSmartFolderRow>,
    pub marked: Vec<(String, String)>,
    pub deleted: Vec<String>,
    pub cleared_tombstones: Vec<String>,
}

impl SyncSmartFolderWrite {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.pulled.is_empty()
            && self.marked.is_empty()
            && self.deleted.is_empty()
            && self.cleared_tombstones.is_empty()
    }
}

pub fn sync_smart_folders_for_scope_sync(
    conn: &ReadConn<'_>,
    account_id: Option<&str>,
) -> Result<Vec<SyncSmartFolderRow>, String> {
    let scope = scope_id_of(account_id);
    let hashes = sync_entry_hashes_sync(conn, scope, NS_SMART_FOLDERS)?;
    let mut rows = Vec::new();
    match account_id {
        Some(aid) => {
            let mut stmt = conn
                .prepare(
                    "SELECT id, name, query, COALESCE(icon, 'Search'), color, COALESCE(sort_order, 0) \
                     FROM smart_folders \
                     WHERE account_id = ?1 AND COALESCE(is_default, 0) = 0 \
                     ORDER BY COALESCE(sort_order, 0), id",
                )
                .map_err(|e| e.to_string())?;
            let iter = stmt
                .query_map(params![aid], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, Option<String>>(4)?,
                        row.get::<_, i64>(5)?,
                    ))
                })
                .map_err(|e| e.to_string())?;
            for item in iter {
                let (id, name, query, icon, color, sort_order) = item.map_err(|e| e.to_string())?;
                let synced_hash = hashes.get(&id).cloned();
                rows.push(SyncSmartFolderRow {
                    id,
                    name,
                    query,
                    icon,
                    color,
                    sort_order,
                    synced_hash,
                });
            }
        }
        None => {
            let mut stmt = conn
                .prepare(
                    "SELECT id, name, query, COALESCE(icon, 'Search'), color, COALESCE(sort_order, 0) \
                     FROM smart_folders \
                     WHERE account_id IS NULL AND COALESCE(is_default, 0) = 0 \
                     ORDER BY COALESCE(sort_order, 0), id",
                )
                .map_err(|e| e.to_string())?;
            let iter = stmt
                .query_map([], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, Option<String>>(4)?,
                        row.get::<_, i64>(5)?,
                    ))
                })
                .map_err(|e| e.to_string())?;
            for item in iter {
                let (id, name, query, icon, color, sort_order) = item.map_err(|e| e.to_string())?;
                let synced_hash = hashes.get(&id).cloned();
                rows.push(SyncSmartFolderRow {
                    id,
                    name,
                    query,
                    icon,
                    color,
                    sort_order,
                    synced_hash,
                });
            }
        }
    }
    Ok(rows)
}

pub fn apply_smart_folder_sync_sync(
    conn: &impl WriteTransactionTarget,
    account_id: Option<&str>,
    write: &SyncSmartFolderWrite,
    now: i64,
) -> Result<(), String> {
    let scope = scope_id_of(account_id);
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    let mut marks = write.marked.clone();
    for row in &write.pulled {
        tx.execute(
            "INSERT INTO smart_folders \
               (id, account_id, name, query, icon, color, sort_order, is_default, created_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 0, ?8) \
             ON CONFLICT(id) DO UPDATE SET \
               account_id = excluded.account_id, \
               name = excluded.name, \
               query = excluded.query, \
               icon = excluded.icon, \
               color = excluded.color, \
               sort_order = excluded.sort_order",
            params![
                row.id,
                account_id,
                row.name,
                row.query,
                row.icon,
                row.color,
                row.sort_order,
                now
            ],
        )
        .map_err(|e| e.to_string())?;
        if let Some(hash) = &row.synced_hash {
            marks.push((row.id.clone(), hash.clone()));
        }
    }
    for id in &write.deleted {
        match account_id {
            Some(aid) => {
                tx.execute(
                    "DELETE FROM smart_folders \
                     WHERE id = ?1 AND account_id = ?2 AND COALESCE(is_default, 0) = 0",
                    params![id, aid],
                )
                .map_err(|e| e.to_string())?;
            }
            None => {
                tx.execute(
                    "DELETE FROM smart_folders \
                     WHERE id = ?1 AND account_id IS NULL AND COALESCE(is_default, 0) = 0",
                    params![id],
                )
                .map_err(|e| e.to_string())?;
            }
        }
    }
    apply_sync_bookkeeping(
        &tx,
        scope,
        NS_SMART_FOLDERS,
        &marks,
        &write.deleted,
        &write.cleared_tombstones,
        now,
    )?;
    tx.commit().map_err(|e| e.to_string())
}

// ── Extension data CRUD + sync rows ────────────────────────

/// Composite key used in `sync_entry_state` / `sync_tombstones` for
/// `extension_data` entries so every `(namespace, entry_id)` pair has a
/// unique identity inside `NS_EXTENSIONS`.
#[must_use]
pub fn extension_sync_key(namespace: &str, entry_id: &str) -> String {
    format!("{namespace}\u{001f}{entry_id}")
}

/// Split a composite `extension_sync_key` back into `(namespace, entry_id)`.
#[must_use]
pub fn split_extension_sync_key(key: &str) -> Option<(&str, &str)> {
    key.split_once('\u{001f}')
}

/// Validate an extension namespace or entry id: non-empty, ASCII printable
/// without control characters or the internal unit separator.
pub fn validate_extension_identifier(label: &str, value: &str) -> Result<(), String> {
    let trimmed = value.trim();
    if trimmed.is_empty() || trimmed != value {
        return Err(format!(
            "{label} must be non-empty with no surrounding whitespace"
        ));
    }
    if value.len() > 128 {
        return Err(format!("{label} exceeds 128 bytes"));
    }
    if value.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return Err(format!("{label} contains control characters"));
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtensionDataRow {
    pub namespace: String,
    pub scope_id: String,
    pub entry_id: String,
    pub payload_json: String,
    pub updated_at: i64,
    pub synced_hash: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SyncExtensionDataWrite {
    pub pulled: Vec<ExtensionDataRow>,
    pub marked: Vec<(String, String)>,
    pub deleted: Vec<String>,
    pub cleared_tombstones: Vec<String>,
}

impl SyncExtensionDataWrite {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.pulled.is_empty()
            && self.marked.is_empty()
            && self.deleted.is_empty()
            && self.cleared_tombstones.is_empty()
    }
}

pub fn db_extension_data_list_sync(
    conn: &ReadConn<'_>,
    namespace: Option<&str>,
    account_id: Option<&str>,
) -> Result<Vec<ExtensionDataRow>, String> {
    let scope_filter = account_id.map(str::to_owned);
    let mut out = Vec::new();
    match (namespace, scope_filter) {
        (Some(ns), Some(scope)) => {
            let mut stmt = conn
                .prepare(
                    "SELECT namespace, scope_id, entry_id, payload_json, updated_at \
                     FROM extension_data WHERE namespace = ?1 AND scope_id = ?2 \
                     ORDER BY entry_id",
                )
                .map_err(|e| e.to_string())?;
            let iter = stmt
                .query_map(params![ns, scope], extension_row_from_sql)
                .map_err(|e| e.to_string())?;
            for row in iter {
                out.push(row.map_err(|e| e.to_string())?);
            }
        }
        (Some(ns), None) => {
            let mut stmt = conn
                .prepare(
                    "SELECT namespace, scope_id, entry_id, payload_json, updated_at \
                     FROM extension_data WHERE namespace = ?1 \
                     ORDER BY scope_id, entry_id",
                )
                .map_err(|e| e.to_string())?;
            let iter = stmt
                .query_map(params![ns], extension_row_from_sql)
                .map_err(|e| e.to_string())?;
            for row in iter {
                out.push(row.map_err(|e| e.to_string())?);
            }
        }
        (None, Some(scope)) => {
            let mut stmt = conn
                .prepare(
                    "SELECT namespace, scope_id, entry_id, payload_json, updated_at \
                     FROM extension_data WHERE scope_id = ?1 \
                     ORDER BY namespace, entry_id",
                )
                .map_err(|e| e.to_string())?;
            let iter = stmt
                .query_map(params![scope], extension_row_from_sql)
                .map_err(|e| e.to_string())?;
            for row in iter {
                out.push(row.map_err(|e| e.to_string())?);
            }
        }
        (None, None) => {
            let mut stmt = conn
                .prepare(
                    "SELECT namespace, scope_id, entry_id, payload_json, updated_at \
                     FROM extension_data ORDER BY namespace, scope_id, entry_id",
                )
                .map_err(|e| e.to_string())?;
            let iter = stmt
                .query_map([], extension_row_from_sql)
                .map_err(|e| e.to_string())?;
            for row in iter {
                out.push(row.map_err(|e| e.to_string())?);
            }
        }
    }
    Ok(out)
}

fn extension_row_from_sql(row: &rusqlite::Row<'_>) -> rusqlite::Result<ExtensionDataRow> {
    Ok(ExtensionDataRow {
        namespace: row.get(0)?,
        scope_id: row.get(1)?,
        entry_id: row.get(2)?,
        payload_json: row.get(3)?,
        updated_at: row.get(4)?,
        synced_hash: None,
    })
}

pub fn db_extension_data_set_sync(
    conn: &impl WriteTarget,
    namespace: &str,
    account_id: Option<&str>,
    entry_id: &str,
    payload_json: &str,
) -> Result<(), String> {
    validate_extension_identifier("namespace", namespace)?;
    validate_extension_identifier("entry_id", entry_id)?;
    serde_json::from_str::<serde_json::Value>(payload_json)
        .map_err(|e| format!("payload_json is not valid JSON: {e}"))?;
    let scope = scope_id_of(account_id);
    conn.execute(
        "INSERT INTO extension_data (namespace, scope_id, entry_id, payload_json, updated_at) \
         VALUES (?1, ?2, ?3, ?4, unixepoch()) \
         ON CONFLICT(namespace, scope_id, entry_id) DO UPDATE SET \
           payload_json = excluded.payload_json, \
           updated_at = unixepoch()",
        params![namespace, scope, entry_id, payload_json],
    )
    .map_err(|e| e.to_string())?;
    // Re-creating an entry clears any pending deletion tombstone for it.
    let key = extension_sync_key(namespace, entry_id);
    conn.execute(
        "DELETE FROM sync_tombstones \
         WHERE scope_id = ?1 AND namespace = ?2 AND entry_id = ?3",
        params![scope, NS_EXTENSIONS, key],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

pub fn db_extension_data_delete_sync(
    conn: &impl WriteTarget,
    namespace: &str,
    account_id: Option<&str>,
    entry_id: &str,
) -> Result<(), String> {
    validate_extension_identifier("namespace", namespace)?;
    validate_extension_identifier("entry_id", entry_id)?;
    let scope = scope_id_of(account_id);
    let key = extension_sync_key(namespace, entry_id);
    record_sync_tombstone_if_synced(conn, scope, NS_EXTENSIONS, &key)?;
    conn.execute(
        "DELETE FROM extension_data \
         WHERE namespace = ?1 AND scope_id = ?2 AND entry_id = ?3",
        params![namespace, scope, entry_id],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

pub fn sync_extension_data_for_scope_sync(
    conn: &ReadConn<'_>,
    scope_id: &str,
) -> Result<Vec<ExtensionDataRow>, String> {
    let hashes = sync_entry_hashes_sync(conn, scope_id, NS_EXTENSIONS)?;
    let mut rows = db_extension_data_list_sync(conn, None, Some(scope_id))?;
    for row in &mut rows {
        let key = extension_sync_key(&row.namespace, &row.entry_id);
        row.synced_hash = hashes.get(&key).cloned();
    }
    Ok(rows)
}

pub fn apply_extension_data_sync_sync(
    conn: &impl WriteTransactionTarget,
    scope_id: &str,
    write: &SyncExtensionDataWrite,
    now: i64,
) -> Result<(), String> {
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    let mut marks = write.marked.clone();
    for row in &write.pulled {
        tx.execute(
            "INSERT INTO extension_data (namespace, scope_id, entry_id, payload_json, updated_at) \
             VALUES (?1, ?2, ?3, ?4, ?5) \
             ON CONFLICT(namespace, scope_id, entry_id) DO UPDATE SET \
               payload_json = excluded.payload_json, \
               updated_at = excluded.updated_at",
            params![row.namespace, scope_id, row.entry_id, row.payload_json, now],
        )
        .map_err(|e| e.to_string())?;
        if let Some(hash) = &row.synced_hash {
            marks.push((
                extension_sync_key(&row.namespace, &row.entry_id),
                hash.clone(),
            ));
        }
    }
    for composite_key in &write.deleted {
        if let Some((namespace, entry_id)) = split_extension_sync_key(composite_key) {
            tx.execute(
                "DELETE FROM extension_data \
                 WHERE namespace = ?1 AND scope_id = ?2 AND entry_id = ?3",
                params![namespace, scope_id, entry_id],
            )
            .map_err(|e| e.to_string())?;
        }
    }
    apply_sync_bookkeeping(
        &tx,
        scope_id,
        NS_EXTENSIONS,
        &marks,
        &write.deleted,
        &write.cleared_tombstones,
        now,
    )?;
    tx.commit().map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{WriteConn, migrations};
    use rusqlite::Connection;

    fn setup_db() -> Connection {
        let conn = Connection::open_in_memory().expect("open in-memory db");
        migrations::run_all(&conn).expect("migrations");
        conn.execute(
            "INSERT INTO accounts (id, email, provider, is_active, sort_order) \
             VALUES ('acc-1', 'a@example.com', 'graph', 1, 0), \
                    ('acc-2', 'b@example.com', 'graph', 1, 1), \
                    ('acc-imap', 'c@example.com', 'imap', 1, 2)",
            [],
        )
        .expect("seed accounts");
        conn
    }

    #[test]
    fn templates_do_not_cross_accounts_or_overwrite_a_newer_edit() {
        let conn = setup_db();
        let write = WriteConn::from_raw(&conn);
        assert!(!explicit_template_vault_sync(&write.as_read(), "acc-1").expect("vault"));
        let row = SyncTemplateRow {
            id: "a".into(),
            account_id: Some("acc-1".into()),
            name: "Bookings".into(),
            subject: None,
            body_html: "Hi".into(),
            synced_hash: Some("hash".into()),
        };
        let pull = SyncTemplateWrite {
            pulled: vec![row.clone()],
            ..Default::default()
        };
        apply_template_sync_sync(&write, Some("acc-1"), &pull, 1).expect("first device");
        apply_template_sync_sync(&write, Some("acc-2"), &pull, 2).expect("skip foreign id");
        assert!(
            sync_templates_for_scope_sync(&write.as_read(), Some("acc-2"))
                .expect("bar")
                .is_empty()
        );
        conn.execute("UPDATE templates SET name='Newer' WHERE id='a'", [])
            .expect("local edit");
        let deletion = SyncTemplateWrite {
            expected: vec![row],
            deleted: vec!["a".into()],
            ..Default::default()
        };
        assert!(apply_template_sync_sync(&write, Some("acc-1"), &deletion, 3).is_err());
        assert_eq!(
            sync_templates_for_scope_sync(&write.as_read(), Some("acc-1")).expect("bookings")[0]
                .name,
            "Newer"
        );
    }

    #[test]
    fn vault_account_defaults_to_first_graph_account_and_respects_override() {
        let conn = setup_db();
        let read = WriteConn::from_raw(&conn);
        assert!(is_vault_account_sync(&read.as_read(), "acc-1").expect("vault check"));
        assert!(!is_vault_account_sync(&read.as_read(), "acc-2").expect("vault check"));
        assert!(!is_vault_account_sync(&read.as_read(), "acc-imap").expect("vault check"));

        conn.execute(
            "INSERT INTO settings (key, value) VALUES (?1, 'acc-2')",
            params![SYNC_VAULT_ACCOUNT_SETTING],
        )
        .expect("set vault");
        assert!(!is_vault_account_sync(&read.as_read(), "acc-1").expect("vault check"));
        assert!(is_vault_account_sync(&read.as_read(), "acc-2").expect("vault check"));

        conn.execute(
            "UPDATE settings SET value = ?1 WHERE key = ?2",
            params![SYNC_VAULT_DISABLED, SYNC_VAULT_ACCOUNT_SETTING],
        )
        .expect("disable vault");
        assert!(!is_vault_account_sync(&read.as_read(), "acc-1").expect("vault check"));
        assert!(!is_vault_account_sync(&read.as_read(), "acc-2").expect("vault check"));
    }

    #[test]
    fn extension_data_crud_records_tombstone_only_when_previously_synced() {
        let conn = setup_db();
        let write = WriteConn::from_raw(&conn);

        db_extension_data_set_sync(
            &write,
            "ext.notes",
            Some("acc-1"),
            "thread-1",
            r#"{"text":"hi"}"#,
        )
        .expect("set");
        let list = db_extension_data_list_sync(&write.as_read(), Some("ext.notes"), Some("acc-1"))
            .expect("list");
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].payload_json, r#"{"text":"hi"}"#);

        // Deleting an unsynced entry leaves no tombstone behind.
        db_extension_data_delete_sync(&write, "ext.notes", Some("acc-1"), "thread-1")
            .expect("delete unsynced");
        assert!(
            sync_tombstones_sync(&write.as_read(), "acc-1", NS_EXTENSIONS)
                .expect("tombstones")
                .is_empty()
        );

        // Mark an entry as synced, then delete it: tombstone must be recorded.
        db_extension_data_set_sync(
            &write,
            "ext.notes",
            Some("acc-1"),
            "thread-2",
            r#"{"text":"ok"}"#,
        )
        .expect("set");
        let key = extension_sync_key("ext.notes", "thread-2");
        apply_extension_data_sync_sync(
            &write,
            "acc-1",
            &SyncExtensionDataWrite {
                marked: vec![(key.clone(), "hash-1".to_owned())],
                ..SyncExtensionDataWrite::default()
            },
            100,
        )
        .expect("mark synced");

        db_extension_data_delete_sync(&write, "ext.notes", Some("acc-1"), "thread-2")
            .expect("delete synced");
        assert_eq!(
            sync_tombstones_sync(&write.as_read(), "acc-1", NS_EXTENSIONS).expect("tombstones"),
            vec![key]
        );
    }

    #[test]
    fn smart_folder_sync_skips_built_in_defaults_and_applies_custom_rows() {
        let conn = setup_db();
        let write = WriteConn::from_raw(&conn);
        // Built-in default smart folders (`is_default = 1`) must not be synced.
        assert!(
            sync_smart_folders_for_scope_sync(&write.as_read(), None)
                .expect("read global")
                .is_empty()
        );

        let pulled = SyncSmartFolderRow {
            id: "sf-custom-1".to_owned(),
            name: "Factures".to_owned(),
            query: "has:attachment facture".to_owned(),
            icon: "Search".to_owned(),
            color: Some("#2F7BF5".to_owned()),
            sort_order: 5,
            synced_hash: Some("h1".to_owned()),
        };
        apply_smart_folder_sync_sync(
            &write,
            None,
            &SyncSmartFolderWrite {
                pulled: vec![pulled],
                ..SyncSmartFolderWrite::default()
            },
            200,
        )
        .expect("apply");

        let rows = sync_smart_folders_for_scope_sync(&write.as_read(), None).expect("read");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].name, "Factures");
        assert_eq!(rows[0].synced_hash.as_deref(), Some("h1"));
    }
}
