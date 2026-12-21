//! Reconcile delegated Graph subscriptions without persisting installation secrets.
use std::{path::Path, time::Duration};

use common::{crypto::StoredSecret, token};
use jiff::Timestamp;
use reqwest::{Client, StatusCode, Url};
use rusqlite::{Connection, OpenFlags};
use serde::Deserialize;
use serde_json::json;

use super::engine;

const COLLECTION: &str = "https://graph.microsoft.com/v1.0/subscriptions";
const RELAY: &str = "https://relay.soflution.com/courly-notify/events";
const RESOURCE: &str = "me/mailFolders('inbox')/messages";
const LIFETIME: Duration = Duration::from_secs(6 * 86400);
static RECONCILE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Check eligibility before asking the user for iOS notification permission.
pub fn push_account_count(data_dir: String) -> Result<u32, String> {
    engine::check_data_dir(&data_dir).map_err(|_| "push_invalid_directory")?;
    let conn = Connection::open_with_flags(
        Path::new(&data_dir).join(db::db::DB_FILE_NAME),
        OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .map_err(|_| "push_database")?;
    conn.query_row(
        "SELECT count(*) FROM accounts WHERE is_active=1 AND is_deleting=0",
        [],
        |row| row.get(0),
    )
    .map_err(|_| "push_database".into())
}

/// Returns only subscription IDs for active accounts. Partial success counts only confirmed
/// subscriptions. A failed cleanup or total failure is reported to the caller.
pub fn sync_push_subscriptions(
    data_dir: String,
    client_state: String,
    enabled: bool,
) -> Result<Vec<String>, String> {
    if !valid_state(&client_state) {
        return Err("push_invalid_state".into());
    }
    engine::check_data_dir(&data_dir).map_err(|_| "push_invalid_directory")?;
    engine::block_on(async {
        let _guard = RECONCILE.lock().await;
        let dir = Path::new(&data_dir);
        let conn = Connection::open_with_flags(
            dir.join(db::db::DB_FILE_NAME),
            OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .map_err(|_| "push_database")?;
        let accounts = active_accounts(&conn).map_err(|_| "push_database")?;
        if accounts.is_empty() {
            return Ok(Vec::new());
        }
        let key = crypto_key::load_encryption_key(dir).map_err(|_| "push_credentials")?;
        let http = Client::builder()
            .https_only(true)
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(20))
            .build()
            .map_err(|_| "push_network")?;
        let mut covered = Vec::new();
        let mut failed = false;
        for id in accounts {
            let outcome = async {
                let bearer = access_token(&http, &conn, &id, key.expose()).await?;
                reconcile(&http, &bearer, &client_state, enabled).await
            }
            .await;
            match outcome {
                Ok(Some(id)) => covered.push(id),
                Ok(None) => (),
                Err(()) => failed = true,
            }
        }
        if failed && covered.is_empty() {
            return Err("push_sync_failed".to_owned());
        }
        Ok(covered)
    })?
}

fn monitored_accounts(
    conn: &Connection,
    key: &[u8; 32],
    state: &str,
    delegate_microsoft: bool,
) -> Result<Vec<serde_json::Value>, String> {
    let mut statement = conn.prepare(
        "SELECT id,provider,coalesce(nullif(imap_username,''),email),imap_host,imap_port,imap_security,imap_password,refresh_token,oauth_client_id
         FROM accounts WHERE is_active=1 AND is_deleting=0 AND
         ((provider='imap' AND auth_method='password') OR
          (?1 AND provider='graph' AND oauth_provider='microsoft_graph'))"
    ).map_err(|_| "push_database")?;
    let mut rows = statement
        .query([delegate_microsoft])
        .map_err(|_| "push_database")?;
    let mut monitors = Vec::new();
    while let Some(row) = rows.next().map_err(|_| "push_database")? {
        let field = |index: usize| {
            row.get::<_, Option<String>>(index)
                .ok()
                .flatten()
                .filter(|value| !value.is_empty())
        };
        let decrypt = |index| {
            StoredSecret::decrypt_optional(field(index), key)
                .ok()
                .flatten()
                .filter(|value| !value.is_empty())
        };
        let Some(id) = field(0) else { continue };
        if field(1).as_deref() == Some("imap") {
            let (Some(user), Some(host), Ok(port), Some(security), Some(password)) = (
                field(2),
                field(3),
                row.get::<_, u16>(4),
                field(5),
                decrypt(6),
            ) else {
                continue;
            };
            if !matches!(security.as_str(), "tls" | "starttls") || !matches!(port, 143 | 993) {
                continue;
            }
            monitors.push(json!({"kind":"imap","id":id,"user":user,"host":host,"port":port,"security":security,"password":password}));
        } else if let Some(refresh) = decrypt(7) {
            let client = rtsk::oauth::default_microsoft_client_id();
            if field(8).as_deref().is_some_and(|value| value != client) {
                continue;
            }
            monitors.push(
                json!({"kind":"graph","id":id,"state":state,"client":client,"refresh":refresh,
                "scope":"https://graph.microsoft.com/Mail.ReadWrite offline_access"}),
            );
        }
    }
    Ok(monitors)
}

/// Keep mailbox credentials inside Rust. Return only confirmed and pending counts.
pub fn register_monitors(
    data_dir: String,
    client_state: String,
    device_token: String,
    profile: String,
    sound: bool,
    subscriptions: Vec<String>,
    delegate_microsoft: bool,
    preview: bool,
) -> Result<(u32, u32), String> {
    if !valid_state(&client_state)
        || !valid_state(&profile)
        || !(32..=256).contains(&device_token.len())
        || !device_token.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Err("push_invalid_state".into());
    }
    engine::check_data_dir(&data_dir).map_err(|_| "push_invalid_directory")?;
    let dir = Path::new(&data_dir);
    let (monitors, counts) = {
        let conn = Connection::open_with_flags(
            dir.join(db::db::DB_FILE_NAME),
            OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .map_err(|_| "push_database")?;
        let key = crypto_key::load_encryption_key(dir).map_err(|_| "push_credentials")?;
        // Aggregate coverage only. No account IDs or addresses in request URLs.
        let counts = conn
            .query_row(
                "SELECT count(*), count(*) FILTER (WHERE is_active=1),
                    count(*) FILTER (WHERE is_active=1 AND provider='graph'),
                    count(*) FILTER (WHERE is_active=1 AND provider='imap')
               FROM accounts WHERE is_deleting=0",
                [],
                |row| Ok([row.get::<_, u32>(0)?, row.get(1)?, row.get(2)?, row.get(3)?]),
            )
            .map_err(|_| "push_database")?;
        let eligible = active_accounts(&conn).map_err(|_| "push_database")?.len();
        let coverage = format!(
            "{}-{}-{}-{}-{}",
            counts[0], counts[1], counts[2], counts[3], eligible
        );
        (
            monitored_accounts(&conn, key.expose(), &client_state, delegate_microsoft)?,
            coverage,
        )
    };
    engine::block_on(async {
        let client = Client::builder()
            .https_only(true)
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(15))
            .build()
            .map_err(|_| "push_network")?;
        let response = client.post(format!("https://relay.soflution.com/courly-notify/devices?coverage={counts}"))
            .header("X-Courly-Build",profile).header("X-Courly-Registration","2")
            .json(&json!({"secret":client_state,"token":device_token,"sound":sound,"preview":preview,
                "enabled":!monitors.is_empty() || !subscriptions.is_empty(),"accounts":monitors,"subscriptions":subscriptions}))
            .send().await.map_err(|_|"push_network")?;
        if response.status() != StatusCode::NO_CONTENT {
            return Err("push_registration".to_owned());
        }
        let count = |header: &str| {
            response
                .headers()
                .get(header)
                .and_then(|value| value.to_str().ok())
                .and_then(|value| value.parse::<u32>().ok())
                .ok_or_else(|| "push_protocol".to_owned())
        };
        Ok((count("x-courly-active")?, count("x-courly-pending")?))
    })?
}

