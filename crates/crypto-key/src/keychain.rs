//! The service holds the profile lock while replacing the old key file.
//! A crash before publication leaves the old key usable, never a partial key.
use super::{
    KEY_FILE_NAME, LoadError, SecretKey, adopt_legacy_key, decode, is_first_install, open_and_read,
};
use security_framework::passwords::{get_generic_password, set_generic_password};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use zeroize::Zeroizing;

const SERVICE: &str = "com.soflution.mail.credentials";
pub(super) const PREFIX: &str = "mac-keychain:v1:";

fn failure(path: &Path, message: impl Into<Box<dyn std::error::Error + Send + Sync>>) -> LoadError {
    LoadError::Io {
        path: path.into(),
        error: std::io::Error::other(message),
    }
}

pub(super) fn read(slot: &str, path: &Path) -> Result<SecretKey, LoadError> {
    if slot.len() != 32 || !slot.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(failure(path, "invalid keychain reference"));
    }
    let bytes = Zeroizing::new(
        get_generic_password(SERVICE, slot)
            .map_err(|e| failure(path, format!("keychain read failed ({})", e.code())))?,
    );
    let key: [u8; 32] = bytes
        .as_slice()
        .try_into()
        .map_err(|_| failure(path, "invalid keychain key length"))?;
    if key == [0; 32] {
        return Err(LoadError::AllZero { path: path.into() });
    }
    Ok(SecretKey::from_bytes(key))
}

/// Promote the original key without re-keying any ciphertext. Fresh profiles
/// only ever persist an opaque random reference in their data directory.
pub fn load_or_migrate(dir: &Path) -> Result<SecretKey, LoadError> {
    migrate(
        dir,
        |slot, key| {
            set_generic_password(SERVICE, slot, key).map_err(|e| {
                failure(
                    &dir.join(KEY_FILE_NAME),
                    format!("keychain write failed ({})", e.code()),
                )
            })
        },
        read,
    )
}

fn migrate(
    dir: &Path,
    put: impl FnOnce(&str, &[u8; 32]) -> Result<(), LoadError>,
    get: impl FnOnce(&str, &Path) -> Result<SecretKey, LoadError>,
) -> Result<SecretKey, LoadError> {
    let path = dir.join(KEY_FILE_NAME);
    adopt_legacy_key(dir, &path)?;
    let io = |e: std::io::Error| failure(&path, e);
    let fresh = !path.try_exists().map_err(io)?;
    let key = if fresh {
        if !is_first_install(dir) {
            return Err(LoadError::NotFound);
        }
        let mut key = SecretKey::from_bytes([0; 32]);
        getrandom::fill(&mut key.bytes).map_err(|e| failure(&path, e))?;
        key
    } else {
        let contents = Zeroizing::new(open_and_read(&path)?);
        if let Some(slot) = contents.strip_prefix(PREFIX) {
            return get(slot, &path);
        }
        decode(&contents, path.clone())?
    };
    let mut random = [0u8; 16];
    getrandom::fill(&mut random).map_err(|e| failure(&path, e))?;
    let slot = format!("{:032x}", u128::from_be_bytes(random));
    put(&slot, key.expose())?;
    if get(&slot, &path)?.expose() != key.expose() {
        return Err(failure(&path, "keychain verification failed"));
    }
    let staging = dir.join(format!("{KEY_FILE_NAME}.{slot}"));
    let mut file = std::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&staging)
        .map_err(io)?;
    let publish = (|| {
        write!(file, "{PREFIX}{slot}")?;
        file.sync_all()?;
        if fresh {
            std::fs::hard_link(&staging, &path)
        } else {
            std::fs::rename(&staging, &path)
        }
    })();
    if fresh || publish.is_err() {
        let _ = std::fs::remove_file(staging);
    }
    publish.map_err(io)?;
    Ok(key)
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::{Engine, engine::general_purpose::STANDARD};
    use std::cell::RefCell;

    #[test]
    fn refuses_to_publish_until_the_key_is_verified() {
        let dir = super::super::tests::temp_dir("keychain").expect("profile");
        let path = dir.join(KEY_FILE_NAME);
        let encoded = STANDARD.encode([32; 32]);
        std::fs::write(&path, &encoded).expect("fixture");
        assert!(
            migrate(
                &dir,
                |_, _| Ok(()),
                |_, _| Ok(SecretKey::from_bytes([1; 32]))
            )
            .is_err()
        );
        assert_eq!(std::fs::read_to_string(&path).expect("original"), encoded);
        let saved = RefCell::new(None);
        let get = |slot: &str, _: &Path| {
            let record = saved.borrow();
            let (name, bytes): &(String, [u8; 32]) = record.as_ref().expect("item");
            assert_eq!(slot, name);
            Ok(SecretKey::from_bytes(*bytes))
        };
        let key = migrate(
            &dir,
            |slot, key| {
                saved.replace(Some((slot.to_owned(), *key)));
                Ok(())
            },
            get,
        )
        .expect("promote");
        assert_eq!(key.expose(), &[32; 32]);
        assert!(
            std::fs::read_to_string(&path)
                .expect("reference")
                .starts_with(PREFIX)
        );
        assert!(
            migrate(
                &dir,
                |_, _| panic!("replaced key"),
                |_, p| Err(failure(p, "locked"))
            )
            .is_err()
        );
        let again = migrate(&dir, |_, _| panic!("rewrote key"), get).expect("reload");
        assert_eq!(again.expose(), key.expose());
        std::fs::remove_dir_all(dir).expect("clean profile");
    }
}
