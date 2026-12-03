//! The bearer token agents present on every request: 32 random bytes shown
//! as 64 hex characters, compared in constant time.
//!
//! On macOS the token lives in the login keychain (service
//! `com.soflution.mail.mcp`, one item per data directory so a development
//! build never shares the token of the installed app). Other systems have no
//! keychain in this build: the token goes to a file readable by its owner
//! only. Tests keep it in memory.

use std::path::Path;
use std::sync::Mutex;

use subtle::ConstantTimeEq as _;

const TOKEN_BYTES: usize = 32;
const TOKEN_HEX_LEN: usize = TOKEN_BYTES * 2;
#[cfg(target_os = "macos")]
const KEYCHAIN_SERVICE: &str = "com.soflution.mail.mcp";
#[cfg(not(target_os = "macos"))]
const TOKEN_FILE: &str = "mcp-token";

/// Where the token is kept.
pub(crate) enum TokenStore {
    /// The system's protected store (keychain on macOS, private file elsewhere).
    System(system::Location),
    /// Process memory only, for tests.
    Memory(Mutex<Option<String>>),
}

impl TokenStore {
    pub(crate) fn new(app_data_dir: &Path, in_memory: bool) -> Self {
        if in_memory {
            return Self::Memory(Mutex::new(None));
        }
        Self::System(system::Location::new(app_data_dir))
    }

    /// The stored token, created on first use. Blocking: call from
    /// `spawn_blocking`.
    pub(crate) fn load_or_create(&self) -> Result<String, String> {
        if let Some(token) = self.read()?.filter(|token| is_well_formed(token)) {
            return Ok(token);
        }
        self.replace()
    }

    /// The stored token, or `None` when none was ever created. Never creates
    /// one: the stdio bridge only reads what the Service made. Blocking.
    pub(crate) fn load(&self) -> Result<Option<String>, String> {
        Ok(self.read()?.filter(|token| is_well_formed(token)))
    }

    /// Store a fresh token and return it. Blocking.
    pub(crate) fn replace(&self) -> Result<String, String> {
        let token = generate()?;
        self.write(&token)?;
        Ok(token)
    }

    fn read(&self) -> Result<Option<String>, String> {
        match self {
            Self::Memory(slot) => Ok(slot
                .lock()
                .map_err(|e| format!("token slot poisoned: {e}"))?
                .clone()),
            Self::System(location) => location.read(),
        }
    }

    fn write(&self, token: &str) -> Result<(), String> {
        match self {
            Self::Memory(slot) => {
                *slot
                    .lock()
                    .map_err(|e| format!("token slot poisoned: {e}"))? = Some(token.to_string());
                Ok(())
            }
            Self::System(location) => location.write(token),
        }
    }
}

#[cfg(target_os = "macos")]
mod system {
    use super::KEYCHAIN_SERVICE;
    use security_framework::passwords::{get_generic_password, set_generic_password};
    use std::path::Path;

    /// `errSecItemNotFound`: no item yet, which is the first-run case.
    const ITEM_NOT_FOUND: i32 = -25300;

    /// The keychain item of one data directory.
    pub(crate) struct Location {
        account: String,
    }

    impl Location {
        pub(super) fn new(app_data_dir: &Path) -> Self {
            let digest = blake3::hash(app_data_dir.to_string_lossy().as_bytes());
            Self {
                account: digest.to_hex()[..16].to_string(),
            }
        }

        pub(super) fn read(&self) -> Result<Option<String>, String> {
            match get_generic_password(KEYCHAIN_SERVICE, &self.account) {
                Ok(bytes) => Ok(String::from_utf8(bytes).ok()),
                Err(error) if error.code() == ITEM_NOT_FOUND => Ok(None),
                Err(error) => Err(format!("keychain read failed (status {})", error.code())),
            }
        }

