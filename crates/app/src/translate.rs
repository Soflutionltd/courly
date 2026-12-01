//! Translation of a mail on the device, through the helper shipped beside
//! the executable (`macos/courly-translate.swift`).
//!
//! The helper wraps the translation engine of the system: nothing is sent
//! anywhere. Where it is missing (another platform, a build without it)
//! no translation is offered at all.

use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::Deserialize;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::{mpsc, oneshot};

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

/// The language mails are translated into: the reader's, the first
/// language of the system when the translator offers it (a German reader
/// gets German even though the interface has no German), the language of
/// the interface otherwise.
pub(crate) fn target_language() -> String {
    sys_locale::get_locales()
        .next()
        .and_then(|locale| writing_language_of(&locale))
        .unwrap_or_else(interface_language)
}

/// The language of the interface, which names languages to the reader.
fn interface_language() -> String {
    rust_i18n::locale().to_string()
}

/// The code [`WRITING_LANGUAGES`] lists for a system locale such as
/// "de-DE" or "zh-Hans-CN", or `None` for a language it does not list.
fn writing_language_of(locale: &str) -> Option<String> {
    let lower = locale.to_ascii_lowercase().replace('_', "-");
    WRITING_LANGUAGES
        .iter()
        .map(|(code, _)| *code)
        .find(|code| {
            let code = code.to_ascii_lowercase();
            lower == code || lower.starts_with(&format!("{code}-"))
        })
        .map(str::to_owned)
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
    let request = serde_json::json!({
        "op": "detect",
        "text": sample,
        "target": target_language(),
        "ui": interface_language(),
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
/// language, its markup untouched, in one request.
pub(crate) async fn translate_html(html: String, source: String) -> Result<String, String> {
    translate_html_into(&html, &source, &target_language()).await
}

/// How a mail is cut into successive requests to the translator.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Steps {
    /// Sentences in the first request.
    pub first: usize,
    /// How much larger each request is than the one before.
    pub growth: usize,
}

impl Steps {
    /// For a mail translated in the background: small requests all along,
    /// so that a translation the reader asks for never waits long behind.
    pub(crate) const BACKGROUND: Self = Self {
        first: 4,
        growth: 1,
    };
}

/// `html` translated from `source` into the reader's language one step at
/// a time, its markup untouched. Each item is the mail with the sentences
/// translated so far, the rest still in the original, and says whether it
/// is the whole of it.
pub(crate) fn translate_html_in_steps(
    html: String,
    source: String,
    steps: Steps,
) -> impl iced::futures::Stream<Item = Result<TranslationStep, String>> + Send + 'static {
    let originals = rtsk::translate_html::text_segments(&html);
    let progress = Progress {
        target: target_language(),
        translated: originals.clone(),
        html,
        source,
        originals,
        next: 0,
        size: steps.first.max(1),
        growth: steps.growth.max(1),
    };
    iced::futures::stream::unfold(Some(progress), |progress| async move {
        let mut progress = progress?;
        match progress.advance().await {
            Ok(step) => {
                let rest = (!step.done).then_some(progress);
                Some((Ok(step), rest))
            }
            Err(error) => Some((Err(error), None)),
        }
    })
}

/// The mail with the sentences translated so far.
#[derive(Debug, Clone)]
pub(crate) struct TranslationStep {
    pub html: String,
    /// Every sentence is translated.
    pub done: bool,
}

struct Progress {
    html: String,
    source: String,
    target: String,
    originals: Vec<String>,
    /// The originals, replaced by their translations as they come.
    translated: Vec<String>,
    /// The first sentence not translated yet.
    next: usize,
    /// Sentences in the next request.
    size: usize,
    growth: usize,
}

impl Progress {
    async fn advance(&mut self) -> Result<TranslationStep, String> {
        if self.originals.is_empty() {
            return Err("the mail has no text to translate".to_string());
        }
        let end = (self.next + self.size).min(self.originals.len());
        let batch = self.originals[self.next..end].to_vec();
        let translated = translate_segments(&self.source, &self.target, batch).await?;
        if translated.len() != end - self.next {
            return Err("the translator returned another number of sentences".to_string());
        }
        self.translated.splice(self.next..end, translated);
        self.next = end;
        self.size = self.size.saturating_mul(self.growth);
        let html = rtsk::translate_html::with_translated_text(&self.html, &self.translated)
            .ok_or_else(|| "the translation does not match the mail".to_string())?;
        Ok(TranslationStep {
            html,
            done: self.next == self.originals.len(),
        })
    }
}

/// The languages a message being written can be translated into, by their
/// own names, so that each reads right whatever the interface language:
/// the ones the on-device translator of macOS offers.
pub(crate) const WRITING_LANGUAGES: [(&str, &str); 19] = [
    ("en", "English"),
    ("fr", "Français"),
    ("de", "Deutsch"),
    ("es", "Español"),
    ("it", "Italiano"),
    ("pt", "Português"),
    ("nl", "Nederlands"),
    ("pl", "Polski"),
    ("ru", "Русский"),
    ("uk", "Українська"),
    ("tr", "Türkçe"),
    ("ar", "العربية"),
    ("hi", "हिन्दी"),
    ("id", "Bahasa Indonesia"),
    ("th", "ไทย"),
    ("vi", "Tiếng Việt"),
    ("zh-Hans", "中文"),
    ("ja", "日本語"),
    ("ko", "한국어"),
];

/// The name [`WRITING_LANGUAGES`] gives the language `code`, or the code.
pub(crate) fn writing_language_name(code: &str) -> String {
    WRITING_LANGUAGES
        .iter()
        .find(|(known, _)| *known == code)
        .map_or_else(|| code.to_owned(), |(_, name)| (*name).to_owned())
}

/// Why the text being written was not translated.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WritingTranslationError {
    /// There is no text to translate.
    Empty,
    /// The text is already in the language asked for.
    AlreadyInTarget,
    /// The language of the text was not recognized.
    UnknownLanguage,
    /// The pair needs a language downloaded in the system settings.
    NeedsDownload,
    /// The translator cannot do it: unsupported pair or system, or a
    /// failure of its own.
    Failed(String),
}

