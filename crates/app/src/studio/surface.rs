use super::{
    document::{self, Node},
    *,
};
use crate::ui::side_panel::templates::{Editor, TemplatesMessage as Format};
use base64::{Engine, engine::general_purpose::STANDARD};
use iced::{
    Point, Rectangle,
    widget::{image::Handle, text_editor},
};
use std::sync::Arc;
pub(crate) fn dispatch(action: Action) -> Message {
    message(Event::Ui(Box::new(action)))
}
pub(super) fn reply(_: window::Id, payload: Value) -> Task<Message> {
    Task::done(message(Event::Reply(Arc::new(payload))))
}
fn request(payload: &Value) -> Task<Message> {
    Task::done(message(Event::Request(payload.to_string())))
}
pub(super) fn string(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}
pub(super) fn items(v: &Value) -> &[Value] {
    v.as_array().map_or(&[], Vec::as_slice)
}
pub(crate) fn tr(en: &'static str, fr: &'static str) -> &'static str {
    if rust_i18n::locale().starts_with("fr") {
        fr
    } else {
        en
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Library,
    Visual,
    Rich,
    Code,
    Plain,
}
#[derive(Debug, Clone, Copy)]
pub enum Operation {
    Up,
    Down,
    Duplicate,
    Remove,
}
#[derive(Debug, Clone)]
pub enum Action {
    Escape,
    Exit(bool),
    Save,
    Discard,
    Cancel,
    Confirm,
    Mode(Mode),
    New(Mode),
    Open(usize, usize),
    Restore,
    Query(String),
    Folder(usize),
    Favorite(String),
    Name(String),
    Subject(String),
    Scope(String),
    Host(&'static str),
    Use,
    Fill(usize, String),
    Preview,
    Mobile(bool),
    Zoom(i16),
    Undo(bool),
    Panel(bool),
    Tab(usize),
    Properties(bool),
    Format(Box<Format>),
    Source(text_editor::Action),
    Select(usize),
    Deselect,
    Edit,
    EndEdit,
    Block(Operation),
    Field(&'static str, String),
    Variable(String),
    Custom(String),
    Add(String),
    Pick(String),
    Picked(u64, String, Result<Vec<String>, String>),
    Grab(String),
    Drop(usize),
    Release,
    Resize(i8, i8),
    Pointer(Point),
    Render(u64),
    Rendered(u64, Result<Arc<Painting>, String>),
    Recover(u64),
    Quick(usize, usize),
    Align(&'static str),
    Full,
    Link(String),
    ApplyLink,
    Lock,
    Screen(usize),
}
#[derive(Debug)]
pub struct Painting {
    pub text: Vec<mail_html::TextLine>,
    pub scale: f32,
    pub tiles: Vec<(Handle, f32)>,
    pub areas: Vec<(usize, Rectangle)>,
    pub width: f32,
    pub height: f32,
}
#[derive(Default, Clone, PartialEq)]
pub(super) struct Draft {
    pub id: Value,
    pub version: Value,
    pub name: String,
    pub subject: String,
    pub account: Value,
    pub html: Arc<str>,
}
impl Draft {
    fn load(m: &Value) -> Self {
        Self {
            id: m["id"].clone(),
            version: m["version"].clone(),
            name: string(&m["name"]).into(),
            subject: string(&m["subject"]).into(),
            account: m["account"].clone(),
            html: string(&m["html"])
                .trim_start_matches("<!--courly-layout-v1-->")
                .into(),
        }
    }
    fn payload(&self, action: &str) -> Value {
        json!({"action":action,"id":self.id,"version":self.version,"name":self.name,"subject":self.subject,"account":self.account,"html":&*self.html})
    }
}
pub(super) struct Workspace {
    pub db: Value,
    pub ui: Value,
    pub assets: Vec<Handle>,
    pub mode: Mode,
    pub draft: Draft,
    pub clean: Draft,
    pub editor: Editor,
    rich_layout: Option<super::rich::Layout>,
    pub source: text_editor::Content,
    pub nodes: Vec<Node>,
    pub painting: Option<Arc<Painting>>,
    pub selected: Option<usize>,
    pub editing: bool,
    pub left: bool,
    pub right: bool,
    pub tab: usize,
    pub model: bool,
    pub folder: usize,
    pub query: String,
    pub preview: bool,
    pub mobile: bool,
    pub zoom: i16,
    pub exit: Option<bool>,
    pub fields: Vec<(String, String)>,
    pub notice: String,
    pub custom: String,
    pub link: String,
    pub lock: bool,
    pub screen: usize,
    pub history: Vec<Arc<str>>,
    pub future: Vec<Arc<str>>,
    pub drag: Option<String>,
    pub sizing: Option<(i8, i8, Point, Rectangle)>,
    pub cursor: Point,
    revision: u64,
    render_id: u64,
    pending_photo: Option<(usize, Rectangle)>,
    after_save: Option<bool>,
    pub replace: bool,
    owns_recovery: bool,
}
pub(super) fn generation() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}
fn delay(millis: u64, action: Action) -> Task<Message> {
    Task::perform(
        async move {
            tokio::time::sleep(std::time::Duration::from_millis(millis)).await;
            action
        },
        dispatch,
    )
}
fn editor(html: &str) -> Editor {
    Editor {
        id: None,
        version: None,
        name: String::new(),
        account_id: None,
        scope_open: false,
        subject: String::new(),
        body: rte::EditorState::from_template(html),
        format_bar: Default::default(),
        saving: false,
    }
}
pub(super) fn paint(html: &str, width: f32, zoom: f32) -> Painting {
    paint_document(html, width, zoom, false)
}

pub(super) fn paint_document(html: &str, width: f32, zoom: f32, keep_text: bool) -> Painting {
    let (mail, areas) = mail_html::render_studio(mail_html::RenderRequest {
        html: format!(
            r#"<body style="margin:0;padding:0;font:16px Arial;color:#14243b;overflow-wrap:anywhere">{html}</body>"#
        ),
        width: width * zoom,
        zoom,
        inline_images: Default::default(),
        remote: None,
        appearance: Default::default(),
        quote_only: false,
    });
    Painting {
        text: if keep_text { mail.text } else { Vec::new() },
        scale: mail
            .tiles
            .first()
            .map_or(1., |tile| tile.px_width as f32 / mail.width.max(1.)),
        width: mail.width,
        height: mail.height,
        tiles: mail
            .tiles
            .into_iter()
            .map(|t| {
                (
                    Handle::from_rgba(t.px_width, t.px_height, t.rgba.to_vec()),
                    t.height,
                )
            })
            .collect(),
        areas: areas
            .into_iter()
            .map(|(index, [x, y, width, height])| {
                (
                    index,
                    Rectangle {
                        x,
                        y,
                        width,
                        height,
                    },
                )
            })
            .collect(),
    }
}
impl Workspace {
    pub(super) fn render_now(&mut self) {
        self.pending_photo = None;
        let html = document::mark(&self.draft.html, &self.nodes);
        self.painting = Some(Arc::new(paint(
            &html,
            self.width(),
            f32::from(self.zoom) / 100.,
        )));
    }
    pub(super) fn new(db: Value, mut ui: Value) -> (Self, Task<Message>) {
        let lang = if string(&db["locale"]).starts_with("fr") {
            "fr"
        } else {
            "en"
        };
        let assets = items(&ui["assets"])
            .iter()
            .filter_map(|s| {
                STANDARD
                    .decode(string(s).split_once(',')?.1)
                    .ok()
                    .map(Handle::from_bytes)
            })
            .collect();
        if ui["component"] == "studio-azur-v1" {
            ui["catalog"] = ui[lang].take();
            ui["en"] = Value::Null;
            ui["fr"] = Value::Null;
            if let Some(community) = ui["catalog"]["community"].as_array_mut() {
                community.extend_from_slice(items(&db["community"]));
            }
        }
        let mut state = Self {
            db,
            ui,
            assets,
            mode: Mode::Library,
            draft: Draft::default(),
            clean: Draft::default(),
            editor: editor(""),
            rich_layout: None,
            source: text_editor::Content::new(),
            nodes: vec![],
            painting: None,
            selected: None,
            editing: false,
            left: true,
            right: true,
            tab: 0,
            model: false,
            folder: 0,
            query: String::new(),
            preview: false,
            mobile: false,
            zoom: 100,
            exit: None,
            fields: vec![],
            notice: String::new(),
            custom: String::new(),
            link: String::new(),
            lock: true,
            screen: 0,
            history: vec![],
            future: vec![],
            drag: None,
            sizing: None,
            cursor: Point::ORIGIN,
            revision: generation(),
            render_id: generation(),
            pending_photo: None,
            after_save: None,
            replace: false,
            owns_recovery: false,
        };
        let task = match string(&state.db["mode"]) {
            "new" => state.update(Action::New(Mode::Visual)),
            "compose" | "copy" => {
                state.replace = state.db["mode"] == "compose";
                state.start(&state.db["draft"].clone(), Mode::Visual)
            }
            "edit" | "fill" => {
                let model = items(&state.db["templates"])
                    .iter()
                    .find(|m| m["id"] == state.db["selected"])
                    .cloned()
                    .unwrap_or_default();
                let start = state.start(&model, Mode::Visual);
                if state.db["mode"] == "fill" {
                    Task::batch([start, state.update(Action::Use)])
                } else {
                    start
                }
            }
            _ => Task::none(),
        };
        (state, task)
    }
    pub fn group(&self, index: usize) -> &[Value] {
        match index {
            0 => items(&self.db["templates"]),
            1 => items(&self.ui["catalog"]["photos"]),
            2 => items(&self.ui["catalog"]["replies"]),
            _ => items(&self.ui["catalog"]["community"]),
        }
    }
    fn expand(&self, html: &str) -> String {
        items(&self.ui["assets"])
            .iter()
            .enumerate()
            .fold(html.to_owned(), |body, (index, s)| {
                body.replace(&format!("courly-asset:{index}"), string(s))
            })
    }
    fn start(&mut self, model: &Value, mode: Mode) -> Task<Message> {
        self.draft = Draft::load(model);
        if model.get("account").is_none() {
            self.draft.account = self.db["defaultAccount"].clone();
        }
        if model["cover"].is_number() {
            self.draft.html = self.expand(&self.draft.html).into();
        }
        self.clean = if !self.replace && self.draft.id.is_null() && !self.draft.html.is_empty() {
            Draft::default()
        } else {
            self.draft.clone()
        };
        self.history.clear();
        self.future.clear();
        self.exit = None;
        self.fields.clear();
        self.after_save = None;
        self.notice.clear();
        self.owns_recovery = false;
        self.selected = None;
        self.preview = false;
        self.painting = None;
        self.revision = generation();
        self.switch(mode)
    }
    fn load_rich_text(&mut self) {
        let (layout, body) = super::rich::Layout::open(Arc::clone(&self.draft.html));
        self.rich_layout = Some(layout);
        self.editor.body = body;
    }
    fn switch(&mut self, mode: Mode) -> Task<Message> {
        self.rich_layout = None;
        self.mode = mode;
        self.editing = false;
        self.selected = None;
        self.drag = None;
        self.sizing = None;
        self.editor = editor("");
        self.preview = false;
        match mode {
            Mode::Rich => self.load_rich_text(),
            Mode::Code => self.source = text_editor::Content::with_text(&self.draft.html),
            Mode::Plain => self.source = text_editor::Content::with_text(&plain(&self.draft.html)),
            _ => {}
        }
        self.render()
    }
    pub fn dirty(&self) -> bool {
        self.draft != self.clean
    }
    pub fn current(&self) -> Option<&Node> {
        self.nodes.get(self.selected?)
    }
    pub fn area(&self) -> Option<Rectangle> {
        let index = self.selected?;
        self.painting
            .as_ref()?
            .areas
            .iter()
            .find(|(i, _)| *i == index)
            .map(|p| p.1)
    }
    pub fn width(&self) -> f32 {
        if self.mobile { 375. } else { 640. }
    }
    fn render(&mut self) -> Task<Message> {
        self.pending_photo = None;
        self.render_id = generation();
        if self.mode == Mode::Visual || self.preview {
            self.nodes = document::nodes(&self.draft.html);
            return delay(35, Action::Render(self.render_id));
        }
        Task::none()
    }
    fn changed(&mut self) -> Task<Message> {
        self.notice.clear();
        self.revision = generation();
        delay(650, Action::Recover(self.revision))
    }
    fn reject_oversize(&mut self) -> Task<Message> {
        self.notice = tr(
            "Change rejected. The template would exceed 2 MB. Previous content kept.",
            "Modification refusée. Le modèle dépasserait 2 Mo. Le contenu précédent est conservé.",
        )
        .into();
        Task::none()
    }
    fn change(&mut self, body: String) -> Task<Message> {
        if body == *self.draft.html {
            return Task::none();
        }
        if body.len() > MAX_SIZE {
            if self.mode == Mode::Rich {
                self.load_rich_text();
            } else if self.editing {
                self.editing = false;
                self.prepare_text(true);
            }
            return self.reject_oversize();
        }
        self.history.push(Arc::clone(&self.draft.html));
        self.future.clear();
        while self.history.len() > 60
            || self.history.iter().map(|s| s.len()).sum::<usize>() > 16 * 1024 * 1024
        {
            self.history.remove(0);
        }
        self.draft.html = body.into();
        Task::batch([self.changed(), self.render()])
    }
    fn patch(&mut self, pairs: &[(&str, String)]) -> Task<Message> {
        self.editing = false;
        if let Some(node) = self.current()
            && let Some(body) = document::change(&self.draft.html, node, pairs)
        {
            return self.change(body);
        }
        self.error()
    }
    fn error(&mut self) -> Task<Message> {
        self.notice = tr(
            "Unable to apply this change. Check the content and the saved version.",
            "Modification impossible. Vérifiez le contenu et la version enregistrée.",
        )
        .into();
        Task::none()
    }
    fn clear(&mut self) -> Task<Message> {
        self.revision = generation();
        if self.owns_recovery {
            self.owns_recovery = false;
            self.db["recovery"] = Value::Null;
            return super::recovery(None);
        }
        Task::none()
    }
    fn leave(&mut self, mail: bool) -> Task<Message> {
        self.exit = None;
        self.replace = false;
        self.preview = false;
        self.fields.clear();
        self.history.clear();
        self.future.clear();
        self.painting = None;
        self.mode = Mode::Library;
        self.rich_layout = None;
        self.render_id = generation();
        self.nodes.clear();
        self.source = text_editor::Content::new();
        self.draft = Draft::default();
        self.clean = Draft::default();
        self.editor = editor("");
        self.notice.clear();
        if mail {
            Task::done(message(Event::Close))
        } else {
            Task::none()
        }
    }
    pub(super) fn reply(&mut self, v: &Value) -> Task<Message> {
        if v["error"] == true || v["recoveryError"] == true {
            self.after_save = None;
            self.exit = None;
            return self.error();
        }
        if v["updatedTemplates"].is_array() {
            self.db["templates"] = v["updatedTemplates"].clone();
        }
        if v["saved"].is_string() {
            let conflict = self.draft.id.is_string() && self.draft.id != v["saved"];
            self.draft.id = v["saved"].clone();
            self.draft.version = v["version"].clone();
            self.clean = self.draft.clone();
            let clear = self.clear();
            self.notice = if conflict {
                tr(
                    "Newer version found. Saved as a copy.",
                    "Une version plus récente existe. Enregistré comme copie.",
                )
            } else {
                tr("Saved", "Enregistré")
            }
            .into();
            if let Some(mail) = self.after_save.take() {
                return Task::batch([clear, self.leave(mail)]);
            }
            return clear;
        }
        if let Some(source) = v["file"].as_str() {
            let model: Value =
                serde_json::from_str(source).unwrap_or_else(|_| json!({"html":source}));
            if !model["html"].is_string()
                || model.get("id").is_some()
                || model.get("account").is_some()
            {
                return self.error();
            }
            let mode = if rtsk::supported_template(string(&model["html"])) {
                Mode::Visual
            } else {
                Mode::Code
            };
            return self.start(&model, mode);
        }
        Task::none()
    }
    fn insert(&mut self, body: &str) -> Task<Message> {
        if self.mode == Mode::Rich {
            let (_, fragment) = super::rich::Layout::open(Arc::from(body));
            self.editor.body.insert_html(&fragment.to_html());
            return self.sync_editor();
        }
        let mut html = self.draft.html.to_string();
        let offset = self.root().map_or(html.len(), |i| self.nodes[i].range.end);
        html.insert_str(offset, body);
        self.editing = false;
        let task = self.change(html);
        self.selected = self.nodes.iter().position(|n| n.range.start >= offset);
        task
    }
    fn root(&self) -> Option<usize> {
        let node = self.current()?;
        document::roots(&self.nodes)
            .into_iter()
            .find(|&index| self.nodes[index].range.contains(&node.range.start))
    }
    fn block(&mut self, op: Operation) -> Task<Message> {
        let Some(index) = self.root() else {
            return Task::none();
        };
        let roots = document::roots(&self.nodes);
        let Some(pos) = roots.iter().position(|&i| i == index) else {
            return Task::none();
        };
        let range = self.nodes[index].range.clone();
        let mut html = self.draft.html.to_string();
        self.editing = false;
        let part = html[range.clone()].to_owned();
        let dest = match op {
            Operation::Duplicate => {
                html.insert_str(range.end, &part);
                Some(range.end)
            }
            Operation::Remove => {
                html.replace_range(range, "");
                None
            }
            Operation::Up if pos > 0 => {
                let start = self.nodes[roots[pos - 1]].range.start;
                html.replace_range(range, "");
                html.insert_str(start, &part);
                Some(start)
            }
            Operation::Down if pos + 1 < roots.len() => {
                let start = self.nodes[roots[pos + 1]].range.end - range.len();
                html.replace_range(range, "");
                html.insert_str(start, &part);
                Some(start)
            }
            _ => return Task::none(),
        };
        let task = self.change(html);
        self.selected =
            dest.and_then(|start| self.nodes.iter().position(|n| n.range.start == start));
        task
    }
    fn sync_editor(&mut self) -> Task<Message> {
        self.sync_editor_at(None)
    }
    fn sync_editor_at(&mut self, anchor: Option<usize>) -> Task<Message> {
        if self.mode == Mode::Rich {
            let Some(layout) = &mut self.rich_layout else {
                return self.error();
            };
            let html = layout.apply(&self.editor.body.document, anchor);
            return self.change(html);
        }
        let html = self
            .editor
            .body
            .to_html()
            .trim_start_matches("<!--courly-layout-v1-->")
            .to_owned();
        if self.mode == Mode::Visual
            && let Some(n) = self.current()
            && n.editable(&self.draft.html)
        {
            let mut body = self.draft.html.to_string();
            let replacement = if matches!(n.tag.as_str(), "a" | "span" | "td" | "th") {
                let edited = document::nodes(&html);
                if edited
                    .first()
                    .is_some_and(|first| first.tag == "p" && first.range.len() == html.len())
                {
                    html[edited[0].inner.clone()].to_owned()
                } else {
                    html
                }
            } else {
                html
            };
            let range = if matches!(n.tag.as_str(), "a" | "span" | "td" | "th") {
                n.inner.clone()
            } else {
                n.range.clone()
            };
            body.replace_range(range, &replacement);
            return self.change(body);
        }
        Task::none()
    }
    fn prepare_text(&mut self, editing: bool) {
        if self.mode != Mode::Visual || self.editing {
            return;
        }
        if let Some(node) = self.current()
            && node.editable(&self.draft.html)
        {
            let range = if matches!(node.tag.as_str(), "a" | "span" | "td" | "th") {
                node.inner.clone()
            } else {
                node.range.clone()
            };
            self.editor = editor(&self.draft.html[range]);
            self.editing = editing;
        }
    }
    fn format(&mut self, action: Format) -> Task<Message> {
        match action {
            Format::Body(change) => {
                // A property edit may have replaced the selected node since the last click.
                if self.mode == Mode::Visual && !self.editing {
                    self.prepare_text(true);
                    if !self.editing {
                        return Task::none();
                    }
                }
                if self.mode == Mode::Rich
                    && matches!(
                        &change,
                        rte::Action::Edit(
                            rte::EditAction::InsertImage { .. }
                                | rte::EditAction::ResizeImage { .. }
                                | rte::EditAction::InsertTable { .. }
                                | rte::EditAction::Table(_)
                                | rte::EditAction::SetBlockType(
                                    rte::BlockKind::Image
                                        | rte::BlockKind::Table
                                        | rte::BlockKind::HorizontalRule
                                )
                        )
                    )
                {
                    return Task::none();
                }
                let before = self.editor.body.document.clone();
                let anchor = self.editor.body.selection.start().block_index;
                if matches!(change, rte::Action::Edit(_)) {
                    self.editor.format_bar.close();
                }
                self.editor.body.perform(change);
                if self.editor.body.document != before {
                    return self.sync_editor_at(Some(anchor));
                }
            }
            Format::ToggleFormatMenu(menu) => {
                self.editor.format_bar.toggle(menu);
                return self.editor.format_bar.focus_field();
            }
            Format::FormatQuery(query) => self.editor.format_bar.set_query(query),
            Format::InstallFonts => return Task::done(Message::InstallFonts(None)),
            Format::OpenFontManager => return Task::done(Message::OpenFontManager(None)),
            _ => {}
        }
        Task::none()
    }
    pub fn resized(&self) -> Option<(f32, f32)> {
        let (horizontal, vertical, anchor, area) = self.sizing?;
        let mut width = (area.width + f32::from(horizontal) * (self.cursor.x - anchor.x)).max(12.);
        let mut height = (area.height + f32::from(vertical) * (self.cursor.y - anchor.y)).max(12.);
        let ratio = area.width / area.height.max(1.);
        let zoom = f32::from(self.zoom) / 100.;
        if self.lock && self.current()?.image() {
            if horizontal == 0 {
                width = height * ratio;
            }
            width = width.min(self.width() * zoom);
            height = width / ratio.max(0.01);
        }
        Some((
            (width / zoom).clamp(8., self.width()).round(),
            (height / zoom).clamp(8., 3000.).round(),
        ))
    }
    pub fn resize_preview(&self) -> Option<Rectangle> {
        if let Some((width, height)) = self.resized() {
            let zoom = f32::from(self.zoom) / 100.;
            return Some(Rectangle {
                width: width * zoom,
                height: height * zoom,
                ..self.area()?
            });
        }
        let (index, rect) = self.pending_photo?;
        (self.selected == Some(index)).then_some(rect)
    }
    fn release(&mut self) -> Task<Message> {
        self.drag = None;
        let size = self.resized();
        let preview = self.selected.zip(self.resize_preview());
        let Some((horizontal, vertical, start, _)) = self.sizing.take() else {
            return Task::none();
        };
        if self.cursor == start {
            return Task::none();
        }
        if let Some((width, height)) = size {
            let photo = self.current().is_some_and(Node::image);
            let mut pairs = Vec::new();
            if horizontal != 0 || photo && self.lock {
                pairs.push(("width", format!("{width}px")));
                pairs.push(("max-width", "100%".into()));
                if photo {
                    pairs.push(("@width", width.to_string()));
                }
            }
            if vertical != 0 || photo {
                if photo && self.lock {
                    pairs.push(("height", "auto".into()));
                    pairs.push(("@height", String::new()));
                } else {
                    pairs.push(("height", format!("{height}px")));
                    if photo {
                        pairs.push(("@height", height.to_string()));
                    }
                }
            }
            let before = self.render_id;
            let task = self.patch(&pairs);
            // Keep the scaled image in place until the matching document arrives.
            if photo && before != self.render_id {
                self.pending_photo = preview;
            }
            return task;
        }
        Task::none()
    }
    fn add(&mut self, kind: String) -> Task<Message> {
        self.drag = None;
        if matches!(kind.as_str(), "image" | "logo" | "gallery" | "replace") {
            return self.update(Action::Pick(kind));
        }
        if let Some(block) = items(&self.ui["catalog"]["blocks"])
            .iter()
            .find(|block| block[0] == kind)
        {
            return self.insert(&self.expand(string(&block[2])));
        }
        self.error()
    }
    pub(super) fn update(&mut self, action: Action) -> Task<Message> {
        match action {
            Action::Screen(i) => self.screen = i,
            Action::Escape => {
                if self.exit.is_some() || !self.fields.is_empty() {
                    return self.update(Action::Cancel);
                }
                if self.preview {
                    return self.update(Action::Preview);
                }
                if self.editing {
                    self.editing = false;
                    return Task::none();
                }
                return self.update(Action::Exit(self.mode == Mode::Library));
            }
            Action::Exit(mail) => {
                if self.dirty() {
                    self.exit = Some(mail);
                } else {
                    return self.leave(mail);
                }
            }
            Action::Cancel => {
                self.fields.clear();
                self.exit = None;
                self.after_save = None;
            }
            Action::Discard => {
                if let Some(mail) = self.exit.take() {
                    return Task::batch([self.clear(), self.leave(mail)]);
                }
            }
            Action::Save => {
                if self.mode == Mode::Library {
                    return Task::none();
                }
                if self.replace {
                    self.exit = None;
                    return self.update(Action::Use);
                }
                if self.draft.name.trim().is_empty() {
                    self.notice = tr("Enter a template name", "Donnez un nom au modèle").into();
                    return Task::none();
                }
                if !rtsk::supported_template(&self.draft.html) || self.draft.html.trim().is_empty()
                {
                    return self.error();
                }
                self.after_save = self.exit.take();
                return request(&self.draft.payload("save"));
            }
            Action::Restore => {
                let task = self.start(&self.db["recovery"].clone(), Mode::Visual);
                self.clean = Draft::default();
                self.owns_recovery = true;
                return task;
            }
            Action::New(mode) => return self.start(&json!({}), mode),
            Action::Mode(mode) => return self.switch(mode),
            Action::Quick(group, index) => {
                let load = self.update(Action::Open(group, index));
                return Task::batch([load, self.update(Action::Use)]);
            }
            Action::Full => {
                return self.patch(&[
                    ("width", "100%".into()),
                    ("max-width", "100%".into()),
                    ("@width", "640".into()),
                    ("@height", String::new()),
                    ("height", "auto".into()),
                ]);
            }
            Action::Align(value) => {
                if self.current().is_some_and(Node::image) {
                    return self.patch(&[
                        (
                            "margin",
                            match value {
                                "left" => "0 auto 0 0",
                                "right" => "0 0 0 auto",
                                _ => "0 auto",
                            }
                            .into(),
                        ),
                        ("display", "block".into()),
                    ]);
                } else {
                    return self.patch(&[("text-align", value.into())]);
                }
            }
            Action::Open(group, index) => {
                if let Some(m) = self.group(group).get(index) {
                    return self.start(&m.clone(), Mode::Visual);
                }
            }
            Action::Favorite(id) => {
                if let Some(favs) = self.db["favorites"].as_array_mut() {
                    if favs.contains(&Value::String(id.clone())) {
                        favs.retain(|i| i != &id);
                    } else {
                        favs.push(json!(id));
                    }
                }
                return request(&json!({"action":"favorite","id":id}));
            }
            Action::Query(q) => self.query = q,
            Action::Folder(index) => self.folder = index,
            Action::Name(name) => {
                self.draft.name = name;
                return self.changed();
            }
            Action::Subject(subject) => {
                self.draft.subject = subject;
                return self.changed();
            }
            Action::Scope(label) => {
                self.draft.account = items(&self.db["accounts"])
                    .iter()
                    .find(|a| a["label"] == label)
                    .map_or(Value::Null, |a| a["id"].clone());
                return self.changed();
            }
            Action::Host(kind) => return request(&self.draft.payload(kind)),
            Action::Use => {
                let recipient = &self.db["recipient"];
                let mut name = string(&recipient["name"]);
                if name.contains('@') {
                    name = "";
                }
                self.fields = document::fields(&self.draft.html, &self.draft.subject)
                    .into_iter()
                    .map(|key| {
                        let value = match key.as_str() {
                            "email" => string(&recipient["email"]),
                            "name" => name,
                            "first_name" => name.split_whitespace().next().unwrap_or_default(),
                            _ => "",
                        };
                        (key, value.to_owned())
                    })
                    .collect();
                if self.fields.is_empty() {
                    return self.update(Action::Confirm);
                }
            }
            Action::Fill(i, value) => {
                if let Some(field) = self.fields.get_mut(i) {
                    field.1 = value;
                }
            }
            Action::Confirm => {
                let mut payload =
                    self.draft
                        .payload(if self.replace { "replace" } else { "insert" });
                payload["html"] = json!(document::resolve(&self.draft.html, &self.fields, true));
                payload["subject"] =
                    json!(document::resolve(&self.draft.subject, &self.fields, false));
                self.fields.clear();
                return request(&payload);
            }
            Action::Panel(left) => {
                if left {
                    self.left = !self.left;
                } else {
                    self.right = !self.right;
                }
            }
            Action::Tab(index) => self.tab = index,
            Action::Properties(model) => self.model = model,
            Action::Preview => {
                self.preview = !self.preview;
                self.editing = false;
                return self.render();
            }
            Action::Mobile(mobile) => {
                self.mobile = mobile;
                return self.render();
            }
            Action::Zoom(delta) => {
                self.zoom = if delta == 0 {
                    100
                } else {
                    (self.zoom + delta).clamp(40, 200)
                };
                return self.render();
            }
            Action::Undo(redo) => {
                let (from, to) = if redo {
                    (&mut self.future, &mut self.history)
                } else {
                    (&mut self.history, &mut self.future)
                };
                if let Some(html) = from.pop() {
                    to.push(std::mem::replace(&mut self.draft.html, html));
                    return Task::batch([self.switch(self.mode), self.changed()]);
                }
            }
            Action::Format(action) => return self.format(*action),
            Action::Source(action) => {
                if matches!(&action, text_editor::Action::Edit(text_editor::Edit::Paste(value)) if value.len() > MAX_SIZE)
                {
                    return self.reject_oversize();
                }
                let edit = matches!(action, text_editor::Action::Edit(_));
                let previous = (edit && self.mode == Mode::Plain).then(|| self.source.text());
                self.source.perform(action);
                if edit {
                    let value = self.source.text();
                    let html = if self.mode == Mode::Plain {
                        format!(
                            "<p>{}</p>",
                            html_escape::encode_text(&value).replace('\n', "<br>")
                        )
                    } else {
                        value
                    };
                    if html.len() > MAX_SIZE {
                        self.source = text_editor::Content::with_text(
                            previous.as_deref().unwrap_or(&self.draft.html),
                        );
                        return self.reject_oversize();
                    }
                    return self.change(html);
                }
            }
            Action::Select(index) => {
                if index >= self.nodes.len() {
                    return Task::none();
                }
                // A first click keeps the original typography and inline layout on screen.
                let edit_text = self.selected == Some(index);
                self.selected = Some(index);
                self.editing = false;
                self.model = false;
                self.link = self.nodes[index].attr("href").into();
                self.prepare_text(edit_text);
            }
            Action::Deselect => {
                self.selected = None;
                self.editing = false;
                self.sizing = None;
                self.link.clear();
                self.editor.format_bar.close();
            }
            Action::Edit => self.prepare_text(true),
            Action::EndEdit => self.editing = false,
            Action::Block(op) => return self.block(op),
            Action::Field(key, value) => {
                let value = if matches!(
                    key,
                    "font-size"
                        | "letter-spacing"
                        | "height"
                        | "width"
                        | "margin"
                        | "border-radius"
                        | "padding-left"
                        | "padding-right"
                        | "padding-top"
                        | "padding-bottom"
                ) && value.parse::<u16>().is_ok()
                {
                    format!("{value}px")
                } else {
                    value
                };
                return self.patch(&[(key, value)]);
            }
            Action::Custom(value) => self.custom = value,
            Action::Variable(field) => {
                let name = field.trim();
                if name.is_empty()
                    || !name
                        .chars()
                        .all(|c| c.is_alphanumeric() || "_.-".contains(c))
                {
                    return self.error();
                }
                let token = format!("{{{{{name}}}}}");
                self.custom.clear();
                if self.mode == Mode::Rich || self.editing {
                    self.editor
                        .body
                        .apply_action(rte::EditAction::InsertText(token));
                    return self.sync_editor();
                }
                return self.insert(&format!("<p>{token}</p>"));
            }
            Action::Link(value) => self.link = value,
            Action::ApplyLink => {
                let href = self.link.trim().to_owned();
                if !["https://", "http://", "mailto:", "tel:", "#"]
                    .iter()
                    .any(|scheme| href.starts_with(scheme))
                {
                    return self.error();
                }
                if self.current().is_some_and(|n| n.tag == "a") {
                    return self.patch(&[("@href", href)]);
                }
                if let Some(node) = self.current()
                    && node.image()
                {
                    if let Some(i) = self
                        .nodes
                        .iter()
                        .position(|p| p.tag == "a" && p.range.contains(&node.range.start))
                    {
                        self.selected = Some(i);
                        return self.patch(&[("@href", href)]);
                    }
                    let mut html = self.draft.html.to_string();
                    html.insert_str(node.range.end, "</a>");
                    html.insert_str(
                        node.range.start,
                        &format!(
                            "<a href=\"{}\">",
                            html_escape::encode_double_quoted_attribute(&href)
                        ),
                    );
                    self.selected = self.selected.map(|index| index + 1);
                    return self.change(html);
                }
                if self.editing || self.mode == Mode::Rich {
                    let selection = self.editor.body.selection_text();
                    self.editor.body.insert_link(
                        if selection.is_empty() {
                            &href
                        } else {
                            &selection
                        },
                        &href,
                    );
                    return self.sync_editor();
                }
            }
            Action::Lock => self.lock = !self.lock,
            Action::Add(kind) => return self.add(kind),
            Action::Grab(kind) => self.drag = Some(kind),
            Action::Drop(index) => {
                if let Some(kind) = self.drag.take() {
                    self.selected = Some(index);
                    return self.add(kind);
                } else {
                    return self.release();
                }
            }
            Action::Resize(h, v) => {
                if let Some(area) = self.resize_preview().or_else(|| self.area()) {
                    self.sizing = Some((h, v, self.cursor, area));
                }
            }
            Action::Pointer(point) => self.cursor = point,
            Action::Release => {
                if let Some(kind) = self.drag.take() {
                    return self.add(kind);
                }
                return self.release();
            }
            Action::Pick(kind) => {
                let revision = self.revision;
                let gallery = kind == "gallery";
                return Task::perform(read_images(gallery), move |images| {
                    dispatch(Action::Picked(revision, kind.clone(), images))
                });
            }
            Action::Picked(revision, kind, images) if revision == self.revision => {
                let Ok(images) = images else {
                    return self.error();
                };
                if images.is_empty() {
                    return Task::none();
                }
                if kind == "replace" {
                    return self.patch(&[("@src", images[0].clone())]);
                }
                let width = if kind == "logo" {
                    140
                } else {
                    640 / images.len()
                };
                let parts=images.iter().map(|src|format!(r#"<img alt="" src="{src}" width="{width}" style="display:block;width:{};max-width:100%;height:auto;border:0">"#,if kind=="logo"{"140px"}else{"100%"})).collect::<Vec<_>>();
                let html = if parts.len() == 1 {
                    format!("<div style=\"padding:0;margin:0\">{}</div>", parts[0])
                } else {
                    let mut html = String::from(
                        r#"<table role="presentation" width="100%" cellpadding="0" cellspacing="0" style="table-layout:fixed;width:100%"><tbody><tr>"#,
                    );
                    for part in &parts {
                        html.push_str(&format!(
                            "<td valign=\"top\" width=\"{}%\">{part}</td>",
                            100 / parts.len()
                        ));
                    }
                    html.push_str("</tr></tbody></table>");
                    html
                };
                return self.insert(&html);
            }
            Action::Recover(revision)
                if revision == self.revision
                    && !self.replace
                    && self.db["mode"] != "fill"
                    && self.mode != Mode::Library =>
            {
                if !self.dirty() {
                    return self.clear();
                }
                if !self.owns_recovery && self.db["recovery"].is_object() {
                    self.notice = tr(
                        "A previous recovery is protected. Save this template.",
                        "Une copie précédente est protégée. Enregistrez ce modèle.",
                    )
                    .into();
                    return Task::none();
                }
                self.owns_recovery = true;
                return request(&self.draft.payload("recover"));
            }
            Action::Render(id) if id == self.render_id => {
                let html = document::mark(&self.draft.html, &self.nodes);
                let width = self.width();
                let zoom = f32::from(self.zoom) / 100.;
                return Task::perform(
                    async move {
                        tokio::task::spawn_blocking(move || Arc::new(paint(&html, width, zoom)))
                            .await
                            .map_err(|_| "render".to_string())
                    },
                    move |reply| dispatch(Action::Rendered(id, reply)),
                );
            }
            Action::Rendered(id, painting) if id == self.render_id => {
                self.pending_photo = None;
                match painting {
                    Ok(p) => self.painting = Some(p),
                    Err(_) => return self.error(),
                }
            }
            Action::Picked(..) | Action::Recover(_) | Action::Render(_) | Action::Rendered(..) => {}
        }
        Task::none()
    }
}
fn plain(body: &str) -> String {
    rte::EditorState::from_html(body).document.flattened_text()
}
async fn read_images(gallery: bool) -> Result<Vec<String>, String> {
    let picker =
        rfd::AsyncFileDialog::new().add_filter("Images", &["png", "jpg", "jpeg", "webp", "gif"]);
    let files = if gallery {
        picker.pick_files().await.unwrap_or_default()
    } else {
        picker.pick_file().await.into_iter().collect()
    };
    if files.len() > 8 {
        return Err("gallery".into());
    }
    tokio::task::spawn_blocking(move || {
        let mut urls = Vec::new();
        let mut size = 0;
        for file in files {
            let path = file.path();
            if std::fs::metadata(path).map_err(|e| e.to_string())?.len() > 32 * 1024 * 1024 {
                return Err("size".into());
            }
            let (w, h) = image::image_dimensions(path).map_err(|e| e.to_string())?;
            if u64::from(w) * u64::from(h) > 48_000_000 {
                return Err("pixels".into());
            }
            let content = std::fs::read(path).map_err(|e| e.to_string())?;
            let format = image::guess_format(&content).map_err(|e| e.to_string())?;
            let (mime, bytes) =
                if w > 1600 || content.len() > 700_000 || format == image::ImageFormat::WebP {
                    let image = image::load_from_memory(&content)
                        .map_err(|e| e.to_string())?
                        .thumbnail(1600, 2000);
                    let mut bytes = std::io::Cursor::new(Vec::new());
                    let format = if image.color().has_alpha() {
                        image::ImageFormat::Png
                    } else {
                        image::ImageFormat::Jpeg
                    };
                    image
                        .write_to(&mut bytes, format)
                        .map_err(|e| e.to_string())?;
                    (format.to_mime_type(), bytes.into_inner())
                } else {
                    (format.to_mime_type(), content)
                };
            let url = format!("data:{mime};base64,{}", STANDARD.encode(bytes));
            size += url.len();
            if size > MAX_SIZE {
                return Err("size".into());
            }
            urls.push(url);
        }
        Ok(urls)
    })
    .await
    .map_err(|e| e.to_string())?
}
#[cfg(test)]
mod tests {
    use super::*;
    fn studio() -> Workspace {
        let ui = serde_json::from_str(include_str!("../../../../extensions/templates/studio.json"))
            .expect("studio fixture");
        let (state, _) = Workspace::new(
            json!({"mode":"library","locale":"fr","defaultAccount":"demo","accounts":[{"label":"demo@example.invalid","id":"demo"}],"favorites":[],"templates":[{"name":"Welcome","version":"old","account":null,"id":"demo","html":"<table width='100%'><tr><td><h2>Bonjour Alex</h2></td></tr></table>"}]}),
            ui,
        );
        state
    }
    #[test]
    fn closing_a_background_tab_requests_confirmation_and_preserves_its_mailbox() {
        let mut editor = studio();
        let _ = editor.update(Action::Open(1, 0));
        let _ = editor.update(Action::Name("Edited".into()));
        let mut host = Studio {
            native: Some(Box::new(editor)),
            ..Studio::default()
        };
        assert_eq!(host.tab(), Some((false, "Edited")));
        assert!(host.view(1200.).is_none());
        let _ = host.activate_tab(false);
        assert!(host.native.as_ref().is_some_and(|e| e.exit.is_none()));
        host.open = false;
        let _ = host.activate_tab(true);
        assert_eq!(host.tab(), Some((true, "Edited")));
        let editor = host.native.as_mut().expect("open editor");
        assert_eq!(editor.exit, Some(true));
        let _ = editor.update(Action::Cancel);
        assert_eq!(editor.draft.account, "demo");
        assert!(editor.dirty());
        let _ = editor.update(Action::Exit(true));
        let _ = editor.update(Action::Discard);
        assert!(!editor.dirty());
    }

    #[test]
    fn oversized_paste_cannot_diverge_from_the_saved_content() {
        let mut state = studio();
        let _ = state.update(Action::Open(0, 0));
        let _ = state.update(Action::Name("Keep this edit".into()));
        let before = Arc::clone(&state.draft.html);
        for mode in [Mode::Code, Mode::Plain] {
            let _ = state.update(Action::Mode(mode));
            let original = state.source.text();
            let paste = if mode == Mode::Plain {
                "&".repeat(MAX_SIZE / 4)
            } else {
                "a".repeat(MAX_SIZE + 1)
            };
            let _ = state.update(Action::Source(text_editor::Action::Edit(
                text_editor::Edit::Paste(Arc::new(paste)),
            )));
            assert_eq!(state.source.text(), original);
            assert!(state.notice.contains('2'));
            assert_eq!(state.draft.html, before);
        }
        let _ = state.update(Action::Mode(Mode::Rich));
        let previous = state.editor.body.to_html();
        state.editor = editor("Rejected text");
        let _ = state.change("b".repeat(MAX_SIZE + 1));
        assert_eq!(state.editor.body.to_html(), previous);
        let _ = state.update(Action::Exit(true));
        assert_eq!(state.exit, Some(true));
        assert_eq!(state.draft.name, "Keep this edit");
    }
    #[test]
    fn documents_are_data_only() {
        let mut state = studio();
        assert_eq!(state.group(1).len() + state.group(2).len(), 8);
        for group in 1..=3 {
            for index in 0..state.group(group).len() {
                let _ = state.update(Action::Open(group, index));
                assert!(rtsk::supported_template(&state.draft.html));
                assert!(!state.draft.html.contains("courly-asset:"));
                assert!(state.dirty());
                assert_eq!(state.draft.account, "demo");
            }
        }
    }
    #[test]
    fn save_failure_does_not_close_or_replace_a_newer_edit() {
        let mut state = studio();
        let _ = state.update(Action::Open(0, 0));
        assert!(state.draft.account.is_null());
        assert!(!state.dirty());
        let _ = state.update(Action::Name("Changed".into()));
        let _ = state.reply(&json!({"updatedTemplates":[]}));
        assert_eq!(state.draft.name, "Changed");
        assert_eq!(state.draft.version, "old");
        let _ = state.update(Action::Exit(true));
        assert_eq!(state.exit, Some(true));
        let _ = state.update(Action::Cancel);
        assert!(state.exit.is_none());
        let _ = state.update(Action::Exit(false));
        let _ = state.update(Action::Save);
        let _ = state.reply(&json!({"error":true}));
        assert!(state.dirty());
        assert_eq!(state.mode, Mode::Visual);
        let _ = state.update(Action::Exit(false));
        let _ = state.update(Action::Save);
        let _ = state.reply(&json!({"saved":"copy","version":"new"}));
        assert_eq!(state.mode, Mode::Library);
    }
    #[test]
    fn edits_inside_a_table_keep_unrelated_markup() {
        let mut state = studio();
        let _ = state.update(Action::Open(0, 0));
        let index = state
            .nodes
            .iter()
            .position(|node| node.tag == "h2")
            .expect("heading node");
        let _ = state.update(Action::Select(index));
        state.editor.body.perform(rte::Action::SelectAll);
        state
            .editor
            .body
            .apply_action(rte::EditAction::InsertText("Bonjour Lise".into()));
        let _ = state.sync_editor();
        assert_eq!(
            &*state.draft.html,
            "<table width='100%'><tr><td><h2>Bonjour Lise</h2></td></tr></table>"
        );
        let _ = state.update(Action::Undo(false));
        assert!(!state.dirty());
        let _ = state.update(Action::Undo(true));
        assert!(state.draft.html.contains("Lise"));
    }
    #[test]
    fn selecting_the_masthead_preserves_the_render_until_editing() {
        let mut state = studio();
        let _ = state.update(Action::Open(1, 0));
        let original = Arc::clone(&state.draft.html);
        let title = state
            .nodes
            .iter()
            .position(|node| {
                node.tag == "div" && state.draft.html[node.inner.clone()].starts_with("Rivages")
            })
            .expect("masthead");
        let _ = state.update(Action::Select(title));
        assert_eq!(state.selected, Some(title));
        assert!(!state.editing);
        let _ = state.update(Action::Select(title));
        assert!(state.editing);
        let _ = state.update(Action::Deselect);
        assert!(state.selected.is_none() && !state.editing);
        assert_eq!(state.draft.html, original);
        assert!(state.history.is_empty());
    }
    #[test]
    fn resize_and_restore_photo_and_text() {
        let mut state = studio();
        let _ = state.update(Action::Open(1, 0));
        state.render_now();
        let index = state
            .nodes
            .iter()
            .position(Node::image)
            .expect("image node");
        let _ = state.update(Action::Select(index));
        let rect = state.area().expect("original image bounds");
        assert!((rect.width - 640.).abs() < 1.1);
        assert!(rect.height > 100.);
        let _ = state.update(Action::Resize(1, 1));
        let previous = state.history.len();
        let _ = state.update(Action::Pointer(Point::new(-120., -40.)));
        let live = state.resize_preview().expect("live photo");
        assert!((live.width - 520.).abs() < 1.1);
        assert_eq!(state.history.len(), previous);
        let _ = state.update(Action::Release);
        assert_eq!(state.history.len(), previous + 1);
        assert_eq!(state.resize_preview(), Some(live));
        state.render_now();
        assert!(state.resize_preview().is_none());
        let small = state.area().expect("resized image bounds");
        assert!(small.width < rect.width - 50.);
        assert!((small.width / small.height - rect.width / rect.height).abs() < 0.05);
        let _ = state.update(Action::Resize(0, 1));
        let _ = state.update(Action::Pointer(Point::new(-120., -5.)));
        let _ = state.update(Action::Release);
        state.render_now();
        assert!(state.area().expect("extended image bounds").height > small.height + 15.);
        let _ = state.update(Action::Full);
        let _ = state.update(Action::Mobile(true));
        state.render_now();
        assert!((state.area().expect("mobile image bounds").width - 375.).abs() < 1.1);
        let _ = state.update(Action::Field("@alt", "Été & mer".into()));
        let _ = state.update(Action::Link("https://example.invalid/".into()));
        let _ = state.update(Action::ApplyLink);
        assert!(state.draft.html.contains("https://example.invalid/"));
        assert!(!state.draft.html.contains("data-azur"));
        assert!(rtsk::supported_template(&state.draft.html));
        let title = state
            .nodes
            .iter()
            .position(|n| n.tag == "h1")
            .expect("title node");
        let _ = state.update(Action::Select(title));
        state.render_now();
        let _ = state.update(Action::Resize(1, 0));
        let _ = state.update(Action::Pointer(Point::new(-220., -5.)));
        let _ = state.update(Action::Release);
        assert!(
            state
                .current()
                .expect("selected title")
                .css("width")
                .ends_with("px")
        );
    }
    #[test]
    fn starter_blocks_reorder_duplicate_delete_and_keep_tables() {
        let mut state = studio();
        let _ = state.update(Action::New(Mode::Visual));
        for key in ["title", "layout2", "text"] {
            let _ = state.update(Action::Add(key.into()));
        }
        assert_eq!(state.draft.html.matches("<td").count(), 3);
        let _ = state.update(Action::Block(Operation::Duplicate));
        assert_eq!(state.draft.html.matches("<p>").count(), 2);
        let _ = state.update(Action::Block(Operation::Remove));
        assert_eq!(state.draft.html.matches("<p>").count(), 1);
        let _ = state.update(Action::Select(0));
        let _ = state.update(Action::Block(Operation::Down));
        assert!(state.draft.html.starts_with("<table"));
        let _ = state.update(Action::Block(Operation::Up));
        assert!(state.draft.html.starts_with("<h2>"));
    }
    #[test]
    fn rich_mode_exposes_only_text_and_updates_the_original_newsletter() {
        let mut state = studio();
        let _ = state.update(Action::Open(1, 0));
        let original = Arc::clone(&state.draft.html);
        let _ = state.update(Action::Mode(Mode::Rich));
        let body = &mut state.editor.body;
        let text = body.to_html();
        for tag in ["<img", "<table", "<hr", "data:image"] {
            assert!(!text.contains(tag), "unexpected graphic {tag}");
        }
        for content in [
            "Rivages",
            "Un été à Calvi",
            "{{first_name}}",
            "Découvrir le guide",
            "À l’heure dorée",
        ] {
            assert!(text.contains(content), "missing {content}");
        }
        assert!(!text.contains("background-color"));
        let title = body
            .document
            .blocks
            .iter()
            .position(|block| block.flattened_text() == "Un été à Calvi")
            .expect("heading");
        assert!(body.replace_range(title, 9..14, "Bastia"));
        let _ = state.sync_editor();
        assert!(*state.draft.html == original.replace("Un été à Calvi", "Un été à Bastia"));
        let _ = state.update(Action::Mode(Mode::Visual));
        assert_eq!(state.nodes.iter().filter(|n| n.image()).count(), 3);
        let _ = state.update(Action::Mode(Mode::Rich));
        let body = &mut state.editor.body;
        let caption = body
            .document
            .blocks
            .iter()
            .position(|block| block.flattened_text() == "À l’heure dorée")
            .expect("caption");
        assert!(body.replace_range(caption, 0..15, "Le soir"));
        let _ = state.sync_editor();
        assert!(state.draft.html.contains("Le soir"));
        assert!(state.draft.html.contains("Un été à Bastia"));
        assert_eq!(state.draft.html.matches("<img").count(), 3);
        assert!(state.draft.html.contains("<table"));
        assert!(rtsk::supported_template(&state.draft.html));
    }

    #[test]
    fn rich_enter_stays_before_a_photo_and_button_formatting_preserves_the_link() {
        let mut state = studio();
        let source = "<p>First</p><img src='cid:photo'><div><a href='https://example.test/' style='background-color:#126ae7;color:white;border-radius:32px'>Visit us</a></div>";
        let _ = state.start(&json!({"html":source}), Mode::Rich);
        state
            .editor
            .body
            .set_selection(rte::DocSelection::caret(rte::DocPosition::new(0, 5)));
        let _ = state.format(Format::Body(rte::Action::Edit(rte::EditAction::SplitBlock)));
        let _ = state.format(Format::Body(rte::Action::Edit(
            rte::EditAction::InsertText("Added".into()),
        )));
        assert!(state.draft.html.contains("Added</p><img"));
        state.editor.body.set_selection(rte::DocSelection::range(
            rte::DocPosition::new(2, 0),
            rte::DocPosition::new(2, 5),
        ));
        let _ = state.format(Format::Body(rte::Action::Edit(
            rte::EditAction::ToggleInlineStyle(rte::InlineStyle::BOLD),
        )));
        assert!(
            state
                .draft
                .html
                .contains("border-radius:32px'><strong>Visit</strong> us</a>")
        );
        assert_eq!(state.draft.html.matches("<a ").count(), 1);
    }

    #[test]
    fn rich_mode_keeps_media_between_paragraphs_and_inside_cells() {
        let mut state = studio();
        let source = "<p>First</p><img src='cid:photo'><hr><table><tr><td>Left</td><td>Right</td></tr></table>";
        let _ = state.start(&json!({"html":source}), Mode::Rich);
        assert_eq!(state.editor.body.document.block_count(), 3);
        state
            .editor
            .body
            .set_selection(rte::DocSelection::caret(rte::DocPosition::new(0, 2)));
        state.editor.body.apply_action(rte::EditAction::SplitBlock);
        let _ = state.sync_editor();
        assert!(
            state
                .draft
                .html
                .contains("</p><img src='cid:photo'><hr><table>")
        );
        assert!(state.draft.html.contains("<td>Left</td><td>Right</td>"));
        state.editor.body.perform(rte::Action::Undo);
        let _ = state.sync_editor();
        assert_eq!(&*state.draft.html, source);
        state.editor.body.perform(rte::Action::SelectAll);
        state
            .editor
            .body
            .apply_action(rte::EditAction::InsertText("Only text".into()));
        let _ = state.sync_editor();
        assert!(state.draft.html.contains("Only text"));
        assert!(
            state
                .draft
                .html
                .contains("<img src='cid:photo'><hr><table>")
        );
        assert!(!state.draft.html.contains("Right"));
    }

    #[test]
    fn rich_formatting_round_trips_without_internal_markers() {
        let mut state = studio();
        let _ = state.update(Action::New(Mode::Rich));
        state
            .editor
            .body
            .apply_action(rte::EditAction::InsertText("Hello".into()));
        state.editor.body.perform(rte::Action::SelectAll);
        for style in [rte::InlineStyle::BOLD, rte::InlineStyle::ITALIC] {
            state
                .editor
                .body
                .apply_action(rte::EditAction::ToggleInlineStyle(style));
        }
        let _ = state.sync_editor();
        let formatted = std::sync::Arc::clone(&state.draft.html);
        assert!(rtsk::supported_template(&formatted));
        assert!(formatted.contains("Hello"));
        assert_ne!(&*formatted, "<p>Hello</p>");
        let _ = state.update(Action::Mode(Mode::Code));
        assert_eq!(state.source.text(), &*formatted);
        let _ = state.update(Action::Mode(Mode::Plain));
        assert_eq!(state.source.text(), "Hello");
    }
}
