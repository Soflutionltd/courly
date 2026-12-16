//! Iced workspace. HTML is document data only.
mod document;
mod rich;
pub(crate) mod signatures;
pub(super) mod smoke;
pub(crate) mod surface;
mod view;
use crate::{
    app::ReadyApp, message::Message, pop_out::PopOutWindow, ui::side_panel::SidePanelMessage,
};
use iced::{Task, window};
use rust_i18n::t;
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Debug, Clone)]
pub enum Event {
    Signatures(Box<signatures::Action>),
    Library,
    New,
    Edit(String),
    Compose(bool),
    Fill(String),
    Recovery(Result<(), String>),
    Request(String),
    Saved(Result<(String, String), String>),
    Ui(Box<surface::Action>),
    Reply(std::sync::Arc<Value>),
    Failed(String),
    Resume,
    CloseTab,
    Close,
    File(Result<Option<String>, String>),
}
#[derive(Default)]
pub struct Studio {
    extension: String,
    native: Option<Box<surface::Workspace>>,
    signatures: Option<Box<signatures::Editor>>,
    account: Option<String>,
    pub open: bool,

    saving: bool,
    target: Option<window::Id>,
    snapshot: Option<(String, String)>,
}
pub fn message(e: Event) -> Message {
    Message::SidePanel(SidePanelMessage::Studio(e))
}
#[derive(Deserialize, Default)]
#[serde(default)]
struct Request {
    version: Option<String>,
    action: String,
    id: Option<String>,
    account: Option<String>,
    name: String,
    subject: String,
    html: String,
}
impl Studio {
    fn activate_tab(&mut self, close: bool) -> Task<Message> {
        if let Some(editor) = self.signatures.as_mut() {
            self.open = true;
            return if close { editor.exit() } else { Task::none() };
        }
        let Some(editor) = self.native.as_mut() else {
            return Task::none();
        };
        self.open = true;
        if close && !self.saving {
            return editor.update(surface::Action::Exit(true));
        }
        Task::none()
    }

    pub(crate) fn tab(&self) -> Option<(bool, &str)> {
        if self.signatures.is_some() {
            return Some((self.open, "Signatures"));
        }
        self.native.as_ref().map(|editor| {
            let name = editor.draft.name.trim();
            (
                self.open,
                if name.is_empty() {
                    surface::tr("Templates", "Modèles")
                } else {
                    name
                },
            )
        })
    }

    pub(crate) fn view(&self, width: f32) -> Option<iced::Element<'_, Message>> {
        if let Some(editor) = self.signatures.as_ref().filter(|_| self.open) {
            return Some(editor.view(width).map(signatures::dispatch));
        }
        self.native
            .as_ref()
            .filter(|_| self.open)
            .map(|editor| editor.view(width).map(surface::dispatch))
    }
}
impl ReadyApp {
    fn studio_templates(&self, active: Option<&str>) -> Vec<Value> {
        self.side_panel.templates.templates.iter().filter(|m|m.visible_for(active)).map(|m|json!({"id":m.id,"name":m.name,"subject":m.subject,"html":m.body_html,"account":m.account_id,"version":m.version()})).collect()
    }
    pub(crate) fn refresh_studio_templates(&self) -> Task<Message> {
        let studio = &self.side_panel.studio;
        if studio.native.is_none() || studio.extension != crate::extension_store::TEMPLATES {
            return Task::none();
        }
        surface::reply(
            self.main_window_id,
            json!({"updatedTemplates":self.studio_templates(studio.account.as_deref())}),
        )
    }

