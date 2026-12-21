//! Standalone storage-only cloud connections (OneDrive & Google Drive) plus
//! global default large-file host preference.
//!
//! Storage-only accounts live encrypted at rest inside the global `settings`
//! table under `cloud_storage_accounts_v1` (OAuth tokens & optional client
//! secrets are encrypted with AES-256-GCM via `common::crypto::encrypt_value`).
//! This lets a user who only uses Outlook (or IMAP) connect a Google Drive or
//! OneDrive purely for large-file links without adding a second mailbox to
//! Courly.

use bytes::Bytes;
use reqwest::header::{AUTHORIZATION, CONTENT_LENGTH, CONTENT_RANGE, CONTENT_TYPE};
use serde::{Deserialize, Serialize};
use service_api::{
    CloudAttachmentHost, CloudStorageAccountSummary, CloudStorageConfigSummary,
    CloudStorageConnectParams, CloudStorageProvider, RedactedString,
};
use std::io::SeekFrom;
use std::path::PathBuf;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncSeekExt};

use service_state::WriteDbState;

/// Attachment bytes source for cloud-hosting uploads. Large attachments live
/// on disk inside the Service vault so uploads stream in fixed-size chunks
/// instead of allocating gigabytes of RAM.
#[derive(Debug, Clone)]
pub(crate) enum UploadPayload {
    Memory(Bytes),
    File { path: PathBuf, size: u64 },
}

