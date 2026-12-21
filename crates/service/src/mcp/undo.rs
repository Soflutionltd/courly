//! Single-use reversals live only in this process. No mail content in the log.
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use db::db::queries_extra::{db_get_local_draft_sync, delete_draft_sync};
use db::db::types::DbLocalDraft;
use service_api::{ActionWirePlan, OperationId, PlanId, WireFolderId, WireMailOperation as Op};

use super::{lock, policy, tools};
use crate::boot::BootSharedState;

#[derive(Default)]
pub(super) struct History(BTreeMap<i64, (Instant, Undo)>);

impl History {
    pub(super) fn insert(&mut self, id: i64, undo: Undo) {
        self.0.insert(id, (Instant::now(), undo));
        while self.0.len() > 100 {
            self.0.pop_first();
        }
    }

    pub(super) fn available(&mut self) -> BTreeMap<i64, Option<String>> {
        self.0
            .retain(|_, (time, _)| time.elapsed() < Duration::from_secs(3600));
        self.0
            .iter()
            .map(|(id, (_, undo))| {
                (
                    *id,
                    match undo {
                        Undo::Draft { draft, .. } => Some(draft.clone()),
                        Undo::Mail { .. } => None,
                    },
                )
            })
            .collect()
    }
}

pub(super) enum Undo {
    Draft {
        account: String,
        draft: String,
        fingerprint: blake3::Hash,
    },
    Mail {
        account: String,
        ids: Vec<String>,
        expected: Vec<State>,
        plan: ActionWirePlan,
    },
}

// The private receipt follows the call, never the serialized MCP response.
// Concurrent calls, including a user approval, must not share a receipt.
tokio::task_local! { static RECEIPT: RefCell<Option<Undo>>; }

pub(super) async fn track<F: Future>(call: F) -> (F::Output, Option<Undo>) {
    RECEIPT
        .scope(RefCell::new(None), async move {
            let response = call.await;
            (response, RECEIPT.with(RefCell::take))
        })
        .await
}

fn remember(undo: Undo) {
    let _ = RECEIPT.try_with(|slot| slot.replace(Some(undo)));
}

fn fingerprint(draft: &DbLocalDraft) -> Option<blake3::Hash> {
    if draft.remote_draft_id.is_some() || draft.sync_status != "pending" {
        return None;
    }
    Some(blake3::hash(&serde_json::to_vec(draft).ok()?))
}

