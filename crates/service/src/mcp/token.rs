//! Bearer tokens: 32 random bytes shown as 64 hex characters.
//!
//! Each agent holds its own token (`access.rs`). The Service keeps only a
//! hash of it; the secret itself is stored for the one kind of agent that
//! needs it back, the `courly --mcp-stdio` bridge, which reads it on every
//! message. A slot names whose token it is: one per bridge client, plus the
//! token every agent shared before accesses existed, which stays readable
//! until the app migrates it.
//!
//! On macOS the tokens live in the login keychain (service
//! `com.soflution.mail.mcp`, accounts derived from the data directory so a
//! development build never shares the tokens of the installed app). Other
//! systems have no keychain in this build: each token goes to a file
//! readable by its owner only. Tests keep them in memory.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Mutex;

const TOKEN_BYTES: usize = 32;
const TOKEN_HEX_LEN: usize = TOKEN_BYTES * 2;
#[cfg(target_os = "macos")]
const KEYCHAIN_SERVICE: &str = "com.soflution.mail.mcp";
#[cfg(not(target_os = "macos"))]
const TOKEN_FILE: &str = "mcp-token";

/// Whose token a stored secret is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Slot<'a> {
    /// The token all agents shared before each got its own.
    Shared,
    /// The bridge started with `--client <name>`.
    Client(&'a str),
}

impl Slot<'_> {
    fn key(self) -> Option<String> {
        match self {
            Self::Shared => Some(String::new()),
            Self::Client(name) => valid_client(name).then(|| format!("-{name}")),
        }
    }
}

