use super::{Arc, CancellationToken, Duration, ResidentEngineInner};
use db::db::queries::{get_setting, set_setting, set_thread_messages_pinned, set_thread_pinned};
use service_api::thread_ui_state::{CardStates, card_store};
use sha2::{Digest, Sha256};

pub(super) async fn run(
    inner: Arc<ResidentEngineInner>,
    cancel: CancellationToken,
    account: String,
    signal: Arc<tokio::sync::Notify>,
) {
    let Ok(client) = reqwest::Client::builder()
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(12))
        .build()
    else {
        log::error!("Courly preference transport unavailable");
        return;
    };
    loop {
        tokio::select! {
            () = cancel.cancelled() => return,
            outcome = exchange(&inner,&account,&client) => match outcome {
                Ok(true) => signal.notify_one(),
                Ok(false) => {},
                Err(_) => log::debug!("Courly preferences pending"),
            }
        }
        tokio::select! {
            () = cancel.cancelled() => return,
            () = tokio::time::sleep(Duration::from_secs(60)) => {}
        }
    }
}

async fn exchange(
    inner: &ResidentEngineInner,
    account: &str,
    client: &reqwest::Client,
) -> Result<bool, String> {
    let aid = account.to_owned();
    let snapshot = inner
        .read_db
        .with_read(move |conn| {
            let Some(grant) = get_setting(conn, "courly.device.v1")? else {
                return Ok(None);
            };
            let email: String = conn
                .query_row(
                    "SELECT email FROM accounts WHERE id=?1 AND is_active=1 AND is_deleting=0",
                    [&aid],
                    |row| row.get(0),
                )
                .map_err(|e| e.to_string())?;
            let key = card_store(&aid);
            Ok(Some((
                grant,
                email,
                get_setting(conn, &key)?,
                get_setting(conn, &format!("pins.{key}"))?,
            )))
        })
        .await?;
    let Some((grant, email, cards, pins)) = snapshot else {
        return Ok(false);
    };
    if email.trim().is_empty() {
        return Ok(false);
    }
    let bearer = common::crypto::decrypt_value(&inner.encryption_key, &grant)?;
    let mailbox = Sha256::digest(email.trim().to_lowercase().as_bytes()).iter().map(|byte| format!("{byte:02x}")).collect::<String>();
    let mut changed = false;
    for (kind, raw) in [("card", cards), ("pin", pins)] {
        let local = CardStates::parse(raw.as_deref())?;
        let mut payload = serde_json::to_value(&local).map_err(|e| e.to_string())?;
        payload["mailbox"] = serde_json::json!(mailbox);
        payload["kind"] = serde_json::json!(kind);
        let response = client
            .post("https://courly-web.antoinep-templates.workers.dev/api/courly/sync")
            .bearer_auth(&bearer)
            .json(&payload)
            .send()
            .await
            .map_err(|_| "network")?;
        if response.status() == reqwest::StatusCode::UNAUTHORIZED {
            return Ok(false);
        }
        let raw = response
            .error_for_status()
            .map_err(|_| "sync")?
            .text()
            .await
            .map_err(|_| "read")?;
        let remote = CardStates::parse(Some(&raw))?;
        if remote == local && (kind != "pin" || local == CardStates::default()) {
            continue;
        }
        let aid = account.to_owned();
        let key = card_store(&aid);
        let key = if kind == "pin" {
            format!("pins.{key}")
        } else {
            key
        };
        changed |= inner.write_db.with_write(move |conn| {
            let tx=conn.transaction().map_err(|e|e.to_string())?;
            let current=get_setting(&tx.as_read(),&key)?;
            let mut merged=CardStates::parse(current.as_deref())?;
            let before=merged.clone();
            merged.merge(&remote);
            let updated = before != merged;
            if !updated && kind != "pin" {return Ok(false)}
            let mut applied=false;
            if kind=="pin" {
                let watermark = format!("{key}.watermark");
                let newest:i64=tx.query_row("SELECT COALESCE(MAX(rowid),0) FROM messages WHERE account_id=?1",[&aid],|row|row.get(0)).map_err(|e|e.to_string())?;
                if !updated && get_setting(&tx.as_read(),&watermark)?.as_deref()==Some(newest.to_string().as_str()) { return Ok(false); }
                set_setting(&tx,&watermark,&newest.to_string())?;
                let mut threads=std::collections::BTreeMap::new();
                let mut statement=tx.prepare("SELECT thread_id,id,message_id_header FROM messages WHERE account_id=?1 AND thread_id IS NOT NULL").map_err(|e|e.to_string())?;
                let messages=statement.query_map([&aid],|row|Ok((row.get::<_,String>(0)?,row.get::<_,String>(1)?,row.get::<_,Option<String>>(2)?))).map_err(|e|e.to_string())?;
                for message in messages {
                    let (thread,id,header)=message.map_err(|e|e.to_string())?;
                    if let Some(value)=merged.latest(&id,header.as_deref()) {
                        let entry=threads.entry(thread).or_insert(value);
                        *entry=(*entry).max(value);
                    }
                }
                for (thread,(_,pinned)) in threads {
                    let current:bool=tx.query_row("SELECT is_pinned FROM threads WHERE account_id=?1 AND id=?2",[&aid,&thread],|row|row.get(0)).map_err(|e|e.to_string())?;
                    if current==pinned {continue}
                    applied=true;
                    set_thread_pinned(&tx,&aid,&thread,pinned)?;
                    set_thread_messages_pinned(&tx,&aid,&thread,pinned)?;
                }
            }
            set_setting(&tx,&key,&serde_json::to_string(&merged).map_err(|e|e.to_string())?)?;
            tx.commit().map_err(|e|e.to_string())?;
            Ok(updated || applied)
        }).await?;
    }
    Ok(changed)
}
