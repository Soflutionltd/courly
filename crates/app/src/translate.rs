//! Translation of a mail on the device, with Lingojet, our Rust
//! translation engine (MPL 2.0), on the models the reader downloaded
//! (`translation_models.rs`).
//!
//! Nothing is sent anywhere. The sentences of a mail are translated
//! together, spread over the cores of the machine.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError, mpsc};

use lingojet::engine::Engine;
use lingojet::segment::{CONTEXT_WINDOW, IcuSegmenter, Segmenter, Span, reassemble};

use crate::translation_models::{self, Missing, PIVOT};

/// Models kept loaded at once: a language both ways, and a pivot.
const LOADED_MODELS: usize = 4;

/// Cores a translation is spread over. Past the performance cores of a
/// current Mac, more threads only wait on each other.
const MAX_THREADS: usize = 8;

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
        // A way not downloaded yet is fetched when the reader asks.
        Ok(_) | Err(Missing::Fetch(_)) => Detection::Ready(language(&source)),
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

/// Whether translating `html` into `target` first downloads a model: the
/// first time the reader translates what they write into a language,
/// downloaded until then only to read it.
pub(crate) fn writing_needs_download(html: &str, target: &str) -> bool {
    let segments = rtsk::translate_html::text_segments(html);
    recognize(&segments.join("\n")).is_some_and(|source| {
        matches!(
            translation_models::chain(&source, target),
            Err(Missing::Fetch(_))
        )
    })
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
        Ok(_) | Err(Missing::Fetch(_)) => {}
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

/// The text being written, translated: the new document, and each piece
/// of text the translator wrote paired with the one it came from, so the
/// original can be put back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WritingTranslation {
    pub html: String,
    /// `(translation, original)`, one per piece translated this time.
    pub pairs: Vec<(String, String)>,
}

/// `html`, the text being written, with the pieces not yet translated put
/// into `target`: the pieces in `already` are the translator's own and stay
/// as they are, so a paragraph written after a translation is the only
/// one translated on the next click.
pub(crate) async fn translate_writing(
    html: String,
    target: String,
    already: std::collections::HashSet<String>,
) -> Result<WritingTranslation, WritingTranslationError> {
    let segments = rtsk::translate_html::text_segments(&html);
    let fresh: Vec<usize> = segments
        .iter()
        .enumerate()
        .filter(|(_, segment)| !segment.trim().is_empty() && !already.contains(*segment))
        .map(|(index, _)| index)
        .collect();
    if fresh.is_empty() {
        return Err(if already.is_empty() {
            WritingTranslationError::Empty
        } else {
            WritingTranslationError::AlreadyInTarget
        });
    }
    let originals: Vec<String> = fresh.iter().map(|&index| segments[index].clone()).collect();
    let source =
        recognize(&originals.join("\n")).ok_or(WritingTranslationError::UnknownLanguage)?;
    if source == target {
        return Err(WritingTranslationError::AlreadyInTarget);
    }
    match translation_models::chain(&source, &target) {
        Ok(_) | Err(Missing::Fetch(_)) => {}
        Err(Missing::Download(_)) => return Err(WritingTranslationError::NeedsDownload),
        Err(Missing::Unsupported) => {
            return Err(WritingTranslationError::Failed(format!(
                "no model from {source} to {target}"
            )));
        }
    }
    let translated = translate_segments(&source, &target, originals.clone())
        .await
        .map_err(WritingTranslationError::Failed)?;
    if translated.len() != originals.len() {
        return Err(WritingTranslationError::Failed(
            "the translation does not match the text".to_string(),
        ));
    }
    let mut pieces = segments;
    for (&index, translation) in fresh.iter().zip(&translated) {
        pieces[index].clone_from(translation);
    }
    let html = rtsk::translate_html::with_translated_text(&html, &pieces).ok_or_else(|| {
        WritingTranslationError::Failed("the translation does not match the text".to_string())
    })?;
    Ok(WritingTranslation {
        html,
        pairs: translated.into_iter().zip(originals).collect(),
    })
}