        pub(super) fn write(&self, token: &str) -> Result<(), String> {
            set_generic_password(KEYCHAIN_SERVICE, &self.account, token.as_bytes())
                .map_err(|error| format!("keychain write failed (status {})", error.code()))
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod system {
    use super::TOKEN_FILE;
    use std::path::{Path, PathBuf};

    /// The token file of one data directory.
    pub(crate) struct Location {
        path: PathBuf,
    }

    impl Location {
        pub(super) fn new(app_data_dir: &Path) -> Self {
            Self {
                path: app_data_dir.join(TOKEN_FILE),
            }
        }

        pub(super) fn read(&self) -> Result<Option<String>, String> {
            match std::fs::read_to_string(&self.path) {
                Ok(text) => Ok(Some(text.trim().to_string())),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
                Err(error) => Err(format!("token file read failed: {error}")),
            }
        }

        pub(super) fn write(&self, token: &str) -> Result<(), String> {
            #[cfg(unix)]
            {
                use std::io::Write as _;
                use std::os::unix::fs::OpenOptionsExt as _;
                let mut file = std::fs::OpenOptions::new()
                    .write(true)
                    .create(true)
                    .truncate(true)
                    .mode(0o600)
                    .open(&self.path)
                    .map_err(|e| format!("token file open failed: {e}"))?;
                file.write_all(token.as_bytes())
                    .map_err(|e| format!("token file write failed: {e}"))
            }
            #[cfg(not(unix))]
            std::fs::write(&self.path, token).map_err(|e| format!("token file write failed: {e}"))
        }
    }
}

/// 32 bytes from the operating system's generator, as lowercase hex.
pub(crate) fn generate() -> Result<String, String> {
    let mut bytes = [0u8; TOKEN_BYTES];
    getrandom::fill(&mut bytes).map_err(|e| format!("system random generator failed: {e}"))?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn is_well_formed(token: &str) -> bool {
    token.len() == TOKEN_HEX_LEN && token.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// Whether an `Authorization` header value is exactly `Bearer <token>`.
/// The comparison takes the same time whatever the position of the first
/// differing byte; only the length is revealed, and it is fixed.
pub(crate) fn authorized(header: Option<&[u8]>, token: &str) -> bool {
    let expected = format!("Bearer {token}");
    let given = header.unwrap_or_default();
    given.len() == expected.len() && bool::from(given.ct_eq(expected.as_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_generated_token_is_64_hex_characters_and_never_repeats() {
        let first = generate().expect("generate");
        let second = generate().expect("generate");
        assert!(is_well_formed(&first));
        assert_ne!(first, second);
    }

    #[test]
    fn the_header_must_carry_exactly_the_token() {
        let token = "a".repeat(64);
        let good = format!("Bearer {token}");
        assert!(authorized(Some(good.as_bytes()), &token));
        assert!(!authorized(None, &token));
        assert!(!authorized(Some(b""), &token));
        assert!(!authorized(Some(token.as_bytes()), &token));
        assert!(!authorized(
            Some(format!("Bearer {}", "b".repeat(64)).as_bytes()),
            &token
        ));
        assert!(!authorized(Some(format!("{good}x").as_bytes()), &token));
        assert!(!authorized(
            Some(format!("bearer {token}").as_bytes()),
            &token
        ));
        assert!(!authorized(
            Some(&good.as_bytes()[..good.len() - 1]),
            &token
        ));
    }

    #[test]
    fn the_memory_store_keeps_one_token_until_it_is_replaced() {
        let store = TokenStore::new(Path::new("unused"), true);
        let first = store.load_or_create().expect("create");
        assert_eq!(store.load_or_create().expect("reload"), first);
        let replaced = store.replace().expect("replace");
        assert_ne!(replaced, first);
        assert_eq!(store.load_or_create().expect("reload"), replaced);
    }

    #[test]
    fn a_malformed_stored_token_is_replaced() {
        let store = TokenStore::Memory(Mutex::new(Some("short".into())));
        let token = store.load_or_create().expect("create");
        assert!(is_well_formed(&token));
    }
}
