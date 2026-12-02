//! The translation models, downloaded on demand.
//!
//! Courly translates with Lingojet, on the models
//! Mozilla releases for it (MPL 2.0). A model goes one way between English
//! and another language; a language is downloaded one way, the one that
//! reads mails, and the other way the first time the reader translates
//! what they write into it. Any two languages are translated through
//! English. Nothing
//! ships with the app: the reader downloads, in the settings, the
//! languages they need, and can remove them.
//!
//! Each model lives in its own folder under `translation-models/` in the
//! app data directory, named by its pair ("fr-en"), with the files from
//! Mozilla and the `config.yml` that tells the engine how to run them. A
//! folder only appears once complete: it is filled aside, then renamed.

use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::Duration;

use serde::Deserialize;
use sha2::{Digest, Sha256};

/// Mozilla's list of released models and where their files are.
const REGISTRY_URL: &str = "https://storage.googleapis.com/moz-fx-translations-data--303e-prod-translations-data/db/models.json";

/// The language every model goes to or from.
pub(crate) const PIVOT: &str = "en";

/// The languages Mozilla releases models for, besides English, by the code
/// its registry uses and by their own name, so that each reads right
/// whatever the interface language.
pub(crate) const LANGUAGES: [(&str, &str); 58] = [
    ("af", "Afrikaans"),
    ("ar", "العربية"),
    ("az", "Azərbaycanca"),
    ("be", "Беларуская"),
    ("bg", "Български"),
    ("bn", "বাংলা"),
    ("bs", "Bosanski"),
    ("ca", "Català"),
    ("cs", "Čeština"),
    ("da", "Dansk"),
    ("de", "Deutsch"),
    ("el", "Ελληνικά"),
    ("es", "Español"),
    ("et", "Eesti"),
    ("eu", "Euskara"),
    ("fa", "فارسی"),
    ("fi", "Suomi"),
    ("fr", "Français"),
    ("gl", "Galego"),
    ("gu", "ગુજરાતી"),
    ("hbs", "Srpskohrvatski"),
    ("he", "עברית"),
    ("hi", "हिन्दी"),
    ("hr", "Hrvatski"),
    ("hu", "Magyar"),
    ("id", "Bahasa Indonesia"),
    ("is", "Íslenska"),
    ("it", "Italiano"),
    ("ja", "日本語"),
    ("kn", "ಕನ್ನಡ"),
    ("lt", "Lietuvių"),
    ("lv", "Latviešu"),
    ("ml", "മലയാളം"),
    ("mr", "मराठी"),
    ("ms", "Bahasa Melayu"),
    ("nb", "Norsk bokmål"),
    ("nl", "Nederlands"),
    ("no", "Norsk"),
    ("pl", "Polski"),
    ("pt", "Português"),
    ("ro", "Română"),
    ("ru", "Русский"),
    ("sk", "Slovenčina"),
    ("sl", "Slovenščina"),
    ("sq", "Shqip"),
    ("sr", "Српски"),
    ("sv", "Svenska"),
    ("ta", "தமிழ்"),
    ("te", "తెలుగు"),
    ("th", "ไทย"),
    ("tl", "Tagalog"),
    ("tr", "Türkçe"),
    ("ug", "ئۇيغۇرچە"),
    ("uk", "Українська"),
    ("ur", "اردو"),
    ("vi", "Tiếng Việt"),
    ("zh", "中文 (简体)"),
    ("zh_hant", "中文 (繁體)"),
];

/// The name of a language by its code, English included, or the code.
pub(crate) fn language_name(code: &str) -> String {
    if code == PIVOT {
        return "English".to_owned();
    }
    LANGUAGES
        .iter()
        .find(|(known, _)| *known == code)
        .map_or_else(|| code.to_owned(), |(_, name)| (*name).to_owned())
}

/// Whether models are released for this language, English included.
pub(crate) fn is_known(code: &str) -> bool {
    code == PIVOT || LANGUAGES.iter().any(|(known, _)| *known == code)
}

fn root() -> Option<PathBuf> {
    crate::APP_DATA_DIR
        .get()
        .map(|data_dir| data_dir.join("translation-models"))
}

fn pair_dir(root: &Path, source: &str, target: &str) -> PathBuf {
    root.join(format!("{source}-{target}"))
}

