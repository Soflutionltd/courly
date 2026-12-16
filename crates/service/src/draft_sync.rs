//! Server-side synchronization for compose drafts.
//!
//! When the UI saves a compose draft (`action.save_draft`), the Service
//! persists it immediately into `local_drafts` and spawns a serialized
//! push task here to mirror the draft to the account's server Drafts
//! folder via `conduit` (`draft_create` / `draft_update` / `draft_discard`).
//!
//! Concurrency & idempotency:
//! - Concurrent saves for the same `draft_id` serialize through a per-draft
//!   async mutex. Each run re-reads the latest row from `local_drafts`, so
//!   rapid auto-saves coalesce cleanly.
//! - After pushing, `mark_draft_synced_if_unmodified_sync` records
//!   `remote_draft_id` unconditionally (so subsequent pushes update rather
//!   than duplicate) and flips `sync_status = 'synced'` only if `updated_at`
//!   has not advanced while the network call was in flight.
//! - Protocols whose `draft_update` is unsupported (IMAP, where UIDs are
//!   immutable) push a new draft via `draft_create` first, record the new
//!   handle, and then best-effort discard the previous handle so the server
//!   never loses the draft or accumulates stale copies.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use conduit_types::{AccountErrorKind, AccountId, Address, DraftHandle, DraftPatch};
use db::db::types::DbLocalDraft;

use crate::boot::BootSharedState;

/// Per-draft lock table preventing concurrent remote pushes of the same draft.
#[derive(Default)]
pub(crate) struct DraftSyncCoordinator {
    locks: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
}

impl DraftSyncCoordinator {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn lock_for(&self, draft_id: &str) -> Arc<tokio::sync::Mutex<()>> {
        let mut map = self.locks.lock().expect("draft_sync locks poisoned");
        Arc::clone(
            map.entry(draft_id.to_string())
                .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(()))),
        )
    }
}

/// Spawn a background sync for a single local draft.
pub(crate) fn spawn_sync(state: Arc<BootSharedState>, account_id: String, draft_id: String) {
    tokio::spawn(async move {
        if state.is_shutting_down() {
            return;
        }
        sync_draft_once(&state, &account_id, &draft_id).await;
    });
}

/// Spawn a startup sweep pushing any `'pending'` drafts (e.g., drafts saved
/// while offline or drained from the WAL on boot).
pub(crate) fn spawn_sync_pending_drafts(state: Arc<BootSharedState>) {
    tokio::spawn(async move {
        if state.is_shutting_down() {
            return;
        }
        let Ok(write_db) = state.write_db_state() else {
            return;
        };
        let pending = match write_db
            .with_write(|conn| {
                db::db::queries_extra::draft_lifecycle::get_all_pending_draft_ids_sync(conn)
            })
            .await
        {
            Ok(rows) => rows,
            Err(e) => {
                log::warn!("draft_sync: failed to list pending drafts on startup: {e}");
                return;
            }
        };
        for (account_id, draft_id) in pending {
            if state.is_shutting_down() {
                break;
            }
            sync_draft_once(&state, &account_id, &draft_id).await;
        }
    });
}

