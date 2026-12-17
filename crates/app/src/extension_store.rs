//! Signed, data-only desktop packages. No installers, paths or executable
//! names come from a catalog. All network access stays in the host.
use crate::updater::{is_newer, verify_signature};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const SIGNATURES: &str = "org.soflution.signatures";
pub const TEMPLATES: &str = "org.soflution.templates";
const BASE: &str = "https://raw.githubusercontent.com/Soflutionltd/courly/courly-extensions";
const CATALOG_MAX: usize = 2 * 1024 * 1024;
const PACKAGE_MAX: usize = 4 * 1024 * 1024;
pub const INTERVAL: Duration = Duration::from_secs(6 * 3600);

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub id: String,
    pub version: String,
    pub name: String,
    pub publisher: String,
    pub description: String,
    pub description_fr: String,
    license: String,
    api: u32,
    host: String,
    surfaces: Vec<String>,
    permissions: Vec<String>,
    optional: Vec<String>,
}

fn valid_version(v: &str) -> bool {
    v.split('.').count() == 3
        && v.split('.')
            .all(|n| n.parse::<u64>().is_ok_and(|value| value.to_string() == n))
}
fn valid_digest(digest: &str) -> bool {
    digest.len() == 64
        && digest
            .bytes()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
}
impl Manifest {
    fn compatible(&self) -> bool {
        if self.api != 1
            || !valid_version(&self.version)
            || !(3..=96).contains(&self.id.len())
            || !self.id.as_bytes()[0].is_ascii_lowercase()
            || !self
                .id
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'.' | b'-'))
            || self.name.is_empty()
            || self.name.len() > 128
            || self.publisher.is_empty()
        {
            return false;
        }
        if self.id == TEMPLATES {
            self.host == "templates"
                && self.publisher == "Soflution"
                && self.surfaces == ["panel", "workspace", "compose"]
                && self.permissions == ["templates", "active-draft"]
                && self.optional == ["assistants"]
        } else if self.id == SIGNATURES {
            self.host == "signatures"
                && self.publisher == "Soflution"
                && self.surfaces == ["workspace"]
                && self.permissions == ["signatures"]
                && self.optional.is_empty()
        } else {
            self.host == "workspace"
                && self.surfaces == ["workspace"]
                && self.permissions.is_empty()
                && self.optional.is_empty()
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Entry {
    pub manifest: Manifest,
    pub sha256: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Installed {
    pub current: Entry,
    /// Fingerprint of the complete verified envelope, including its signature.
    pub file_sha256: String,
    pub previous: Option<Entry>,
    pub blocked: Option<String>,
    pub enabled: bool,
}
impl Installed {
    pub fn accepts(&self, e: &Entry) -> bool {
        e.manifest.id == self.current.manifest.id
            && e.manifest.publisher == self.current.manifest.publisher
            && is_newer(&e.manifest.version, &self.current.manifest.version)
            && self
                .blocked
                .as_ref()
                .is_none_or(|v| is_newer(&e.manifest.version, v))
    }
    pub fn rollback(&mut self) -> bool {
        let Some(old) = self.previous.take() else {
            return false;
        };
        self.blocked = Some(self.current.manifest.version.clone());
        self.current = old;
        true
    }
}
pub type Packages = BTreeMap<String, Installed>;

#[derive(Deserialize)]
struct Envelope {
    version: String,
    signed: String,
    signature: String,
}
#[derive(Debug, Clone, Deserialize)]
pub struct Catalog {
    kind: String,
    pub version: String,
    pub entries: Vec<Entry>,
    #[serde(default)]
    pub ratings: BTreeMap<String, Rating>,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct Rating {
    pub discussion: u32,
    pub votes: [u32; 5],
}

impl Rating {
    pub fn score(&self) -> Option<(f64, u64)> {
        let total: u64 = self.votes.iter().copied().map(u64::from).sum();
        let weighted: u64 = self
            .votes
            .iter()
            .enumerate()
            .map(|(index, count)| (index as u64 + 1) * u64::from(*count))
            .sum();
        (total > 0).then(|| (weighted as f64 / total as f64, total))
    }
}

#[derive(Deserialize)]
pub struct Package {
    kind: String,
    version: String,
    manifest: Manifest,
    #[serde(default)]
    pub html: String,
    #[serde(default)]
    pub ui: serde_json::Value,
    pub community: Vec<serde_json::Value>,
}

fn verify(raw: &[u8]) -> Result<Envelope, String> {
    let doc: Envelope = serde_json::from_slice(raw).map_err(|e| e.to_string())?;
    if !valid_version(&doc.version) {
        return Err("Invalid signed version".into());
    }
    verify_signature(doc.signed.as_bytes(), &doc.signature, &doc.version)?;
    Ok(doc)
}

fn catalog(raw: &[u8]) -> Result<Catalog, String> {
    let signed = verify(raw)?;
    let mut list: Catalog = serde_json::from_str(&signed.signed).map_err(|e| e.to_string())?;
    let mut seen = HashSet::new();
    if list.kind != "courly.catalog.v1"
        || list.version != signed.version
        || !list
            .entries
            .iter()
            .all(|e| valid_digest(&e.sha256) && seen.insert(e.manifest.id.clone()))
    {
        return Err("Invalid extension catalog".into());
    }
    if list
        .ratings
        .iter()
        .any(|(id, rating)| !seen.contains(id) || rating.discussion == 0)
    {
        return Err("Invalid extension rating".into());
    }
    list.entries.retain(|entry| entry.manifest.compatible());
    Ok(list)
}

fn digest(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn valid_workspace(body: &Package) -> bool {
    let ui = &body.ui;
    if body.manifest.id == SIGNATURES {
        return body.html.is_empty()
            && body.community.is_empty()
            && crate::studio::signatures::valid_description(ui);
    }
    if ui.is_null() {
        // Old signatures remain verifiable for migration. Never run their contents.
        return body.html.contains("default-src 'none'")
            && body.html.contains("Content-Security-Policy");
    }
    if !body.html.is_empty() {
        return false;
    }
    if body.manifest.id == TEMPLATES {
        return ui["component"] == "studio-azur-v1"
            && ui["screens"]
                == serde_json::json!([
                    "library",
                    "visual",
                    "rich",
                    "source",
                    "preview",
                    "variables"
                ])
            && ui["assets"].as_array().is_some_and(|items| {
                items.len() <= 32
                    && items.iter().all(|item| {
                        item.as_str()
                            .is_some_and(|url| url.starts_with("data:image/"))
                    })
            })
            && ["en", "fr"].iter().all(|lang| {
                ["blocks", "community", "photos", "replies"]
                    .iter()
                    .all(|key| ui[*lang][*key].is_array())
            });
    }
    ui["component"] == "workspace-v1"
        && ui["screens"].as_array().is_some_and(|items| {
            !items.is_empty()
                && items
                    .iter()
                    .all(|item| item["title"].is_string() && item["text"].is_string())
        })
}
fn package(raw: &[u8], expected: &Entry) -> Result<Package, String> {
    let doc = verify(raw)?;
    if digest(doc.signed.as_bytes()) != expected.sha256 {
        return Err("Extension digest mismatch".into());
    }
    let body: Package = serde_json::from_str(&doc.signed).map_err(|e| e.to_string())?;
    if body.kind != "courly.package.v1"
        || body.version != doc.version
        || body.manifest.version != doc.version
        || body.manifest != expected.manifest
        || !body.manifest.compatible()
        || !valid_workspace(&body)
        || body.community.iter().any(|m| {
            m["format"] != 1
                || m.get("id").is_some()
                || m.get("account").is_some()
                || ["name", "subject", "html"]
                    .iter()
                    .any(|key| !m[key].is_string())
        })
    {
        return Err("Invalid extension or unsupported permissions".into());
    }
    Ok(body)
}

fn path(root: &Path, entry: &Entry) -> Result<PathBuf, String> {
    if !valid_digest(&entry.sha256) {
        return Err("Invalid package id".into());
    }
    Ok(root
        .join("extensions")
        .join(format!("{}.json", entry.sha256)))
}
fn read(path: &Path, max: usize) -> Result<Vec<u8>, String> {
    use std::io::Read as _;
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .map_err(|e| e.to_string())?
        .take(max as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() > max {
        return Err("Extension size limit".into());
    }
    Ok(bytes)
}
pub fn load(root: &Path, id: &str, entry: &Entry) -> Result<Package, String> {
    if entry.manifest.id != id {
        return Err("Extension identity mismatch".into());
    }
    package(&read(&path(root, entry)?, PACKAGE_MAX)?, entry)
}
fn save(path: &Path, bytes: &[u8]) -> Result<(), String> {
    use std::io::Write as _;
    let folder = path.parent().ok_or("Missing package directory")?;
    std::fs::create_dir_all(folder).map_err(|e| e.to_string())?;
    let mut file = tempfile::NamedTempFile::new_in(folder).map_err(|e| e.to_string())?;
    file.write_all(bytes)
        .and_then(|()| file.as_file().sync_all())
        .map_err(|e| e.to_string())?;
    file.persist(path).map_err(|e| e.to_string())?;
    Ok(())
}
pub fn remove(root: &Path, entry: &Entry) -> Result<(), String> {
    match std::fs::remove_file(path(root, entry)?) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.to_string()),
    }
}

async fn fetch(client: &reqwest::Client, file: &str, max: usize) -> Result<Vec<u8>, String> {
    let mut response = client
        .get(format!("{BASE}/{file}"))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if response.status() != reqwest::StatusCode::OK {
        return Err(format!("Extension server: {}", response.status()));
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|e| e.to_string())? {
        if bytes.len() + chunk.len() > max {
            return Err("Extension size limit".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}
#[derive(Debug, Clone)]
pub enum Action {
    Page(usize),
    Browse,
    Automatic,
    Check,
    Install(String),
    Remove(String),
    Toggle(String, bool),
    Launch(String),
    Rate(String),
}
#[derive(Debug, Clone)]
pub struct Download {
    pub catalog: Catalog,
    pub staged: Vec<(Entry, String)>,
    pub offline: bool,
    pub failed: bool,
}

const BUNDLED_SIGNATURES: &[u8] = include_bytes!("../../../extensions/signatures/package.json");

pub(crate) fn bundled_signatures() -> Result<&'static Entry, String> {
    static ENTRY: std::sync::OnceLock<Result<Entry, String>> = std::sync::OnceLock::new();
    ENTRY
        .get_or_init(|| {
            let doc = verify(BUNDLED_SIGNATURES)?;
            let body: Package = serde_json::from_str(&doc.signed).map_err(|e| e.to_string())?;
            if body.manifest.id != SIGNATURES {
                return Err("Invalid bundled signature extension".into());
            }
            let entry = Entry {
                manifest: body.manifest,
                sha256: digest(doc.signed.as_bytes()),
            };
            package(BUNDLED_SIGNATURES, &entry)?;
            Ok(entry)
        })
        .as_ref()
        .map_err(Clone::clone)
}

fn stage(root: &Path, entry: &Entry, bytes: &[u8]) -> Result<String, String> {
    package(bytes, entry)?;
    save(&path(root, entry)?, bytes)?;
    Ok(digest(bytes))
}

fn fingerprint(root: &Path, id: &str, entry: &Entry) -> Result<String, String> {
    if entry.manifest.id != id {
        return Err("Extension identity mismatch".into());
    }
    let bytes = read(&path(root, entry)?, PACKAGE_MAX)?;
    package(&bytes, entry)?;
    Ok(digest(&bytes))
}

pub async fn refresh(
    root: PathBuf,
    installed: Packages,
    action: Action,
    allow_updates: bool,
    legacy: bool,
) -> Result<Download, String> {
    let client = reqwest::Client::builder()
        .user_agent("Courly-Extensions/1")
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(25))
        .build()
        .map_err(|e| e.to_string())?;
    let index = root.join("extensions/catalog.json");
    let cached = read(&index, CATALOG_MAX)
        .ok()
        .and_then(|bytes| catalog(&bytes).ok());
    let fresh = async {
        let raw = fetch(&client, "catalog.json", CATALOG_MAX).await?;
        let next = catalog(&raw)?;
        if let Some(previous) = &cached
            && (is_newer(&previous.version, &next.version)
                || (previous.version == next.version
                    && (previous.entries != next.entries || previous.ratings != next.ratings)))
        {
            return Err("Catalog rollback or reused version".to_owned());
        }
        save(&index, &raw)?;
        Ok(next)
    }
    .await;
    let (catalog, offline) = match fresh {
        Ok(next) => (next, false),
        Err(error) => {
            log::warn!("Extension catalog: {error}");
            (cached.ok_or(error)?, true)
        }
    };
    let mut staged = Vec::new();
    let mut failed = false;
    for entry in &catalog.entries {
        let id = &entry.manifest.id;
        let explicit = matches!(&action,Action::Install(requested) if requested==id);
        let wanted = match installed.get(id) {
            None => explicit || (legacy && id == TEMPLATES),
            Some(old) => {
                (explicit || (allow_updates && old.enabled))
                    && (old.accepts(entry)
                        || (old.current == *entry
                            && (!path(&root, entry)?.is_file()
                                || (matches!(action, Action::Check)
                                    && fingerprint(&root, id, entry).as_ref().ok()
                                        != Some(&old.file_sha256)))))
            }
        };
        if !wanted {
            continue;
        }
        let result = async {
            let bytes = fetch(
                &client,
                &format!("packages/{}.json", entry.sha256),
                PACKAGE_MAX,
            )
            .await?;
            stage(&root, entry, &bytes)
        }
        .await;
        match result {
            Ok(hash) => staged.push((entry.clone(), hash)),
            Err(e) => {
                failed = true;
                log::warn!("Extension download failed for {id}: {e}");
            }
        }
    }
    if matches!(action, Action::Install(_)) && staged.is_empty() {
        failed = true;
    }
    Ok(Download {
        catalog,
        staged,
        offline,
        failed,
    })
}

use crate::app::ReadyApp;
use crate::message::Message;
use crate::ui::settings::SettingsMessage;
use crate::ui::side_panel::extensions::{Change, Registry, Status};
use iced::Task;
use rust_i18n::t;
use std::sync::Arc;

#[derive(Default)]
pub struct Market {
    pub page: usize,
    pub busy: bool,
    pub catalog: Option<Catalog>,
    pub note: Option<String>,
    last_check: Option<std::time::Instant>,
}

impl ReadyApp {
    pub(crate) fn commit_extensions(&mut self, registry: Registry) -> Task<Message> {
        let mut next = self.window.clone();
        next.extensions = registry;
        let Some(root) = crate::APP_DATA_DIR.get() else {
            return Task::none();
        };
        if let Err(e) = next.try_save(root) {
            log::error!("Extension state: {e}");
            self.settings.extensions.clone_from(&self.window.extensions);
            self.settings.extension_save_failed = true;
            return Task::none();
        }
        // Only collect unreferenced program files after committing the pointer.
        // Templates, draft recovery and user preferences live elsewhere.
        for (id, old) in &self.window.extensions.packages {
            let kept = next.extensions.packages.get(id);
            for entry in std::iter::once(&old.current).chain(old.previous.iter()) {
                if kept
                    .is_none_or(|pkg| pkg.current != *entry && pkg.previous.as_ref() != Some(entry))
                    && let Err(e) = remove(root, entry)
                {
                    log::warn!("Extension cleanup: {e}");
                    self.settings.marketplace.note = Some(t!("ext.cleanup").into_owned());
                }
            }
        }
        self.settings.extension_save_failed = false;
        self.settings.extensions.clone_from(&next.extensions);
        self.window = next;
        self.refresh_extensions()
    }

    pub(crate) fn market(&mut self, action: Action) -> Task<Message> {
        let market = &mut self.settings.marketplace;
        if market.busy {
            return Task::none();
        }
        let registry = &self.window.extensions;
        match &action {
            Action::Install(id)
                if id == SIGNATURES
                    && !registry.packages.contains_key(id)
                    && !market.catalog.as_ref().is_some_and(|catalog| {
                        catalog.entries.iter().any(|entry| entry.manifest.id == *id)
                    }) =>
            {
                let Some(root) = crate::APP_DATA_DIR.get() else {
                    market.note = Some(t!("ext.local_install_failed").into_owned());
                    return Task::none();
                };
                match bundled_signatures().and_then(|entry| {
                    let file_sha256 = stage(root, entry, BUNDLED_SIGNATURES)?;
                    Ok(Installed {
                        current: entry.clone(),
                        file_sha256,
                        previous: None,
                        blocked: None,
                        enabled: true,
                    })
                }) {
                    Ok(installed) => {
                        let mut next = registry.clone();
                        next.packages.insert(id.clone(), installed);
                        market.note = None;
                        return self.commit_extensions(next);
                    }
                    Err(error) => {
                        log::error!("Bundled extension installation failed: {error}");
                        market.note = Some(t!("ext.local_install_failed").into_owned());
                        return Task::none();
                    }
                }
            }
            Action::Rate(id) => {
                if let Some(rating) = market
                    .catalog
                    .as_ref()
                    .and_then(|catalog| catalog.ratings.get(id))
                {
                    crate::ui::reading_pane::open_url_in_browser(&format!(
                        "https://github.com/Soflutionltd/courly/discussions/{}",
                        rating.discussion
                    ));
                }
                return Task::none();
            }
            Action::Page(page) => {
                market.page = *page;
                return Task::none();
            }
            Action::Remove(id) | Action::Toggle(id, _) => {
                let mut next = registry.clone();
                if let Action::Toggle(_, enabled) = &action {
                    if let Some(pkg) = next.packages.get_mut(id) {
                        pkg.enabled = *enabled;
                    }
                } else {
                    next.packages.remove(id);
                }
                market.note = None;
                return self.commit_extensions(next);
            }
            Action::Launch(id) if id == TEMPLATES && self.side_panel.library_open => {
                let back =
                    self.handle_side_panel(crate::ui::side_panel::SidePanelMessage::BackToMail);
                return Task::batch([back, self.open_panel_extension(id.clone())]);
            }
            Action::Launch(id) => return self.open_workspace(id),
            Action::Browse if market.catalog.is_some() => return Task::none(),
            Action::Automatic
                if (!registry.migrate
                    && (!self.settings.auto_update
                        || !registry.packages.values().any(|p| p.enabled)))
                    || market
                        .last_check
                        .is_some_and(|last| last.elapsed() < INTERVAL) =>
            {
                return Task::none();
            }
            _ => {}
        }
        let Some(root) = crate::APP_DATA_DIR.get() else {
            return Task::none();
        };
        market.busy = true;
        market.note = None;
        if matches!(action, Action::Check | Action::Automatic) {
            market.last_check = Some(std::time::Instant::now());
        }
        let update = matches!(action, Action::Check)
            || (matches!(action, Action::Automatic) && self.settings.auto_update);
        Task::perform(
            refresh(
                root.clone(),
                registry.packages.clone(),
                action,
                update,
                registry.migrate,
            ),
            |r| Message::Settings(SettingsMessage::MarketReady(r.map(Arc::new))),
        )
    }

    pub(crate) fn market_ready(&mut self, result: Result<Arc<Download>, String>) -> Task<Message> {
        let market = &mut self.settings.marketplace;
        market.busy = false;
        let report = match result {
            Ok(download) => download,
            Err(e) => {
                log::warn!("Extension check failed: {e}");
                market.note = Some(t!("ext.unavailable").into_owned());
                return Task::none();
            }
        };
        market.catalog = Some(report.catalog.clone());
        let mut registry = self.window.extensions.clone();
        let mut changed = false;
        for (entry, hash) in &report.staged {
            let id = &entry.manifest.id;
            let old = registry.packages.get(id);
            if old.is_some_and(|pkg| !pkg.accepts(entry) && pkg.current != *entry) {
                continue;
            }
            let previous = old.and_then(|pkg| {
                if pkg.current == *entry {
                    pkg.previous.clone()
                } else {
                    Some(pkg.current.clone())
                }
            });
            let enabled = old.is_none_or(|p| p.enabled);
            let blocked = old
                .filter(|pkg| pkg.current == *entry)
                .and_then(|pkg| pkg.blocked.clone());
            if id == TEMPLATES && old.is_none() {
                if registry.migrate {
                    registry.templates = Status::Enabled;
                    registry.migrate = false;
                } else {
                    registry.apply(Change::Install);
                }
            }
            registry.packages.insert(
                id.clone(),
                Installed {
                    current: entry.clone(),
                    file_sha256: hash.clone(),
                    enabled,
                    previous,
                    blocked,
                },
            );
            changed = true;
        }
        market.note = Some(
            if report.failed {
                t!("ext.rejected")
            } else if report.offline {
                t!("ext.offline")
            } else if changed {
                t!("ext.updated")
            } else {
                t!("ext.checked")
            }
            .into_owned(),
        );
        if changed {
            self.commit_extensions(registry)
        } else {
            Task::none()
        }
    }

    pub(crate) fn rollback_extension(&mut self, id: &str, digest: &str) -> Task<Message> {
        let mut next = self.window.extensions.clone();
        let Some(pkg) = next.packages.get_mut(id) else {
            return Task::none();
        };
        if pkg.current.sha256 != digest {
            return Task::none();
        }
        if let Some(previous) = &pkg.previous
            && let Some(root) = crate::APP_DATA_DIR.get()
            && let Ok(hash) = fingerprint(root, id, previous)
            && pkg.rollback()
        {
            pkg.file_sha256 = hash;
            self.settings.marketplace.note = Some(t!("ext.rollback").into_owned());
            self.status = t!("ext.rollback").into_owned();
            return self.commit_extensions(next);
        }
        self.settings.marketplace.note = Some(t!("ext.rejected").into_owned());
        Task::none()
    }
}

/// Exercise the same signed installation path as Settings in an isolated
/// temporary profile for the desktop bridge smoke test.
pub async fn verify_template_channel(channel: Option<PathBuf>) -> Result<String, String> {
    let profile = tempfile::tempdir().map_err(|e| e.to_string())?;
    let root = profile.path();
    let p = if let Some(source) = channel {
        let list = catalog(&read(&source.join("catalog.json"), CATALOG_MAX)?)?;
        let entry = list
            .entries
            .into_iter()
            .find(|e| e.manifest.id == TEMPLATES)
            .ok_or("Missing Templates")?;
        stage(
            root,
            &entry,
            &read(
                &source
                    .join("packages")
                    .join(format!("{}.json", entry.sha256)),
                PACKAGE_MAX,
            )?,
        )?;
        entry
    } else {
        let browse = refresh(
            root.to_owned(),
            Packages::new(),
            Action::Browse,
            false,
            false,
        )
        .await?;
        if !browse.staged.is_empty() || browse.offline {
            return Err("Expected catalog only".into());
        }
        let mut installed = refresh(
            root.to_owned(),
            Packages::new(),
            Action::Install(TEMPLATES.into()),
            false,
            false,
        )
        .await?;
        let (entry, file_sha256) = installed
            .staged
            .pop()
            .ok_or("Missing verified installation")?;
        let pkg = Installed {
            current: entry.clone(),
            file_sha256,
            previous: None,
            blocked: None,
            enabled: true,
        };
        let check = |pkg: Installed, action| {
            refresh(
                root.to_owned(),
                Packages::from([(TEMPLATES.into(), pkg)]),
                action,
                true,
                false,
            )
        };
        if !check(pkg.clone(), Action::Automatic)
            .await?
            .staged
            .is_empty()
        {
            return Err("Unchanged extension downloaded".into());
        }
        let mut old = pkg.clone();
        old.current.manifest.version = "1.0.0".into();
        old.current.sha256 = "0".repeat(64);
        old.enabled = false;
        if !check(old.clone(), Action::Automatic)
            .await?
            .staged
            .is_empty()
        {
            return Err("Disabled extension downloaded".into());
        }
        old.enabled = true;
        if check(old, Action::Automatic)
            .await?
            .staged
            .first()
            .map(|p| &p.0)
            != Some(&entry)
        {
            return Err("Automatic upgrade failed".into());
        }
        save(&path(root, &entry)?, b"damaged")?;
        if check(pkg, Action::Check)
            .await?
            .staged
            .first()
            .map(|p| &p.0)
            != Some(&entry)
        {
            return Err("Manual repair failed".into());
        }
        entry
    };
    let package = load(root, TEMPLATES, &p)?;
    Ok(if package.ui.is_null() {
        package.html
    } else {
        package.ui.to_string()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn signatures_can_be_verified_offline() {
        let entry = bundled_signatures().expect("signed signatures package");
        let body = package(BUNDLED_SIGNATURES, entry).expect("valid workspace");
        assert_eq!(body.manifest.id, SIGNATURES);
        assert_eq!(
            body.ui,
            serde_json::from_str::<serde_json::Value>(include_str!(
                "../../../extensions/signatures/studio.json"
            ))
            .expect("signature extension fixture")
        );
    }

    const SIGNED: &[u8] = include_bytes!("../tests/extension-fixtures/catalog.json");
    fn entry() -> Entry {
        catalog(SIGNED)
            .expect("signed test catalog")
            .entries
            .remove(0)
    }

    #[test]
    fn poll_scores_are_weighted_and_legacy_catalogs_still_load() {
        assert!(catalog(SIGNED).expect("legacy catalog").ratings.is_empty());
        let mut rating = Rating {
            discussion: 15,
            votes: [0; 5],
        };
        assert_eq!(rating.score(), None);
        rating.votes = [1, 0, 0, 0, 3];
        assert_eq!(rating.score(), Some((4.0, 4)));
        rating.votes = [u32::MAX; 5];
        assert_eq!(rating.score(), Some((3.0, 5 * u64::from(u32::MAX))));
        for votes in ["[1,2]", "[0,0,-1,0,0]", "[0,0,0,0,0,0]"] {
            assert!(
                serde_json::from_str::<Rating>(&format!(r#"{{"discussion":15,"votes":{votes}}}"#))
                    .is_err()
            );
        }
    }

    #[test]
    fn shortcuts_require_an_installed_active_package_but_not_a_sidebar_pin() {
        use crate::ui::side_panel::extensions::Change;
        let mut registry = Registry::default();
        assert!(registry.shortcut_label(TEMPLATES).is_none());
        let current = entry();
        registry.packages.insert(
            TEMPLATES.into(),
            Installed {
                file_sha256: current.sha256.clone(),
                current,
                enabled: true,
                blocked: None,
                previous: None,
            },
        );
        registry.apply(Change::Install);
        registry.apply(Change::Calendar(false));
        registry.apply(Change::Compose(false));
        registry.apply(Change::Pin(false));
        assert!(registry.shortcut_label(TEMPLATES).is_some());
        assert!(registry.shortcut_label("uninstalled").is_none());
        registry.apply(Change::Enable(false));
        assert!(registry.shortcut_label(TEMPLATES).is_none());
        registry.apply(Change::Enable(true));
        assert!(registry.shortcut_label(TEMPLATES).is_some());
        registry.apply(Change::Uninstall);
        assert!(registry.shortcut_label(TEMPLATES).is_none());
    }

    #[test]
    fn signatures_cover_every_byte_and_version() {
        assert_eq!(entry().manifest.id, TEMPLATES);
        let mut tampered: serde_json::Value = serde_json::from_slice(SIGNED).expect("json");
        tampered["version"] = "1.0.1".into();
        assert!(catalog(tampered.to_string().as_bytes()).is_err());
        tampered["version"] = "1.0.0".into();
        tampered["signed"] = tampered["signed"]
            .as_str()
            .expect("signed")
            .replace("Templates", "Templates!")
            .into();
        assert!(catalog(tampered.to_string().as_bytes()).is_err());
        assert!(catalog(br#"{"version":"1.0.0","signed":"{}","signature":""}"#).is_err());
        assert!(package(SIGNED, &entry()).is_err());
    }

    #[test]
    fn signatures_only_accept_the_reserved_host_and_permissions() {
        let manifest: Manifest =
            serde_json::from_str(include_str!("../../../extensions/signatures/manifest.json"))
                .expect("signature extension fixture");
        assert!(manifest.compatible());
        let mut invalid = manifest.clone();
        invalid.permissions.push("mail-send".into());
        assert!(!invalid.compatible());
        invalid = manifest.clone();
        invalid.publisher = "other".into();
        assert!(!invalid.compatible());
        invalid = manifest;
        invalid.host = "templates".into();
        assert!(!invalid.compatible());
    }

    #[test]
    fn no_privilege_escalation_or_paths_from_manifest() {
        let mut extension = entry();
        extension.manifest.permissions.push("mail-send".into());
        assert!(!extension.manifest.compatible());
        extension.manifest.id = "another.publisher".into();
        assert!(!extension.manifest.compatible());
        extension.sha256 = "../escape".into();
        assert!(path(Path::new("root"), &extension).is_err());
    }

    #[test]
    fn rollback_quarantines_the_failed_version() {
        let original = entry();
        let mut newer = original.clone();
        newer.manifest.version = "1.2.0".into();
        let mut installed = Installed {
            current: newer.clone(),
            file_sha256: String::new(),
            previous: Some(original.clone()),
            enabled: true,
            blocked: None,
        };
        assert!(!installed.accepts(&original));
        assert!(installed.rollback());
        assert_eq!(installed.current, original);
        assert!(!installed.accepts(&newer));
        newer.manifest.version = "1.2.1".into();
        assert!(installed.accepts(&newer));
        assert!(!installed.rollback());
    }

    #[test]
    fn invalid_download_does_not_replace_a_file() {
        let dir = tempfile::tempdir().expect("test directory");
        let p = entry();
        let file = path(dir.path(), &p).expect("path");
        save(&file, b"previous").expect("save");
        assert!(stage(dir.path(), &p, b"unsigned").is_err());
        assert_eq!(std::fs::read(&file).expect("previous"), b"previous");
        assert!(load(dir.path(), TEMPLATES, &p).is_err());
        remove(dir.path(), &p).expect("remove");
        assert!(!file.exists());
    }

    #[test]
    fn signed_channel_accepts_only_matching_packages() {
        let dir = tempfile::tempdir().expect("test directory");
        let mut p = entry();
        assert!(stage(dir.path(), &p, SIGNED).is_err());
        // When exercising a release, verify the real files as well as the
        // fixed cross-type signature rejection fixture above.
        if let Some(channel) = std::env::var_os("COURLY_SIGNED_CHANNEL").map(PathBuf::from) {
            let contents =
                catalog(&read(&channel.join("catalog.json"), CATALOG_MAX).expect("channel"))
                    .expect("verified catalog");
            p = contents
                .entries
                .into_iter()
                .find(|e| e.manifest.id == TEMPLATES)
                .expect("Templates");
            let bytes = read(
                &channel.join("packages").join(format!("{}.json", p.sha256)),
                PACKAGE_MAX,
            )
            .expect("package");
            stage(dir.path(), &p, &bytes).expect("verified install");
            let body = load(dir.path(), TEMPLATES, &p).expect("verified offline load");
            assert!(body.html.contains("window.receive"));
            assert!(load(dir.path(), "other", &p).is_err());
            let mut altered: serde_json::Value = serde_json::from_slice(&bytes).expect("json");
            altered["signed"] = altered["signed"]
                .as_str()
                .expect("payload")
                .replace("Courly", "Tampered")
                .into();
            assert!(stage(dir.path(), &p, altered.to_string().as_bytes()).is_err());
            assert!(load(dir.path(), TEMPLATES, &p).is_ok());
            p.manifest.version = "999.0.0".into();
            assert!(stage(dir.path(), &p, &bytes).is_err());
        }
    }
}