    pub(crate) fn handle_studio(&mut self, event: Event) -> Task<Message> {
        if self.side_panel.studio.signatures.is_some() {
            return match event {
                Event::Library
                | Event::New
                | Event::Edit(_)
                | Event::Compose(_)
                | Event::Fill(_) => {
                    self.side_panel.studio.open = true;
                    self.update_signatures_editor(signatures::Action::Navigate(
                        signatures::Next::Templates(Box::new(event)),
                    ))
                }
                Event::CloseTab => self.side_panel.studio.activate_tab(true),
                Event::Resume => self.side_panel.studio.activate_tab(false),
                Event::Signatures(action) => self.update_signatures_editor(*action),
                Event::Ui(action) => match *action {
                    surface::Action::Escape => {
                        self.update_signatures_editor(signatures::Action::Escape)
                    }
                    surface::Action::Save => {
                        self.update_signatures_editor(signatures::Action::Save)
                    }
                    _ => Task::none(),
                },
                _ => Task::none(),
            };
        }
        let isolated = self.side_panel.studio.native.is_some()
            && self.side_panel.studio.extension != crate::extension_store::TEMPLATES;
        if !isolated
            && self.side_panel.studio.native.is_none()
            && !self.window.extensions.enabled()
            && !matches!(event, Event::Close | Event::Failed(_))
        {
            return Task::none();
        }
        match event {
            Event::Library | Event::New | Event::Edit(_) | Event::Compose(_) | Event::Fill(_) => {
                self.launch_studio(event)
            }
            Event::Signatures(_) => Task::none(),
            Event::Resume => self.side_panel.studio.activate_tab(false),
            Event::CloseTab => self.side_panel.studio.activate_tab(true),
            Event::Close => {
                if self.side_panel.studio.saving {
                    return Task::none();
                }
                self.side_panel.studio = Studio::default();
                self.reload_templates()
            }
            Event::Ui(action) => {
                if self.side_panel.studio.saving {
                    return Task::none();
                }
                if let Some(editor) = self.side_panel.studio.native.as_mut() {
                    editor.update(*action)
                } else {
                    Task::none()
                }
            }
            Event::Reply(payload) => {
                if let Some(editor) = self.side_panel.studio.native.as_mut() {
                    editor.reply(&payload)
                } else {
                    Task::none()
                }
            }
            Event::Failed(error) => {
                log::error!("Template studio: {error}");
                self.status = if isolated {
                    t!("ext.workspace_failed")
                } else {
                    t!("ext.failed")
                }
                .into_owned();
                self.side_panel.studio = Studio::default();
                Task::none()
            }
            Event::Saved(answer) => {
                self.side_panel.studio.saving = false;
                match answer {
                    Ok((id, version)) => Task::batch([
                        self.reload_templates(),
                        surface::reply(self.main_window_id, json!({"saved":id,"version":version})),
                    ]),
                    Err(_) => surface::reply(self.main_window_id, json!({"error":true})),
                }
            }
            Event::Recovery(answer) => {
                if answer.is_err() {
                    return surface::reply(self.main_window_id, json!({"recoveryError":true}));
                }
                Task::none()
            }
            Event::File(answer) => surface::reply(
                self.main_window_id,
                match answer {
                    Ok(Some(html)) => json!({"file":html}),
                    Ok(None) => json!({"done":true}),
                    Err(_) => json!({"error":true}),
                },
            ),
            Event::Request(raw) => {
                if self.side_panel.studio.native.is_none() {
                    return Task::none();
                }
                let error = || surface::reply(self.main_window_id, json!({"error":true}));
                let Ok(req) = serde_json::from_str::<Request>(&raw) else {
                    return error();
                };
                if isolated && !matches!(req.action.as_str(), "loaded" | "close") {
                    return Task::none();
                }
                if matches!(req.action.as_str(), "replace" | "insert" | "save")
                    && !rtsk::supported_template(&req.html)
                {
                    return error();
                }
                if req.html.len() > MAX_SIZE
                    || req.name.len() > 512
                    || req.subject.len() > 4096
                    || req.subject.contains(['\n', '\r'])
                {
                    return error();
                }
                if self.side_panel.studio.saving {
                    return Task::none();
                }
                match req.action.as_str() {
                    "loaded" => Task::none(),
                    "close" => self.handle_studio(Event::Close),
                    "publish" => {
                        crate::ui::reading_pane::open_url_in_browser(
                            "https://github.com/Soflutionltd/courly/upload/main/extensions/templates/community",
                        );
                        Task::none()
                    }
                    "recover" | "clear" => recovery(if req.action == "recover" {
                        Some(
                            json!({"account":req.account,"name":req.name,"subject":req.subject,"html":req.html}),
                        )
                    } else {
                        None
                    }),
                    "import" | "export" | "share" => {
                        Task::perform(file(req), |answer| message(Event::File(answer)))
                    }
                    "favorite" => {
                        if let Some(id) = req.id {
                            self.window.extensions.favorite(id);
                            self.settings.extensions = self.window.extensions.clone();
                            return self.schedule_window_save();
                        }
                        error()
                    }
                    "save" => {
                        if req.name.trim().is_empty()
                            || req.html.trim().is_empty()
                            || req.account.as_ref().is_some_and(|id| {
                                !self.sidebar.accounts.iter().any(|a| &a.id == id)
                            })
                        {
                            return error();
                        }
                        let Some(client) = self.service_client.clone() else {
                            return error();
                        };
                        self.side_panel.studio.saving = true;
                        let params = service_api::TemplateSaveParams {
                            expected_version: req.version,
                            id: req.id,
                            account_id: req.account,
                            name: req.name,
                            subject: Some(req.subject),
                            body_html: req.html,
                        };
                        Task::perform(
                            async move {
                                let version = rtsk::db::queries_extra::template_version(
                                    params.account_id.as_deref(),
                                    &params.name,
                                    params.subject.as_deref(),
                                    &params.body_html,
                                );
                                client
                                    .save_template(params)
                                    .await
                                    .map(|id| (id, version))
                                    .map_err(|e| e.to_string())
                            },
                            |r| message(Event::Saved(r)),
                        )
                    }
                    "insert" | "replace" => {
                        let target = self.side_panel.studio.target;
                        if req.html.is_empty()
                            || self.template_target() != target
                            || self.template_account() != self.side_panel.studio.account.as_deref()
                        {
                            return error();
                        }
                        if let Some(id) = target {
                            let Some(PopOutWindow::Compose(state)) =
                                self.pop_out_windows.get_mut(&id)
                            else {
                                return error();
                            };
                            if !self.side_panel.studio.snapshot.as_ref().is_some_and(
                                |(html, subject)| {
                                    *html == state.body.to_html() && *subject == state.subject
                                },
                            ) {
                                return error();
                            }
                            if req.action == "replace" {
                                state.body = rte::EditorState::from_template(&req.html);
                                state.subject = req.subject;
                            } else {
                                state.body.insert_template(&req.html);
                                if state.subject.trim().is_empty() {
                                    state.subject = req.subject;
                                }
                            }
                            state.draft_dirty = true;
                            self.handle_studio(Event::Close)
                        } else if req.action == "insert" {
                            let close = self.handle_studio(Event::Close);
                            Task::batch([
                                close,
                                self.open_compose_from_template(Some(&req.subject), &req.html),
                            ])
                        } else {
                            error()
                        }
                    }
                    _ => error(),
                }
            }
        }
    }

