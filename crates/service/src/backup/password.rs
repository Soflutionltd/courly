//! The archives' password: generated once, kept in the login keychain on
//! macOS (service `com.soflution.mail.backup`, account derived from the data
//! directory so a development build never shares the installed app's), in a
//! file readable by its owner elsewhere, in memory for tests.
//!
//! Losing it loses every archive, so it is never replaced once created: the
//! settings screen lets the user copy it into a password manager.

use std::path::Path;
use std::sync::Mutex;

/// Long enough for a 186-bit secret, in characters that survive being read
/// aloud or retyped: no `0`/`O`, `1`/`l`/`I`.
const LENGTH: usize = 32;
const ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz23456789";

pub(crate) enum PasswordStore {
    System(system::Location),
    Memory(Mutex<Option<String>>),
}

impl PasswordStore {
    pub(crate) fn new(app_data_dir: &Path, in_memory: bool) -> Self {
        if in_memory {
            return Self::Memory(Mutex::new(None));
        }
        Self::System(system::Location::new(app_data_dir))
    }

    /// The password if there is one. Blocking, like [`Self::get_or_create`].
    pub(crate) fn existing(&self) -> Result<Option<String>, String> {
        match self {
            Self::Memory(slot) => slot
                .lock()
                .map(|slot| slot.clone())
                .map_err(|_| "backup password slot poisoned".to_owned()),
            Self::System(location) => location.read(),
        }
    }

    /// The password, created on the first call. Blocking: call from
    /// `spawn_blocking`.
    pub(crate) fn get_or_create(&self) -> Result<String, String> {
        match self {
            Self::Memory(slot) => {
                let mut slot = slot
                    .lock()
                    .map_err(|_| "backup password slot poisoned".to_owned())?;
                if let Some(password) = slot.as_ref() {
                    return Ok(password.clone());
                }
                let password = generate()?;
                *slot = Some(password.clone());
                Ok(password)
            }
            Self::System(location) => {
                if let Some(password) = location.read()? {
                    return Ok(password);
                }
                let password = generate()?;
                location.write(&password)?;
                Ok(password)
            }
        }
    }
}

fn generate() -> Result<String, String> {
    // Rejection sampling keeps every character equally likely: 57 does not
    // divide 256, so bytes past the last whole multiple are drawn again.
    let limit = u8::try_from(256 - 256 % ALPHABET.len()).unwrap_or(u8::MAX);
    let mut password = String::with_capacity(LENGTH);
    let mut buffer = [0u8; 64];
    while password.len() < LENGTH {
        getrandom::fill(&mut buffer)
            .map_err(|error| format!("system random generator failed: {error}"))?;
        for byte in buffer {
            if password.len() == LENGTH {
                break;
            }
            if byte < limit {
                password.push(char::from(ALPHABET[usize::from(byte) % ALPHABET.len()]));
            }
        }
    }
    Ok(password)
}

#[cfg(target_os = "macos")]
mod system {
    use security_framework::passwords::{get_generic_password, set_generic_password};
    use std::path::Path;

    const KEYCHAIN_SERVICE: &str = "com.soflution.mail.backup";
    /// `errSecItemNotFound`: no item yet.
    const ITEM_NOT_FOUND: i32 = -25300;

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

        pub(super) fn write(&self, password: &str) -> Result<(), String> {
            set_generic_password(KEYCHAIN_SERVICE, &self.account, password.as_bytes())
                .map_err(|error| format!("keychain write failed (status {})", error.code()))
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod system {
    use std::path::{Path, PathBuf};

    const FILE: &str = "backup-password";

    pub(crate) struct Location {
        path: PathBuf,
    }

    impl Location {
        pub(super) fn new(app_data_dir: &Path) -> Self {
            Self {
                path: app_data_dir.join(FILE),
            }
        }

        pub(super) fn read(&self) -> Result<Option<String>, String> {
            match std::fs::read_to_string(&self.path) {
                Ok(text) => Ok(Some(text.trim().to_string())),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
                Err(error) => Err(format!("backup password read failed: {error}")),
            }
        }

        pub(super) fn write(&self, password: &str) -> Result<(), String> {
            #[cfg(unix)]
            {
                use std::io::Write as _;
                use std::os::unix::fs::OpenOptionsExt as _;
                let mut file = std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(0o600)
                    .open(&self.path)
                    .map_err(|e| format!("backup password open failed: {e}"))?;
                file.write_all(password.as_bytes())
                    .map_err(|e| format!("backup password write failed: {e}"))
            }
            #[cfg(not(unix))]
            std::fs::write(&self.path, password)
                .map_err(|e| format!("backup password write failed: {e}"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_password_is_long_unambiguous_and_kept() {
        let store = PasswordStore::new(Path::new("unused"), true);
        assert_eq!(store.existing().expect("none yet"), None);
        let first = store.get_or_create().expect("create");
        assert_eq!(first.len(), LENGTH);
        assert!(first.bytes().all(|byte| ALPHABET.contains(&byte)));
        assert_eq!(store.get_or_create().expect("read"), first);
        assert_ne!(generate().expect("generate"), first);
    }
}
