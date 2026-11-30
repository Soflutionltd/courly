//! Translation of a mail on the device, through the helper shipped beside
//! the executable (`macos/courly-translate.swift`).
//!
//! The helper wraps the translation engine of the system: nothing is sent
//! anywhere. Where it is missing (another platform, a build without it)
//! no translation is offered at all.

use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

use serde::Deserialize;
use tokio::io::AsyncWriteExt;

const HELPER_NAME: &str = "courly-translate";

/// A whole mail is translated in a few seconds; past this the helper is
/// stuck and the reader gets an error instead of an endless wait.
const HELPER_TIMEOUT: Duration = Duration::from_secs(90);

/// How much of a mail the language is recognized from.
const DETECTION_SAMPLE_CHARS: usize = 2000;

/// A language as the reader sees it: its code and its name in the
/// interface language ("en", "anglais").
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Language {
    pub code: String,
    pub name: String,
}

/// What can be done about the language a mail is written in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Detection {
    /// It can be translated right away.
    Ready(Language),
    /// It could be, once the reader has downloaded the language in the
    /// system settings.
    NeedsDownload(Language),
    /// Nothing to offer: already in the reader's language, not recognized,
    /// not supported, or no translator on this machine.
    Nothing,
}

/// The helper, when this build ships one.
fn helper_path() -> Option<PathBuf> {
    let path = std::env::current_exe().ok()?.parent()?.join(HELPER_NAME);
    path.is_file().then_some(path)
}

/// Whether mails can be translated on this machine at all.
pub(crate) fn is_available() -> bool {
    helper_path().is_some()
}

/// Open the system settings page where translation languages are
/// downloaded (Language & Region, then Translation Languages).
pub(crate) fn open_language_settings() {
    #[cfg(target_os = "macos")]
    if let Err(error) = std::process::Command::new("open")
        .arg("x-apple.systempreferences:com.apple.Localization-Settings.extension")
        .spawn()
    {
        log::warn!("the language settings could not be opened: {error}");
    }
}

/// The language mails are translated into: the one of the interface.
pub(crate) fn target_language() -> String {
    rust_i18n::locale().to_string()
}

#[derive(Deserialize)]
struct DetectAnswer {
    status: String,
    source: Option<String>,
    source_name: Option<String>,
}

#[derive(Deserialize)]
struct TranslateAnswer {
    segments: Option<Vec<String>>,
    error: Option<String>,
}

/// Recognize the language of `text` and say whether it can be translated
/// into the reader's language.
pub(crate) async fn detect(text: String) -> Detection {
    let sample: String = text.chars().take(DETECTION_SAMPLE_CHARS).collect();
    let target = target_language();
    let request = serde_json::json!({
        "op": "detect",
        "text": sample,
        "target": target,
        "ui": target,
    });
    let answer = match ask::<DetectAnswer>(&request).await {
        Ok(answer) => answer,
        Err(error) => {
            log::warn!("mail language could not be recognized: {error}");
            return Detection::Nothing;
        }
    };
    let Some(code) = answer.source else {
        return Detection::Nothing;
    };
    let language = Language {
        name: answer.source_name.unwrap_or_else(|| code.clone()),
        code,
    };
    match answer.status.as_str() {
        "installed" => Detection::Ready(language),
        "supported" => Detection::NeedsDownload(language),
        _ => Detection::Nothing,
    }
}

/// `html` with its text translated from `source` into the reader's
/// language, its markup untouched.
pub(crate) async fn translate_html(html: String, source: String) -> Result<String, String> {
    let segments = rtsk::translate_html::text_segments(&html);
    if segments.is_empty() {
        return Err("the mail has no text to translate".to_string());
    }
    let request = serde_json::json!({
        "op": "translate",
        "source": source,
        "target": target_language(),
        "segments": segments,
    });
    let answer = ask::<TranslateAnswer>(&request).await?;
    if let Some(error) = answer.error {
        return Err(error);
    }
    let translated = answer
        .segments
        .ok_or_else(|| "the translator returned no text".to_string())?;
    rtsk::translate_html::with_translated_text(&html, &translated)
        .ok_or_else(|| "the translation does not match the mail".to_string())
}

/// Run the helper on one request and parse its answer.
async fn ask<T: for<'de> Deserialize<'de>>(request: &serde_json::Value) -> Result<T, String> {
    let helper = helper_path().ok_or_else(|| "no translator on this machine".to_string())?;
    let mut child = tokio::process::Command::new(helper)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|error| format!("the translator did not start: {error}"))?;
    let mut stdin = child
        .stdin
        .take()
        .ok_or_else(|| "the translator has no input".to_string())?;
    let body = serde_json::to_vec(request).map_err(|error| error.to_string())?;
    stdin
        .write_all(&body)
        .await
        .map_err(|error| format!("the translator did not take the request: {error}"))?;
    // Closing the input is what tells the helper the request is complete.
    drop(stdin);
    let output = tokio::time::timeout(HELPER_TIMEOUT, child.wait_with_output())
        .await
        .map_err(|_| "the translator did not answer in time".to_string())?
        .map_err(|error| format!("the translator stopped: {error}"))?;
    serde_json::from_slice(&output.stdout)
        .map_err(|error| format!("the translator answered something unreadable: {error}"))
}