/// `html` translated into `target` from the language it is recognized in,
/// its markup untouched: the text being written, or a mail translated into
/// a language the reader chose.
pub(crate) async fn translate_into(
    html: String,
    target: String,
) -> Result<String, WritingTranslationError> {
    let segments = rtsk::translate_html::text_segments(&html);
    if segments.iter().all(|segment| segment.trim().is_empty()) {
        return Err(WritingTranslationError::Empty);
    }
    let sample: String = segments
        .join("\n")
        .chars()
        .take(DETECTION_SAMPLE_CHARS)
        .collect();
    let ui = interface_language();
    let request = serde_json::json!({
        "op": "detect",
        "text": sample,
        "target": target,
        "ui": ui,
    });
    let answer = ask::<DetectAnswer>(&request)
        .await
        .map_err(WritingTranslationError::Failed)?;
    let source = match (answer.status.as_str(), answer.source) {
        ("installed", Some(source)) => source,
        ("same", _) => return Err(WritingTranslationError::AlreadyInTarget),
        ("supported", _) => return Err(WritingTranslationError::NeedsDownload),
        ("unknown", _) | (_, None) => return Err(WritingTranslationError::UnknownLanguage),
        (status, Some(_)) => {
            return Err(WritingTranslationError::Failed(format!(
                "the translator cannot translate this text ({status})"
            )));
        }
    };
    translate_html_into(&html, &source, &target)
        .await
        .map_err(WritingTranslationError::Failed)
}

/// `html` with its text translated from `source` into `target`, its markup
/// untouched.
async fn translate_html_into(html: &str, source: &str, target: &str) -> Result<String, String> {
    let segments = rtsk::translate_html::text_segments(html);
    if segments.is_empty() {
        return Err("the mail has no text to translate".to_string());
    }
    let translated = translate_segments(source, target, segments).await?;
    rtsk::translate_html::with_translated_text(html, &translated)
        .ok_or_else(|| "the translation does not match the mail".to_string())
}

/// `segments` translated from `source` into `target`, in the same order.
async fn translate_segments(
    source: &str,
    target: &str,
    segments: Vec<String>,
) -> Result<Vec<String>, String> {
    let request = serde_json::json!({
        "op": "translate",
        "source": source,
        "target": target,
        "segments": segments,
    });
    let answer = ask::<TranslateAnswer>(&request).await?;
    if let Some(error) = answer.error {
        return Err(error);
    }
    answer
        .segments
        .ok_or_else(|| "the translator returned no text".to_string())
}

/// Answers awaited from the helper, by request id.
type Pending = Arc<Mutex<HashMap<u64, oneshot::Sender<Vec<u8>>>>>;

/// The helper, started once and kept running: each language pair's model
/// stays loaded between translations, which saves about a second each time.
struct Resident {
    /// Request lines, written to the helper in order by one task.
    lines: mpsc::UnboundedSender<String>,
    pending: Pending,
    /// False once the helper stopped: the next request starts another.
    alive: Arc<AtomicBool>,
}

static RESIDENT: Mutex<Option<Resident>> = Mutex::new(None);
static NEXT_REQUEST: AtomicU64 = AtomicU64::new(1);