fn valid_state(state: &str) -> bool {
    state.len() == 64 && state.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn active_accounts(conn: &Connection) -> rusqlite::Result<Vec<String>> {
    conn.prepare(
        "SELECT id FROM accounts WHERE provider = 'graph'
        AND oauth_provider = 'microsoft_graph' AND is_active = 1 AND is_deleting = 0
        AND (length(access_token) > 0 OR length(refresh_token) > 0)",
    )?
    .query_map([], |row| row.get(0))?
    .collect()
}

async fn access_token(
    http: &Client,
    conn: &Connection,
    id: &str,
    key: &[u8; 32],
) -> Result<String, ()> {
    let lock = token::get_refresh_lock(id);
    let _guard = lock.lock().await;
    let (access, refresh, expiry, client, secret) = conn.query_row(
        "SELECT access_token, refresh_token, token_expires_at, oauth_client_id, oauth_client_secret
         FROM accounts WHERE id = ?1 AND provider = 'graph' AND oauth_provider = 'microsoft_graph'
         AND is_active = 1 AND is_deleting = 0", [id], |row| Ok((
            row.get::<_,Option<String>>(0)?, row.get::<_,Option<String>>(1)?,
            row.get::<_,Option<i64>>(2)?, row.get::<_,Option<String>>(3)?,
            row.get::<_,Option<String>>(4)?,
         ))).map_err(|_| ())?;
    let now = Timestamp::now().as_second();
    if let Some(raw) = access.filter(|raw| !raw.is_empty())
        && expiry.is_none_or(|end| end > now + 60 || (end > now && refresh.is_none()))
    {
        return StoredSecret::parse(raw)
            .and_then(|value| value.decrypt(key))
            .map_err(|_| ());
    }
    let refresh = StoredSecret::decrypt_optional(refresh, key)
        .map_err(|_| ())?
        .ok_or(())?;
    let secret = StoredSecret::decrypt_optional(secret, key).map_err(|_| ())?;
    // Never use a database-supplied URL for a refresh token.
    let endpoint = token::oauth_token_endpoint("microsoft_graph", None).map_err(|_| ())?;
    let fresh = token::refresh_oauth_token(
        http,
        &endpoint,
        &refresh,
        &client.ok_or(())?,
        secret.as_deref(),
    )
    .await
    .map_err(|_| ())?;
    Ok(fresh.access_token)
}

