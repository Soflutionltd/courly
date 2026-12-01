//! Translation of a mail on the device, with Bergamot, the engine of
//! Firefox, run by the helper shipped beside the executable
//! (`bergamot/courly-bergamot.cpp`) on the models the reader downloaded
//! (`translation_models.rs`).
//!
//! Nothing is sent anywhere. Where the helper is missing (a build without
//! it) no translation is offered at all.

use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::sync::{mpsc, oneshot};

use crate::translation_models::{self, Missing, PIVOT};

const HELPER_NAME: &str = "courly-bergamot";

/// A whole mail is translated in well under a second; past this the
/// helper is stuck and the reader gets an error instead of an endless wait.
const HELPER_TIMEOUT: Duration = Duration::from_secs(90);

/// How much of a mail the language is recognized from.
const DETECTION_SAMPLE_CHARS: usize = 2000;

/// Below this, the recognizer is guessing: short or mixed text.
const MINIMUM_CONFIDENCE: f64 = 0.5;

/// A language as the reader sees it: its code and its own name.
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
    /// It could be, once a language is downloaded in the settings.
    NeedsDownload(Language),
    /// Nothing to offer: already in the reader's language, not recognized,
    /// or no model for it.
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

/// The language mails are translated into: the reader's, the first
/// language of the system when models exist for it (a German reader gets
/// German even though the interface has no German), the language of the
/// interface otherwise.
pub(crate) fn target_language() -> String {
    sys_locale::get_locales()
        .next()
        .and_then(|locale| model_language_of(&locale))
        .or_else(|| model_language_of(&rust_i18n::locale()))
        .unwrap_or_else(|| PIVOT.to_owned())
}

/// The model code of a locale such as "de-DE", "zh-Hans-CN" or "zh-TW",
/// or `None` for a language without models.
fn model_language_of(locale: &str) -> Option<String> {
    let lower = locale.to_ascii_lowercase().replace('_', "-");
    let mut parts = lower.split('-');
    let language = parts.next()?;
    let traditional = parts.any(|part| matches!(part, "hant" | "tw" | "hk" | "mo"));
    let code = if language == "zh" && traditional {
        "zh_hant"
    } else {
        language
    };
    translation_models::is_known(code).then(|| code.to_owned())
}

/// The model code of a language recognized by its ISO 639-3 code.
fn model_language_of_iso3(code: &str) -> Option<&'static str> {
    Some(match code {
        "eng" => "en",
        "afr" => "af",
        "arb" => "ar",
        "aze" => "az",
        "bel" => "be",
        "bul" => "bg",
        "ben" => "bn",
        "cat" => "ca",
        "ces" => "cs",
        "dan" => "da",
        "deu" => "de",
        "ell" => "el",
        "spa" => "es",
        "est" => "et",
        "pes" => "fa",
        "fin" => "fi",
        "fra" => "fr",
        "guj" => "gu",
        "heb" => "he",
        "hin" => "hi",
        "hrv" => "hr",
        "hun" => "hu",
        "ind" => "id",
        "ita" => "it",
        "jpn" => "ja",
        "kan" => "kn",
        "lit" => "lt",
        "lav" => "lv",
        "mal" => "ml",
        "mar" => "mr",
        "nob" => "nb",
        "nld" => "nl",
        "pol" => "pl",
        "por" => "pt",
        "ron" => "ro",
        "rus" => "ru",
        "slk" => "sk",
        "slv" => "sl",
        "srp" => "sr",
        "swe" => "sv",
        "tam" => "ta",
        "tel" => "te",
        "tha" => "th",
        "tgl" => "tl",
        "tur" => "tr",
        "ukr" => "uk",
        "urd" => "ur",
        "vie" => "vi",
        "cmn" => "zh",
        _ => return None,
    })
}

/// The language of `text`, when recognized with confidence and released
/// with models.
fn recognize(text: &str) -> Option<String> {
    let sample: String = text.chars().take(DETECTION_SAMPLE_CHARS).collect();
    let info = whatlang::detect(&sample)?;
    if info.confidence() < MINIMUM_CONFIDENCE {
        return None;
    }
    model_language_of_iso3(info.lang().code()).map(str::to_owned)
}

fn language(code: &str) -> Language {
    Language {
        code: code.to_owned(),
        name: translation_models::language_name(code),
    }
}

