use super::context::ActionContext;
use super::log::MutationLog;
use super::outcome::{ActionError, ActionOutcome};
use crate::conduit::ConduitProviderKind;
use crate::sync::SyncRuntime;
use db::db::pending_ops::db_pending_ops_enqueue_sync;
use db::db::queries::{set_thread_messages_pinned, set_thread_pinned};

/// Commit the local change and its provider intent together.
pub async fn pin(
    ctx: &ActionContext,
    account_id: &str,
    thread_id: &str,
    pinned: bool,
) -> ActionOutcome {
    let mlog = MutationLog::begin("pin", account_id, thread_id);

    let db = ctx.write_db.clone();
    let aid = account_id.to_string();
    let tid = thread_id.to_string();
    let local_result = db
        .with_write(move |conn| {
            let tx = conn
                .transaction()
                .map_err(|e| format!("begin pin transaction: {e}"))?;
            set_thread_pinned(&tx, &aid, &tid, pinned)?;
            set_thread_messages_pinned(&tx, &aid, &tid, pinned)?;
            let graph: bool = tx
                .query_row(
                    "SELECT provider = 'graph' FROM accounts WHERE id = ?1",
                    [&aid],
                    |row| row.get(0),
                )
                .map_err(|error| format!("read pin provider: {error}"))?;
            if graph {
                db_pending_ops_enqueue_sync(
                    &tx,
                    &uuid::Uuid::new_v4().to_string(),
                    &aid,
                    "pin",
                    &tid,
                    &serde_json::json!({"pinned": pinned}).to_string(),
                    168,
                )?;
            }
            if !graph {
                use service_api::thread_ui_state::{CardStates, card_store};
                let key = format!("pins.{}",card_store(&aid));
                let raw = db::db::queries::get_setting(&tx.as_read(),&key)?;
                let mut pins = CardStates::parse(raw.as_deref())?;
                let now = u64::try_from(jiff::Timestamp::now().as_millisecond()).map_err(|e|e.to_string())?;
                let mut statement = tx.prepare("SELECT id,message_id_header FROM messages WHERE account_id=?1 AND thread_id=?2").map_err(|e|e.to_string())?;
                let messages = statement.query_map([&aid,&tid],|row|Ok((row.get::<_,String>(0)?,row.get::<_,Option<String>>(1)?))).map_err(|e|e.to_string())?;
                for message in messages {
                    let (id,header) = message.map_err(|e|e.to_string())?;
                    pins.set(&id,header.as_deref(),pinned,now);
                }
                db::db::queries::set_setting(&tx,&key,&serde_json::to_string(&pins).map_err(|e|e.to_string())?)?;
            }
            tx.commit()
                .map_err(|e| format!("commit pin transaction: {e}"))
        })
        .await
        .map_err(ActionError::db);

    let outcome = match local_result {
        Ok(()) => ActionOutcome::Success,
        Err(e) => ActionOutcome::Failed { error: e },
    };
    mlog.emit(&outcome);
    outcome
}

/// Replay only the remote half. A retry must never overwrite a newer local choice.
pub(crate) async fn replay(
    ctx: &ActionContext,
    runtime: Option<&SyncRuntime>,
    account_id: &str,
    thread_id: &str,
    pinned: bool,
) -> Result<(), ActionError> {
    let runtime = runtime.ok_or_else(|| ActionError::invalid_state("sync unavailable"))?;
    let account = runtime
        .resident_action_account(account_id)
        .await
        .map_err(ActionError::invalid_state)?;
    if account.provider != ConduitProviderKind::Graph {
        return Err(ActionError::invalid_state("unsupported pin provider"));
    }
    let mut ids = super::dispatch_target::resolve_thread_messages(
        ctx,
        account_id,
        thread_id,
        account.provider,
    )
    .await?;
    if ids.is_empty() {
        return Err(ActionError::invalid_state("no provider messages for pin"));
    }
    // A folder's local cache may omit older copies in Sent or Archives.
    let thread = conduit_types::ThreadId(thread_id.to_owned());
    let remote = account
        .engine
        .thread_hydrate(
            &conduit_types::AccountId(account_id.to_owned()),
            thread.clone(),
        )
        .await
        .map_err(super::dispatch_target::engine_error_to_action_error)?;
    let members: Vec<_> = remote
        .messages
        .into_iter()
        .filter(|message| message.thread_id.as_ref() == Some(&thread))
        .map(|message| message.id)
        .collect();
    if !members.iter().any(|id| ids.contains(id)) {
        return Err(ActionError::invalid_state("pin conversation changed"));
    }
    ids = members;
    ids.sort_unstable_by(|left, right| left.0.cmp(&right.0));
    ids.dedup();
    super::dispatch_target::dispatch_pin(&account, account_id, ids, pinned).await
}
