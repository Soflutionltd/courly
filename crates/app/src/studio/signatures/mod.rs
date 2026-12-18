//! Native signature workspace. Only the mail fragment travels to recipients.
mod catalog;
mod document;
mod files;
mod inline;
#[cfg(feature = "dev-seed")]
pub(crate) mod smoke;
mod social;
#[cfg(test)]
mod tests;
mod view;
use super::{
    Event, Studio, message,
    surface::{self, Painting, tr},
};
use crate::{Message, ReadyApp, extension_store::SIGNATURES, service_client::ServiceClient};
use document::{Design, LAYOUTS, invalid};
use iced::{Task, widget::text_editor};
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
    #[serde(default)]
    name: String,
    #[serde(default)]
    revision: u64,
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
            name: String::new(),
            revision: 0,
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
    Opening(text_editor::Action),
    Inline(&'static str, text_editor::Action),
    Html(text_editor::Action),
    ConvertHtml,
    Field(&'static str, String),
    Size(&'static str, u16),
    Add,
    Extra(usize, bool, String),
    Remove(usize),
    Move(usize, usize),
    StartDrag(Option<usize>),
    Layout(&'static str),
    Template(usize),
    Gallery(u64, Result<Arc<Painting>, String>),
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
    CopyBody,
    Copied(u64, bool),
    ApplyToDraft,
    Search(String),
    ToggleFolder(String),
    FolderField,
    RemoveNetwork(&'static str),
    TextLine(&'static str, usize, Option<String>),
    ToggleLeft(bool),
    ToggleRight(bool),
    Pointer(iced::Point),
    Resize(&'static str, f32),
    Release,
}
fn text_section(key: &'static str) -> &'static str {
    match key {
        "button" | "note" | "legal" | "eco" => key,
        _ => "identity",
    }
}

pub fn dispatch(action: Action) -> Message {
    message(Event::Signatures(Box::new(action)))
}
pub struct Editor {
    accounts: Vec<Account>,
    list: Vec<Draft>,
    query: String,
    collapsed: std::collections::BTreeSet<String>,
    editing_folder: bool,
    opening: text_editor::Content,
    inline: text_editor::Content,
    idle: text_editor::Content,
    html: text_editor::Content,
    target: Option<(iced::window::Id, String)>,
    requested_id: Option<String>,
    create_on_load: bool,
    loading: bool,
    from_settings: bool,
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
    gallery: Vec<Arc<Painting>>,
    loading_gallery: bool,
    error: String,
    drag: Option<usize>,
    editing: Option<&'static str>,
    compact_left: bool,
    pointer: iced::Point,
    resize: Option<(&'static str, f32, f32, u16)>,
    resize_frame: Option<u64>,
    inline_frame: Option<u64>,
    left: bool,
    right: bool,
    thumbnails: std::cell::RefCell<view::Thumbnails>,
}
impl Editor {
    fn new(accounts: Vec<Account>, draft: Draft) -> Self {
        Self {
            accounts,
            list: vec![],
            query: String::new(),
            collapsed: Default::default(),
            editing_folder: false,
            inline: text_editor::Content::new(),
            idle: text_editor::Content::new(),
            opening: text_editor::Content::with_text(draft.design.get("opening")),
            html: text_editor::Content::with_text(draft.design.get("source")),
            target: None,
            requested_id: None,
            create_on_load: false,
            loading: false,
            from_settings: false,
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
            gallery: vec![],
            loading_gallery: false,
            error: String::new(),
            drag: None,
            editing: None,
            compact_left: false,
            pointer: iced::Point::ORIGIN,
            resize: None,
            resize_frame: None,
            inline_frame: None,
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
        self.opening = text_editor::Content::with_text(draft.design.get("opening"));
        self.html = text_editor::Content::with_text(draft.design.get("source"));
        self.editing_folder = false;
        self.collapsed.remove(draft.design.get("folder"));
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
        self.inline_frame = None;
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
        let field = self.editing;
        Task::perform(
            async move {
                tokio::task::spawn_blocking(move || {
                    let html = design.preview_field(dark, mobile, field)?;
                    Ok(Arc::new(surface::paint_document(&html, width, zoom, true)))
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
                    if self.from_settings {
                        self.tab = 3;
                        self.right = true;
                        self.compact_left = false;
                    }
                }
            }
            Next::Account(id) => {
                self.query.clear();
                self.collapsed.clear();
                let desired = self.requested_id.take();
                if let Some(account) = self.accounts.iter().find(|a| a.id == id) {
                    if desired.is_some()
                        && !self
                            .list
                            .iter()
                            .any(|entry| entry.account == id && entry.id == desired)
                    {
                        self.replace(Draft::new(account));
                        self.notice = tr(
                            "This signature is no longer available.",
                            "Cette signature n’est plus disponible.",
                        )
                        .into();
                        return self.paint();
                    }
                    self.replace(
                        self.list
                            .iter()
                            .filter(|s| s.account == id)
                            .min_by_key(|s| (desired.is_none() || s.id != desired, !s.new_mail))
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
        self.render = surface::generation();
        self.inline_frame = None;
        Task::batch([self.render_now(self.render), self.next_preview()])
    }
    fn media_target(&self, key: &'static str) -> files::MediaTarget {
        let (width, zoom) = self.dimensions();
        files::MediaTarget {
            key,
            design: self.draft.design.clone(),
            width,
            zoom,
            dark: self.dark,
            mobile: self.mobile,
        }
    }
    fn next_preview(&mut self) -> Task<Message> {
        let index = self.gallery.len();
        if self.tab != 3 || index >= catalog::COLLECTION.len() || self.loading_gallery {
            return Task::none();
        }
        let session = self.session;
        self.loading_gallery = true;
        Task::perform(
            async move {
                tokio::task::spawn_blocking(move || catalog::preview(index))
                    .await
                    .map_err(|_| invalid())?
            },
            move |answer| dispatch(Action::Gallery(session, answer)),
        )
    }
    fn reset_inspector() -> Task<Message> {
        use iced::widget::operation::{AbsoluteOffset, Animation, scroll_to};
        scroll_to(
            "signature-inspector",
            AbsoluteOffset {
                x: None,
                y: Some(0.),
            },
            Animation::Instant,
        )
    }
    fn file(&mut self, media: Option<&'static str>) -> Task<Message> {
        self.busy = true;
        let session = self.session;
        let target = media.map(|key| self.media_target(key));
        Task::perform(files::read(target), move |value| {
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
                self.loading = false;
                self.busy = false;
                match answer {
                    Ok(list) => {
                        self.list = list;
                        if std::mem::take(&mut self.create_on_load) {
                            return self.select(Next::New);
                        }
                        return self.select(Next::Account(self.draft.account.clone()));
                    }
                    Err(error) => self.notice = error,
                }
            }
            File(session, answer) if session == self.session => {
                self.busy = false;
                match answer {
                    Ok(Some(files::Import::Asset(key, src, page))) => {
                        self.remember();
                        self.draft.design.put(key, src);
                        self.editing = None;
                        self.section = key;
                        self.compact_left = false;
                        self.right = true;
                        self.tab = 0;
                        self.render = surface::generation();
                        self.inline_frame = None;
                        use iced::widget::operation::{AbsoluteOffset, Animation, scroll_to};
                        let left = page
                            .areas
                            .iter()
                            .find(|(id, _)| document::TARGETS.get(*id) == Some(&key))
                            .map(|(_, rect)| rect.x);
                        self.preview = Some(page);
                        self.error.clear();
                        return Task::batch([
                            Self::reset_inspector(),
                            scroll_to(
                                "signature-preview",
                                AbsoluteOffset { x: left, y: None },
                                Animation::Instant,
                            ),
                            iced::advanced::widget::operate(
                                crate::ui::scroll_to_child::scroll_to_child(
                                    "signature-preview".into(),
                                    "signature-selected-media".into(),
                                    -crate::ui::layout::SPACE_LG,
                                ),
                            ),
                        ]);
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
                            self.opening = text_editor::Content::with_text(design.get("opening"));
                            self.html = text_editor::Content::with_text(design.get("source"));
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
                            if item.id == self.draft.id && item.account == self.draft.account {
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
            Gallery(session, answer) => {
                if session == self.session {
                    self.loading_gallery = false;
                    match answer {
                        Ok(page) => {
                            self.gallery.push(page);
                            return self.next_preview();
                        }
                        Err(error) => self.notice = error,
                    }
                }
                return Task::none();
            }
            Paint(id) if id == self.render => return self.render_now(id),
            Rendered(id, output) if id == self.render || Some(id) == self.inline_frame => {
                if Some(id) == self.inline_frame {
                    self.inline_frame = None;
                    if id != self.render {
                        self.inline_frame = Some(self.render);
                        return self.render_now(self.render);
                    }
                }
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
            Inline(key, action) => return self.inline_action(key, action),
            Edit(field) => {
                self.editing = field;
                if let Some(key) = field {
                    self.inline = text_editor::Content::with_text(self.label(key));
                    self.section = text_section(key);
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
            CopyBody => match self
                .draft
                .design
                .check_ready()
                .and_then(|()| self.draft.design.render(false, false))
            {
                Ok(html) => {
                    let session = self.session;
                    return iced::clipboard::write(iced::advanced::clipboard::Content::Html(html))
                        .map(move |answer| dispatch(Copied(session, answer.is_ok())));
                }
                Err(reason) => self.notice = reason,
            },
            Copied(session, ok) if session == self.session => {
                self.notice = if ok {
                    tr("Signature copied", "Signature copiée")
                } else {
                    tr(
                        "Could not copy the signature",
                        "Copie de la signature impossible",
                    )
                }
                .into();
            }
            Copied(..) | ApplyToDraft => return Task::none(),
            Search(value) => {
                self.query = value;
                return Task::none();
            }
            ToggleFolder(folder) => {
                if !self.collapsed.remove(&folder) {
                    self.collapsed.insert(folder);
                }
                return Task::none();
            }
            FolderField => {
                self.editing_folder = !self.editing_folder;
                return Task::none();
            }
            Tab(index) => {
                self.editing = None;
                self.tab = index;
                self.compact_left = false;
                self.right = true;
                return Task::batch([Self::reset_inspector(), self.next_preview()]);
            }
            Template(index) => {
                let Some(template) = catalog::COLLECTION.get(index) else {
                    self.notice = invalid();
                    return Task::none();
                };
                self.remember();
                template.apply(&mut self.draft.design);
                self.editing = None;
                self.tab = 0;
                self.section = "identity";
                self.inline_frame = None;
                self.render = surface::generation();
                return Task::batch([Self::reset_inspector(), self.render_now(self.render)]);
            }
            Opening(action) => {
                let too_long = || {
                    tr(
                    "Shorten the sign-off. The last change was not applied.",
                    "Raccourcissez la formule de politesse. La dernière modification n’a pas été appliquée.",
                ).to_owned()
                };
                if matches!(&action, text_editor::Action::Edit(text_editor::Edit::Paste(value)) if value.len() > document::FIELD_LIMIT)
                {
                    self.notice = too_long();
                    return Task::none();
                }
                let edit = action.is_edit();
                self.opening.perform(action);
                if edit {
                    let value = self.opening.text();
                    let previous = self.draft.design.get("opening");
                    if value.len() > document::FIELD_LIMIT {
                        self.opening = text_editor::Content::with_text(previous);
                        self.notice = too_long();
                        return Task::none();
                    }
                    if value != previous {
                        self.remember();
                        if value.is_empty() {
                            self.draft.design.fields.remove("opening");
                        } else {
                            self.draft.design.put("opening", value);
                        }
                    }
                }
                if self.editing.take().is_some() {
                    return self.paint();
                }
                return Task::none();
            }
            Html(action) => {
                let edit = matches!(action, text_editor::Action::Edit(_));
                if matches!(&action, text_editor::Action::Edit(text_editor::Edit::Paste(value)) if value.len() > document::LIMIT)
                {
                    self.notice = invalid();
                    return Task::none();
                }
                self.html.perform(action);
                if !edit {
                    return Task::none();
                }
                let source = self.html.text();
                if source.len() > document::LIMIT {
                    self.html = text_editor::Content::with_text(self.draft.design.get("source"));
                    self.notice = invalid();
                    return Task::none();
                }
                self.remember();
                self.draft.design.put("source", source);
            }
            ConvertHtml => {
                if let Err(message) = self.draft.design.check_ready() {
                    self.notice = message;
                    return Task::none();
                }
                let Ok(source) = self.draft.design.render(false, false) else {
                    self.notice = invalid();
                    return Task::none();
                };
                if !rtsk::provider::html_sanitizer::supported_template(&source) {
                    self.notice = invalid();
                    return Task::none();
                }
                self.remember();
                let mut design = Design::default();
                design.put("folder", self.draft.design.get("folder").to_owned());
                self.opening = text_editor::Content::new();
                self.html = text_editor::Content::with_text(&source);
                design.put("source", source);
                self.draft.design = design;
            }
            Section(key) => {
                let was_editing = self.editing.take().is_some();
                self.tab = 0;
                self.section = key;
                self.compact_left = false;
                self.right = true;
                if was_editing {
                    return Task::batch([Self::reset_inspector(), self.paint()]);
                }
                return Self::reset_inspector();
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
                self.inline_frame = None;
                self.editing = None;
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
            Photo(key) => {
                self.editing = None;
                self.section = key;
                self.tab = 0;
                self.compact_left = false;
                self.right = true;
                return Task::batch([Self::reset_inspector(), self.file(Some(key))]);
            }
            Export(format) => {
                let session = self.session;
                self.busy = true;
                return Task::perform(files::write(self.draft.clone(), format), move |value| {
                    dispatch(Exported(session, value))
                });
            }
            Undo(redo) => {
                self.editing = None;
                let (from, to) = if redo {
                    (&mut self.redo, &mut self.history)
                } else {
                    (&mut self.history, &mut self.redo)
                };
                if let Some(prev) = from.pop() {
                    to.push(std::mem::replace(&mut self.draft, prev));
                    self.opening =
                        text_editor::Content::with_text(self.draft.design.get("opening"));
                    self.html = text_editor::Content::with_text(self.draft.design.get("source"));
                }
            }
            edit => {
                self.editing = None;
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
                    TextLine(key, index, value) => {
                        let mut lines: Vec<_> =
                            doc.get(key).split('\n').map(str::to_owned).collect();
                        match value {
                            Some(line) if index == usize::MAX => lines.push(line),
                            Some(line) if index < lines.len() => lines[index] = line,
                            None if index < lines.len() => {
                                lines.remove(index);
                            }
                            _ => return Task::none(),
                        }
                        doc.put(key, lines.join("\n"));
                    }
                    RemoveNetwork(key) => {
                        if let Some(network) = social::NETWORKS.iter().find(|n| n.key == key) {
                            doc.fields.remove(key);
                            doc.fields.remove(network.color_key);
                        }
                    }
                    Field("url", value) => {
                        if !doc.fields.contains_key("banner_url") {
                            doc.put("banner_url", doc.get("url").to_owned());
                        }
                        doc.put("url", value);
                    }
                    Field(key, value) if social::NETWORKS.iter().any(|n| n.key == key) => {
                        if doc.get("social_mode").is_empty() {
                            doc.put("social_mode", "brand");
                        }
                        doc.put(key, value);
                    }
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
    use iced::futures::{StreamExt, stream};
    // Keep requests mailbox-scoped and ordered. Empty mailboxes have nothing to restore.
    let mut list = vec![];
    let active = accounts
        .into_iter()
        .filter(|account| rows.iter().any(|entry| entry.account_id == account.id));
    let requests = stream::iter(active)
        .map(|account| {
            let client = Arc::clone(&client);
            async move {
                let docs = client
                    .extension_data_list(Some(SIGNATURES.into()), Some(account.id.clone()))
                    .await
                    .map_err(|_| read_error())?;
                Ok::<_, String>((account, docs))
            }
        })
        .buffered(3);
    iced::futures::pin_mut!(requests);
    while let Some(answer) = requests.next().await {
        let (account, docs) = answer?;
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
            designs
                .entry(stored.fingerprint.clone())
                .or_insert_with(Vec::new)
                .push((uuid, !slot, stored));
        }
        let mut used = std::collections::HashSet::new();
        let mut counts = std::collections::HashMap::new();
        let entries = rows
            .iter()
            .filter(|s| s.account_id == account.id)
            .map(|entry| (entry, key(&entry.body_html)))
            .collect::<Vec<_>>();
        for (entry, id) in &entries {
            *counts.entry((&entry.name, id.clone())).or_insert(0usize) += 1;
        }
        for (entry, id) in entries {
            // Equal HTML can belong to distinct copies or revisions with different folders.
            let (document_id, next_slot, design, rule) = match designs
                .get_mut(&id)
                .and_then(|versions| {
                    if counts.get(&(&entry.name, id.clone())) != Some(&1) {
                        return None;
                    }
                    let mut matching = versions.iter().enumerate().filter(|(_, (uuid, _, doc))| {
                        !used.contains(uuid)
                            && (doc.name == entry.name
                                || doc.name.is_empty() && versions.len() == 1)
                    });
                    let (mut index, (first, _, initial)) = matching.next()?;
                    let mut newest = initial.revision;
                    for (i, (uuid, _, doc)) in matching {
                        if first != uuid {
                            return None;
                        }
                        if doc.revision > newest {
                            index = i;
                            newest = doc.revision;
                        }
                    }
                    Some(versions.swap_remove(index))
                })
                .and_then(|(uuid, slot, doc)| Some((uuid, slot, doc.restore(&entry.body_html)?)))
            {
                Some((document_id, next_slot, stored)) => {
                    used.insert(document_id);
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
    db: Arc<crate::db::Db>,
    graph: bool,
    baseline: (String, bool, bool),
) -> Result<(String, String), String> {
    use service_api::{ExtensionDataSetParams, SignatureCreateParams, SignatureUpdateParams};
    let design = draft.design;
    design.validate()?;
    design.check_ready()?;
    if draft.name.trim().is_empty()
        || draft.name.len() > 128
        || (!draft.rule.is_empty() && !valid_rule(&draft.rule))
    {
        return Err(invalid());
    }
    let html = storage_html(&design, &draft.rule)?;
    let plain = design.plain();
    let entry_id = format!("{}.{}", draft.document_id, draft.next_slot);
    let mut stored = Stored::pack(design, draft.rule, &html);
    stored.name = draft.name.clone();
    stored.revision = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| write_error())?
        .as_millis()
        .try_into()
        .map_err(|_| write_error())?;
    let payload_json = serde_json::to_string(&stored).map_err(|_| invalid())?;
    let rows = rtsk::db::queries_extra::db_get_all_signatures(&db.read_db_state())
        .await
        .map_err(|_| read_error())?;
    if rows.iter().any(|row| {
        row.account_id == draft.account
            && Some(&row.id) != draft.id.as_ref()
            && row.name == draft.name
            && row.body_html == html
    }) {
        return Err(tr(
            "Use a different name for this copy.",
            "Donnez un autre nom à cette copie.",
        )
        .into());
    }
    if graph {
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
        editor.target = self
            .inline_compose_for_selected_thread()
            .and_then(|(window, state)| Some((window, state.from_account.as_ref()?.email.clone())));
        editor.from_settings = self.show_settings;
        editor.loading = true;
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
    pub(crate) fn signature_details(&mut self) -> Task<Message> {
        use crate::ui::settings::{SettingsMessage, SignatureDetail, Tab};
        if !self.show_settings
            || self.settings.active_tab != Tab::Signatures
            || self
                .settings
                .extensions
                .shortcut_label(SIGNATURES)
                .is_none()
        {
            return Task::none();
        }
        let Some(client) = self.service_client.clone() else {
            return Task::none();
        };
        let Some(account) = self.settings.signature_account() else {
            return Task::none();
        };
        let sender = Account {
            id: account.id.clone(),
            email: account.email.clone(),
            name: account.display_name.clone().unwrap_or_default(),
        };
        let request = uuid::Uuid::new_v4();
        self.settings.signature_page.request = Some(request);
        let db = Arc::clone(&self.db);
        Task::perform(
            async move {
                let entries = load(db, client, vec![sender]).await?;
                Ok(entries
                    .into_iter()
                    .filter_map(|entry| {
                        let thumbnail = ["photo", "logo", "banner"]
                            .iter()
                            .find_map(|field| document::asset_bytes(entry.design.get(field)))
                            .map(iced::widget::image::Handle::from_bytes);
                        Some((
                            entry.id?,
                            SignatureDetail {
                                folder: entry.design.get("folder").trim().to_owned(),
                                thumbnail,
                            },
                        ))
                    })
                    .collect())
            },
            move |answer| Message::Settings(SettingsMessage::SignatureDetails(request, answer)),
        )
    }

    pub(crate) fn open_settings_signature(&mut self, id: Option<String>) -> Task<Message> {
        let account = if let Some(ref key) = id {
            let Some(sig) = self.settings.signatures.iter().find(|sig| &sig.id == key) else {
                return crate::handlers::signatures::load_signatures_async(&self.db)
                    .map(Message::SignatureOp);
            };
            sig.account_id.clone()
        } else {
            let Some(account) = self
                .sidebar
                .accounts
                .iter()
                .find(|a| a.id == self.settings.signature_page.account)
                .or_else(|| {
                    self.sidebar
                        .selected_account_index()
                        .and_then(|i| self.sidebar.accounts.get(i))
                })
                .or_else(|| self.sidebar.accounts.first())
            else {
                return Task::none();
            };
            account.id.clone()
        };
        let open = self.open_panel_extension(SIGNATURES.into());
        let Some(editor) = self.side_panel.studio.signatures.as_mut() else {
            return open;
        };
        if editor.dirty() || editor.pending.is_some() {
            editor.notice = tr(
                "Save or discard the current edits first.",
                "Enregistrez ou abandonnez les modifications en cours.",
            )
            .into();
            return open;
        }
        let Some(sender) = editor.accounts.iter().find(|a| a.id == account) else {
            return open;
        };
        if editor.busy && !editor.loading {
            return open;
        }
        editor.from_settings = true;
        editor.target = None;
        editor.requested_id = id;
        if editor.busy {
            editor.create_on_load = editor.requested_id.is_none();
            editor.replace(Draft::new(sender));
            return open;
        }
        let select = if editor.requested_id.is_some() {
            Next::Account(account)
        } else {
            editor.replace(Draft::new(sender));
            Next::New
        };
        Task::batch([open, editor.select(select)])
    }

    pub(crate) fn edit_draft_signature(
        &mut self,
        window: iced::window::Id,
        account: String,
        email: String,
        signature: Option<String>,
    ) -> Task<Message> {
        let open = self.open_panel_extension(SIGNATURES.into());
        if let Some(editor) = self.side_panel.studio.signatures.as_mut() {
            if editor.dirty() || editor.pending.is_some() {
                editor.notice = tr(
                    "Save or discard the current edits first.",
                    "Enregistrez ou abandonnez les modifications en cours.",
                )
                .into();
                return open;
            }
            if let Some(sender) = editor.accounts.iter().find(|a| a.id == account) {
                if editor.busy && !editor.loading {
                    return open;
                }
                editor.from_settings = false;
                editor.create_on_load = false;
                editor.target = Some((window, email));
                editor.requested_id = signature;
                if editor.busy {
                    if editor.list.is_empty() {
                        editor.replace(Draft::new(sender));
                    }
                } else {
                    return Task::batch([open, editor.select(Next::Account(account))]);
                }
            }
        }
        open
    }
    fn use_signature_in_draft(&mut self) -> Task<Message> {
        use crate::pop_out::{
            PopOutWindow,
            compose::{ComposeMode, ComposeState},
        };
        let Some(editor) = self.side_panel.studio.signatures.as_mut() else {
            return Task::none();
        };
        if editor.busy
            || editor.pending.is_some()
            || self.window.extensions.shortcut_label(SIGNATURES).is_none()
        {
            return Task::none();
        }
        let doc = &editor.draft.design;
        let body = match doc.check_ready().and_then(|()| doc.render(false, false)) {
            Ok(html) => html,
            Err(error) => {
                editor.notice = error;
                return Task::none();
            }
        };
        let account = editor.draft.account.clone();
        let signature = editor.draft.id.clone();
        let mut open = Task::none();
        let (window, email) = if let Some((window, email)) = editor.target.clone() {
            if !matches!(self.pop_out_windows.get(&window), Some(PopOutWindow::Compose(state))
                if !state.sending
                    && state.from_account.as_ref().is_some_and(|sender|
                        sender.id == account && sender.email.eq_ignore_ascii_case(&email))
                    && (!state.inline || self.inline_compose == Some(window)))
            {
                editor.notice = tr(
                    "Reopen Signature from a draft with this sender.",
                    "Rouvrez Signature depuis un brouillon avec cette adresse d’envoi.",
                )
                .into();
                return Task::none();
            }
            (window, email)
        } else {
            if self.inline_compose.is_some() {
                editor.notice = tr(
                    "Open Signature from the draft first.",
                    "Ouvrez Signature depuis le brouillon.",
                )
                .into();
                return Task::none();
            }
            let Some(sender) = self.sidebar.accounts.iter().find(|a| a.id == account) else {
                return Task::none();
            };
            let email = sender.email.clone();
            let state = ComposeState::new(&self.sidebar.accounts)
                .with_from(Some(&(account.clone(), sender.email.clone())));
            open = self.open_inline_compose(state, ComposeMode::New);
            let Some(window) = self.inline_compose else {
                return open;
            };
            if let Some(editor) = self.side_panel.studio.signatures.as_mut() {
                editor.target = Some((window, email.clone()));
            }
            (window, email)
        };
        let apply = self.set_draft_signature(window, &account, &email, signature, Some(body));
        if let Some(editor) = self.side_panel.studio.signatures.as_mut() {
            editor.from_settings = false;
        }
        let show = self.show_mail_view();
        let focus = if self.inline_compose == Some(window) {
            self.main_window_id
        } else {
            window
        };
        Task::batch([open, show, apply, iced::window::gain_focus(focus)])
    }
    pub(super) fn update_signatures_editor(&mut self, action: Action) -> Task<Message> {
        if matches!(action, Action::ApplyToDraft) {
            return self.use_signature_in_draft();
        }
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
            if editor.from_settings {
                self.settings.signature_page.account = editor.draft.account.clone();
                self.settings.signature_page.selected = editor.draft.id.clone();
                self.settings.signature_page.choosing = false;
                self.settings.signature_page.more = false;
                self.show_settings = true;
            }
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
                    Arc::clone(&self.db),
                    self.sidebar
                        .accounts
                        .iter()
                        .any(|a| a.id == editor.draft.account && a.provider == "graph"),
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
