//! Native signature workspace. Only the mail fragment travels to recipients.
mod document;
mod files;
#[cfg(feature = "dev-seed")]
pub(crate) mod smoke;
#[cfg(test)]
mod tests;
mod view;
use super::{
    Event, Studio, message,
    surface::{self, Painting, tr},
};
use crate::{Message, ReadyApp, extension_store::SIGNATURES, service_client::ServiceClient};
use document::{Design, LAYOUTS, invalid};
use iced::Task;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::sync::Arc;

pub(crate) fn valid_description(ui: &Value) -> bool {
    ui["component"] == "signatures-azur-v1"
        && ui["screens"] == serde_json::json!(["content", "style", "rules"])
        && ui["layouts"] == serde_json::json!(LAYOUTS)
}
#[derive(Clone, Debug)]
struct Account {
    id: String,
    email: String,
    name: String,
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Draft {
    // Two alternating slots keep the last editable copy valid if saving the mail fragment fails.
    document_id: uuid::Uuid,
    next_slot: bool,
    saved_hash: String,
    id: Option<String>,
    account: String,
    name: String,
    design: Design,
    new_mail: bool,
    replies: bool,
    rule: String,
}
impl Draft {
    fn new(account: &Account) -> Self {
        let mut design = Design::default();
        design.put("name", account.name.clone());
        design.put("email", account.email.clone());
        Self {
            document_id: uuid::Uuid::new_v4(),
            account: account.id.clone(),
            name: tr("Professional", "Professionnelle").into(),
            design,
            ..Self::default()
        }
    }
}
#[derive(Serialize, Deserialize)]
struct Stored {
    fingerprint: String,
    design: Design,
    rule: String,
}
impl Stored {
    // The full-size media already travels in the mail fragment. Only store references here.
    fn pack(mut design: Design, rule: String, html: &str) -> Self {
        for field in document::MEDIA {
            if !design.get(field).is_empty() {
                design.put(field, key(design.get(field)));
            }
        }
        Self {
            fingerprint: key(html),
            design,
            rule,
        }
    }
    fn restore(mut self, html: &str) -> Option<Self> {
        if self.fingerprint != key(html) {
            return None;
        }
        let mut images = std::collections::HashMap::new();
        for src in html
            .split("src=\"")
            .skip(1)
            .filter_map(|s| s.split_once('"').map(|pair| pair.0))
            .filter(|s| s.starts_with("data:image/"))
        {
            images.insert(key(src), src);
        }
        for field in document::MEDIA {
            if !self.design.get(field).is_empty() {
                let src = *images.get(self.design.get(field))?;
                self.design.put(field, src);
            }
        }
        (storage_html(&self.design, &self.rule).ok()?.as_str() == html).then_some(self)
    }
}
fn key(html: &str) -> String {
    let mut hash = Sha256::new();
    hash.update(html.as_bytes());
    hash.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

fn storage_html(design: &Design, rule: &str) -> Result<String, String> {
    let body = design.render(false, false)?;
    if rule.is_empty() {
        return Ok(body);
    }
    let token = if let Some(raw) = rule.strip_prefix("hash:") {
        rtsk::blob_hash::BlobHash::from_hex(raw).map_err(|_| invalid())?
    } else {
        rtsk::blob_hash::BlobHash::hash(rule.trim().to_ascii_lowercase().as_bytes())
    };
    let marked = format!("<!--courly-rule:{token}-->{body}");
    if marked.len() > document::LIMIT {
        return Err(invalid());
    }
    Ok(marked)
}
fn existing_rule(html: &str) -> String {
    html.strip_prefix("<!--courly-rule:")
        .and_then(|s| s.split_once("-->"))
        .and_then(|(token, _)| rtsk::blob_hash::BlobHash::from_hex(token).ok())
        .map(|token| format!("hash:{token}"))
        .unwrap_or_default()
}
fn valid_rule(value: &str) -> bool {
    if let Some(token) = value.strip_prefix("hash:") {
        return rtsk::blob_hash::BlobHash::from_hex(token).is_ok();
    }
    let Some((_, domain)) = value.split_once('@') else {
        return false;
    };
    domain.contains('.')
        && !domain.contains('@')
        && !value.contains([' ', '\n', '\r', ',', ';'])
        && value.len() <= 254
}
#[derive(Clone, Debug)]
pub enum Next {
    Templates(Box<Event>),
    Close,
    New,
    Load(usize),
    Import,
    Account(String),
}
#[derive(Clone, Debug)]
pub enum Action {
    Switch(u64, Box<Event>),
    Loaded(u64, Result<Vec<Draft>, String>),
    Refreshed(u64, Result<Vec<Draft>, String>),
    Saved(u64, Result<(String, String), String>),
    Save,
    Escape,
    Navigate(Next),
    Discard,
    Cancel,
    Duplicate,
    Undo(bool),
    Tab(u8),
    Section(&'static str),
    Field(&'static str, String),
    Size(&'static str, u16),
    Add,
    Extra(usize, bool, String),
    Remove(usize),
    Move(usize, usize),
    StartDrag(Option<usize>),
    Layout(&'static str),
    Photo(&'static str),
    File(u64, Result<Option<files::Import>, String>),
    Export(files::Format),
    Exported(u64, Result<bool, String>),
    Mobile(bool),
    Dark,
    Zoom(i8),
    Paint(u64),
    Rendered(u64, Result<Arc<Painting>, String>),
    Edit(Option<&'static str>),
    ToggleLeft(bool),
    ToggleRight(bool),
    Pointer(iced::Point),
    Resize(&'static str, f32),
    Release,
}
pub fn dispatch(action: Action) -> Message {
    message(Event::Signatures(Box::new(action)))
}
pub struct Editor {
    accounts: Vec<Account>,
    list: Vec<Draft>,
    draft: Draft,
    original: Draft,
    history: Vec<Draft>,
    redo: Vec<Draft>,
    pending: Option<Next>,
    session: u64,
    refresh: Option<u64>,
    busy: bool,
    notice: String,
    tab: u8,
    section: &'static str,
    zoom: i8,
    mobile: bool,
    dark: bool,
    render: u64,
    preview: Option<Arc<Painting>>,
    error: String,
    drag: Option<usize>,
    editing: Option<&'static str>,
    compact_left: bool,
    pointer: iced::Point,
    resize: Option<(&'static str, f32, f32, u16)>,
    resize_frame: Option<u64>,
    left: bool,
    right: bool,
    thumbnails: std::cell::RefCell<view::Thumbnails>,
}
impl Editor {
    fn new(accounts: Vec<Account>, draft: Draft) -> Self {
        Self {
            accounts,
            list: vec![],
            original: draft.clone(),
            draft,
            history: vec![],
            redo: vec![],
            pending: None,
            session: surface::generation(),
            refresh: None,
            busy: false,
            notice: String::new(),
            tab: 0,
            section: "identity",
            zoom: 10,
            mobile: false,
            dark: false,
            render: 0,
            preview: None,
            error: String::new(),
            drag: None,
            editing: None,
            compact_left: false,
            pointer: iced::Point::ORIGIN,
            resize: None,
            resize_frame: None,
            left: true,
            right: true,
            thumbnails: Default::default(),
        }
    }
    fn dirty(&self) -> bool {
        self.original != self.draft
    }
    pub(super) fn exit(&mut self) -> Task<Message> {
        Task::done(dispatch(Action::Navigate(Next::Close)))
    }
    fn replace(&mut self, draft: Draft) {
        self.editing = None;
        self.history.clear();
        self.redo.clear();
        self.preview = None;
        self.resize = None;
        self.resize_frame = None;
        self.drag = None;
        self.original = draft.clone();
        self.draft = draft;
        self.notice.clear();
    }
    fn paint(&mut self) -> Task<Message> {
        // Keep the focused overlay alive when the selected text is cleared.
        if self
            .editing
            .is_some_and(|field| self.draft.design.get(field).is_empty())
        {
            self.render = surface::generation();
            return Task::none();
        }
        let id = surface::generation();
        self.render = id;
        Task::perform(
            async { tokio::time::sleep(std::time::Duration::from_millis(55)).await },
            move |()| dispatch(Action::Paint(id)),
        )
    }
    fn dimensions(&self) -> (f32, f32) {
        (
            if self.mobile {
                318.
            } else {
                f32::from(self.draft.design.size("width"))
            },
            f32::from(self.zoom) / 10.,
        )
    }
    fn render_now(&self, id: u64) -> Task<Message> {
        let (width, zoom) = self.dimensions();
        let (dark, mobile) = (self.dark, self.mobile);
        let design = self.draft.design.clone();
        Task::perform(
            async move {
                tokio::task::spawn_blocking(move || {
                    let html = design.preview(dark, mobile)?;
                    Ok(Arc::new(surface::paint(&html, width, zoom)))
                })
                .await
                .map_err(|_| invalid())?
            },
            move |value| dispatch(Action::Rendered(id, value)),
        )
    }
    fn remember(&mut self) {
        if self.history.len() >= 60 {
            self.history.remove(0);
        }
        self.history.push(self.draft.clone());
        self.redo.clear();
        self.notice.clear();
    }
    fn select(&mut self, next: Next) -> Task<Message> {
        self.pending = None;
        match next {
            Next::Close => return Task::done(dispatch(Action::Discard)),
            Next::Templates(event) => {
                return Task::done(dispatch(Action::Switch(self.session, event)));
            }
            Next::New => {
                if let Some(account) = self.accounts.iter().find(|a| a.id == self.draft.account) {
                    self.replace(Draft::new(account));
                    self.draft.name = tr("New signature", "Nouvelle signature").to_owned();
                }
            }
            Next::Account(id) => {
                if let Some(account) = self.accounts.iter().find(|a| a.id == id) {
                    self.replace(
                        self.list
                            .iter()
                            .find(|s| s.account == id)
                            .cloned()
                            .unwrap_or_else(|| Draft::new(account)),
                    );
                }
            }
            Next::Load(index) => {
                if let Some(item) = self.list.get(index) {
                    self.replace(item.clone());
                }
            }
            Next::Import => return self.file(None),
        }
        self.paint()
    }
    fn file(&mut self, media: Option<&'static str>) -> Task<Message> {
        self.busy = true;
        let session = self.session;
        Task::perform(files::read(media), move |value| {
            dispatch(Action::File(session, value))
        })
    }
    fn change(&mut self, action: Action) -> Task<Message> {
        use Action::*;
        if let Rendered(id, _) = &action
            && Some(*id) == self.resize_frame
        {
            self.resize_frame = None;
        }
        match action {
            Refreshed(token, answer) if self.refresh == Some(token) => {
                self.refresh = None;
                if self.busy
                    || self.dirty()
                    || self.pending.is_some()
                    || self.resize.is_some()
                    || self.drag.is_some()
                {
                    return Task::none();
                }
                let list = match answer {
                    Ok(list) => list,
                    Err(error) => {
                        self.notice = error;
                        return Task::none();
                    }
                };
                let was_empty = !self
                    .list
                    .iter()
                    .any(|item| item.account == self.draft.account);
                self.list = list;
                let active = self
                    .list
                    .iter()
                    .find(|item| item.account == self.draft.account && item.id == self.draft.id);
                if let Some(item) = active {
                    if item.saved_hash != self.draft.saved_hash
                        || item.design != self.draft.design
                        || item.rule != self.draft.rule
                        || item.name != self.draft.name
                        || item.new_mail != self.draft.new_mail
                        || item.replies != self.draft.replies
                    {
                        self.replace(item.clone());
                        return self.paint();
                    }
                } else if self.draft.id.is_some()
                    || (was_empty
                        && self
                            .list
                            .iter()
                            .any(|item| item.account == self.draft.account))
                {
                    return self.select(Next::Account(self.draft.account.clone()));
                }
                return Task::none();
            }
            Loaded(session, answer) if session == self.session => {
                self.busy = false;
                match answer {
                    Ok(list) => {
                        self.list = list;
                        return self.select(Next::Account(self.draft.account.clone()));
                    }
                    Err(error) => self.notice = error,
                }
            }
            File(session, answer) if session == self.session => {
                self.busy = false;
                match answer {
                    Ok(Some(files::Import::Asset(key, src))) => {
                        self.remember();
                        self.draft.design.put(key, src);
                        self.section = key;
                        self.compact_left = false;
                        self.right = true;
                        self.tab = 0;
                    }
                    Ok(Some(files::Import::Design(mut design, name, team))) => {
                        if let Some(account) =
                            self.accounts.iter().find(|a| a.id == self.draft.account)
                        {
                            let blank = Draft::new(account);
                            if team {
                                design.put("name", account.name.clone());
                                design.put("email", account.email.clone());
                            }
                            self.replace(blank);
                            self.draft.design = design;
                            self.draft.name = name;
                        }
                    }
                    Ok(None) => return Task::none(),
                    Err(error) => self.notice = error,
                }
            }
            Exported(session, answer) if session == self.session => {
                self.busy = false;
                self.notice = match answer {
                    Ok(true) => tr("Exported", "Exportée").into(),
                    Ok(false) => String::new(),
                    Err(error) => error,
                };
            }
            Saved(session, answer) if session == self.session => {
                self.busy = false;
                match answer {
                    Err(error) => {
                        self.notice = error;
                        self.pending = None;
                        return Task::none();
                    }
                    Ok((id, hash)) => {
                        self.draft.id = Some(id);
                        self.draft.saved_hash = hash;
                        self.draft.next_slot = !self.draft.next_slot;
                        let mut replaced = false;
                        for item in &mut self.list {
                            if item.id == self.draft.id {
                                *item = self.draft.clone();
                                replaced = true;
                            } else if item.account == self.draft.account {
                                if self.draft.new_mail {
                                    item.new_mail = false;
                                }
                                if self.draft.replies {
                                    item.replies = false;
                                }
                            }
                        }
                        if !replaced {
                            self.list.push(self.draft.clone());
                        }
                        self.original = self.draft.clone();
                        self.history.clear();
                        self.redo.clear();
                        self.notice = tr("Saved", "Enregistrée").into();
                        if let Some(next) = self.pending.take() {
                            return self.select(next);
                        }
                    }
                }
            }
            Paint(id) if id == self.render => return self.render_now(id),
            Rendered(id, output) if id == self.render => {
                match output {
                    Ok(page) => {
                        self.preview = Some(page);
                        self.error.clear();
                    }
                    Err(reason) => self.error = reason,
                }
                return Task::none();
            }
            Switch(..) | Paint(_) | Rendered(..) | Loaded(..) | Refreshed(..) | File(..)
            | Saved(..) | Exported(..) | Save => {
                return Task::none();
            }
            _ if self.busy => return Task::none(),
            _ if self.pending.is_some() && !matches!(action, Escape | Discard | Cancel) => {
                return Task::none();
            }
            Edit(field) => {
                self.editing = field;
                if let Some(key) = field {
                    self.section = if matches!(key, "button" | "note" | "legal") {
                        key
                    } else {
                        "identity"
                    };
                    self.tab = 0;
                    return iced::widget::operation::focus("signature-field");
                }
                return self.paint();
            }
            Escape if self.editing.is_some() => {
                self.editing = None;
                return self.paint();
            }
            Escape if self.pending.is_some() => self.pending = None,
            Escape => return self.exit(),
            Cancel => self.pending = None,
            Discard => {
                if let Some(next) = self.pending.take() {
                    return self.select(next);
                }
            }
            Navigate(next) => {
                self.editing = None;
                if self.dirty() {
                    self.pending = Some(next);
                } else {
                    return self.select(next);
                }
            }
            Tab(index) => {
                self.editing = None;
                self.tab = index;
                self.compact_left = false;
                self.right = true;
            }
            Section(key) => {
                self.editing = None;
                self.tab = 0;
                self.section = key;
                self.compact_left = false;
                self.right = true;
            }
            ToggleLeft(compact) => {
                if compact {
                    self.left = true;
                    self.compact_left = !self.compact_left;
                } else {
                    self.left = !self.left;
                }
                return Task::none();
            }
            ToggleRight(compact) => {
                if compact && self.compact_left {
                    self.compact_left = false;
                    self.right = true;
                } else {
                    self.right = !self.right;
                }
                return Task::none();
            }
            Resize(key, units) => {
                self.remember();
                self.resize = Some((key, self.pointer.x, units, self.draft.design.size(key)));
                return Task::none();
            }
            Pointer(point) => {
                self.pointer = point;
                let Some((key, start, units, initial)) = self.resize else {
                    return Task::none();
                };
                let (min, max) = document::bounds(key);
                let extent = f32::from(initial) + (point.x - start) * units;
                let next = (min..max)
                    .find(|&n| f32::from(n) + 0.5 > extent)
                    .unwrap_or(max);
                self.draft.design.sizes.insert(key.into(), next);
                if self.resize_frame.is_some() {
                    return Task::none();
                }
                self.render = surface::generation();
                self.resize_frame = Some(self.render);
                return self.render_now(self.render);
            }
            Release => {
                if self.resize.take().is_none() {
                    return Task::none();
                }
                self.resize_frame = None;
            }
            StartDrag(index) => {
                self.drag = index;
                return Task::none();
            }
            Dark => self.dark = !self.dark,
            Mobile(mobile) => self.mobile = mobile,
            Zoom(step) => self.zoom = (self.zoom + step).clamp(5, 16),
            Photo(key) => return self.file(Some(key)),
            Export(format) => {
                let session = self.session;
                self.busy = true;
                return Task::perform(files::write(self.draft.clone(), format), move |value| {
                    dispatch(Exported(session, value))
                });
            }
            Undo(redo) => {
                let (from, to) = if redo {
                    (&mut self.redo, &mut self.history)
                } else {
                    (&mut self.history, &mut self.redo)
                };
                if let Some(prev) = from.pop() {
                    to.push(std::mem::replace(&mut self.draft, prev));
                }
            }
            edit => {
                self.remember();
                let doc = &mut self.draft.design;
                match edit {
                    Duplicate => {
                        self.draft.id = None;
                        self.draft.document_id = uuid::Uuid::new_v4();
                        self.draft.name += tr(" copy", " copie");
                        self.draft.rule.clear();
                        self.draft.new_mail = false;
                        self.draft.replies = false;
                    }
                    Field("signature", value) => self.draft.name = value,
                    Field("new", value) => self.draft.new_mail = value == "yes",
                    Field("reply", value) => self.draft.replies = value == "yes",
                    Field("rule", value) => self.draft.rule = value.trim().to_ascii_lowercase(),
                    Field(key, value) => doc.put(key, value),
                    Size(key, value) => {
                        doc.sizes.insert(key.into(), value);
                    }
                    Add => doc.extra.push(Default::default()),
                    Extra(i, second, value) => {
                        if let Some(pair) = doc.extra.get_mut(i) {
                            if second {
                                pair.1 = value;
                            } else {
                                pair.0 = value;
                            }
                        }
                    }
                    Remove(i) if i < doc.extra.len() => {
                        doc.extra.remove(i);
                    }
                    Move(from, to) if from < doc.order.len() && to < doc.order.len() => {
                        let kind = doc.order.remove(from);
                        doc.order.insert(to, kind);
                        self.drag = None;
                    }
                    Layout(layout) => {
                        doc.preset(layout);
                        self.tab = 1;
                    }
                    _ => {}
                }
            }
        }
        self.paint()
    }
}

fn read_error() -> String {
    tr(
        "Cannot load signatures. Reopen the editor.",
        "Chargement impossible. Rouvrez l’éditeur de signatures.",
    )
    .into()
}
fn write_error() -> String {
    tr(
        "Cannot save this signature. Your changes are still open.",
        "Enregistrement impossible. Vos modifications restent ouvertes.",
    )
    .into()
}
async fn load(
    db: Arc<crate::db::Db>,
    client: Arc<ServiceClient>,
    accounts: Vec<Account>,
) -> Result<Vec<Draft>, String> {
    let db = db.read_db_state();
    let rows = rtsk::db::queries_extra::db_get_all_signatures(&db)
        .await
        .map_err(|_| read_error())?;
    let mut list = vec![];
    for account in accounts {
        let docs = client
            .extension_data_list(Some(SIGNATURES.into()), Some(account.id.clone()))
            .await
            .map_err(|_| read_error())?;
        let mut designs = std::collections::HashMap::new();
        for row in docs
            .into_iter()
            .filter(|d| d.account_id.as_ref() == Some(&account.id))
        {
            let Some((id, slot)) = row.entry_id.split_once('.') else {
                continue;
            };
            let (Ok(uuid), Ok(slot), Ok(stored)) = (
                uuid::Uuid::parse_str(id),
                slot.parse::<bool>(),
                serde_json::from_str::<Stored>(&row.payload_json),
            ) else {
                continue;
            };
            designs.insert(stored.fingerprint.clone(), (uuid, !slot, stored));
        }
        for entry in rows.iter().filter(|s| s.account_id == account.id) {
            let id = key(&entry.body_html);
            let (document_id, next_slot, design, rule) = match designs
                .remove(&id)
                .and_then(|(uuid, slot, doc)| Some((uuid, slot, doc.restore(&entry.body_html)?)))
            {
                Some((document_id, next_slot, stored)) => {
                    (document_id, next_slot, stored.design, stored.rule)
                }
                _ => {
                    let mut design = Design::default();
                    design.put(
                        "source",
                        crate::signature_html::strip_route(&entry.body_html).to_owned(),
                    );
                    (
                        uuid::Uuid::new_v4(),
                        false,
                        design,
                        existing_rule(&entry.body_html),
                    )
                }
            };
            list.push(Draft {
                document_id,
                next_slot,
                saved_hash: id,
                id: Some(entry.id.clone()),
                account: entry.account_id.clone(),
                name: entry.name.clone(),
                design,
                rule,
                new_mail: entry.is_default != 0,
                replies: entry.is_reply_default != 0,
            });
        }
    }
    Ok(list)
}
fn check_document_size(document: &Value) -> Result<(), String> {
    if serde_json::to_vec(document).map_err(|_| invalid())?.len() > document::LIMIT {
        return Err(tr(
            "Mailbox sync exceeds 2 MiB. Reduce the size of your images.",
            "La synchronisation de la boîte dépasse 2 Mio. Réduisez la taille des images.",
        )
        .into());
    }
    Ok(())
}
async fn store(
    client: Arc<ServiceClient>,
    draft: Draft,
    graph_db: Option<Arc<crate::db::Db>>,
    baseline: (String, bool, bool),
) -> Result<(String, String), String> {
    use service_api::{ExtensionDataSetParams, SignatureCreateParams, SignatureUpdateParams};
    let design = draft.design;
    design.validate()?;
    if draft.name.trim().is_empty()
        || draft.name.len() > 128
        || (!draft.rule.is_empty() && !valid_rule(&draft.rule))
        || (!design.get("button").is_empty() && design.get("url").is_empty())
        || (design.plain().trim().is_empty()
            && document::MEDIA.iter().all(|key| design.get(key).is_empty())
            && design.get("source").is_empty())
    {
        return Err(invalid());
    }
    let html = storage_html(&design, &draft.rule)?;
    let plain = design.plain();
    let entry_id = format!("{}.{}", draft.document_id, draft.next_slot);
    let payload_json =
        serde_json::to_string(&Stored::pack(design, draft.rule, &html)).map_err(|_| invalid())?;
    if let Some(db) = graph_db {
        let rows = rtsk::db::queries_extra::db_get_all_signatures(&db.read_db_state())
            .await
            .map_err(|_| read_error())?;
        if let Some(id) = &draft.id
            && !rows.iter().any(|row| {
                row.account_id == draft.account
                    && row.id == *id
                    && row.name == baseline.0
                    && (row.is_default != 0) == baseline.1
                    && (row.is_reply_default != 0) == baseline.2
                    && key(&row.body_html) == draft.saved_hash
            })
        {
            return Err(tr(
                "This signature changed on another device. Duplicate it to keep your edits.",
                "Cette signature a changé sur un autre appareil. Dupliquez-la pour conserver vos modifications.",
            ).into());
        }
        let mut signatures = vec![
            serde_json::json!({"id":draft.id.as_deref().unwrap_or("00000000-0000-0000-0000-000000000000"),"name":draft.name,"body_html":html,"body_text":plain,"is_default":draft.new_mail,"is_reply_default":draft.replies,"sort_order":i64::MAX}),
        ];
        for row in rows.iter().filter(|row| {
            row.account_id == draft.account
                && draft.id.as_ref() != Some(&row.id)
                && row.source != "gmail_sync"
        }) {
            signatures.push(serde_json::json!({"id":row.server_id.as_ref().unwrap_or(&row.id),"name":row.name,"body_html":row.body_html,"body_text":row.body_text,"is_default":row.is_default!=0,"is_reply_default":row.is_reply_default!=0,"sort_order":row.sort_order}));
        }
        check_document_size(&serde_json::json!({"version":1,"signatures":signatures}))?;
        let docs = client
            .extension_data_list(None, Some(draft.account.clone()))
            .await
            .map_err(|_| read_error())?;
        let mut entries = vec![
            serde_json::json!({"namespace":SIGNATURES,"entry_id":entry_id,"payload_json":payload_json}),
        ];
        for doc in docs
            .iter()
            .filter(|doc| doc.namespace != SIGNATURES || doc.entry_id != entry_id)
        {
            entries.push(serde_json::json!({"namespace":doc.namespace,"entry_id":doc.entry_id,"payload_json":doc.payload_json}));
        }
        check_document_size(&serde_json::json!({"version":1,"entries":entries}))?;
    }
    client
        .extension_data_set(ExtensionDataSetParams {
            namespace: SIGNATURES.into(),
            account_id: Some(draft.account.clone()),
            entry_id,
            payload_json,
        })
        .await
        .map_err(|_| write_error())?;
    let saved_hash = key(&html);
    if let Some(id) = draft.id {
        client
            .update_signature(SignatureUpdateParams {
                id: id.clone(),
                name: Some(draft.name),
                body_html: Some(html),
                body_text: Some(plain),
                is_default: Some(draft.new_mail),
                is_reply_default: Some(draft.replies),
            })
            .await
            .map_err(|_| write_error())?;
        Ok((id, saved_hash))
    } else {
        client
            .create_signature(SignatureCreateParams {
                account_id: draft.account,
                name: draft.name,
                body_html: html,
                body_text: Some(plain),
                is_default: draft.new_mail,
                is_reply_default: draft.replies,
            })
            .await
            .map(|id| (id, saved_hash))
            .map_err(|_| write_error())
    }
}
impl ReadyApp {
    pub(crate) fn reload_synced_signatures(&mut self) -> Task<Message> {
        let Some(editor) = self.side_panel.studio.signatures.as_mut() else {
            return Task::none();
        };
        let Some(client) = self.service_client.clone() else {
            return Task::none();
        };
        if editor.busy || editor.dirty() || editor.pending.is_some() {
            return Task::none();
        }
        let token = surface::generation();
        editor.refresh = Some(token);
        Task::perform(
            load(Arc::clone(&self.db), client, editor.accounts.clone()),
            move |answer| dispatch(Action::Refreshed(token, answer)),
        )
    }

    pub(super) fn launch_signatures(&mut self, ui: &Value) -> Task<Message> {
        if !valid_description(ui) {
            return Task::none();
        }
        let accounts: Vec<_> = self
            .sidebar
            .accounts
            .iter()
            .map(|a| Account {
                id: a.id.clone(),
                email: a.email.clone(),
                name: a.display_name.clone().unwrap_or_default(),
            })
            .collect();
        let active = self
            .template_account()
            .and_then(|id| accounts.iter().find(|a| a.id == id))
            .or_else(|| accounts.first());
        let (Some(account), Some(client)) = (active, self.service_client.clone()) else {
            self.status = tr(
                "Connect a mailbox first",
                "Connectez d'abord une boîte mail",
            )
            .to_owned();
            return Task::none();
        };
        let mut editor = Editor::new(accounts.clone(), Draft::new(account));
        editor.busy = true;
        let session = editor.session;
        self.side_panel.studio = Studio {
            open: true,
            extension: SIGNATURES.into(),
            signatures: Some(Box::new(editor)),
            ..Studio::default()
        };
        Task::perform(
            load(Arc::clone(&self.db), client, accounts),
            move |answer| dispatch(Action::Loaded(session, answer)),
        )
    }
    pub(super) fn update_signatures_editor(&mut self, action: Action) -> Task<Message> {
        let Some(editor) = self.side_panel.studio.signatures.as_mut() else {
            return Task::none();
        };
        if let Action::Switch(session, event) = action {
            if editor.session != session || editor.busy {
                return Task::none();
            }
            self.side_panel.studio = Studio::default();
            self.side_panel.library_open = false;
            return Task::batch([
                crate::handlers::signatures::load_signatures_async(&self.db)
                    .map(Message::SignatureOp),
                self.handle_studio(*event),
            ]);
        }
        if !editor.busy
            && matches!(action, Action::Discard)
            && (editor.pending.is_none() || matches!(editor.pending, Some(Next::Close)))
        {
            self.side_panel.studio = Studio::default();
            self.side_panel.library_open = false;
            return crate::handlers::signatures::load_signatures_async(&self.db)
                .map(Message::SignatureOp);
        }
        if matches!(action, Action::Save) && !editor.busy {
            let Some(client) = self.service_client.clone().filter(|_| {
                self.window.extensions.shortcut_label(SIGNATURES).is_some()
                    && self
                        .sidebar
                        .accounts
                        .iter()
                        .any(|a| a.id == editor.draft.account)
            }) else {
                editor.notice = tr(
                    "Account or extension unavailable",
                    "Compte ou extension indisponible",
                )
                .into();
                return Task::none();
            };
            editor.refresh = None;
            editor.busy = true;
            let session = editor.session;
            return Task::perform(
                store(
                    client,
                    editor.draft.clone(),
                    self.sidebar
                        .accounts
                        .iter()
                        .any(|a| a.id == editor.draft.account && a.provider == "graph")
                        .then(|| Arc::clone(&self.db)),
                    (
                        editor.original.name.clone(),
                        editor.original.new_mail,
                        editor.original.replies,
                    ),
                ),
                move |answer| dispatch(Action::Saved(session, answer)),
            );
        }
        editor.change(action)
    }
}