/// The folder of the model from `source` to `target`, once downloaded.
fn installed_pair(source: &str, target: &str) -> Option<PathBuf> {
    let dir = pair_dir(&root()?, source, target);
    dir.join("config.yml").is_file().then_some(dir)
}

/// Whether a language is downloaded. English always is: it has no model
/// of its own.
pub(crate) fn is_installed(code: &str) -> bool {
    code == PIVOT || installed_pair(code, PIVOT).is_some() || installed_pair(PIVOT, code).is_some()
}

/// The file that records that Mozilla releases no model from `source` to
/// `target`, found when the language was downloaded.
fn unreleased_mark(root: &Path, source: &str, target: &str) -> PathBuf {
    root.join(format!("{source}-{target}.unreleased"))
}

fn is_unreleased(source: &str, target: &str) -> bool {
    root().is_some_and(|root| unreleased_mark(&root, source, target).is_file())
}

/// Why a text cannot be translated between two languages yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Missing {
    /// These languages are to be downloaded first.
    Download(Vec<String>),
    /// The languages are downloaded, but not these ways between them and
    /// English: they are fetched the first time they are needed.
    Fetch(Vec<(String, String)>),
    /// No model is released for this way between them.
    Unsupported,
}

/// The model folders that translate `source` into `target`: one, or two
/// through English.
pub(crate) fn chain(source: &str, target: &str) -> Result<Vec<PathBuf>, Missing> {
    if !is_known(source) || !is_known(target) || source == target {
        return Err(Missing::Unsupported);
    }
    let steps: Vec<(&str, &str)> = if source == PIVOT || target == PIVOT {
        vec![(source, target)]
    } else {
        vec![(source, PIVOT), (PIVOT, target)]
    };
    let mut folders = Vec::with_capacity(steps.len());
    let mut missing = Vec::new();
    let mut to_fetch = Vec::new();
    for (from, to) in steps {
        if let Some(folder) = installed_pair(from, to) {
            folders.push(folder);
            continue;
        }
        let language = if from == PIVOT { to } else { from };
        // A language whose download failed may have left a mark: it is
        // to be downloaded again, not reported as without models.
        if !is_installed(language) {
            missing.push(language.to_owned());
        } else if is_unreleased(from, to) {
            return Err(Missing::Unsupported);
        } else {
            to_fetch.push((from.to_owned(), to.to_owned()));
        }
    }
    if !missing.is_empty() {
        Err(Missing::Download(missing))
    } else if !to_fetch.is_empty() {
        Err(Missing::Fetch(to_fetch))
    } else {
        Ok(folders)
    }
}

/// How much room a language takes on disk, in bytes.
pub(crate) fn size_on_disk(code: &str) -> u64 {
    let Some(root) = root() else {
        return 0;
    };
    [pair_dir(&root, code, PIVOT), pair_dir(&root, PIVOT, code)]
        .iter()
        .filter_map(|dir| std::fs::read_dir(dir).ok())
        .flatten()
        .filter_map(|entry| entry.ok()?.metadata().ok())
        .map(|metadata| metadata.len())
        .sum()
}

#[derive(Deserialize)]
struct Registry {
    #[serde(rename = "baseUrl")]
    base_url: String,
    models: std::collections::HashMap<String, Vec<RegistryModel>>,
}

#[derive(Deserialize)]
struct RegistryModel {
    /// Absent on models Mozilla has not released yet.
    #[serde(rename = "releaseStatus")]
    release_status: Option<String>,
    files: std::collections::HashMap<String, RegistryFile>,
}

#[derive(Deserialize)]
struct RegistryFile {
    path: String,
    #[serde(rename = "uncompressedHash")]
    uncompressed_hash: Option<String>,
}

static HTTP: LazyLock<Result<reqwest::Client, String>> = LazyLock::new(|| {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(600))
        .user_agent(concat!("Courly/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|error| format!("no HTTP client: {error}"))
});

fn client() -> Result<&'static reqwest::Client, String> {
    HTTP.as_ref().map_err(Clone::clone)
}

async fn fetch(url: &str) -> Result<Vec<u8>, String> {
    let response = client()?
        .get(url)
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|error| format!("{url}: {error}"))?;
    response
        .bytes()
        .await
        .map(|bytes| bytes.to_vec())
        .map_err(|error| format!("{url}: {error}"))
}

/// One download at a time: two asking for the same model would fill the
/// same folder.
static DOWNLOADS: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