/// Recognize the language of `text` and say whether it can be translated
/// into the reader's language.
pub(crate) async fn detect(text: String) -> Detection {
    let Some(source) = recognize(&text) else {
        return Detection::Nothing;
    };
    match translation_models::chain(&source, &target_language()) {
        Ok(_) => Detection::Ready(language(&source)),
        Err(Missing::Download(_)) => Detection::NeedsDownload(language(&source)),
        Err(Missing::Unsupported) => Detection::Nothing,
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

/// The languages a text can be translated into from a menu, by their own
/// names: English and every downloaded language.
pub(crate) fn menu_languages() -> Vec<(&'static str, &'static str)> {
    std::iter::once((PIVOT, "English"))
        .chain(
            translation_models::LANGUAGES
                .iter()
                .copied()
                .filter(|(code, _)| translation_models::is_installed(code)),
        )
        .collect()
}

/// The own name of the language `code`, or the code.
pub(crate) fn writing_language_name(code: &str) -> String {
    translation_models::language_name(code)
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
    /// A language must be downloaded in the settings first.
    NeedsDownload,
    /// The translator cannot do it: no model this way, or a failure of its
    /// own.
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
    let source = recognize(&segments.join("\n")).ok_or(WritingTranslationError::UnknownLanguage)?;
    if source == target {
        return Err(WritingTranslationError::AlreadyInTarget);
    }
    match translation_models::chain(&source, &target) {
        Ok(_) => {}
        Err(Missing::Download(_)) => return Err(WritingTranslationError::NeedsDownload),
        Err(Missing::Unsupported) => {
            return Err(WritingTranslationError::Failed(format!(
                "no model from {source} to {target}"
            )));
        }
    }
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
    let chain = translation_models::chain(source, target).map_err(|missing| match missing {
        Missing::Download(languages) => format!("to download first: {}", languages.join(", ")),
        Missing::Unsupported => format!("no model from {source} to {target}"),
    })?;
    ask(&chain, segments).await
}

/// Answers awaited from the helper, by request id.
type Pending = Arc<Mutex<HashMap<u64, oneshot::Sender<Result<Vec<String>, String>>>>>;

/// The helper, started once and kept running: a model stays loaded
/// between translations.
struct Resident {
    /// Requests, written to the helper in order by one task.
    requests: mpsc::UnboundedSender<Vec<u8>>,
    pending: Pending,
    /// False once the helper stopped: the next request starts another.
    alive: Arc<AtomicBool>,
}

static RESIDENT: Mutex<Option<Resident>> = Mutex::new(None);
static NEXT_REQUEST: AtomicU64 = AtomicU64::new(1);

/// The running helper's input and its table of awaited answers, starting
/// it when it is not running.
fn resident() -> Result<(mpsc::UnboundedSender<Vec<u8>>, Pending), String> {
    let mut slot = RESIDENT
        .lock()
        .map_err(|_| "the translator is unusable".to_string())?;
    if let Some(resident) = slot
        .as_ref()
        .filter(|resident| resident.alive.load(Ordering::Acquire))
    {
        return Ok((resident.requests.clone(), Arc::clone(&resident.pending)));
    }
    let resident = start_resident()?;
    let handles = (resident.requests.clone(), Arc::clone(&resident.pending));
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
    let (requests, mut to_write) = mpsc::unbounded_channel::<Vec<u8>>();

    let writer_alive = Arc::clone(&alive);
    tokio::spawn(async move {
        while let Some(request) = to_write.recv().await {
            if stdin.write_all(&request).await.is_err() || stdin.flush().await.is_err() {
                writer_alive.store(false, Ordering::Release);
                break;
            }
        }
    });

    let reader_pending = Arc::clone(&pending);
    let reader_alive = Arc::clone(&alive);
    tokio::spawn(async move {
        let mut answers = BufReader::new(stdout);
        loop {
            match read_answer(&mut answers).await {
                Ok(Some((id, answer))) => {
                    let waiting = reader_pending
                        .lock()
                        .ok()
                        .and_then(|mut pending| pending.remove(&id));
                    if let Some(waiting) = waiting {
                        // The request may have been given up meanwhile.
                        let _ = waiting.send(answer);
                    }
                }
                Ok(None) => break,
                Err(error) => {
                    log::warn!("the translator stopped making sense: {error}");
                    break;
                }
            }
        }
        // The helper stopped: whoever still waits gets an error at once,
        // by the dropped senders.
        reader_alive.store(false, Ordering::Release);
        if let Ok(mut pending) = reader_pending.lock() {
            pending.clear();
        }
        if let Err(error) = child.kill().await {
            log::warn!("the translator could not be stopped: {error}");
        }
    });

    Ok(Resident {
        requests,
        pending,
        alive,
    })
}

/// A string of the helper's framing: its length in bytes on a line, then
/// exactly that many bytes.
fn frame(out: &mut Vec<u8>, text: &str) {
    out.extend_from_slice(format!("{}\n", text.len()).as_bytes());
    out.extend_from_slice(text.as_bytes());
}

fn request_bytes(id: u64, models: &[PathBuf], segments: &[String]) -> Vec<u8> {
    let mut out = format!("translate {id} {} {}\n", models.len(), segments.len()).into_bytes();
    for model in models {
        frame(&mut out, &model.to_string_lossy());
    }
    for segment in segments {
        frame(&mut out, segment);
    }
    out
}

async fn read_string<R: AsyncBufReadExt + Unpin>(reader: &mut R) -> Result<String, String> {
    let mut line = String::new();
    reader
        .read_line(&mut line)
        .await
        .map_err(|error| error.to_string())?;
    let length: usize = line
        .trim()
        .parse()
        .map_err(|_| format!("a string framed wrongly: {line:?}"))?;
    let mut bytes = vec![0; length];
    reader
        .read_exact(&mut bytes)
        .await
        .map_err(|error| error.to_string())?;
    String::from_utf8(bytes).map_err(|_| "text that is not UTF-8".to_string())
}

/// The next answer of the helper and the request it answers, `None` once
/// its output closed.
async fn read_answer<R: AsyncBufReadExt + Unpin>(
    reader: &mut R,
) -> Result<Option<(u64, Result<Vec<String>, String>)>, String> {
    let mut header = String::new();
    let read = reader
        .read_line(&mut header)
        .await
        .map_err(|error| error.to_string())?;
    if read == 0 {
        return Ok(None);
    }
    let unreadable = || format!("an unreadable line: {header:?}");
    let fields: Vec<&str> = header.split_whitespace().collect();
    let id = fields
        .get(1)
        .and_then(|id| id.parse::<u64>().ok())
        .ok_or_else(unreadable)?;
    match fields.first().copied() {
        Some("ok") => {
            let count: usize = fields
                .get(2)
                .and_then(|count| count.parse().ok())
                .ok_or_else(unreadable)?;
            let mut segments = Vec::with_capacity(count);
            for _ in 0..count {
                segments.push(read_string(reader).await?);
            }
            Ok(Some((id, Ok(segments))))
        }
        Some("error") => Ok(Some((id, Err(read_string(reader).await?)))),
        _ => Err(unreadable()),
    }
}

/// Forgets a request whose answer is no longer awaited: the reader left
/// the message before it was translated.
struct ForgetOnDrop {
    id: u64,
    pending: Pending,
}

impl Drop for ForgetOnDrop {
    fn drop(&mut self) {
        if let Ok(mut pending) = self.pending.lock() {
            pending.remove(&self.id);
        }
    }
}

/// Have the resident helper translate `segments` through the models of
/// `chain`.
async fn ask(chain: &[PathBuf], segments: Vec<String>) -> Result<Vec<String>, String> {
    if segments.is_empty() {
        return Ok(Vec::new());
    }
    let (requests, pending) = resident()?;
    let id = NEXT_REQUEST.fetch_add(1, Ordering::Relaxed);
    let (answer_to, answer) = oneshot::channel();
    pending
        .lock()
        .map_err(|_| "the translator is unusable".to_string())?
        .insert(id, answer_to);
    let _forget = ForgetOnDrop {
        id,
        pending: Arc::clone(&pending),
    };
    requests
        .send(request_bytes(id, chain, &segments))
        .map_err(|_| "the translator stopped".to_string())?;
    let translated = tokio::time::timeout(HELPER_TIMEOUT, answer)
        .await
        .map_err(|_| "the translator did not answer in time".to_string())?
        .map_err(|_| "the translator stopped".to_string())??;
    if translated.len() != segments.len() {
        return Err("the translator returned another number of sentences".to_string());
    }
    Ok(translated)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_system_locale_gives_the_language_mails_are_translated_into() {
        assert_eq!(model_language_of("fr-FR").as_deref(), Some("fr"));
        assert_eq!(model_language_of("de_DE").as_deref(), Some("de"));
        assert_eq!(model_language_of("en").as_deref(), Some("en"));
        assert_eq!(model_language_of("zh-Hans-CN").as_deref(), Some("zh"));
        assert_eq!(model_language_of("zh-TW").as_deref(), Some("zh_hant"));
        assert_eq!(model_language_of("pt-BR").as_deref(), Some("pt"));
        // No models for it.
        assert_eq!(model_language_of("ko-KR"), None);
        // A code is not mistaken for the start of a longer one.
        assert_eq!(model_language_of("frr"), None);
    }

    #[test]
    fn the_language_of_a_text_is_recognized() {
        assert_eq!(
            recognize("Thanks for your message and for sending the documents so quickly.")
                .as_deref(),
            Some("en")
        );
        assert_eq!(
            recognize("Merci pour votre message et pour l'envoi des documents si rapidement.")
                .as_deref(),
            Some("fr")
        );
        assert_eq!(recognize("ok"), None);
    }

    #[tokio::test]
    async fn answers_of_the_helper_are_read_by_their_framing() {
        let bytes = b"ok 7 2\n7\nBonjour0\nerror 8\n13\nno model in x".to_vec();
        let mut reader = BufReader::new(&bytes[..]);
        let (id, answer) = read_answer(&mut reader)
            .await
            .expect("a readable answer")
            .expect("an answer");
        assert_eq!(id, 7);
        assert_eq!(answer, Ok(vec!["Bonjour".to_owned(), String::new()]));
        let (id, answer) = read_answer(&mut reader)
            .await
            .expect("a readable answer")
            .expect("an answer");
        assert_eq!(id, 8);
        assert_eq!(answer, Err("no model in x".to_owned()));
        assert_eq!(
            read_answer(&mut reader)
                .await
                .expect("the end of the answers"),
            None
        );
    }

    #[test]
    fn a_request_frames_its_strings_by_length_in_bytes() {
        let bytes = request_bytes(3, &[PathBuf::from("/m/fr-en")], &["Été\nici".to_owned()]);
        assert_eq!(
            String::from_utf8(bytes).expect("a request in UTF-8"),
            "translate 3 1 1\n8\n/m/fr-en9\nÉté\nici"
        );
    }
}