/// A client name safe to use in a keychain account or a file name: 1 to 40
/// lowercase letters, digits and dashes.
pub(crate) fn valid_client(name: &str) -> bool {
    (1..=40).contains(&name.len())
        && name
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

/// Where the tokens are kept.
pub(crate) enum TokenStore {
    /// The system's protected store (keychain on macOS, private files
    /// elsewhere).
    System(system::Location),
    /// Process memory only, for tests.
    Memory(Mutex<HashMap<String, String>>),
}

impl TokenStore {
    pub(crate) fn new(app_data_dir: &Path, in_memory: bool) -> Self {
        if in_memory {
            return Self::Memory(Mutex::new(HashMap::new()));
        }
        Self::System(system::Location::new(app_data_dir))
    }

    /// The token stored in `slot`, `None` when there is none. Blocking: call
    /// from `spawn_blocking` on a multi-threaded runtime.
    pub(crate) fn load(&self, slot: Slot<'_>) -> Result<Option<String>, String> {
        let Some(key) = slot.key() else {
            return Ok(None);
        };
        let stored = match self {
            Self::Memory(slots) => slots
                .lock()
                .map_err(|e| format!("token slots poisoned: {e}"))?
                .get(&key)
                .cloned(),
            Self::System(location) => location.read(&key)?,
        };
        Ok(stored.filter(|token| is_well_formed(token)))
    }

    /// Store `token` in `slot`. Blocking.
    pub(crate) fn save(&self, slot: Slot<'_>, token: &str) -> Result<(), String> {
        let key = slot.key().ok_or("invalid client name")?;
        match self {
            Self::Memory(slots) => {
                slots
                    .lock()
                    .map_err(|e| format!("token slots poisoned: {e}"))?
                    .insert(key, token.to_string());
                Ok(())
            }
            Self::System(location) => location.write(&key, token),
        }
    }

    /// Forget the token in `slot`; nothing stored is not an error. Blocking.
    pub(crate) fn remove(&self, slot: Slot<'_>) -> Result<(), String> {
        let Some(key) = slot.key() else {
            return Ok(());
        };
        match self {
            Self::Memory(slots) => {
                slots
                    .lock()
                    .map_err(|e| format!("token slots poisoned: {e}"))?
                    .remove(&key);
                Ok(())
            }
            Self::System(location) => location.delete(&key),
        }
    }
}

#[cfg(target_os = "macos")]
mod system {
    use super::KEYCHAIN_SERVICE;
    use security_framework::passwords::{
        delete_generic_password, get_generic_password, set_generic_password,
    };
    use std::path::Path;

    /// `errSecItemNotFound`: no item yet.
    const ITEM_NOT_FOUND: i32 = -25300;

    /// The keychain items of one data directory: the account is a digest of
    /// the directory, followed by the slot key.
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

        fn account(&self, key: &str) -> String {
            format!("{}{key}", self.account)
        }

        pub(super) fn read(&self, key: &str) -> Result<Option<String>, String> {
            match get_generic_password(KEYCHAIN_SERVICE, &self.account(key)) {
                Ok(bytes) => Ok(String::from_utf8(bytes).ok()),
                Err(error) if error.code() == ITEM_NOT_FOUND => Ok(None),
                Err(error) => Err(format!("keychain read failed (status {})", error.code())),
            }
        }

        pub(super) fn write(&self, key: &str, token: &str) -> Result<(), String> {
            set_generic_password(KEYCHAIN_SERVICE, &self.account(key), token.as_bytes())
                .map_err(|error| format!("keychain write failed (status {})", error.code()))
        }

        pub(super) fn delete(&self, key: &str) -> Result<(), String> {
            match delete_generic_password(KEYCHAIN_SERVICE, &self.account(key)) {
                Ok(()) => Ok(()),
                Err(error) if error.code() == ITEM_NOT_FOUND => Ok(()),
                Err(error) => Err(format!("keychain delete failed (status {})", error.code())),
            }
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod system {
    use super::TOKEN_FILE;
    use std::path::{Path, PathBuf};

    /// The token files of one data directory: `mcp-token` followed by the
    /// slot key.
    pub(crate) struct Location {
        dir: PathBuf,
    }

    impl Location {
        pub(super) fn new(app_data_dir: &Path) -> Self {
            Self {
                dir: app_data_dir.to_path_buf(),
            }
        }

        fn path(&self, key: &str) -> PathBuf {
            self.dir.join(format!("{TOKEN_FILE}{key}"))
        }

        pub(super) fn read(&self, key: &str) -> Result<Option<String>, String> {
            match std::fs::read_to_string(self.path(key)) {
                Ok(text) => Ok(Some(text.trim().to_string())),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
                Err(error) => Err(format!("token file read failed: {error}")),
            }
        }

        pub(super) fn write(&self, key: &str, token: &str) -> Result<(), String> {
            #[cfg(unix)]
            {
                use std::io::Write as _;
                use std::os::unix::fs::OpenOptionsExt as _;
                let mut file = std::fs::OpenOptions::new()
                    .write(true)
                    .create(true)
                    .truncate(true)
                    .mode(0o600)
                    .open(self.path(key))
                    .map_err(|e| format!("token file open failed: {e}"))?;
                file.write_all(token.as_bytes())
                    .map_err(|e| format!("token file write failed: {e}"))
            }
            #[cfg(not(unix))]
            std::fs::write(self.path(key), token)
                .map_err(|e| format!("token file write failed: {e}"))
        }

        pub(super) fn delete(&self, key: &str) -> Result<(), String> {
            match std::fs::remove_file(self.path(key)) {
                Ok(()) => Ok(()),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(error) => Err(format!("token file delete failed: {error}")),
            }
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

/// The hash the Service keeps of a token: comparing hashes reveals nothing
/// about the token itself, so a lookup needs no constant-time comparison.
pub(crate) fn hash(token: &str) -> String {
    blake3::hash(token.as_bytes()).to_hex().to_string()
}

/// The token of an `Authorization: Bearer <token>` header, when it is one.
pub(crate) fn bearer(header: Option<&[u8]>) -> Option<&str> {
    let value = std::str::from_utf8(header?).ok()?;
    let token = value.strip_prefix("Bearer ")?;
    is_well_formed(token).then_some(token)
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
    fn only_a_well_formed_bearer_header_yields_a_token() {
        let token = "a".repeat(64);
        let good = format!("Bearer {token}");
        assert_eq!(bearer(Some(good.as_bytes())), Some(token.as_str()));
        assert_eq!(bearer(None), None);
        assert_eq!(bearer(Some(b"")), None);
        assert_eq!(bearer(Some(token.as_bytes())), None);
        assert_eq!(bearer(Some(format!("bearer {token}").as_bytes())), None);
        assert_eq!(bearer(Some(format!("{good}x").as_bytes())), None);
        assert_eq!(bearer(Some(&good.as_bytes()[..good.len() - 1])), None);
        assert_ne!(hash(&token), hash(&"b".repeat(64)));
    }

    #[test]
    fn the_memory_store_keeps_one_token_per_slot() {
        let store = TokenStore::new(Path::new("unused"), true);
        let shared = generate().expect("generate");
        let cursor = generate().expect("generate");
        store.save(Slot::Shared, &shared).expect("save");
        store.save(Slot::Client("cursor"), &cursor).expect("save");
        assert_eq!(store.load(Slot::Shared).expect("load"), Some(shared));
        assert_eq!(
            store.load(Slot::Client("cursor")).expect("load"),
            Some(cursor)
        );
        assert_eq!(store.load(Slot::Client("codex")).expect("load"), None);
        store.remove(Slot::Client("cursor")).expect("remove");
        store.remove(Slot::Client("cursor")).expect("remove twice");
        assert_eq!(store.load(Slot::Client("cursor")).expect("load"), None);
    }

    #[test]
    fn a_client_name_never_escapes_its_slot() {
        assert!(valid_client("claude-desktop"));
        assert!(valid_client("hub"));
        assert!(!valid_client(""));
        assert!(!valid_client("../x"));
        assert!(!valid_client("Cursor"));
        assert!(!valid_client(&"a".repeat(41)));
        let store = TokenStore::new(Path::new("unused"), true);
        assert!(store.save(Slot::Client("../x"), &"a".repeat(64)).is_err());
        assert_eq!(store.load(Slot::Client("../x")).expect("load"), None);
    }

    #[test]
    fn a_malformed_stored_token_reads_as_none() {
        let store = TokenStore::new(Path::new("unused"), true);
        store.save(Slot::Shared, "short").expect("save");
        assert_eq!(store.load(Slot::Shared).expect("load"), None);
    }
}