#[derive(Deserialize)]
struct Page {
    value: Vec<Subscription>,
    #[serde(rename = "@odata.nextLink")]
    next: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Subscription {
    id: String,
    notification_url: Option<String>,
    resource: Option<String>,
    change_type: Option<String>,
    client_state: Option<String>,
}

impl Subscription {
    fn candidate(&self) -> bool {
        self.notification_url.as_deref() == Some(RELAY)
            && self.resource.as_deref().is_some_and(|resource| {
                resource
                    .trim_start_matches('/')
                    .eq_ignore_ascii_case(RESOURCE)
            })
            && self.change_type.as_deref() == Some("created")
    }

    fn owned(&self, id: &str, state: &str) -> bool {
        self.id == id && self.candidate() && self.client_state.as_deref() == Some(state)
    }
}

fn page_url(link: &str) -> Result<Url, ()> {
    let url = Url::parse(link).map_err(|_| ())?;
    if url.as_str().split('?').next() != Some(COLLECTION) {
        return Err(());
    }
    Ok(url)
}

fn creation(state: &str, expiry: &str) -> serde_json::Value {
    json!({
        "changeType": "created",
        "notificationUrl": RELAY,
        "resource": RESOURCE,
        "expirationDateTime": expiry,
        "clientState": state
    })
}

async fn reconcile(
    http: &Client,
    bearer: &str,
    state: &str,
    enabled: bool,
) -> Result<Option<String>, ()> {
    let mut next = Some(COLLECTION.to_owned());
    let mut candidates = std::collections::BTreeSet::new();
    let mut seen = std::collections::HashSet::new();
    // Collect before deleting so pagination cannot skip an entry.
    while let Some(link) = next {
        let url = page_url(&link)?;
        if !seen.insert(link) {
            return Err(());
        }
        let page = http
            .get(url)
            .bearer_auth(bearer)
            .send()
            .await
            .and_then(reqwest::Response::error_for_status)
            .map_err(|_| ())?
            .json::<Page>()
            .await
            .map_err(|_| ())?;
        candidates.extend(
            page.value
                .into_iter()
                .filter(Subscription::candidate)
                .map(|entry| entry.id),
        );
        next = page.next;
    }

    let expiry = Timestamp::now()
        .checked_add(LIFETIME)
        .map_err(|_| ())?
        .to_string();
    for id in candidates {
        if id.is_empty()
            || !id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        {
            return Err(());
        }
        let url = format!("{COLLECTION}/{id}");
        // Graph redacts clientState in collection responses. An endpoint
        // shared by several installations is never proof of ownership.
        let response = http
            .get(&url)
            .bearer_auth(bearer)
            .send()
            .await
            .map_err(|_| ())?;
        if response.status() == StatusCode::NOT_FOUND {
            continue;
        }
        let detail = response
            .error_for_status()
            .map_err(|_| ())?
            .json::<Subscription>()
            .await
            .map_err(|_| ())?;
        if detail.client_state.as_deref().is_none_or(str::is_empty) {
            return Err(());
        }
        if !detail.owned(&id, state) {
            continue;
        }
        let request = if enabled {
            http.patch(&url)
                .json(&json!({"expirationDateTime": expiry}))
        } else {
            http.delete(&url)
        };
        let status = request
            .bearer_auth(bearer)
            .send()
            .await
            .map_err(|_| ())?
            .status();
        match (enabled, status) {
            (_, StatusCode::NOT_FOUND) | (false, StatusCode::NO_CONTENT) => continue,
            (true, StatusCode::OK) => return Ok(Some(id)),
            _ => return Err(()),
        }
    }
    if enabled {
        let response = http
            .post(COLLECTION)
            .bearer_auth(bearer)
            .json(&creation(state, &expiry))
            .send()
            .await
            .map_err(|_| ())?;
        if response.status() != StatusCode::CREATED {
            return Err(());
        }
        let created = response.json::<Subscription>().await.map_err(|_| ())?;
        if created.id.is_empty() {
            return Err(());
        }
        return Ok(Some(created.id));
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_active_graph_accounts_with_credentials() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE accounts(id TEXT, provider TEXT, oauth_provider TEXT,
             is_active INTEGER, is_deleting INTEGER, access_token TEXT, refresh_token TEXT);
             INSERT INTO accounts VALUES
              ('a','graph','microsoft_graph',1,0,'stored',NULL),
              ('b','graph','microsoft_graph',1,0,NULL,'stored'),
              ('c','graph','microsoft_graph',0,0,'stored',NULL),
              ('d','graph','microsoft_graph',1,1,'stored',NULL),
              ('e','graph','microsoft_graph',1,0,'',NULL),
              ('f','imap','microsoft_graph',1,0,'stored',NULL),
              ('g','graph','other',1,0,'stored',NULL);",
        )
        .unwrap();
        let mut ids = active_accounts(&conn).unwrap();
        ids.sort();
        assert_eq!(ids, ["a", "b"]);
    }