    fn verified_extension(&self, id: &str) -> Option<crate::extension_store::Package> {
        let installed = self.window.extensions.packages.get(id)?;
        if !installed.enabled {
            return None;
        }
        match crate::extension_store::load(crate::APP_DATA_DIR.get()?, id, &installed.current) {
            Ok(package) => Some(package),
            Err(error) => {
                log::error!("Extension verification: {error}");
                None
            }
        }
    }

    fn handle_unavailable_extension(&mut self, id: &str) -> Task<Message> {
        self.status = if id == crate::extension_store::TEMPLATES {
            t!("ext.failed")
        } else {
            t!("ext.workspace_failed")
        }
        .into_owned();
        if let Some(pkg) = self.window.extensions.packages.get(id) {
            return self.rollback_extension(id, &pkg.current.sha256.clone());
        }
        Task::none()
    }

    pub(crate) fn open_workspace(&mut self, id: &str) -> Task<Message> {
        if self.side_panel.studio.tab().is_some() && self.side_panel.studio.extension == id {
            return self.side_panel.studio.activate_tab(false);
        }
        if self.side_panel.studio.tab().is_some() && id != crate::extension_store::TEMPLATES {
            self.status = surface::tr(
                "Close the current editor first",
                "Fermez d'abord l'éditeur ouvert",
            )
            .into();
            return self.side_panel.studio.activate_tab(false);
        }
        if self.side_panel.studio.native.is_some() || id == crate::extension_store::TEMPLATES {
            return Task::none();
        }
        let Some(package) = self.verified_extension(id) else {
            return self.handle_unavailable_extension(id);
        };
        if id == crate::extension_store::SIGNATURES {
            return self.launch_signatures(&package.ui);
        }
        if package.ui.is_null() {
            return self.handle_studio(Event::Failed("Native workspace required".into()));
        }
        let (native, task) = surface::Workspace::new(json!({}), package.ui);
        self.side_panel.studio = Studio {
            open: true,
            extension: id.into(),
            native: Some(Box::new(native)),
            ..Default::default()
        };
        task
    }

