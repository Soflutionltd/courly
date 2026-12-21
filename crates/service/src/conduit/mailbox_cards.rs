use conduit_sync::SyncEngine;
use conduit_types::AccountId;
use db::db::queries::{get_setting, set_setting};
use service_api::thread_ui_state::{CardStates, card_store};
use service_state::WriteDbState;

const KEY: &str = "conversation-cards-v1";

pub(super) async fn sync(
    engine: &SyncEngine,
    account_id: &str,
    read_db: &db::db::ReadDbState,
    write_db: &WriteDbState,
    previous: &mut Option<(Option<String>, Option<String>)>,
    poll: bool,
) -> Result<bool, String> {
    let key = card_store(account_id);
    let read_key = key.clone();
    let raw = read_db
        .with_read(move |conn| get_setting(conn, &read_key))
        .await?;
    if !poll && previous.as_ref().is_some_and(|(local, _)| *local == raw) {
        return Ok(false);
    }
    let account = AccountId(account_id.to_owned());
    let revision = engine
        .app_data_index(&account)
        .await
        .map_err(|error| error.to_string())?
        .remove(KEY);
    if previous
        .as_ref()
        .is_some_and(|(local, rev)| *local == raw && *rev == revision)
    {
        return Ok(false);
    }
    let stored = if revision.is_some() {
        Some(
            engine
                .app_data_get(&account, KEY.into())
                .await
                .map_err(|error| error.to_string())?
                .ok_or("card revision changed")?,
        )
    } else {
        None
    };
    let local = CardStates::parse(raw.as_deref())?;
    let remote = CardStates::parse(stored.as_deref())?;
    let mut merged = local.clone();
    merged.merge(&remote);
    if merged != remote {
        let encoded = serde_json::to_string(&merged).map_err(|error| error.to_string())?;
        engine
            .app_data_replace(&account, KEY.into(), encoded, revision.clone())
            .await
            .map_err(|error| error.to_string())?;
    }
    if merged != local {
        write_db
            .with_write(move |conn| {
                // A tap while the provider was responding must survive this pass.
                let latest = get_setting(&conn.as_read(), &key)?;
                merged.merge(&CardStates::parse(latest.as_deref())?);
                set_setting(
                    conn,
                    &key,
                    &serde_json::to_string(&merged).map_err(|error| error.to_string())?,
                )
            })
            .await?;
        *previous = None;
        return Ok(true);
    }
    *previous = Some((raw, revision));
    Ok(false)
}