    #[test]
    fn registration_uses_active_accounts_only_and_requires_delegation() {
        let conn = Connection::open_in_memory().unwrap();
        let key = [7; 32];
        let stored = common::crypto::encrypt_value(&key, "fixture").unwrap();
        conn.execute_batch("CREATE TABLE accounts(id TEXT, provider TEXT, email TEXT, imap_username TEXT, imap_host TEXT, imap_port INTEGER, imap_security TEXT, imap_password TEXT, refresh_token TEXT, oauth_client_id TEXT, is_active INTEGER, is_deleting INTEGER, auth_method TEXT, oauth_provider TEXT);").unwrap();
        for (id, host, active) in [
            ("a", "imap.gmail.com", 1),
            ("b", "imap.example.org", 1),
            ("c", "imap.example.org", 0),
        ] {
            conn.execute("INSERT INTO accounts VALUES (?1,'imap','user@example.org',NULL,?2,993,'tls',?3,NULL,NULL,?4,0,'password',NULL)",rusqlite::params![id,host,stored,active]).unwrap();
        }
        conn.execute("INSERT INTO accounts VALUES ('d','graph','example@example.org',NULL,NULL,NULL,NULL,NULL,?1,NULL,1,0,'oauth2','microsoft_graph')",[stored]).unwrap();
        let local = monitored_accounts(&conn, &key, "state", false).unwrap();
        assert_eq!(local.len(), 2);
        assert!(
            local
                .iter()
                .all(|row| row["kind"] == "imap" && row["password"] == "fixture")
        );
        assert_eq!(
            monitored_accounts(&conn, &key, "state", true)
                .unwrap()
                .len(),
            3
        );
    }

    #[test]
    fn state_must_be_exactly_64_hex_digits() {
        assert!(valid_state(&"0aBF".repeat(16)));
        for state in [
            "a".repeat(63),
            "b".repeat(65),
            "g".repeat(64),
            "é".repeat(32),
        ] {
            assert!(!valid_state(&state));
        }
    }