async fn registry() -> Result<Registry, String> {
    serde_json::from_slice(&fetch(REGISTRY_URL).await?)
        .map_err(|error| format!("the list of models is unreadable: {error}"))
}

/// Release statuses taken, best first. Some pairs (English to Russian and
/// Korean, Japanese, Korean and Chinese to English) have no plain release,
/// only a desktop one and a lighter Android one: the Android one is a
/// quarter smaller and scores the same on Mozilla's own measures.
const RELEASES: [&str; 3] = ["Release", "Release Android", "Release Desktop"];

/// The model Mozilla releases from `source` to `target`, if any.
fn released<'a>(registry: &'a Registry, source: &str, target: &str) -> Option<&'a RegistryModel> {
    let models = registry.models.get(&format!("{source}-{target}"))?;
    RELEASES.iter().find_map(|status| {
        models
            .iter()
            .find(|m| m.release_status.as_deref() == Some(*status))
    })
}

async fn mark_unreleased(root: &Path, source: &str, target: &str) -> Result<(), String> {
    let mark = unreleased_mark(root, source, target);
    tokio::fs::create_dir_all(root)
        .await
        .and(tokio::fs::write(&mark, b"").await)
        .map_err(|error| format!("{}: {error}", mark.display()))
}

/// Download a language, one way only: from English for the language
/// mails are translated into, into English for any other, the way that
/// reads mails written in it. The other way is fetched the first time it
/// is needed, to translate what the reader writes (`fetch_ways`).
pub(crate) async fn download(code: String) -> Result<(), String> {
    if code == PIVOT || !is_known(&code) {
        return Err(format!("no models to download for {code}"));
    }
    let root = root().ok_or_else(|| "no data folder".to_string())?;
    let _one_at_a_time = DOWNLOADS.lock().await;
    let registry = registry().await?;
    let reading = (code.clone(), PIVOT.to_owned());
    let writing = (PIVOT.to_owned(), code.clone());
    let ways = if code == crate::translate::target_language() {
        [writing, reading]
    } else {
        [reading, writing]
    };
    // The first way Mozilla releases; a language released one way only is
    // still of use that way.
    for (source, target) in &ways {
        if installed_pair(source, target).is_some() {
            return Ok(());
        }
        match released(&registry, source, target) {
            Some(model) => {
                return download_pair(&root, source, target, &registry.base_url, model).await;
            }
            None => mark_unreleased(&root, source, target).await?,
        }
    }
    Err(format!("Mozilla releases no model for {code}"))
}

/// Download the models of `ways`, of languages already downloaded the
/// other way.
pub(crate) async fn fetch_ways(ways: Vec<(String, String)>) -> Result<(), String> {
    let root = root().ok_or_else(|| "no data folder".to_string())?;
    let _one_at_a_time = DOWNLOADS.lock().await;
    let registry = registry().await?;
    for (source, target) in &ways {
        if installed_pair(source, target).is_some() {
            continue;
        }
        let Some(model) = released(&registry, source, target) else {
            mark_unreleased(&root, source, target).await?;
            return Err(format!(
                "Mozilla releases no model from {source} to {target}"
            ));
        };
        download_pair(&root, source, target, &registry.base_url, model).await?;
    }
    Ok(())
}

/// Remove the lexical shortlists downloaded before they were left out:
/// the engine does not use them.
pub(crate) fn remove_shortlists() {
    let Some(entries) = root().and_then(|root| std::fs::read_dir(root).ok()) else {
        return;
    };
    for file in entries
        .filter_map(Result::ok)
        .filter(|entry| entry.path().is_dir())
        .filter_map(|folder| std::fs::read_dir(folder.path()).ok())
        .flatten()
        .filter_map(Result::ok)
        .filter(|file| file.file_name().to_string_lossy().starts_with("lex."))
    {
        if let Err(error) = std::fs::remove_file(file.path()) {
            log::warn!("{}: {error}", file.path().display());
        }
    }
}

