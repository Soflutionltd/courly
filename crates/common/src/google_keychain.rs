//! The private Mac build pins its public client and a credential fingerprint.
//! Only the signed app receives the credential, over stdin after signing.
use security_framework::passwords::{get_generic_password, set_generic_password};
use sha2::{Digest, Sha256};
use std::io::Read;
use zeroize::Zeroizing;

const SERVICE: &str = "com.soflution.mail.google-oauth";
const CLIENT: Option<&str> = option_env!("COURLY_GOOGLE_CLIENT_ID");
const FINGERPRINT: Option<&str> = option_env!("COURLY_GOOGLE_KEYCHAIN_SHA256");
const NOT_FOUND: i32 = -25300;

const _: () = assert!(
    FINGERPRINT.is_none()
        || (CLIENT.is_some() && option_env!("COURLY_GOOGLE_CLIENT_SECRET").is_none()),
    "A Keychain build requires a Google client ID without an embedded secret"
);

fn validate(bytes: &[u8], fingerprint: &str) -> Result<(), String> {
    if !(20..=256).contains(&bytes.len())
        || !bytes.iter().all(u8::is_ascii_graphic)
        || hex::encode(Sha256::digest(bytes)) != fingerprint
    {
        return Err("Google OAuth credential does not match this build".into());
    }
    Ok(())
}

fn read(client: &str, fingerprint: &str) -> Result<Zeroizing<String>, String> {
    let bytes = Zeroizing::new(
        get_generic_password(SERVICE, client)
            .map_err(|error| format!("Google OAuth Keychain read failed ({})", error.code()))?,
    );
    validate(&bytes, fingerprint)?;
    let value = std::str::from_utf8(&bytes).map_err(|_| "Invalid Google OAuth credential")?;
    Ok(Zeroizing::new(value.to_owned()))
}

fn configured() -> Result<(&'static str, &'static str), String> {
    CLIENT
        .zip(FINGERPRINT)
        .ok_or_else(|| "Google Keychain provisioning is disabled".into())
}

/// Never replace an unrelated item or a different credential during an update.
pub fn provision() -> Result<(), String> {
    let (client, fingerprint) = configured()?;
    let mut input = Zeroizing::new(Vec::with_capacity(257));
    std::io::stdin()
        .lock()
        .take(257)
        .read_to_end(&mut input)
        .map_err(|_| "Could not read the Google credential from the installer")?;
    validate(&input, fingerprint)?;
    match get_generic_password(SERVICE, client) {
        Ok(existing) => validate(&Zeroizing::new(existing), fingerprint)?,
        Err(error) if error.code() == NOT_FOUND => {
            set_generic_password(SERVICE, client, &input).map_err(|error| {
                format!("Google OAuth Keychain write failed ({})", error.code())
            })?;
        }
        Err(error) => {
            return Err(format!(
                "Google OAuth Keychain access failed ({})",
                error.code()
            ));
        }
    }
    verify()
}

/// The installer checks access from a fresh signed process without exporting the item.
pub fn verify() -> Result<(), String> {
    let (client, fingerprint) = configured()?;
    read(client, fingerprint).map(drop)
}

pub fn manages(client_id: &str) -> bool {
    FINGERPRINT.is_some() && !client_id.is_empty() && CLIENT == Some(client_id)
}

// A different endpoint must fail closed even for an old account that still
// has a client secret of its own. Only unrelated clients may fall through.
fn use_keychain(managed: bool, endpoint: &str) -> Result<bool, String> {
    if managed && endpoint != super::token::GOOGLE_TOKEN_ENDPOINT {
        return Err("Unexpected Google OAuth token endpoint".into());
    }
    Ok(managed)
}

/// Resolve only at the token request, never in the UI, IPC or account database.
pub async fn for_request(
    client_id: &str,
    endpoint: &str,
) -> Result<Option<Zeroizing<String>>, String> {
    if !use_keychain(manages(client_id), endpoint)? {
        return Ok(None);
    }
    let (client, fingerprint) = configured()?;
    tokio::task::spawn_blocking(move || read(client, fingerprint))
        .await
        .map_err(|_| "Google OAuth Keychain request failed")?
        .map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_pinned_client_and_exact_google_endpoint_can_use_keychain() {
        let endpoint = crate::token::GOOGLE_TOKEN_ENDPOINT;
        assert_eq!(use_keychain(true, endpoint), Ok(true));
        assert_eq!(use_keychain(false, endpoint), Ok(false));
        assert!(!manages(""));
        assert!(!manages("custom"));
        for other in [
            "http://oauth2.googleapis.com/token",
            "https://example.test/token",
            "https://oauth2.googleapis.com/token?redirect=1",
        ] {
            assert!(use_keychain(true, other).is_err());
            assert_eq!(use_keychain(false, other), Ok(false));
        }
    }

    #[test]
    fn provisioning_rejects_mismatches_before_changing_keychain() {
        let fixture = b"fictional-test-credential";
        let expected = hex::encode(Sha256::digest(fixture));
        assert!(validate(fixture, &expected).is_ok());
        assert!(validate(b"different-test-credential", &expected).is_err());
        for malformed in [b"".as_slice(), b"private-test-credential\n", &[b'a'; 257]] {
            assert!(validate(malformed, &hex::encode(Sha256::digest(malformed))).is_err());
        }
    }
}
