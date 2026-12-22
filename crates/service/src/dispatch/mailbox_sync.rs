use crate::boot::BootSharedState;
use common::crypto::{StoredSecret, decrypt_value, encrypt_value};
use db::db::queries::{get_setting, set_setting};
use serde::Deserialize;
use serde_json::json;
use std::sync::Weak;
use std::time::Duration;

const BASE: &str = "https://courly-web.antoinep-templates.workers.dev/api/courly/";
const DEVICE: &str = "courly.device.mailboxes.v2";

#[derive(Deserialize)]
struct Owner {
    owner: String,
}

#[derive(Deserialize)]
struct Directory {
    mailboxes: Vec<Mailbox>,
}

#[derive(Deserialize)]
struct Mailbox {
    id: String,
    email: String,
}

#[derive(Deserialize)]
struct Credentials {
    email: String,
    access: String,
    refresh: String,
    expires: i64,
    contacts: bool,
}

pub(super) async fn run(weak: Weak<BootSharedState>) {
    let Ok(http) = reqwest::Client::builder()
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(20))
        .build()
    else {
        log::error!("Mailbox sync transport unavailable");
        return;
    };
    loop {
        tokio::time::sleep(Duration::from_secs(15)).await;
        let Some(boot) = weak.upgrade() else { return };
        match exchange(&boot, &http).await {
            Ok(false) => continue,
            Ok(true) => {}
            Err(_) => log::warn!("Mailbox authorization sync pending"),
        }
        drop(boot);
        tokio::time::sleep(Duration::from_secs(45)).await;
    }
}