async fn download_pair(
    root: &Path,
    source: &str,
    target: &str,
    base_url: &str,
    model: &RegistryModel,
) -> Result<(), String> {
    let folder = pair_dir(root, source, target);
    let partial = root.join(format!(".{source}-{target}.part"));
    let _ = tokio::fs::remove_dir_all(&partial).await;
    tokio::fs::create_dir_all(&partial)
        .await
        .map_err(|error| format!("{}: {error}", partial.display()))?;
    let mut names = std::collections::HashMap::new();
    // The lexical shortlist is left out: the engine does not use it
    // (`translate.rs`), and it weighs about 4.5 MB.
    for (kind, file) in model
        .files
        .iter()
        .filter(|(kind, _)| *kind != "lexicalShortlist")
    {
        let compressed = fetch(&format!("{base_url}/{}", file.path)).await?;
        let bytes = gunzip(&compressed)?;
        if let Some(expected) = &file.uncompressed_hash {
            let actual: String = Sha256::digest(&bytes)
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect();
            if !actual.eq_ignore_ascii_case(expected) {
                return Err(format!(
                    "{}: the file is not the one Mozilla lists",
                    file.path
                ));
            }
        }
        let name = file
            .path
            .rsplit('/')
            .next()
            .unwrap_or(&file.path)
            .trim_end_matches(".gz")
            .to_owned();
        tokio::fs::write(partial.join(&name), &bytes)
            .await
            .map_err(|error| format!("{name}: {error}"))?;
        names.insert(kind.clone(), name);
    }
    let config = engine_config(&names)?;
    tokio::fs::write(partial.join("config.yml"), config)
        .await
        .map_err(|error| format!("config.yml: {error}"))?;
    let _ = tokio::fs::remove_dir_all(&folder).await;
    tokio::fs::rename(&partial, &folder)
        .await
        .map_err(|error| format!("{}: {error}", folder.display()))
}

fn gunzip(compressed: &[u8]) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let mut bytes = Vec::new();
    flate2::read::GzDecoder::new(compressed)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("a downloaded file is not readable: {error}"))?;
    Ok(bytes)
}

/// The engine settings for a model, by the file names of its parts, the
/// ones Firefox runs them with.
fn engine_config(names: &std::collections::HashMap<String, String>) -> Result<String, String> {
    let file = |kind: &str| {
        names
            .get(kind)
            .ok_or_else(|| format!("the model has no {kind} file"))
    };
    let model = file("model")?;
    let vocabs = match (
        names.get("vocab"),
        names.get("srcVocab"),
        names.get("trgVocab"),
    ) {
        (Some(vocab), _, _) => [vocab.clone(), vocab.clone()],
        (None, Some(source), Some(target)) => [source.clone(), target.clone()],
        _ => return Err("the model has no vocabulary".to_string()),
    };
    // A model quantized without precomputed alphas runs the other way.
    let precision = if model.ends_with("intgemm8.bin") {
        "int8shiftAll"
    } else {
        "int8shiftAlphaAll"
    };
    Ok(format!(
        "models:\n  - {model}\nvocabs:\n  - {}\n  - {}\n\
         beam-size: 1\nnormalize: 1.0\nword-penalty: 0\nmax-length-break: 128\n\
         mini-batch-words: 1024\nworkspace: 128\nmax-length-factor: 2.0\nskip-cost: true\n\
         cpu-threads: 0\nquiet: true\nquiet-translation: true\ngemm-precision: {precision}\n",
        vocabs[0], vocabs[1]
    ))
}