impl UploadPayload {
    pub(crate) fn len(&self) -> u64 {
        match self {
            Self::Memory(bytes) => bytes.len() as u64,
            Self::File { size, .. } => *size,
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Materialize the payload into memory (used only by paths whose upstream
    /// API currently requires a contiguous `Bytes` buffer).
    pub(crate) async fn read_all(self) -> Result<Bytes, String> {
        match self {
            Self::Memory(bytes) => Ok(bytes),
            Self::File { path, .. } => tokio::fs::read(&path)
                .await
                .map(Bytes::from)
                .map_err(|e| format!("read upload payload {}: {e}", path.display())),
        }
    }
}

pub(crate) const SETTING_ACCOUNTS: &str = "cloud_storage_accounts_v1";
pub(crate) const SETTING_DEFAULT_HOST: &str = "cloud_attachment_default_host";

const ONEDRIVE_TOKEN_URL: &str = "https://login.microsoftonline.com/common/oauth2/v2.0/token";
const ONEDRIVE_ATTACHMENTS_FOLDER: &str = "Attachments";
/// 5 MiB (exact multiple of OneDrive's 320 KiB chunk alignment).
const ONEDRIVE_CHUNK_SIZE: usize = 5 * 1024 * 1024;
const GOOGLE_TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
const GOOGLE_USERINFO_URL: &str = "https://www.googleapis.com/oauth2/v2/userinfo";
const GOOGLE_DRIVE_UPLOAD_URL: &str =
    "https://www.googleapis.com/upload/drive/v3/files?uploadType=resumable";
/// 8 MiB (exact multiple of Google Drive's 256 KiB resumable chunk alignment).
const GOOGLE_DRIVE_CHUNK_SIZE: usize = 8 * 1024 * 1024;
/// Per-request / per-chunk timeout (each chunk is at most 8 MiB).
const UPLOAD_TIMEOUT: Duration = Duration::from_secs(300);

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredCloudAccount {
    id: String,
    provider: CloudStorageProvider,
    email: String,
    #[serde(default)]
    display_name: Option<String>,
    /// AES-256-GCM encrypted OAuth access token.
    access_token_enc: String,
    /// AES-256-GCM encrypted OAuth refresh token (if issued).
    #[serde(default)]
    refresh_token_enc: Option<String>,
    /// Unix epoch seconds when the access token expires.
    token_expires_at: i64,
    /// Public OAuth client ID used to mint/refresh this token.
    client_id: String,
    /// Optional AES-256-GCM encrypted OAuth client secret (Google Desktop clients).
    #[serde(default)]
    client_secret_enc: Option<String>,
}

impl StoredCloudAccount {
    fn to_summary(&self) -> CloudStorageAccountSummary {
        CloudStorageAccountSummary {
            id: self.id.clone(),
            provider: self.provider,
            email: self.email.clone(),
            display_name: self.display_name.clone(),
        }
    }
}

pub(crate) async fn load_default_host(write_db: &WriteDbState) -> CloudAttachmentHost {
    let raw = write_db
        .with_read(|conn| {
            rtsk::db::queries::get_setting(conn, SETTING_DEFAULT_HOST)
                .map_err(|e| format!("read {SETTING_DEFAULT_HOST}: {e}"))
        })
        .await
        .ok()
        .flatten();
    raw.as_deref()
        .and_then(|s| serde_json::from_str::<CloudAttachmentHost>(s).ok())
        .unwrap_or_default()
}

pub(crate) async fn save_default_host(
    write_db: &WriteDbState,
    default_host: &CloudAttachmentHost,
) -> Result<(), String> {
    let serialized = serde_json::to_string(default_host)
        .map_err(|e| format!("serialize default cloud host: {e}"))?;
    write_db
        .with_write(move |conn| {
            db::db::queries::set_setting(conn, SETTING_DEFAULT_HOST, &serialized)
        })
        .await
}

async fn load_stored_accounts(write_db: &WriteDbState) -> Result<Vec<StoredCloudAccount>, String> {
    let raw = write_db
        .with_read(|conn| {
            rtsk::db::queries::get_setting(conn, SETTING_ACCOUNTS)
                .map_err(|e| format!("read {SETTING_ACCOUNTS}: {e}"))
        })
        .await?;
    decode_accounts(raw)
}

fn decode_accounts(raw: Option<String>) -> Result<Vec<StoredCloudAccount>, String> {
    match raw {
        Some(json) if !json.trim().is_empty() => {
            serde_json::from_str(&json).map_err(|e| format!("parse {SETTING_ACCOUNTS}: {e}"))
        }
        _ => Ok(Vec::new()),
    }
}

// Read and write on the same writer so concurrent changes to other accounts survive.
async fn update_stored_accounts(
    write_db: &WriteDbState,
    update: impl FnOnce(&mut Vec<StoredCloudAccount>) -> Result<(), String> + Send + 'static,
) -> Result<(), String> {
    write_db
        .with_write(move |conn| {
            let mut accounts =
                decode_accounts(db::db::queries::get_setting(conn, SETTING_ACCOUNTS)?)?;
            update(&mut accounts)?;
            let serialized = serde_json::to_string(&accounts)
                .map_err(|e| format!("serialize {SETTING_ACCOUNTS}: {e}"))?;
            db::db::queries::set_setting(conn, SETTING_ACCOUNTS, &serialized)
        })
        .await
}

fn apply_refresh(
    accounts: &mut [StoredCloudAccount],
    previous_access: &str,
    refreshed: StoredCloudAccount,
) -> Result<(), String> {
    let current = accounts
        .iter_mut()
        .find(|account| account.id == refreshed.id && account.client_id == refreshed.client_id)
        .ok_or_else(|| "Cloud storage account changed during refresh".to_owned())?;
    if current.access_token_enc == previous_access {
        *current = refreshed;
    }
    Ok(())
}

async fn has_google_oauth_client(write_db: &WriteDbState) -> bool {
    if cfg!(target_os = "macos")
        || option_env!("COURLY_GOOGLE_CLIENT_ID").is_some_and(|v| !v.trim().is_empty())
        || std::env::var("COURLY_GOOGLE_CLIENT_ID")
            .ok()
            .is_some_and(|v| !v.trim().is_empty())
    {
        return true;
    }
    write_db
        .with_read(|conn| {
            let has_mail_google: bool = conn
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM accounts WHERE oauth_provider = 'google' AND oauth_client_id IS NOT NULL AND oauth_client_id != '')",
                    [],
                    |row| row.get(0),
                )
                .unwrap_or(false);
            Ok(has_mail_google)
        })
        .await
        .unwrap_or(false)
}

pub(crate) async fn get_config_summary(
    write_db: &WriteDbState,
) -> Result<CloudStorageConfigSummary, String> {
    let default_host = load_default_host(write_db).await;
    let accounts = load_stored_accounts(write_db).await?;
    let has_google = has_google_oauth_client(write_db).await;
    Ok(CloudStorageConfigSummary {
        default_host,
        storage_accounts: accounts
            .iter()
            .map(StoredCloudAccount::to_summary)
            .collect(),
        has_google_oauth_client: has_google,
    })
}

pub(crate) async fn connect_storage_account(
    write_db: &WriteDbState,
    encryption_key: &[u8; 32],
    params: CloudStorageConnectParams,
) -> Result<CloudStorageConfigSummary, String> {
    let (provider_id, token_url, scopes, user_info_url) = match params.provider {
        CloudStorageProvider::OneDrive => (
            "microsoft_graph".to_string(),
            ONEDRIVE_TOKEN_URL.to_string(),
            vec![
                "Files.ReadWrite".to_string(),
                "offline_access".to_string(),
                "openid".to_string(),
                "profile".to_string(),
                "User.Read".to_string(),
            ],
            None,
        ),
        CloudStorageProvider::GoogleDrive => (
            "google".to_string(),
            GOOGLE_TOKEN_URL.to_string(),
            vec![
                "https://www.googleapis.com/auth/drive.file".to_string(),
                "openid".to_string(),
                "email".to_string(),
                "profile".to_string(),
            ],
            Some(GOOGLE_USERINFO_URL.to_string()),
        ),
    };

    let client_secret_plain = params.client_secret.map(RedactedString::into_inner);
    let provider = rtsk::oauth::GenericOAuthProvider::from_request(
        rtsk::oauth::OAuthProviderAuthorizationRequest {
            provider_id,
            auth_url: String::new(),
            token_url,
            scopes,
            user_info_url,
            use_pkce: true,
            client_id: params.client_id.clone(),
            client_secret: client_secret_plain.clone(),
        },
    );

    let auth = rtsk::oauth::OAuthAuthorizationFlow {
        code: params.code.into_inner(),
        redirect_uri: params.redirect_uri,
        code_verifier: params.code_verifier,
    };

    let bundle = rtsk::oauth::exchange_code_with_provider(&provider, auth).await?;
    let email = bundle.user_info.email.trim().to_string();
    if email.is_empty() {
        return Err("OAuth provider did not return an email address".to_string());
    }
    let display_name = if bundle.user_info.name.trim().is_empty() {
        None
    } else {
        Some(bundle.user_info.name.trim().to_string())
    };

    let id_prefix = match params.provider {
        CloudStorageProvider::OneDrive => "onedrive",
        CloudStorageProvider::GoogleDrive => "gdrive",
    };
    let storage_id = format!("{id_prefix}:{}", email.to_ascii_lowercase());

    let access_token_enc =
        common::crypto::encrypt_value(encryption_key, &bundle.tokens.access_token)
            .map_err(|e| format!("encrypt cloud storage access token: {e}"))?;
    let refresh_token_enc = match bundle.tokens.refresh_token.as_deref() {
        Some(rt) if !rt.is_empty() => Some(
            common::crypto::encrypt_value(encryption_key, rt)
                .map_err(|e| format!("encrypt cloud storage refresh token: {e}"))?,
        ),
        _ => None,
    };
    let client_secret_enc = match client_secret_plain.as_deref() {
        Some(cs) if !cs.is_empty() => Some(
            common::crypto::encrypt_value(encryption_key, cs)
                .map_err(|e| format!("encrypt cloud storage client secret: {e}"))?,
        ),
        _ => None,
    };

    let expires_in = i64::try_from(bundle.tokens.expires_in).unwrap_or(3600);
    let token_expires_at = jiff::Timestamp::now().as_second() + expires_in;

    let connected = StoredCloudAccount {
        id: storage_id,
        provider: params.provider,
        email,
        display_name,
        access_token_enc,
        refresh_token_enc,
        token_expires_at,
        client_id: params.client_id,
        client_secret_enc,
    };
    update_stored_accounts(write_db, move |accounts| {
        accounts.retain(|a| a.id != connected.id);
        accounts.push(connected);
        Ok(())
    })
    .await?;
    get_config_summary(write_db).await
}

pub(crate) async fn disconnect_storage_account(
    write_db: &WriteDbState,
    storage_id: &str,
) -> Result<CloudStorageConfigSummary, String> {
    let removed = storage_id.to_owned();
    update_stored_accounts(write_db, move |accounts| {
        accounts.retain(|a| a.id != removed);
        Ok(())
    })
    .await?;

    let default_host = load_default_host(write_db).await;
    if matches!(
        &default_host,
        CloudAttachmentHost::StorageAccount { storage_id: current } if current == storage_id
    ) {
        save_default_host(write_db, &CloudAttachmentHost::Auto).await?;
    }
    get_config_summary(write_db).await
}

/// Upload an attachment to a standalone storage-only cloud account and return
/// `(share_url, host_label)`.
pub(crate) async fn upload_to_storage_account(
    write_db: &WriteDbState,
    encryption_key: &[u8; 32],
    storage_id: &str,
    filename: &str,
    mime_type: &str,
    payload: UploadPayload,
) -> Result<(String, &'static str), String> {
    let mut accounts = load_stored_accounts(write_db).await?;
    let idx = accounts
        .iter()
        .position(|a| a.id == storage_id)
        .ok_or_else(|| format!("Cloud storage account '{storage_id}' is not connected"))?;

    let provider = accounts[idx].provider;
    let access_token =
        ensure_valid_access_token(write_db, encryption_key, &mut accounts, idx).await?;

    let url = match provider {
        CloudStorageProvider::OneDrive => upload_onedrive(&access_token, filename, payload).await?,
        CloudStorageProvider::GoogleDrive => {
            upload_google_drive(&access_token, filename, mime_type, payload).await?
        }
    };
    Ok((url, provider.display_name()))
}

async fn ensure_valid_access_token(
    write_db: &WriteDbState,
    encryption_key: &[u8; 32],
    accounts: &mut [StoredCloudAccount],
    idx: usize,
) -> Result<String, String> {
    let now = jiff::Timestamp::now().as_second();
    if accounts[idx].token_expires_at > now + 120 {
        return common::crypto::decrypt_value(encryption_key, &accounts[idx].access_token_enc)
            .map_err(|e| format!("decrypt cloud storage access token: {e}"));
    }

    let refresh_enc = accounts[idx]
        .refresh_token_enc
        .as_deref()
        .ok_or_else(|| "Cloud storage token expired and no refresh token is available; please reconnect in Settings".to_string())?;
    let refresh_token = common::crypto::decrypt_value(encryption_key, refresh_enc)
        .map_err(|e| format!("decrypt cloud storage refresh token: {e}"))?;
    let client_secret = match accounts[idx].client_secret_enc.as_deref() {
        Some(enc) => Some(
            common::crypto::decrypt_value(encryption_key, enc)
                .map_err(|e| format!("decrypt cloud storage client secret: {e}"))?,
        ),
        None => None,
    };

    let (token_url, scope) = match accounts[idx].provider {
        CloudStorageProvider::OneDrive => (
            ONEDRIVE_TOKEN_URL,
            Some("Files.ReadWrite offline_access openid profile User.Read"),
        ),
        CloudStorageProvider::GoogleDrive => (GOOGLE_TOKEN_URL, None),
    };

    let client = common::http::oauth_token_http_client();
    let mut form: Vec<(&str, &str)> = vec![
        ("grant_type", "refresh_token"),
        ("refresh_token", refresh_token.as_str()),
        ("client_id", accounts[idx].client_id.as_str()),
    ];
    #[cfg(target_os = "macos")]
    let keychain =
        common::google_keychain::for_request(&accounts[idx].client_id, token_url).await?;
    let client_secret = client_secret.as_deref();
    #[cfg(target_os = "macos")]
    let client_secret = common::google_keychain::request_secret(
        &accounts[idx].client_id,
        keychain.as_ref(),
        client_secret,
    );
    if let Some(cs) = client_secret {
        form.push(("client_secret", cs));
    }
    if let Some(sc) = scope {
        form.push(("scope", sc));
    }

    let resp = client
        .post(token_url)
        .form(&form)
        .send()
        .await
        .map_err(|e| format!("refresh cloud storage token: {e}"))?;
    let status = resp.status();
    let text = resp
        .text()
        .await
        .map_err(|e| format!("read cloud storage refresh response: {e}"))?;
    if !status.is_success() {
        return Err(format!(
            "Cloud storage token refresh failed (HTTP {}): please reconnect in Settings",
            status.as_u16()
        ));
    }

    #[derive(Deserialize)]
    struct RefreshResponse {
        access_token: String,
        #[serde(default)]
        refresh_token: Option<String>,
        #[serde(default)]
        expires_in: Option<u64>,
    }

    let parsed: RefreshResponse = serde_json::from_str(&text)
        .map_err(|e| format!("parse cloud storage refresh response: {e}"))?;

    let previous_access = accounts[idx].access_token_enc.clone();
    accounts[idx].access_token_enc =
        common::crypto::encrypt_value(encryption_key, &parsed.access_token)
            .map_err(|e| format!("encrypt refreshed access token: {e}"))?;
    if let Some(new_rt) = parsed.refresh_token.as_deref()
        && !new_rt.is_empty()
    {
        accounts[idx].refresh_token_enc = Some(
            common::crypto::encrypt_value(encryption_key, new_rt)
                .map_err(|e| format!("encrypt refreshed refresh token: {e}"))?,
        );
    }
    let expires_in = i64::try_from(parsed.expires_in.unwrap_or(3600)).unwrap_or(3600);
    accounts[idx].token_expires_at = jiff::Timestamp::now().as_second() + expires_in;
    let refreshed = accounts[idx].clone();
    update_stored_accounts(write_db, move |current| {
        apply_refresh(current, &previous_access, refreshed)
    })
    .await?;
    Ok(parsed.access_token)
}

enum ChunkReader {
    Memory { bytes: Bytes },
    File { file: tokio::fs::File, total: u64 },
}

impl ChunkReader {
    async fn open(payload: UploadPayload) -> Result<Self, String> {
        match payload {
            UploadPayload::Memory(bytes) => Ok(Self::Memory { bytes }),
            UploadPayload::File { path, .. } => {
                let file = tokio::fs::File::open(&path)
                    .await
                    .map_err(|e| format!("open upload payload {}: {e}", path.display()))?;
                let meta = file
                    .metadata()
                    .await
                    .map_err(|e| format!("stat upload payload {}: {e}", path.display()))?;
                Ok(Self::File {
                    file,
                    total: meta.len(),
                })
            }
        }
    }