    #[test]
    fn creation_requests_only_inbox_events_without_resource_data() {
        let state = "a".repeat(64);
        let body = creation(&state, "2030-01-01T00:00:00Z");
        assert_eq!(
            body,
            json!({
                "changeType": "created",
                "resource": "me/mailFolders('inbox')/messages",
                "notificationUrl": "https://relay.soflution.com/courly-notify/events",
                "clientState": state,
                "expirationDateTime": "2030-01-01T00:00:00Z"
            })
        );
    }

    #[test]
    fn renewal_and_removal_require_matching_detail() {
        let state = "a".repeat(64);
        let mut entry = creation(&state, "2030-01-01T00:00:00Z");
        entry["id"] = json!("one");
        entry["clientState"] = json!(null);
        let mut page: Page = serde_json::from_value(json!({"value": [entry]})).unwrap();
        let mut subscription = page.value.pop().unwrap();
        assert!(subscription.candidate());
        assert!(!subscription.owned("one", &state));
        subscription.client_state = Some(state.clone());
        assert!(subscription.owned("one", &state));
        assert!(!subscription.owned("two", &state));
        assert!(!subscription.owned("one", &"b".repeat(64)));
        subscription.notification_url = Some(format!("{RELAY}/other"));
        assert!(!subscription.owned("one", &state));
        subscription.notification_url = Some(RELAY.to_owned());
        subscription.resource = Some("me/messages".to_owned());
        assert!(!subscription.owned("one", &state));
        subscription.resource = Some(RESOURCE.to_owned());
        subscription.change_type = Some("updated".to_owned());
        assert!(!subscription.owned("one", &state));
    }

    #[test]
    fn pagination_keeps_bearer_on_graph_subscriptions_only() {
        assert!(page_url(&format!("{COLLECTION}?$skiptoken=abc")).is_ok());
        for link in [
            RELAY,
            "http://graph.microsoft.com/v1.0/subscriptions",
            "https://graph.microsoft.com@other.invalid/v1.0/subscriptions",
            "https://graph.microsoft.com/v1.0/me/messages",
        ] {
            assert!(page_url(link).is_err());
        }
    }
}

/// Only the iOS notification extension shares these credentials. No tokens cross Dart.
pub fn configure_previews(data_dir: String, enabled: bool) -> Result<(), String> {
    engine::check_data_dir(&data_dir).map_err(|_| "push_invalid_directory")?;
    #[cfg(target_os = "ios")]
    {
        use security_framework::access_control::{ProtectionMode, SecAccessControl};
        use security_framework::passwords::{PasswordOptions,delete_generic_password_options,set_generic_password_options};
        use sha2::{Sha256, Digest};
        let options = || {
            let mut item = PasswordOptions::new_generic_password("courly.lock.preview","graph");
            item.set_access_group("TB8CC687M3.com.soflution.courly.preview");
            item
        };
        let mut entries = serde_json::Map::new();
        if enabled {
            let dir = Path::new(&data_dir);
            let conn = Connection::open_with_flags(dir.join(db::db::DB_FILE_NAME),OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(|_|"push_database")?;
            let key = crypto_key::load_encryption_key(dir).map_err(|_|"push_credentials")?;
            for row in monitored_accounts(&conn,key.expose(),"",true)? {
                if row["kind"] != "graph" {continue}
                let id = row["id"].as_str().ok_or("push_credentials")?;
                let hash = Sha256::digest(id.as_bytes()).iter().map(|byte| format!("{byte:02x}")).collect::<String>();
                entries.insert(hash,json!({"refresh":row["refresh"],"client":row["client"]}));
            }
        }
        match delete_generic_password_options(options()) {
            Ok(()) => (),
            Err(error) if error.code()== -25300 => (),
            Err(_) => return Err("push_keychain".into()),
        }
        if !entries.is_empty() {
            let mut item=options();
            item.set_access_control(SecAccessControl::create_with_protection(Some(ProtectionMode::AccessibleAfterFirstUnlockThisDeviceOnly),0).map_err(|_|"push_keychain")?);
            let bytes=serde_json::to_vec(&entries).map_err(|_|"push_credentials")?;
            set_generic_password_options(&bytes,item).map_err(|_|"push_keychain")?;
        }
    }
    #[cfg(not(target_os = "ios"))]
    if enabled {return Err("push_unsupported".into())}
    Ok(())
}