/// `html` with each piece of text the translator wrote put back as it was
/// written, by `originals` (translation to original). Pieces typed or
/// changed since stay as they are. `None` when the document cannot be
/// rewritten.
pub(crate) fn restore_originals(
    html: &str,
    originals: &std::collections::HashMap<String, String>,
) -> Option<String> {
    let pieces: Vec<String> = rtsk::translate_html::text_segments(html)
        .into_iter()
        .map(|piece| originals.get(&piece).cloned().unwrap_or(piece))
        .collect();
    rtsk::translate_html::with_translated_text(html, &pieces)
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
    let chain = match translation_models::chain(source, target) {
        // The languages are downloaded, not yet these ways: the first
        // translation of what the reader writes, most often.
        Err(Missing::Fetch(ways)) => {
            translation_models::fetch_ways(ways).await?;
            translation_models::chain(source, target)
        }
        chain => chain,
    }
    .map_err(|missing| match missing {
        Missing::Download(languages) => format!("to download first: {}", languages.join(", ")),
        Missing::Fetch(ways) => format!("still missing after download: {ways:?}"),
        Missing::Unsupported => format!("no model from {source} to {target}"),
    })?;
    ask(&chain, segments).await
}

/// A translation asked of the translator thread.
struct Job {
    chain: Vec<PathBuf>,
    segments: Vec<String>,
    reply: tokio::sync::oneshot::Sender<Result<Vec<String>, String>>,
}

/// The translator thread, started on the first translation. It owns the
/// loaded models (an engine cannot be shared between threads) and
/// translates one request at a time: each already spreads over the cores,
/// and two at once would only slow each other.
static TRANSLATOR: Mutex<Option<mpsc::Sender<Job>>> = Mutex::new(None);

/// Stop the background translator thread so loaded models are dropped and
/// their RAM returned to the allocator. The next translation restarts it
/// transparently. Returns `true` if a translator thread was running.
pub fn unload_engines() -> bool {
    TRANSLATOR
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take()
        .is_some()
}

fn translator() -> Result<mpsc::Sender<Job>, String> {
    let mut slot = TRANSLATOR.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(jobs) = slot.as_ref() {
        return Ok(jobs.clone());
    }
    let (jobs, inbox) = mpsc::channel::<Job>();
    std::thread::Builder::new()
        .name("translator".to_owned())
        .spawn(move || serve(&inbox))
        .map_err(|error| format!("the translator did not start: {error}"))?;
    *slot = Some(jobs.clone());
    Ok(jobs)
}

/// The translator thread: requests in order, models kept loaded.
fn serve(inbox: &mpsc::Receiver<Job>) {
    translation_models::remove_shortlists();
    let mut engines: Vec<(PathBuf, Engine)> = Vec::new();
    for job in inbox {
        // Given up meanwhile: the reader left the message.
        if job.reply.is_closed() {
            continue;
        }
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            run_chain(&mut engines, &job.chain, job.segments)
        }))
        .unwrap_or_else(|_| {
            // An engine that failed halfway is not trusted again.
            engines.clear();
            Err("the translator failed on this text".to_string())
        });
        let _ = job.reply.send(result);
    }
}

/// The files of the model in `folder`, as its `config.yml` lists them:
/// the model, then the source and target vocabularies.
fn model_files(folder: &Path) -> Result<[PathBuf; 3], String> {
    let config = std::fs::read_to_string(folder.join("config.yml"))
        .map_err(|error| format!("no model in {}: {error}", folder.display()))?;
    let mut section = "";
    let mut model = None;
    let mut vocabs = Vec::new();
    for line in config.lines() {
        if let Some(item) = line.trim_start().strip_prefix("- ") {
            match section {
                "models" if model.is_none() => model = Some(folder.join(item.trim())),
                "vocabs" => vocabs.push(folder.join(item.trim())),
                _ => {}
            }
        } else if let Some(name) = line.strip_suffix(':') {
            section = name.trim();
        } else if !line.starts_with(' ') {
            section = "";
        }
    }
    match (model, vocabs.as_slice()) {
        (Some(model), [source, target]) => Ok([model, source.clone(), target.clone()]),
        _ => Err(format!("an unreadable model in {}", folder.display())),
    }
}