    fn total_len(&self) -> u64 {
        match self {
            Self::Memory { bytes } => bytes.len() as u64,
            Self::File { total, .. } => *total,
        }
    }

    /// Read up to `max_len` bytes starting at `offset`.
    async fn read_chunk(&mut self, offset: u64, max_len: usize) -> Result<Bytes, String> {
        match self {
            Self::Memory { bytes } => {
                let start = usize::try_from(offset).unwrap_or(bytes.len());
                let end = start.saturating_add(max_len).min(bytes.len());
                Ok(bytes.slice(start..end))
            }
            Self::File { file, total } => {
                let remaining = total.saturating_sub(offset);
                let target_len = usize::try_from(remaining).unwrap_or(max_len).min(max_len);
                if target_len == 0 {
                    return Ok(Bytes::new());
                }
                file.seek(SeekFrom::Start(offset))
                    .await
                    .map_err(|e| format!("seek upload payload to {offset}: {e}"))?;
                let mut buf = vec![0u8; target_len];
                let mut filled = 0usize;
                while filled < target_len {
                    let n = file
                        .read(&mut buf[filled..])
                        .await
                        .map_err(|e| format!("read upload payload at {offset}: {e}"))?;
                    if n == 0 {
                        break;
                    }
                    filled += n;
                }
                buf.truncate(filled);
                Ok(Bytes::from(buf))
            }
        }
    }
}

async fn upload_onedrive(
    access_token: &str,
    filename: &str,
    payload: UploadPayload,
) -> Result<String, String> {
    if payload.is_empty() {
        return Err("cannot upload an empty attachment to OneDrive".to_string());
    }
    let mut reader = ChunkReader::open(payload).await?;
    let total = reader.total_len();
    if total == 0 {
        return Err("cannot upload an empty attachment to OneDrive".to_string());
    }

    let client = common::http::shared_http_client();
    let encoded = percent_encode_path_segment(filename);
    let session_url = format!(
        "https://graph.microsoft.com/v1.0/me/drive/root:/{ONEDRIVE_ATTACHMENTS_FOLDER}/{encoded}:/createUploadSession"
    );

    let session_body = serde_json::json!({
        "item": {
            "@microsoft.graph.conflictBehavior": "rename",
            "name": filename
        }
    });
    let resp = client
        .post(&session_url)
        .header(AUTHORIZATION, format!("Bearer {access_token}"))
        .json(&session_body)
        .timeout(UPLOAD_TIMEOUT)
        .send()
        .await
        .map_err(|e| format!("OneDrive createUploadSession failed: {e}"))?;
    let status = resp.status();
    let text = resp
        .text()
        .await
        .map_err(|e| format!("OneDrive createUploadSession body: {e}"))?;
    if !status.is_success() {
        return Err(format!(
            "OneDrive rejected upload session (HTTP {}): {}",
            status.as_u16(),
            text.chars().take(200).collect::<String>()
        ));
    }
    let upload_url = parse_onedrive_upload_url(&text)?;

    let mut offset = 0u64;
    let mut item_id: Option<String> = None;
    while offset < total {
        let chunk = reader.read_chunk(offset, ONEDRIVE_CHUNK_SIZE).await?;
        if chunk.is_empty() {
            return Err("OneDrive upload payload truncated before declared size".to_string());
        }
        let chunk_len = chunk.len() as u64;
        let end = offset + chunk_len;
        let content_range = format!("bytes {offset}-{}/{total}", end - 1);
        let put_resp = client
            .put(&upload_url)
            .header(CONTENT_LENGTH, chunk_len.to_string())
            .header(CONTENT_RANGE, content_range)
            .body(chunk)
            .timeout(UPLOAD_TIMEOUT)
            .send()
            .await
            .map_err(|e| format!("OneDrive chunk upload failed: {e}"))?;
        let put_status = put_resp.status();
        let put_body = put_resp
            .text()
            .await
            .map_err(|e| format!("OneDrive chunk upload body: {e}"))?;
        match put_status.as_u16() {
            200 | 201 => {
                item_id = Some(parse_onedrive_item_id(&put_body)?);
                break;
            }
            202 => {
                offset = end;
            }
            code => {
                return Err(format!(
                    "OneDrive chunk upload failed (HTTP {code}): {}",
                    put_body.chars().take(200).collect::<String>()
                ));
            }
        }
    }

    let item_id = item_id.ok_or_else(|| "OneDrive upload completed without item ID".to_string())?;
    let link_url = format!("https://graph.microsoft.com/v1.0/me/drive/items/{item_id}/createLink");
    let link_resp = client
        .post(&link_url)
        .header(AUTHORIZATION, format!("Bearer {access_token}"))
        .json(&serde_json::json!({ "type": "view", "scope": "anonymous" }))
        .timeout(UPLOAD_TIMEOUT)
        .send()
        .await
        .map_err(|e| format!("OneDrive createLink failed: {e}"))?;
    let link_status = link_resp.status();
    let link_body = link_resp
        .text()
        .await
        .map_err(|e| format!("OneDrive createLink body: {e}"))?;
    if !link_status.is_success() {
        return Err(format!(
            "OneDrive createLink failed (HTTP {}): {}",
            link_status.as_u16(),
            link_body.chars().take(200).collect::<String>()
        ));
    }
    parse_onedrive_share_url(&link_body)
}

async fn upload_google_drive(
    access_token: &str,
    filename: &str,
    mime_type: &str,
    payload: UploadPayload,
) -> Result<String, String> {
    if payload.is_empty() {
        return Err("cannot upload an empty attachment to Google Drive".to_string());
    }
    let mut reader = ChunkReader::open(payload).await?;
    let total = reader.total_len();
    if total == 0 {
        return Err("cannot upload an empty attachment to Google Drive".to_string());
    }

    let client = common::http::shared_http_client();
    let metadata = serde_json::json!({
        "name": filename,
        "mimeType": mime_type
    });

    let init_resp = client
        .post(GOOGLE_DRIVE_UPLOAD_URL)
        .header(AUTHORIZATION, format!("Bearer {access_token}"))
        .header("X-Upload-Content-Type", mime_type)
        .header("X-Upload-Content-Length", total.to_string())
        .json(&metadata)
        .timeout(UPLOAD_TIMEOUT)
        .send()
        .await
        .map_err(|e| format!("Google Drive init upload failed: {e}"))?;
    let init_status = init_resp.status();
    let location = init_resp
        .headers()
        .get("location")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    if !init_status.is_success() {
        let body = init_resp.text().await.unwrap_or_default();
        return Err(format!(
            "Google Drive rejected upload session (HTTP {}): {}",
            init_status.as_u16(),
            body.chars().take(200).collect::<String>()
        ));
    }
    let upload_url = location
        .filter(|u| u.starts_with("https://"))
        .ok_or_else(|| "Google Drive did not return a valid HTTPS upload Location".to_string())?;

    // Stream in 8 MiB chunks (multiple of Drive's 256 KiB alignment) so
    // multi-gigabyte uploads use constant RAM and each chunk gets its own timeout.
    let mut offset = 0u64;
    let mut file_id: Option<String> = None;
    while offset < total {
        let chunk = reader.read_chunk(offset, GOOGLE_DRIVE_CHUNK_SIZE).await?;
        if chunk.is_empty() {
            return Err("Google Drive upload payload truncated before declared size".to_string());
        }
        let chunk_len = chunk.len() as u64;
        let end = offset + chunk_len;
        let content_range = format!("bytes {offset}-{}/{total}", end - 1);

        let put_resp = client
            .put(&upload_url)
            .header(CONTENT_TYPE, mime_type)
            .header(CONTENT_LENGTH, chunk_len.to_string())
            .header(CONTENT_RANGE, content_range)
            .body(chunk)
            .timeout(UPLOAD_TIMEOUT)
            .send()
            .await
            .map_err(|e| format!("Google Drive upload failed: {e}"))?;
        let put_status = put_resp.status();
        let range_header = put_resp
            .headers()
            .get(reqwest::header::RANGE)
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        let put_body = put_resp
            .text()
            .await
            .map_err(|e| format!("Google Drive upload response: {e}"))?;

        match put_status.as_u16() {
            200 | 201 => {
                file_id = Some(parse_google_file_id(&put_body)?);
                break;
            }
            308 => {
                let next_offset = range_header
                    .as_deref()
                    .and_then(parse_google_range_end)
                    .map(|last_accepted| last_accepted.saturating_add(1))
                    .unwrap_or(end);
                if next_offset <= offset || next_offset > end {
                    return Err(format!(
                        "Google Drive returned unexpected resume range {range_header:?} for offset {offset}..{end}"
                    ));
                }
                offset = next_offset;
            }
            code => {
                return Err(format!(
                    "Google Drive upload failed (HTTP {code}): {}",
                    put_body.chars().take(200).collect::<String>()
                ));
            }
        }
    }
    let file_id =
        file_id.ok_or_else(|| "Google Drive upload completed without file ID".to_string())?;

    let perm_url = format!("https://www.googleapis.com/drive/v3/files/{file_id}/permissions");
    let perm_resp = client
        .post(&perm_url)
        .header(AUTHORIZATION, format!("Bearer {access_token}"))
        .json(&serde_json::json!({ "role": "reader", "type": "anyone" }))
        .timeout(UPLOAD_TIMEOUT)
        .send()
        .await
        .map_err(|e| format!("Google Drive share permission failed: {e}"))?;
    if !perm_resp.status().is_success() {
        let status = perm_resp.status().as_u16();
        let body = perm_resp.text().await.unwrap_or_default();
        return Err(format!(
            "Google Drive share permission failed (HTTP {status}): {}",
            body.chars().take(200).collect::<String>()
        ));
    }

    let get_url = format!("https://www.googleapis.com/drive/v3/files/{file_id}?fields=webViewLink");
    let get_resp = client
        .get(&get_url)
        .header(AUTHORIZATION, format!("Bearer {access_token}"))
        .timeout(UPLOAD_TIMEOUT)
        .send()
        .await
        .map_err(|e| format!("Google Drive get link failed: {e}"))?;
    let get_status = get_resp.status();
    let get_body = get_resp
        .text()
        .await
        .map_err(|e| format!("Google Drive get link body: {e}"))?;
    if !get_status.is_success() {
        return Err(format!(
            "Google Drive get link failed (HTTP {}): {}",
            get_status.as_u16(),
            get_body.chars().take(200).collect::<String>()
        ));
    }
    parse_google_web_view_link(&get_body)
}

/// Parse Google Drive's `308 Resume Incomplete` `Range: bytes=0-<end>` header
/// and return the inclusive last accepted byte offset.
fn parse_google_range_end(header: &str) -> Option<u64> {
    let range = header.trim().strip_prefix("bytes=")?;
    let (_, end) = range.split_once('-')?;
    end.trim().parse::<u64>().ok()
}

fn percent_encode_path_segment(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for &b in input.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn parse_onedrive_upload_url(json: &str) -> Result<String, String> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Session {
        upload_url: String,
    }
    let s: Session =
        serde_json::from_str(json).map_err(|e| format!("parse OneDrive uploadUrl: {e}"))?;
    if !s.upload_url.starts_with("https://") {
        return Err("OneDrive returned non-HTTPS uploadUrl".to_string());
    }
    Ok(s.upload_url)
}

fn parse_onedrive_item_id(json: &str) -> Result<String, String> {
    #[derive(Deserialize)]
    struct Item {
        id: String,
    }
    let item: Item =
        serde_json::from_str(json).map_err(|e| format!("parse OneDrive item id: {e}"))?;
    if item.id.is_empty() {
        return Err("OneDrive returned empty item id".to_string());
    }
    Ok(item.id)
}

fn parse_onedrive_share_url(json: &str) -> Result<String, String> {
    #[derive(Deserialize)]
    struct Resp {
        link: Link,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Link {
        web_url: String,
    }
    let r: Resp =
        serde_json::from_str(json).map_err(|e| format!("parse OneDrive share link: {e}"))?;
    if !r.link.web_url.starts_with("https://") {
        return Err("OneDrive returned non-HTTPS share link".to_string());
    }
    Ok(r.link.web_url)
}

fn parse_google_file_id(json: &str) -> Result<String, String> {
    #[derive(Deserialize)]
    struct Resp {
        id: String,
    }
    let r: Resp =
        serde_json::from_str(json).map_err(|e| format!("parse Google Drive file id: {e}"))?;
    if r.id.is_empty() {
        return Err("Google Drive returned empty file id".to_string());
    }
    Ok(r.id)
}

fn parse_google_web_view_link(json: &str) -> Result<String, String> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Resp {
        web_view_link: String,
    }
    let r: Resp =
        serde_json::from_str(json).map_err(|e| format!("parse Google Drive webViewLink: {e}"))?;
    if !r.web_view_link.starts_with("https://") {
        return Err("Google Drive returned non-HTTPS webViewLink".to_string());
    }
    Ok(r.web_view_link)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cloud_refresh_cannot_restore_an_old_or_disconnected_account() {
        let mut refreshed = StoredCloudAccount {
            id: "drive".into(),
            provider: CloudStorageProvider::GoogleDrive,
            email: "person@example.org".into(),
            display_name: None,
            access_token_enc: "renewed".into(),
            refresh_token_enc: None,
            token_expires_at: 300,
            client_id: "desktop".into(),
            client_secret_enc: None,
        };
        assert!(apply_refresh(&mut [], "old", refreshed.clone()).is_err());
        let mut current = [refreshed.clone()];
        current[0].client_id = "native".into();
        current[0].access_token_enc = "fresh".into();
        assert!(apply_refresh(&mut current, "old", refreshed.clone()).is_err());
        refreshed.client_id = "native".into();
        apply_refresh(&mut current, "old", refreshed.clone()).expect("concurrent refresh");
        assert_eq!(current[0].access_token_enc, "fresh");
        apply_refresh(&mut current, "fresh", refreshed).expect("current refresh");
        assert_eq!(current[0].access_token_enc, "renewed");
    }

    #[test]
    fn percent_encodes_spaces_and_specials() {
        assert_eq!(
            percent_encode_path_segment("report #1 (final).pdf"),
            "report%20%231%20%28final%29.pdf"
        );
    }

    #[test]
    fn parses_onedrive_and_google_drive_responses() {
        assert_eq!(
            parse_onedrive_upload_url(r#"{"uploadUrl":"https://graph.test/session"}"#)
                .expect("onedrive url"),
            "https://graph.test/session"
        );
        assert!(parse_onedrive_upload_url(r#"{"uploadUrl":"http://evil.test"}"#).is_err());

        assert_eq!(
            parse_onedrive_share_url(r#"{"link":{"webUrl":"https://1drv.ms/u/s!abc"}}"#)
                .expect("share url"),
            "https://1drv.ms/u/s!abc"
        );
        assert_eq!(
            parse_google_file_id(r#"{"id":"file-42"}"#).expect("file id"),
            "file-42"
        );
        assert_eq!(
            parse_google_web_view_link(
                r#"{"webViewLink":"https://drive.google.com/file/d/42/view"}"#
            )
            .expect("view link"),
            "https://drive.google.com/file/d/42/view"
        );
    }

    #[test]
    fn parses_google_resume_range_header() {
        assert_eq!(parse_google_range_end("bytes=0-8388607"), Some(8_388_607));
        assert_eq!(parse_google_range_end("bytes=0-0"), Some(0));
        assert_eq!(parse_google_range_end("invalid"), None);
    }

    #[tokio::test]
    async fn chunk_reader_reads_file_in_slices_without_loading_whole_file() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("chunked.bin");
        tokio::fs::write(&path, b"abcdefghij").await.expect("write");

        let mut reader = ChunkReader::open(UploadPayload::File { path, size: 10 })
            .await
            .expect("open");
        assert_eq!(reader.total_len(), 10);
        assert_eq!(reader.read_chunk(0, 4).await.expect("c1").as_ref(), b"abcd");
        assert_eq!(reader.read_chunk(4, 4).await.expect("c2").as_ref(), b"efgh");
        assert_eq!(reader.read_chunk(8, 4).await.expect("c3").as_ref(), b"ij");
        assert!(reader.read_chunk(10, 4).await.expect("eof").is_empty());
    }
}