pub(super) fn created(draft: DbLocalDraft) {
    if let Some(fingerprint) = fingerprint(&draft) {
        remember(Undo::Draft {
            account: draft.account_id,
            draft: draft.id,
            fingerprint,
        });
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct State {
    folders: Vec<String>,
    labels: BTreeSet<String>,
    flags: [bool; 3],
    messages: Vec<(String, [bool; 3])>,
    membership: Vec<(String, String, String)>,
}

fn load(conn: &db::db::ReadConn<'_>, account: &str, id: &str) -> Result<State, db::db::ReadError> {
    let args = [account, id];
    let flags = conn.query_row(
        "SELECT is_read, is_starred, is_pinned FROM threads WHERE account_id=?1 AND id=?2",
        args,
        |row| Ok([row.get(0)?, row.get(1)?, row.get(2)?]),
    )?;
    let folders = conn.prepare("SELECT folder_id FROM thread_folders WHERE account_id=?1 AND thread_id=?2 ORDER BY folder_id")?
                .query_map(args,  |row| row.get(0))?.collect::<rusqlite::Result<_>>()?;
    let labels = conn.prepare("SELECT label_id FROM thread_labels WHERE account_id=?1 AND thread_id=?2 ORDER BY label_id")?
                .query_map(args,  |row| row.get(0))?.collect::<rusqlite::Result<_>>()?;
    let messages = conn.prepare("SELECT id,is_read, is_starred, is_pinned FROM messages WHERE account_id=?1 AND thread_id=?2 ORDER BY id LIMIT 501")?
                .query_map(args,  |row| Ok((row.get(0)?, [row.get(1)?, row.get(2)?, row.get(3)?])))?.collect::<rusqlite::Result<Vec<_>>>()?;
    let membership = conn.prepare("SELECT 'f',m.id,f.folder_id FROM messages m JOIN message_folders f ON m.account_id=f.account_id AND m.id=f.message_id
                 WHERE m.account_id=?1 AND m.thread_id=?2 UNION ALL
                 SELECT 'l',m.id,l.label_id FROM messages m JOIN message_labels l ON m.account_id=l.account_id AND m.id=l.message_id
                 WHERE m.account_id=?1 AND m.thread_id=?2 ORDER BY 1,2,3 LIMIT 2001")?
                .query_map(args,  |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?.collect::<rusqlite::Result<_>>()?;
    Ok(State {
        flags,
        folders,
        labels,
        messages,
        membership,
    })
}

pub(super) async fn snapshot(
    boot: &Arc<BootSharedState>,
    account: &str,
    ids: &[String],
) -> Option<Vec<State>> {
    let account = account.to_owned();
    let ids = ids.to_vec();
    let answer = tools::read(boot, move |conn| {
        ids.iter()
            .map(|id| load(conn, &account, id).map_err(|error| error.to_string()))
            .collect::<Result<Vec<_>, _>>()
    })
    .await;
    match answer {
        Ok(rows)
            if rows.iter().all(|row| !row.messages.is_empty())
                && rows.iter().map(|row| row.messages.len()).sum::<usize>() <= 500
                && rows.iter().map(|row| row.membership.len()).sum::<usize>() <= 2000 =>
        {
            Some(rows)
        }
        Ok(_) => None,
        Err(error) => {
            log::warn!("Cannot capture filing history: {}", error.message);
            None
        }
    }
}

impl State {
    pub(super) fn set_source(&self, operation: &mut Op) {
        if let Op::MoveToFolder { dest, source } = operation
            && source.is_none()
            && let [original] = self.folders.as_slice()
            && *original != dest.0
            && self.uniform("f", original)
        {
            *source = Some(WireFolderId(original.clone()));
        }
    }

    fn uniform(&self, kind: &str, key: &str) -> bool {
        let count = self
            .membership
            .iter()
            .filter(|(k, _, v)| k == kind && v == key)
            .count();
        count == 0 || count == self.messages.len()
    }

    fn inverse(&self, after: &Self, ops: &[Op]) -> Option<Vec<Op>> {
        if !self
            .messages
            .iter()
            .map(|m| &m.0)
            .eq(after.messages.iter().map(|m| &m.0))
        {
            return None;
        }
        let mut inverse = Vec::new();
        for op in ops {
            let back = match op {
                Op::Archive | Op::Trash | Op::MoveToFolder { .. } => {
                    if self.folders == after.folders {
                        continue;
                    }
                    let [original] = self.folders.as_slice() else {
                        return None;
                    };
                    if after.folders.len() > 1 || !self.uniform("f", original) {
                        return None;
                    }
                    if let Op::MoveToFolder { dest, .. } = op
                        && after.folders.first() != Some(&dest.0)
                    {
                        return None;
                    }
                    Op::MoveToFolder {
                        dest: WireFolderId(original.clone()),
                        source: after.folders.first().cloned().map(WireFolderId),
                    }
                }
                Op::SetRead { to } | Op::SetStarred { to } | Op::SetPinned { to } => {
                    let index = match op {
                        Op::SetRead { .. } => 0,
                        Op::SetStarred { .. } => 1,
                        _ => 2,
                    };
                    let old = self.flags[index];
                    if self.messages.iter().any(|(_, flags)| flags[index] != old)
                        || after.flags[index] != *to
                    {
                        return None;
                    }
                    if old == *to {
                        continue;
                    }
                    match index {
                        0 => Op::SetRead { to: old },
                        1 => Op::SetStarred { to: old },
                        _ => Op::SetPinned { to: old },
                    }
                }
                Op::AddLabel { label_id } | Op::RemoveLabel { label_id } => {
                    let old = self.labels.contains(&label_id.0);
                    if !self.uniform("l", &label_id.0)
                        || after.labels.contains(&label_id.0) != matches!(op, Op::AddLabel { .. })
                    {
                        return None;
                    }
                    if after.labels.contains(&label_id.0) == old {
                        continue;
                    }
                    if old {
                        Op::AddLabel {
                            label_id: label_id.clone(),
                        }
                    } else {
                        Op::RemoveLabel {
                            label_id: label_id.clone(),
                        }
                    }
                }
                _ => return None,
            };
            if !inverse.contains(&back) {
                inverse.push(back);
            }
        }
        Some(inverse)
    }
}

pub(super) async fn filed(
    boot: &Arc<BootSharedState>,
    account: &str,
    ids: &[String],
    ops: &[Op],
    before: Vec<State>,
) {
    let Some(expected) = snapshot(boot, account, ids).await else {
        return;
    };
    let mut plan = ActionWirePlan {
        plan_id: PlanId::new_v7(),
        operations: Vec::new(),
    };
    for ((id, old), new) in ids.iter().zip(&before).zip(&expected) {
        let Some(back) = old.inverse(new, ops) else {
            return;
        };
        for mut operation in
            tools::mail::build_plan(account, std::slice::from_ref(id), &back).operations
        {
            let Ok(next) = u32::try_from(plan.operations.len()) else {
                return;
            };
            operation.operation_id = OperationId(next);
            plan.operations.push(operation);
        }
    }
    if !plan.operations.is_empty() {
        remember(Undo::Mail {
            account: account.to_string(),
            ids: ids.to_vec(),
            expected,
            plan,
        });
    }
}

const STALE: &str = "This action can no longer be undone safely.";

pub(crate) async fn apply(boot: &Arc<BootSharedState>, id: i64) -> Result<(), String> {
    let undo = {
        let mut history = lock(&boot.mcp().history);
        let (when, undo) = history.0.remove(&id).ok_or(STALE)?;
        if when.elapsed() >= Duration::from_secs(3600) {
            return Err(STALE.into());
        }
        undo
    };
    let account = match &undo {
        Undo::Draft { account, .. } | Undo::Mail { account, .. } => account.clone(),
    };
    if policy::load(boot, None).await?.is_hidden(&account) {
        return Err(STALE.into());
    }
    tools::require_account(boot, &account)
        .await
        .map_err(|error| error.message)?;
    match undo {
        Undo::Draft {
            account: owner,
            draft,
            fingerprint: expected,
        } => {
            boot.write_db_state()
                .map_err(|error| error.to_string())?
                .with_write(move |conn| {
                    let current = db_get_local_draft_sync(conn, &draft)?.ok_or(STALE)?;
                    if current.account_id != owner || fingerprint(&current) != Some(expected) {
                        return Err(STALE.into());
                    }
                    delete_draft_sync(conn, &draft)
                })
                .await?;
            tools::notify_mailbox_changed(boot, &account).await;
        }
        Undo::Mail {
            ids,
            expected,
            plan,
            ..
        } => {
            if snapshot(boot, &account, &ids).await.as_ref() != Some(&expected) {
                return Err(STALE.into());
            }
            let response = Box::pin(tools::mail::submit(boot, &account, ids.len(), plan))
                .await
                .map_err(|error| error.message)?;
            if response["status"] != "completed" {
                return Err(
                    "Reversal not confirmed. Check the mailbox before trying again.".into(),
                );
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use service_api::WireLabelId;

    #[tokio::test]
    async fn mailbox_snapshot_detects_later_changes_in_a_migrated_database() {
        let directory = tempfile::tempdir().expect("temporary mailbox directory");
        let db = service_state::WriteDbState::from_pool(
            db::db::open_writer_pool(directory.path()).expect("open test database"),
        );
        db.with_write_sync(|conn| {
            conn.execute_batch("INSERT INTO accounts (id,email,provider,is_active) VALUES ('a','alex@example.com','imap',1);
                INSERT INTO threads (account_id,id,last_message_at) VALUES ('a','t',1);
                INSERT INTO messages (account_id,id,thread_id,date,is_read) VALUES ('a','m','t',1,0);").map_err(|error|error.to_string())
        }).expect("insert test messages");
        let read =
            |conn: &db::db::ReadConn<'_>| load(conn, "a", "t").map_err(|error| error.to_string());
        let initial = db.with_read(read).await.expect("initial mailbox snapshot");
        assert_eq!(initial.messages.len(), 1);
        db.with_write_sync(|conn| {
            conn.execute_batch("UPDATE messages SET is_read=1")
                .map_err(|error| error.to_string())
        })
        .expect("mark test message read");
        assert_ne!(
            initial,
            db.with_read(read).await.expect("updated mailbox snapshot")
        );
    }

    fn sample(folder: &str) -> State {
        State {
            folders: vec![folder.into()],
            messages: vec![("a".into(), [false; 3])],
            ..Default::default()
        }
    }

    #[test]
    fn moves_restore_only_unambiguous_originals() {
        let mut original = sample("inbox");
        let archived = sample("archive");
        let mut forward = Op::MoveToFolder {
            dest: WireFolderId("archive".into()),
            source: None,
        };
        original.set_source(&mut forward);
        assert!(
            matches!(forward,Op::MoveToFolder{source:Some(WireFolderId(ref name)),..} if name=="inbox")
        );
        assert_eq!(
            original.inverse(&archived, &[Op::Archive]),
            Some(vec![Op::MoveToFolder {
                dest: WireFolderId("inbox".into()),
                source: Some(WireFolderId("archive".into()))
            }])
        );
        assert!(
            original
                .inverse(&archived, &[Op::PermanentDelete])
                .is_none()
        );
        original.folders.push("other".into());
        assert!(original.inverse(&archived, &[Op::Trash]).is_none());
    }

    #[test]
    fn unchanged_flags_and_existing_labels_are_never_inverted() {
        let mut original = sample("inbox");
        original.labels.insert("old".into());
        let mut after = original.clone();
        after.flags[0] = true;
        after.messages[0].1[0] = true;
        after.labels.insert("new".into());
        let ops = [
            Op::SetRead { to: true },
            Op::SetPinned { to: false },
            Op::AddLabel {
                label_id: WireLabelId("old".into()),
            },
            Op::AddLabel {
                label_id: WireLabelId("new".into()),
            },
        ];
        assert_eq!(
            original.inverse(&after, &ops),
            Some(vec![
                Op::SetRead { to: false },
                Op::RemoveLabel {
                    label_id: WireLabelId("new".into())
                }
            ])
        );
        after.messages.push(("b".into(), [true; 3]));
        assert!(original.inverse(&after, &ops).is_none());
        original.messages.push(("b".into(), [true; 3]));
        assert!(original.inverse(&after, &ops).is_none());
    }

    #[tokio::test]
    async fn private_receipts_are_scoped_to_the_originating_call() {
        let call = |name: &'static str| {
            track(async move {
                remember(Undo::Draft {
                    account: "a".into(),
                    draft: name.into(),
                    fingerprint: blake3::hash(name.as_bytes()),
                });
                tokio::task::yield_now().await;
            })
        };
        let ((_, one), (_, two)) = tokio::join!(call("first"), call("second"));
        let mut history = History::default();
        history.insert(1, one.expect("first undo receipt"));
        history.insert(2, two.expect("second undo receipt"));
        assert_eq!(history.available()[&1].as_deref(), Some("first"));
        assert_eq!(history.available()[&2].as_deref(), Some("second"));
        history.0.get_mut(&1).expect("first history entry").0 -= Duration::from_secs(3601);
        assert!(!history.available().contains_key(&1));
    }

    #[test]
    fn draft_guard_compares_contents_even_with_the_same_timestamp() {
        let mut draft:DbLocalDraft=serde_json::from_value(serde_json::json!({"id":"d","account_id":"a","sync_status":"pending","created_at":1,"updated_at":1})).expect("test draft");
        let initial = fingerprint(&draft).expect("pending draft fingerprint");
        draft.subject = Some("edited".into());
        assert_ne!(fingerprint(&draft), Some(initial));
        draft.sync_status = "sending".into();
        assert_eq!(fingerprint(&draft), None);
        draft.sync_status = "pending".into();
        draft.remote_draft_id = Some("remote".into());
        assert_eq!(fingerprint(&draft), None);
    }
}
