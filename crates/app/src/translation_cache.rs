//! Translations kept on disk, so that a mail translated once, or in the
//! background as it arrived, shows translated at once on a click.
//!
//! One file per mail and language under `translations/` in the app data
//! directory, named by a hash of the account, the message and the
//! language. Files older than [`KEEP_FOR`] are removed the first time a
//! translation is stored in a run.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};

use tokio::sync::Semaphore;

/// How long a translation is kept: a mail is rarely opened again later.
const KEEP_FOR: Duration = Duration::from_secs(30 * 24 * 60 * 60);

/// How many new mails one look translates at most, newest first: a large
/// first sync should not keep the translator busy for an hour.
const AHEAD_LIMIT: usize = 50;

static PRUNED: AtomicBool = AtomicBool::new(false);

/// One background translation run at a time: a burst of new mail is
/// translated mail after mail, never in parallel with itself.
static AHEAD: Semaphore = Semaphore::const_new(1);

fn directory() -> Option<PathBuf> {
    crate::APP_DATA_DIR
        .get()
        .map(|data_dir| data_dir.join("translations"))
}

fn file_in(directory: &Path, account_id: &str, message_id: &str, target: &str) -> PathBuf {
    let mut key = blake3::Hasher::new();
    for part in [account_id, message_id, target] {
        key.update(part.as_bytes());
        // A separator no id contains, so that ("ab", "c") and ("a", "bc")
        // differ.
        key.update(&[0]);
    }
    directory.join(format!("{}.html", key.finalize().to_hex()))
}

/// The translation of a mail into `target` kept earlier, if any.
pub(crate) async fn load(account_id: String, message_id: String, target: String) -> Option<String> {
    let file = file_in(&directory()?, &account_id, &message_id, &target);
    read_cached(&file).await
}

async fn read_cached(file: &Path) -> Option<String> {
    match tokio::fs::read_to_string(file.with_extension("v2.html")).await {
        Ok(html) => Some(html),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            // Keep earlier translations offline unless the old decoder left
            // byte pieces behind. New translations can legitimately quote code.
            let html = tokio::fs::read_to_string(file).await.ok()?;
            (!html.contains("&lt;0x")).then_some(html)
        }
        Err(_) => None,
    }
}

/// Keep the translation of a mail into `target`.
pub(crate) async fn store(account_id: String, message_id: String, target: String, html: String) {
    let Some(directory) = directory() else {
        return;
    };
    if let Err(error) = tokio::fs::create_dir_all(&directory).await {
        log::warn!("the translations folder could not be made: {error}");
        return;
    }
    if !PRUNED.swap(true, Ordering::AcqRel) {
        prune(&directory).await;
    }
    let file = file_in(&directory, &account_id, &message_id, &target).with_extension("v2.html");
    // Written aside then renamed, so that a reader never sees half a file.
    let partial = file.with_extension("part");
    let written = async {
        tokio::fs::write(&partial, html.as_bytes()).await?;
        tokio::fs::rename(&partial, &file).await
    };
    if let Err(error) = written.await {
        log::warn!("a translation could not be kept: {error}");
    }
}

/// Remove the translations kept longer than [`KEEP_FOR`].
async fn prune(directory: &Path) {
    let Ok(mut entries) = tokio::fs::read_dir(directory).await else {
        return;
    };
    let now = SystemTime::now();
    while let Ok(Some(entry)) = entries.next_entry().await {
        let old = entry
            .metadata()
            .await
            .and_then(|metadata| metadata.modified())
            .ok()
            .and_then(|modified| now.duration_since(modified).ok())
            .is_some_and(|age| age > KEEP_FOR);
        if old && let Err(error) = tokio::fs::remove_file(entry.path()).await {
            log::warn!("an old translation could not be removed: {error}");
        }
    }
}

/// Translate into the reader's language, in the background, the mails
/// just arrived that are written in another language, and keep the
/// translations: a click on one then shows it translated at once.
/// `mails` are `(account id, message id)`.
pub(crate) async fn translate_new_mail(
    body_store: rtsk::body_store::BodyStoreReadState,
    mut mails: Vec<(String, String)>,
) {
    if mails.is_empty() {
        return;
    }
    mails.truncate(AHEAD_LIMIT);
    let Ok(_turn) = AHEAD.acquire().await else {
        return;
    };
    let target = crate::translate::target_language();
    let message_ids = mails.iter().map(|(_, id)| id.clone()).collect();
    let bodies = match body_store.get_batch(message_ids).await {
        Ok(bodies) => bodies,
        Err(error) => {
            log::warn!("new mail could not be read for translation: {error}");
            return;
        }
    };
    for body in bodies {
        let Some(account_id) = mails
            .iter()
            .find(|(_, id)| *id == body.message_id)
            .map(|(account, _)| account.clone())
        else {
            continue;
        };
        let Some(html) = body.body_html else {
            continue;
        };
        translate_one(account_id, body.message_id, html, &target).await;
    }
}

async fn translate_one(account_id: String, message_id: String, html: String, target: &str) {
    use iced::futures::StreamExt;

    if load(account_id.clone(), message_id.clone(), target.to_owned())
        .await
        .is_some()
    {
        return;
    }
    let text = rtsk::translate_html::text_segments(&html).join("\n");
    let crate::translate::Detection::Ready(language) = crate::translate::detect(text).await else {
        return;
    };
    let steps = crate::translate::translate_html_in_steps(
        html,
        language.code,
        crate::translate::Steps::BACKGROUND,
    );
    let mut steps = std::pin::pin!(steps);
    while let Some(step) = steps.next().await {
        match step {
            Ok(step) if step.done => {
                store(account_id, message_id, target.to_owned(), step.html).await;
                return;
            }
            Ok(_) => {}
            Err(error) => {
                log::warn!("a new mail could not be translated ahead: {error}");
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn legacy_byte_pieces_are_retranslated_only_once() {
        let directory = tempfile::tempdir().expect("cache folder");
        let file = file_in(directory.path(), "a", "m", "fr");
        tokio::fs::write(&file, "Hello").await.expect("legacy text");
        assert_eq!(read_cached(&file).await.as_deref(), Some("Hello"));
        let escaped = "&lt;0x40&gt;";
        tokio::fs::write(&file, escaped).await.expect("old output");
        assert!(read_cached(&file).await.is_none());
        tokio::fs::write(file.with_extension("v2.html"), escaped)
            .await
            .expect("literal example");
        assert_eq!(read_cached(&file).await.as_deref(), Some(escaped));
    }

    #[test]
    fn each_mail_and_language_has_its_own_file() {
        let directory = Path::new("translations");
        let french = file_in(directory, "account", "message", "fr");
        assert_eq!(french, file_in(directory, "account", "message", "fr"));
        assert_ne!(french, file_in(directory, "account", "message", "de"));
        assert_ne!(french, file_in(directory, "other", "message", "fr"));
        assert_ne!(
            file_in(directory, "ab", "c", "fr"),
            file_in(directory, "a", "bc", "fr")
        );
    }
}