/// The engine for the model in `folder`, loaded once and kept among
/// `engines`, the most recently used last.
fn engine<'a>(
    engines: &'a mut Vec<(PathBuf, Engine)>,
    folder: &Path,
) -> Result<&'a Engine, String> {
    if let Some(position) = engines.iter().position(|(known, _)| known == folder) {
        let entry = engines.remove(position);
        engines.push(entry);
    } else {
        let loaded = load_engine(folder)?;
        if engines.len() >= LOADED_MODELS {
            engines.remove(0);
        }
        engines.push((folder.to_path_buf(), loaded));
    }
    engines
        .last()
        .map(|(_, engine)| engine)
        .ok_or_else(|| "no model loaded".to_string())
}

fn load_engine(folder: &Path) -> Result<Engine, String> {
    let [model, source_vocab, target_vocab] = model_files(folder)?;
    let threads = std::thread::available_parallelism()
        .map_or(1, std::num::NonZero::get)
        .min(MAX_THREADS);
    // The lexical shortlist Bergamot uses is left out on purpose: shared
    // by a batch of sentences, it makes the engine pick wrong words.
    Ok(Engine::load_mmapped(&model, &source_vocab, &target_vocab)
        .map_err(|error| format!("{}: {error}", folder.display()))?
        .with_threads(threads))
}

/// `texts` translated by `engine`, each cut into sentences that are all
/// translated together, then put back with the spacing of the original.
fn translate_texts(engine: &Engine, texts: &[String]) -> Result<Vec<String>, String> {
    let segmenter = IcuSegmenter::new();
    let spans: Vec<Vec<Span>> = texts.iter().map(|text| segmenter.sentences(text)).collect();
    let sentences: Vec<&str> = texts
        .iter()
        .zip(&spans)
        .flat_map(|(text, spans)| spans.iter().map(move |span| span.of(text)))
        .collect();
    // A sentence too long for the model at once (rare) is cut to fit;
    // every other one goes in the batch.
    let fits: Vec<bool> = sentences
        .iter()
        .map(|sentence| engine.src_ids(sentence).len() <= CONTEXT_WINDOW)
        .collect();
    let batch: Vec<&str> = sentences
        .iter()
        .zip(&fits)
        .filter_map(|(sentence, fits)| fits.then_some(*sentence))
        .collect();
    let batched = if batch.is_empty() {
        Vec::new()
    } else {
        engine.translate_batch(&batch)
    };
    if batched.len() != batch.len() {
        return Err("the translator returned another number of sentences".to_string());
    }
    let translated = merge_sentences(&sentences, &fits, batched, |sentence| {
        engine.translate_long(sentence)
    })?;
    let mut translated = translated.into_iter();
    Ok(texts
        .iter()
        .zip(&spans)
        .map(|(text, spans)| {
            let pieces: Vec<String> = translated.by_ref().take(spans.len()).collect();
            reassemble(text, spans, &pieces)
        })
        .collect())
}

/// Decode SentencePiece byte fallbacks from model output only, before
/// the HTML writer escapes the translation. Preserve literal code samples.
fn restore_bytes(source: &str, translation: String) -> String {
    if !translation.contains("<0x") || source.contains("<0x") {
        return translation;
    }
    static PIECES: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"(?:<0x[0-9A-Fa-f]{2}>)+").expect("valid byte piece pattern")
    });
    PIECES
        .replace_all(&translation, |pieces: &regex::Captures<'_>| {
            let raw = &pieces[0];
            let bytes = (3..raw.len())
                .step_by(6)
                .map(|index| {
                    u8::from_str_radix(&raw[index..index + 2], 16).expect("two hex digits")
                })
                .collect::<Vec<_>>();
            match String::from_utf8(bytes) {
                Ok(text) if !text.chars().any(char::is_control) && source.contains(&text) => text,
                _ => raw.to_owned(),
            }
        })
        .into_owned()
}

/// Long sentences are absent from the batch. Consume a result only for
/// sentences that actually went into it.
fn merge_sentences(
    sentences: &[&str],
    fits: &[bool],
    batched: Vec<String>,
    translate_long: impl Fn(&str) -> String,
) -> Result<Vec<String>, String> {
    let mut batched = batched.into_iter();
    sentences
        .iter()
        .zip(fits)
        .map(|(sentence, fits)| {
            let translated = if *fits {
                batched
                    .next()
                    .ok_or_else(|| "a sentence was not translated".to_string())?
            } else {
                translate_long(sentence)
            };
            Ok(restore_bytes(sentence, translated))
        })
        .collect()
}