/// The running helper's input and its table of awaited answers, starting
/// it when it is not running.
fn resident() -> Result<(mpsc::UnboundedSender<String>, Pending), String> {
    let mut slot = RESIDENT
        .lock()
        .map_err(|_| "the translator is unusable".to_string())?;
    if let Some(resident) = slot
        .as_ref()
        .filter(|resident| resident.alive.load(Ordering::Acquire))
    {
        return Ok((resident.lines.clone(), Arc::clone(&resident.pending)));
    }
    let resident = start_resident()?;
    let handles = (resident.lines.clone(), Arc::clone(&resident.pending));
    *slot = Some(resident);
    Ok(handles)
}

fn start_resident() -> Result<Resident, String> {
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
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| "the translator has no output".to_string())?;
    let pending: Pending = Arc::default();
    let alive = Arc::new(AtomicBool::new(true));
    let (lines, mut to_write) = mpsc::unbounded_channel::<String>();

    let writer_alive = Arc::clone(&alive);
    tokio::spawn(async move {
        while let Some(line) = to_write.recv().await {
            if stdin.write_all(line.as_bytes()).await.is_err() || stdin.flush().await.is_err() {
                writer_alive.store(false, Ordering::Release);
                break;
            }
        }
    });

    let reader_pending = Arc::clone(&pending);
    let reader_alive = Arc::clone(&alive);
    tokio::spawn(async move {
        let mut answers = BufReader::new(stdout).lines();
        while let Ok(Some(line)) = answers.next_line().await {
            let Some(id) = serde_json::from_str::<AnswerId>(&line)
                .ok()
                .and_then(|answer| u64::try_from(answer.id).ok())
            else {
                log::warn!("the translator answered a line with no request");
                continue;
            };
            let waiting = reader_pending
                .lock()
                .ok()
                .and_then(|mut pending| pending.remove(&id));
            if let Some(waiting) = waiting {
                // The request may have been given up meanwhile.
                let _ = waiting.send(line.into_bytes());
            }
        }
        // The helper stopped: whoever still waits gets an error at once,
        // by the dropped senders.
        reader_alive.store(false, Ordering::Release);
        if let Ok(mut pending) = reader_pending.lock() {
            pending.clear();
        }
        if let Err(error) = child.wait().await {
            log::warn!("the translator could not be waited for: {error}");
        }
    });

    Ok(Resident {
        lines,
        pending,
        alive,
    })
}

#[derive(Deserialize)]
struct AnswerId {
    id: i64,
}

/// Tells the helper to drop a request whose answer is no longer awaited:
/// the reader left the message before it was translated.
struct CancelOnDrop {
    id: u64,
    lines: mpsc::UnboundedSender<String>,
    pending: Pending,
    answered: bool,
}

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        if self.answered {
            return;
        }
        if let Ok(mut pending) = self.pending.lock() {
            pending.remove(&self.id);
        }
        let cancel =
            serde_json::json!({ "id": 0, "op": "cancel", "target": "", "cancels": self.id });
        // A helper already gone has nothing to cancel.
        let _ = self.lines.send(format!("{cancel}\n"));
    }
}

/// Send one request to the resident helper and parse its answer.
async fn ask<T: for<'de> Deserialize<'de>>(request: &serde_json::Value) -> Result<T, String> {
    let (lines, pending) = resident()?;
    let id = NEXT_REQUEST.fetch_add(1, Ordering::Relaxed);
    let mut request = request.clone();
    request["id"] = serde_json::Value::from(id);
    let (answer_to, answer) = oneshot::channel();
    pending
        .lock()
        .map_err(|_| "the translator is unusable".to_string())?
        .insert(id, answer_to);
    let mut guard = CancelOnDrop {
        id,
        lines: lines.clone(),
        pending,
        answered: false,
    };
    lines
        .send(format!("{request}\n"))
        .map_err(|_| "the translator stopped".to_string())?;
    let line = tokio::time::timeout(HELPER_TIMEOUT, answer)
        .await
        .map_err(|_| "the translator did not answer in time".to_string())?
        .map_err(|_| "the translator stopped".to_string())?;
    guard.answered = true;
    serde_json::from_slice(&line)
        .map_err(|error| format!("the translator answered something unreadable: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_system_locale_gives_the_language_mails_are_translated_into() {
        assert_eq!(writing_language_of("fr-FR").as_deref(), Some("fr"));
        assert_eq!(writing_language_of("de_DE").as_deref(), Some("de"));
        assert_eq!(writing_language_of("en").as_deref(), Some("en"));
        assert_eq!(
            writing_language_of("zh-Hans-CN").as_deref(),
            Some("zh-Hans")
        );
        assert_eq!(writing_language_of("pt-BR").as_deref(), Some("pt"));
        // Not offered by the translator: the interface language is used.
        assert_eq!(writing_language_of("eu-ES"), None);
        // A code is not mistaken for the start of a longer one.
        assert_eq!(writing_language_of("frr"), None);
    }
}