async fn sync_draft_once(state: &Arc<BootSharedState>, account_id: &str, draft_id: &str) {
    let lock = state.draft_sync().lock_for(draft_id);
    let _guard = lock.lock().await;

    if state.is_shutting_down() {
        return;
    }

    let Some(sync_runtime) = state.sync_runtime() else {
        return;
    };
    let Ok(write_db) = state.write_db_state() else {
        return;
    };

    let draft_id_lookup = draft_id.to_string();
    let draft = match write_db
        .with_write(move |conn| {
            db::db::queries_extra::db_get_local_draft_sync(conn, &draft_id_lookup)
        })
        .await
    {
        Ok(Some(row)) => row,
        Ok(None) => return,
        Err(e) => {
            log::warn!("draft_sync: load draft {draft_id} failed: {e}");
            return;
        }
    };

    if draft.account_id != account_id || draft.sync_status != "pending" {
        return;
    }

    // Do not push completely empty drafts (no recipients, no subject, no body).
    if is_empty_draft(&draft) {
        return;
    }

    let action_account = match sync_runtime.resident_action_account(account_id).await {
        Ok(acc) => acc,
        Err(e) => {
            log::debug!("draft_sync: account {account_id} not ready for draft sync: {e}");
            return;
        }
    };

    let account = AccountId(account_id.to_string());
    let caps = match action_account.engine.account_capabilities(&account) {
        Ok(c) => c,
        Err(e) => {
            log::debug!("draft_sync: capabilities unavailable for {account_id}: {e}");
            return;
        }
    };

    if !caps.pim_methods.draft_create {
        return;
    }

    let patch = build_draft_patch(&draft);

    let pushed_remote_id: Option<(String, Option<String>)> = match draft.remote_draft_id.as_deref()
    {
        Some(existing_id) if caps.pim_methods.draft_update => {
            match action_account
                .engine
                .draft_update(&account, DraftHandle(existing_id.to_string()), patch)
                .await
            {
                Ok(()) => Some((existing_id.to_string(), None)),
                Err(conduit_sync::Error::Account(err))
                    if matches!(err.kind(), AccountErrorKind::NotFound(_)) =>
                {
                    // A concurrent move to Trash can invalidate this handle.
                    // Never turn a failed update into a new server message.
                    // A genuine unsynced edit stays available in local_drafts.
                    log::debug!("draft_sync: missing provider draft during update of {draft_id}");
                    None
                }
                Err(e) => {
                    log::warn!("draft_sync: update draft {draft_id} on {account_id} failed: {e}");
                    None
                }
            }
        }
        Some(existing_id) => {
            // Provider supports create+discard but not in-place update (IMAP):
            // create the new copy first so the draft is never lost, then discard
            // the previous UID after recording the new handle.
            match action_account.engine.draft_create(&account, patch).await {
                Ok(new_handle) => Some((new_handle.0, Some(existing_id.to_string()))),
                Err(e) => {
                    log::warn!("draft_sync: replace draft {draft_id} on {account_id} failed: {e}");
                    None
                }
            }
        }
        None => match action_account.engine.draft_create(&account, patch).await {
            Ok(handle) => Some((handle.0, None)),
            Err(e) => {
                log::warn!("draft_sync: create draft {draft_id} on {account_id} failed: {e}");
                None
            }
        },
    };

    let Some((remote_id, old_to_discard)) = pushed_remote_id else {
        return;
    };

    let discard = match write_db
        .with_write(move |conn| finish_push(conn, &draft, remote_id, old_to_discard))
        .await
    {
        Ok(discard) => discard,
        Err(e) => {
            log::warn!("draft_sync: persist remote_draft_id for {draft_id} failed: {e}");
            return;
        }
    };

    if let Some(handle) = discard
        && let Err(e) = action_account
            .engine
            .draft_discard(&account, DraftHandle(handle))
            .await
    {
        log::warn!("draft_sync: discard superseded draft for {draft_id} failed: {e}");
    }

    crate::mcp::notify_mailbox_changed(state, account_id).await;
}

/// A trash move can retire a pending draft while IMAP is creating its
/// replacement. Decide which handle to discard on the same writer turn
/// as recording the new handle. Never discard an in-place update.
pub(crate) fn finish_push(
    conn: &impl db::db::WriteTarget,
    draft: &DbLocalDraft,
    remote_id: String,
    replaced: Option<String>,
) -> Result<Option<String>, String> {
    use db::db::queries_extra::{db_get_local_draft_sync, mark_draft_synced_if_unmodified_sync};
    let current = db_get_local_draft_sync(conn, &draft.id)?;
    if !current.as_ref().is_some_and(|row| {
        row.account_id == draft.account_id
            && row.sync_status == "pending"
            && row.remote_draft_id == draft.remote_draft_id
    }) {
        return Ok((draft.remote_draft_id.as_deref() != Some(&remote_id)).then_some(remote_id));
    }
    mark_draft_synced_if_unmodified_sync(conn, &draft.id, &remote_id, draft.updated_at)?;
    Ok(replaced.filter(|old| *old != remote_id))
}

fn is_empty_draft(draft: &DbLocalDraft) -> bool {
    let has_text = |opt: &Option<String>| opt.as_deref().is_some_and(|s| !s.trim().is_empty());
    !has_text(&draft.to_addresses)
        && !has_text(&draft.cc_addresses)
        && !has_text(&draft.bcc_addresses)
        && !has_text(&draft.subject)
        && !has_text(&draft.body_html)
}