/// `segments` translated through the models of `chain`, one after the
/// other: through English when neither language is English.
fn run_chain(
    engines: &mut Vec<(PathBuf, Engine)>,
    chain: &[PathBuf],
    segments: Vec<String>,
) -> Result<Vec<String>, String> {
    let mut texts = segments;
    for folder in chain {
        texts = translate_texts(engine(engines, folder)?, &texts)?;
    }
    Ok(texts)
}

/// Have the translator thread translate `segments` through the models of
/// `chain`.
async fn ask(chain: &[PathBuf], segments: Vec<String>) -> Result<Vec<String>, String> {
    if segments.is_empty() {
        return Ok(Vec::new());
    }
    let count = segments.len();
    let (reply, answer) = tokio::sync::oneshot::channel();
    let job = Job {
        chain: chain.to_vec(),
        segments,
        reply,
    };
    if translator()?.send(job).is_err() {
        // The thread is gone: the next translation starts another.
        *TRANSLATOR.lock().unwrap_or_else(PoisonError::into_inner) = None;
        return Err("the translator stopped".to_string());
    }
    let translated = answer
        .await
        .map_err(|_| "the translator stopped".to_string())??;
    if translated.len() != count {
        return Err("the translator returned another number of sentences".to_string());
    }
    Ok(translated)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_sentences_do_not_consume_the_next_short_translation() {
        let translations = merge_sentences(
            &["long", "a", "longer", "b"],
            &[false, true, false, true],
            vec!["A".into(), "B".into()],
            str::to_uppercase,
        )
        .expect("mixed batch");
        assert_eq!(translations, ["LONG", "A", "LONGER", "B"]);
    }

    #[test]
    fn translated_byte_pieces_restore_symbols_before_html_escaping() {
        let translated = restore_bytes(
            "£12 +1 a@example.org",
            "<0xC2><0xA3>12 <0x2B>1 a<0x40>example.org".into(),
        );
        assert_eq!(translated, "£12 +1 a@example.org");
        for literal in ["<0xC2>", "<0xFF>", "<0xz!>", "<0xé>", "<0x00>", "<0x41>"] {
            assert_eq!(restore_bytes("text", literal.into()), literal);
        }
        assert_eq!(restore_bytes("literal <0x40> @", "<0x40>".into()), "<0x40>");
        let text = restore_bytes("<b>", "<0x3C>b<0x3E>".into());
        let html =
            rtsk::translate_html::with_translated_text("<p>Test</p>", &[text]).expect("HTML");
        assert_eq!(html, "<p>&lt;b&gt;</p>");
    }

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

    #[test]
    fn the_files_of_a_model_are_read_from_its_settings() {
        let folder = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/translation-config-test/zh-en");
        std::fs::create_dir_all(&folder).expect("a test folder");
        std::fs::write(
            folder.join("config.yml"),
            "models:\n  - model.zhen.intgemm8.bin\nvocabs:\n  - srcvocab.zhen.spm\n  - trgvocab.zhen.spm\nshortlist:\n  - lex.zhen.bin\n  - false\nbeam-size: 1\n",
        )
        .expect("a test config");
        let [model, source, target] = model_files(&folder).expect("the files of a model");
        assert_eq!(model, folder.join("model.zhen.intgemm8.bin"));
        assert_eq!(source, folder.join("srcvocab.zhen.spm"));
        assert_eq!(target, folder.join("trgvocab.zhen.spm"));
        assert!(model_files(&folder.join("missing")).is_err());
    }

    /// Translates with the model a test downloaded into `target/`
    /// (`translation_models::tests::french_downloads_from_mozilla`).
    #[tokio::test]
    #[ignore = "needs the French models downloaded by another ignored test"]
    async fn sentences_and_their_spacing_come_back_in_order() {
        let folder = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/translation-download-test/translation-models/en-fr");
        let translated = ask(
            &[folder],
            vec![
                "Thanks for your message. I had a look at the contract.".to_owned(),
                "   ".to_owned(),
                "\nBest regards, ".to_owned(),
            ],
        )
        .await
        .expect("a translation");
        // Two sentences, each translated, kept in order with their space.
        assert!(translated[0].starts_with("Merci pour "));
        assert!(translated[0].ends_with(". J'ai regardé le contrat."));
        assert_eq!(translated[1], "   ");
        assert!(translated[2].starts_with('\n') && translated[2].ends_with(' '));
    }
}