/// Remove a language and its models.
pub(crate) async fn remove(code: String) -> Result<(), String> {
    let root = root().ok_or_else(|| "no data folder".to_string())?;
    let _one_at_a_time = DOWNLOADS.lock().await;
    for dir in [pair_dir(&root, &code, PIVOT), pair_dir(&root, PIVOT, &code)] {
        match tokio::fs::remove_dir_all(&dir).await {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(format!("{}: {error}", dir.display())),
        }
    }
    for mark in [
        unreleased_mark(&root, &code, PIVOT),
        unreleased_mark(&root, PIVOT, &code),
    ] {
        match tokio::fs::remove_file(&mark).await {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(format!("{}: {error}", mark.display())),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(pairs: &[(&str, &str)]) -> std::collections::HashMap<String, String> {
        pairs
            .iter()
            .map(|(kind, name)| ((*kind).to_owned(), (*name).to_owned()))
            .collect()
    }

    #[test]
    fn a_model_with_one_vocabulary_uses_it_both_ways() {
        let config = engine_config(&names(&[
            ("model", "model.enfr.intgemm.alphas.bin"),
            ("lexicalShortlist", "lex.50.50.enfr.s2t.bin"),
            ("vocab", "vocab.enfr.spm"),
        ]))
        .expect("a complete model");
        assert!(config.contains("  - vocab.enfr.spm\n  - vocab.enfr.spm\n"));
        assert!(config.contains("gemm-precision: int8shiftAlphaAll"));
    }

    #[test]
    fn a_model_with_two_vocabularies_and_no_alphas_is_run_as_such() {
        let config = engine_config(&names(&[
            ("model", "model.zhen.intgemm8.bin"),
            ("lexicalShortlist", "lex.zhen.bin"),
            ("srcVocab", "srcvocab.zhen.spm"),
            ("trgVocab", "trgvocab.zhen.spm"),
        ]))
        .expect("a complete model");
        assert!(config.contains("  - srcvocab.zhen.spm\n  - trgvocab.zhen.spm\n"));
        assert!(config.contains("gemm-precision: int8shiftAll"));
    }

    #[test]
    fn the_registry_reads_with_models_not_yet_released() {
        let registry: Registry = serde_json::from_str(
            r#"{"baseUrl": "https://example.com", "models": {"fr-en": [
                {"releaseStatus": null, "files": {}},
                {"releaseStatus": "Release", "files": {"model": {"path": "m.bin.gz"}}}
            ]}}"#,
        )
        .expect("a registry with an unreleased model");
        let model = released(&registry, "fr", "en").expect("the released model");
        assert_eq!(model.release_status.as_deref(), Some("Release"));
    }

    #[test]
    fn the_android_release_is_taken_when_there_is_no_plain_one() {
        let registry: Registry = serde_json::from_str(
            r#"{"baseUrl": "https://example.com", "models": {"zh-en": [
                {"releaseStatus": "Release Desktop", "files": {}},
                {"releaseStatus": "Release Android", "files": {}},
                {"releaseStatus": null, "files": {}}
            ]}}"#,
        )
        .expect("a registry with two partial releases");
        let model = released(&registry, "zh", "en").expect("a released model");
        assert_eq!(model.release_status.as_deref(), Some("Release Android"));
        assert!(released(&registry, "en", "zh").is_none());
    }

    /// Downloads German from Mozilla for real, into `target/`: one way
    /// first, without its shortlist, then the other way when asked for.
    #[test]
    #[ignore = "downloads about 65 MB from Mozilla"]
    fn german_downloads_one_way_then_the_other() {
        let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/translation-download-test");
        let _ = std::fs::remove_dir_all(&dir);
        crate::APP_DATA_DIR
            .set(dir)
            .expect("the data folder is set once");
        let runtime = tokio::runtime::Runtime::new().expect("a runtime");
        runtime
            .block_on(download("de".to_owned()))
            .expect("German downloads");
        let ways = [("de", "en"), ("en", "de")];
        let installed: Vec<_> = ways
            .iter()
            .filter(|(source, target)| installed_pair(source, target).is_some())
            .collect();
        assert_eq!(installed.len(), 1, "one way only");
        let (source, target) = *installed[0];
        let one_way = size_on_disk("de");
        assert!(
            one_way < 34_000_000,
            "one way without its shortlist weighs {one_way} bytes"
        );
        let Err(Missing::Fetch(missing)) = chain(target, source) else {
            panic!("the other way is to be fetched");
        };
        assert_eq!(missing, vec![(target.to_owned(), source.to_owned())]);
        runtime
            .block_on(fetch_ways(missing))
            .expect("the other way downloads");
        assert!(chain(target, source).is_ok());
        let has_shortlist = ways.iter().any(|(source, target)| {
            let folder = installed_pair(source, target).expect("both ways");
            std::fs::read_dir(folder)
                .expect("a model folder")
                .filter_map(Result::ok)
                .any(|file| file.file_name().to_string_lossy().starts_with("lex."))
        });
        assert!(!has_shortlist, "no shortlist is downloaded");
    }

    #[test]
    fn an_incomplete_model_is_refused() {
        assert!(engine_config(&names(&[("model", "model.bin")])).is_err());
    }

    #[test]
    fn two_languages_other_than_english_go_through_it() {
        // Nothing is downloaded in tests: both halves are missing.
        assert_eq!(
            chain("de", "fr"),
            Err(Missing::Download(vec!["de".to_owned(), "fr".to_owned()]))
        );
        assert_eq!(
            chain("en", "fr"),
            Err(Missing::Download(vec!["fr".to_owned()]))
        );
        assert_eq!(chain("fr", "fr"), Err(Missing::Unsupported));
        assert_eq!(chain("xx", "fr"), Err(Missing::Unsupported));
    }
}