async fn exchange(boot: &BootSharedState, http: &reqwest::Client) -> Result<bool, String> {
    let db = boot.read_db_state().ok_or("database")?;
    let Some(raw) = db.with_read(|conn| get_setting(conn, DEVICE)).await? else {
        return Ok(false);
    };
    let key = boot.encryption_key().ok_or("key")?;
    let device = decrypt_value(&key, &raw)?;
    let post = |path: &str| http.post(format!("{BASE}{path}")).bearer_auth(&device);
    let response = post("owner")
        .json(&json!({}))
        .send()
        .await
        .map_err(|_| "network")?;
    if response.status() == reqwest::StatusCode::UNAUTHORIZED {
        return Ok(false);
    }
    let identity: Owner = response
        .error_for_status()
        .map_err(|_| "grant")?
        .json()
        .await
        .map_err(|_| "directory")?;
    let primary = identity.owner.to_lowercase();
    let client = rtsk::oauth::default_microsoft_client_id();
    let (accounts, proof)=db.with_read(move |conn|{
        let mut stmt=conn.prepare("SELECT email,access_token,refresh_token FROM accounts WHERE provider='graph' AND oauth_provider='microsoft_graph' AND is_active=1 AND is_deleting=0 AND oauth_client_id=?1 AND coalesce(oauth_client_secret,'')=''").map_err(|_|"accounts".to_string())?;
        let mut accounts=Vec::new();
        let mut proof=None;
        let mut rows=stmt.query([client]).map_err(|_|"query".to_string())?;
        while let Some(row)=rows.next().map_err(|_|"row".to_string())?{
            let email=row.get::<_,String>(0).map_err(|_|"email".to_string())?.trim().to_lowercase();
            if email==primary {
                proof=StoredSecret::decrypt_optional(row.get(1).map_err(|_|"access".to_string())?,&key)?;
            } else if let Some(refresh)=row.get::<_,Option<String>>(2).map_err(|_|"refresh".to_string())? {
                accounts.push((email,refresh));
            }
        }
        Ok((accounts,proof))
    }).await?;
    let Some(proof) = proof else {
        return Err("primary account required".into());
    };
    // A pairing code alone never authorizes switching the preferences owner.
    let directory: Directory = post("verified-directory")
        .json(&json!({"proof":proof}))
        .send()
        .await
        .map_err(|_| "network")?
        .error_for_status()
        .map_err(|_| "identity")?
        .json()
        .await
        .map_err(|_| "directory")?;
    // Preserve the previous preferences grant until the web consent actually succeeds.
    let previous = db
        .with_read(|conn| get_setting(conn, "courly.device.v1"))
        .await?;
    if previous.as_deref() != Some(raw.as_str()) {
        boot.write_db_state()
            .map_err(|_| "writer")?
            .with_write(move |conn| set_setting(conn, "courly.device.v1", &raw))
            .await?;
    }
    let writer = boot.write_db_state().map_err(|_| "writer")?;
    let mut pending = false;
    for (email, encrypted) in accounts {
        if directory
            .mailboxes
            .iter()
            .any(|entry| entry.email.eq_ignore_ascii_case(&email))
        {
            continue;
        }
        let refresh = StoredSecret::parse(encrypted)?.decrypt(&key)?;
        if !post("publish")
            .json(&json!({"proof":proof,"email":email,"refresh":refresh}))
            .send()
            .await
            .is_ok_and(|reply| reply.status().is_success())
        {
            pending = true;
        }
    }
    for entry in directory.mailboxes {
        let marker = format!("courly.seen.{}", entry.id);
        let email = entry.email.clone();
        let seen = marker.clone();
        let skip = writer
            .with_write(move |conn| {
                if get_setting(&conn.as_read(), &seen)?.is_some() {
                    return Ok(true);
                }
                let exists: bool = conn
                    .query_row(
                        "SELECT EXISTS(SELECT 1 FROM accounts WHERE lower(email)=lower(?1))",
                        [email],
                        |row| row.get(0),
                    )
                    .map_err(|e| e.to_string())?;
                if exists {
                    set_setting(conn, &seen, "1")?;
                }
                Ok(exists)
            })
            .await?;
        if skip {
            continue;
        }
        let Ok(response) = post("restore")
            .json(&json!({"proof":proof,"id":entry.id}))
            .send()
            .await
        else {
            pending = true;
            continue;
        };
        if !response.status().is_success() {
            pending = true;
            continue;
        }
        let grant: Credentials = response.json().await.map_err(|_| "restore")?;
        if !grant.email.eq_ignore_ascii_case(&entry.email)
            || grant.refresh.is_empty()
            || grant.access.is_empty()
        {
            return Err("identity".into());
        }
        let params = db::db::queries_extra::CreateAccountParams {
            account_name: grant.email.clone(),
            email: grant.email,
            provider: "graph".into(),
            display_name: None,
            account_color: "#0F6CBD".into(),
            auth_method: "oauth2".into(),
            access_token: Some(encrypt_value(&key, &grant.access)?),
            refresh_token: Some(encrypt_value(&key, &grant.refresh)?),
            token_expires_at: Some(grant.expires),
            oauth_provider: Some("microsoft_graph".into()),
            oauth_client_id: Some(client.to_owned()),
            oauth_client_secret: None,
            oauth_token_url: None,
            oauth_extra_scopes: grant.contacts.then(|| "Contacts.Read".to_owned()),
            imap_host: None,
            imap_port: None,
            imap_security: None,
            imap_username: None,
            imap_password: None,
            smtp_host: None,
            smtp_port: None,
            smtp_security: None,
            smtp_username: None,
            smtp_password: None,
            jmap_url: None,
            accept_invalid_certs: false,
        };
        let created = writer
            .with_write(move |conn| {
                let tx = conn.transaction().map_err(|e| e.to_string())?;
                let exists: bool = tx
                    .query_row(
                        "SELECT EXISTS(SELECT 1 FROM accounts WHERE lower(email)=lower(?1))",
                        [&params.email],
                        |row| row.get(0),
                    )
                    .map_err(|e| e.to_string())?;
                let id = if exists {
                    None
                } else {
                    Some(db::db::queries_extra::create_account_sync(&tx, &params)?)
                };
                set_setting(&tx, &marker, "1")?;
                tx.commit().map_err(|e| e.to_string())?;
                Ok(id)
            })
            .await?;
        if let (Some(id), Some(runtime)) = (created, boot.sync_runtime()) {
            runtime.start_account(id).await;
        }
    }
    if pending {
        Err("partial".into())
    } else {
        Ok(true)
    }
}