    fn launch_studio(&mut self, event: Event) -> Task<Message> {
        if self.side_panel.studio.native.is_some() {
            return self.handle_studio(Event::Resume);
        }
        let target = self.template_target();
        let compose = target.and_then(|id| match self.pop_out_windows.get(&id) {
            Some(PopOutWindow::Compose(s)) => Some(s),
            _ => None,
        });
        let recipient = compose.and_then(|s| match s.to.tokens.as_slice() {
            [one] if !one.is_group => Some(json!({"email":one.email,"name":one.label})),
            _ => None,
        });
        let snapshot = compose.map(|s| (s.body.to_html(), s.subject.clone()));
        let mut mode = "library";
        let mut selected = None;
        match event {
            Event::New => mode = "new",
            Event::Edit(id) => {
                mode = "edit";
                selected = Some(id);
            }
            Event::Fill(id) => {
                mode = "fill";
                selected = Some(id);
            }
            Event::Compose(copy) => mode = if copy { "copy" } else { "compose" },
            _ => {}
        }
        let accounts: Vec<Value> = self
            .sidebar
            .accounts
            .iter()
            .map(|a| json!({"id":a.id,"label":a.email}))
            .collect();
        let account = self.template_account().map(str::to_owned);
        let templates = self.studio_templates(account.as_deref());
        if let Some(selected) = &selected
            && !templates
                .iter()
                .any(|m| m["id"].as_str() == Some(selected.as_str()))
        {
            return Task::none();
        }
        let recovery = crate::APP_DATA_DIR
            .get()
            .and_then(|dir| std::fs::read(dir.join(RECOVERY)).ok())
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
            .filter(|m| {
                m["account"]
                    .as_str()
                    .is_none_or(|id| Some(id) == account.as_deref())
            });
        let id = crate::extension_store::TEMPLATES;
        let Some(package) = self.verified_extension(id) else {
            return self.handle_unavailable_extension(id);
        };
        let community = package.community;
        let payload = json!({"defaultAccount":account,"recovery":recovery,"community":community,"locale":rust_i18n::locale().to_string(),"mode":mode,"selected":selected,"accounts":accounts,"templates":templates,
            "favorites":self.window.extensions.favorites,"recipient":recipient,"draft":snapshot.as_ref().map(|(html,subject)|json!({"html":html,"subject":subject}))});
        if package.ui.is_null() {
            return self.handle_studio(Event::Failed("Native Templates package required".into()));
        }
        let (native, task) = surface::Workspace::new(payload, package.ui);
        self.side_panel.studio = Studio {
            extension: id.into(),
            account,
            native: Some(Box::new(native)),
            open: true,
            saving: false,
            target,
            signatures: None,
            snapshot,
        };
        task
    }
}
const RECOVERY: &str = "templates-recovery.json";
fn recovery(copy: Option<Value>) -> Task<Message> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static WRITER: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    static LATEST: AtomicU64 = AtomicU64::new(0);
    let revision = LATEST.fetch_add(1, Ordering::SeqCst) + 1;
    Task::perform(
        async move {
            let _guard = WRITER.lock().await;
            if LATEST.load(Ordering::SeqCst) != revision {
                return Ok(());
            }
            let dir = crate::APP_DATA_DIR
                .get()
                .ok_or("Missing application data directory")?;
            let path = dir.join(RECOVERY);
            let bytes = serde_json::to_vec(&copy).map_err(|e| e.to_string())?;
            crate::handlers::attachments::atomic_write(&path, &bytes)
                .await
                .map_err(|e| e.to_string())
        },
        |r| message(Event::Recovery(r)),
    )
}
const MAX_SIZE: usize = 2 * 1024 * 1024;

async fn file(req: Request) -> Result<Option<String>, String> {
    let dialog = rfd::AsyncFileDialog::new();
    if req.action == "import" {
        let Some(file) = dialog
            .add_filter("HTML / JSON", &["html", "htm", "json"])
            .pick_file()
            .await
        else {
            return Ok(None);
        };
        let bytes = tokio::fs::metadata(file.path())
            .await
            .map_err(|e| e.to_string())?
            .len();
        if bytes > MAX_SIZE as u64 {
            return Err("size".into());
        }
        return tokio::fs::read_to_string(file.path())
            .await
            .map(Some)
            .map_err(|e| e.to_string());
    }
    let share = req.action == "share";
    let Some(file) = dialog
        .set_file_name(if share {
            "template.json"
        } else {
            "template.html"
        })
        .save_file()
        .await
    else {
        return Ok(None);
    };
    let content = if share {
        serde_json::to_string_pretty(
            &json!({"format":1,"name":req.name,"subject":req.subject,"html":req.html}),
        )
        .map_err(|e| e.to_string())?
    } else {
        req.html
    };
    tokio::fs::write(file.path(), content)
        .await
        .map_err(|e| e.to_string())?;
    Ok(None)
}