/// Convert a `local_drafts` row into a `conduit_types::DraftPatch`.
pub(crate) fn build_draft_patch(draft: &DbLocalDraft) -> DraftPatch {
    let mut patch = DraftPatch::default();
    if let Some(from) = draft
        .from_email
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        patch.from = Some(Some(Address::bare(from)));
    }
    patch.to = Some(parse_address_csv(draft.to_addresses.as_deref()));
    patch.cc = Some(parse_address_csv(draft.cc_addresses.as_deref()));
    patch.bcc = Some(parse_address_csv(draft.bcc_addresses.as_deref()));
    patch.subject = Some(
        draft
            .subject
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned),
    );
    let html = draft.body_html.as_deref().unwrap_or_default();
    if !html.trim().is_empty() {
        patch.body_html = Some(Some(html.to_string()));
        patch.body_text = Some(Some(strip_html_to_text(html)));
    } else {
        patch.body_html = Some(None);
        patch.body_text = Some(Some(String::new()));
    }
    if let Some(reply_to) = draft
        .reply_to_message_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        patch.in_reply_to = Some(Some(reply_to.to_string()));
    }
    patch
}

fn parse_address_csv(csv: Option<&str>) -> Vec<Address> {
    let Some(raw) = csv else {
        return Vec::new();
    };
    raw.split(',')
        .map(str::trim)
        .filter(|entry| !entry.is_empty() && entry.contains('@'))
        .map(parse_single_address)
        .collect()
}

fn parse_single_address(entry: &str) -> Address {
    if let (Some(open), Some(close)) = (entry.find('<'), entry.rfind('>'))
        && open < close
    {
        let addr = entry[open + 1..close].trim();
        let name = entry[..open].trim().trim_matches('"');
        if !name.is_empty() {
            return Address::named(name, addr);
        }
        return Address::bare(addr);
    }
    Address::bare(entry)
}

fn strip_html_to_text(html: &str) -> String {
    let normalized = html
        .replace("<br>", "\n")
        .replace("<br/>", "\n")
        .replace("<br />", "\n")
        .replace("</p>", "\n")
        .replace("</div>", "\n")
        .replace("&nbsp;", " ")
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"");
    let mut out = String::with_capacity(normalized.len());
    let mut in_tag = false;
    for ch in normalized.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_draft() -> DbLocalDraft {
        DbLocalDraft {
            id: "draft-1".into(),
            account_id: "acc-1".into(),
            to_addresses: Some("Alice <alice@example.com>, bob@example.com".into()),
            cc_addresses: Some("carol@example.com".into()),
            bcc_addresses: None,
            subject: Some("Hello world".into()),
            body_html: Some("<p>Line 1</p><p>Line 2 &amp; more</p>".into()),
            reply_to_message_id: Some("<orig@example.com>".into()),
            thread_id: None,
            from_email: Some("me@example.com".into()),
            signature_id: None,
            remote_draft_id: None,
            attachments: None,
            signature_separator_index: None,
            created_at: 10,
            updated_at: 20,
            sync_status: "pending".into(),
        }
    }

    #[test]
    fn build_draft_patch_populates_addresses_and_bodies() {
        let draft = sample_draft();
        let patch = build_draft_patch(&draft);

        let to = patch.to.expect("to present");
        assert_eq!(to.len(), 2);
        assert_eq!(to[0].name.as_deref(), Some("Alice"));
        assert_eq!(to[0].address, "alice@example.com");
        assert_eq!(to[1].name, None);
        assert_eq!(to[1].address, "bob@example.com");

        let cc = patch.cc.expect("cc present");
        assert_eq!(cc.len(), 1);
        assert_eq!(cc[0].address, "carol@example.com");
        assert_eq!(patch.bcc.expect("bcc present").len(), 0);
        assert_eq!(patch.subject, Some(Some("Hello world".to_string())));
        assert_eq!(
            patch.body_text,
            Some(Some("Line 1\nLine 2 & more".to_string()))
        );
        assert_eq!(
            patch.in_reply_to,
            Some(Some("<orig@example.com>".to_string()))
        );
    }

    #[test]
    fn empty_draft_is_skipped() {
        let mut draft = sample_draft();
        draft.to_addresses = None;
        draft.cc_addresses = None;
        draft.subject = Some("   ".into());
        draft.body_html = None;
        assert!(is_empty_draft(&draft));
    }
}
