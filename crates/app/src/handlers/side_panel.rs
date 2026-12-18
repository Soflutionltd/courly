//! The side panel: open, close and switch modules on the user's word only,
//! keep My Day's events loaded while it shows, and manage templates.

use std::sync::Arc;

use iced::Task;
use jiff::Zoned;
use rust_i18n::t;

use crate::app::ReadyApp;
use crate::message::Message;
use crate::pop_out::compose::ComposeMessage;
use crate::pop_out::{PopOutMessage, PopOutWindow};
use crate::ui::calendar::{CalendarEventData, CalendarMessage};
use crate::ui::side_panel::SidePanelMessage;
use crate::ui::side_panel::my_day::MyDayMessage;
use crate::ui::side_panel::templates::Templates;
use crate::ui::side_panel::templates::{Template, TemplatesMessage};

/// Hour a new event from My Day starts at on a day other than today.
const NEW_EVENT_DEFAULT_HOUR: u32 = 9;

impl ReadyApp {
    pub(crate) fn open_panel_extension(&mut self, id: String) -> Task<Message> {
        if self.window.extensions.shortcut_label(&id).is_none() {
            return Task::none();
        }
        if id == crate::extension_store::SIGNATURES {
            return self.open_workspace(&id);
        }
        self.side_panel.my_day.daily.page = None;
        if id == crate::extension_store::TEMPLATES {
            self.side_panel.workspace = None;
            self.side_panel.module = crate::ui::side_panel::Module::Templates;
        } else {
            // Workspace-only packages have no mail access. Keep their code in the isolated host.
            self.side_panel.workspace = Some(id);
        }
        self.set_side_panel(true)
    }

    pub(crate) fn handle_side_panel(&mut self, message: SidePanelMessage) -> Task<Message> {
        use crate::ui::side_panel::Module;
        let menu_was_open = std::mem::take(&mut self.side_panel.tab_menu);
        match message {
            SidePanelMessage::Browse(event) => {
                self.side_panel.catalog_view.update(event);
                Task::none()
            }
            SidePanelMessage::Inbox => {
                if !self.release_inline_compose() {
                    return Task::none();
                }
                let show = self.update(Message::SetAppMode(crate::app::AppMode::Mail));
                let inbox = self.update(Message::Sidebar(
                    crate::ui::sidebar::SidebarMessage::Select(types::SidebarSelection::Inbox),
                ));
                Task::batch([show, inbox])
            }
            SidePanelMessage::NewMail => {
                let show = self.update(Message::SetAppMode(crate::app::AppMode::Mail));
                Task::batch([show, self.update(Message::Compose)])
            }
            SidePanelMessage::CloseEditor => {
                if let Some(id) = self.inline_compose {
                    return self.close_draft_tab(id);
                }
                Task::none()
            }
            SidePanelMessage::ToggleTabs => {
                self.side_panel.tab_menu = !menu_was_open;
                Task::none()
            }
            SidePanelMessage::DismissTabs => Task::none(),
            SidePanelMessage::SelectReader(id) => self.select_reading_tab(id),
            SidePanelMessage::CloseReader(id) => self.close_reading_tab(id),
            SidePanelMessage::SelectDraft(id) => self.select_draft_tab(id),
            SidePanelMessage::CloseDraft(id) => self.close_draft_tab(id),
            SidePanelMessage::CloseCalendar => {
                self.side_panel.calendar_tab = false;
                if self.app_mode == crate::app::AppMode::Calendar {
                    self.app_mode = crate::app::AppMode::Mail;
                }
                Task::none()
            }
            SidePanelMessage::CloseLibrary => {
                self.side_panel.library_tab = false;
                self.side_panel.library_open = false;
                Task::none()
            }
            SidePanelMessage::Manage => {
                self.side_panel.library_tab = true;
                self.side_panel.studio.open = false;
                self.toolbar
                    .update(crate::ui::toolbar::ToolbarMessage::Done);
                self.toolbar.overflow_open = false;
                self.toolbar.menu = None;
                self.side_panel.dragging = None;
                self.side_panel.library_open = true;
                self.market(crate::extension_store::Action::Browse)
            }
            SidePanelMessage::BackToMail => {
                self.side_panel.library_tab = false;
                self.side_panel.library_open = false;
                self.update(Message::SetAppMode(crate::app::AppMode::Mail))
            }
            SidePanelMessage::Drag(module) => {
                self.side_panel.dragging = module;
                Task::none()
            }
            SidePanelMessage::Move(module) => {
                if self.side_panel.dragging.is_some_and(|m| m != module) {
                    self.side_panel.dragging = None;
                    self.window
                        .extensions
                        .apply(crate::ui::side_panel::extensions::Change::Swap);
                    self.settings.extensions = self.window.extensions.clone();
                    return self.schedule_window_save();
                }
                Task::none()
            }
            SidePanelMessage::Studio(event) => self.handle_studio(event),
            SidePanelMessage::Toggle => self.set_side_panel(!self.side_panel.open),
            SidePanelMessage::Close => self.set_side_panel(false),
            SidePanelMessage::Show(module) => {
                self.side_panel.my_day.daily.page = None;
                self.side_panel.dragging = None;
                if !self.window.extensions.tabs().any(|m| m == module)
                    && !(module == Module::Templates
                        && self.window.extensions.enabled()
                        && self.window.extensions.compose)
                {
                    return Task::none();
                }
                self.side_panel.workspace = None;
                self.side_panel.module = module;
                self.set_side_panel(true)
            }
            SidePanelMessage::MyDay(message) => self.handle_my_day(message),
            SidePanelMessage::Templates(message) if self.window.extensions.enabled() => {
                self.handle_templates(message)
            }
            SidePanelMessage::Templates(_) => Task::none(),
        }
    }

    pub(crate) fn refresh_extensions(&mut self) -> Task<Message> {
        if self
            .side_panel
            .workspace
            .as_ref()
            .is_some_and(|id| self.window.extensions.shortcut_label(id).is_none())
        {
            self.side_panel.workspace = None;
        }
        if !self.side_panel.shows_templates() || !self.window.extensions.enabled() {
            self.side_panel.module = self.window.extensions.resolve(self.side_panel.module);
        }
        if !self.window.extensions.enabled() {
            self.side_panel.templates = Templates::default();
        }
        self.set_side_panel(self.side_panel.open)
    }
    pub(super) fn set_side_panel(&mut self, open: bool) -> Task<Message> {
        // Clamping on a narrow window can also change the two left columns.
        (self.sidebar_width, self.thread_list_width) = self
            .side_panel
            .toggle_widths(open, (self.sidebar_width, self.thread_list_width));
        self.side_panel.set_open(open);
        self.clamp_panel_widths();
        self.window.side_panel_open = open;
        self.window.side_panel_module = self.side_panel.module;
        if let Some(data_dir) = crate::APP_DATA_DIR.get() {
            self.window.save(data_dir);
        }
        // My Day lists the calendars too: an open panel that has none yet
        // loads them with the events.
        let agenda =
            if open && self.window.extensions.calendar && self.calendar.calendars.is_empty() {
                self.reload_calendar_events()
            } else {
                self.reload_my_day()
            };
        Task::batch([agenda, self.reload_templates()])
    }

    /// Loads My Day's events when it is on screen; nothing otherwise.
    pub(crate) fn reload_my_day(&mut self) -> Task<Message> {
        if !self.window.extensions.calendar || !self.side_panel.shows_my_day() {
            return Task::none();
        }
        let (generation, from, to) = self.side_panel.my_day.begin_load(self.calendar.week_start);
        let db = Arc::clone(&self.db);
        let items = self.reload_daily_items();
        let events = Task::perform(
            async move { db.load_calendar_events_for_view(from, to).await },
            move |result| {
                Message::SidePanel(SidePanelMessage::MyDay(MyDayMessage::Loaded(
                    generation, result,
                )))
            },
        );
        Task::batch([events, items])
    }

    pub(super) fn reload_daily_items(&mut self) -> Task<Message> {
        if !self.window.extensions.calendar || !self.side_panel.shows_my_day() {
            return Task::none();
        }
        self.side_panel.my_day.daily.generation += 1;
        let generation = self.side_panel.my_day.daily.generation;
        self.fetch_commitments().map(move |loaded| {
            crate::ui::side_panel::daily::message(crate::ui::side_panel::daily::Event::Items(
                generation, loaded,
            ))
        })
    }

    fn handle_my_day(&mut self, message: MyDayMessage) -> Task<Message> {
        let my_day = &mut self.side_panel.my_day;
        match message {
            MyDayMessage::PrevMonth => {
                my_day.shift_month(-1);
                self.reload_my_day()
            }
            MyDayMessage::NextMonth => {
                my_day.shift_month(1);
                self.reload_my_day()
            }
            MyDayMessage::SelectDate(date) => {
                my_day.select(date);
                self.reload_my_day()
            }
            MyDayMessage::Today => {
                let today = my_day.today;
                my_day.select(today);
                self.reload_my_day()
            }
            MyDayMessage::ToggleMonth => {
                my_day.unfolded = !my_day.unfolded;
                let start = my_day.start;
                my_day.select(start);
                self.reload_my_day()
            }
            MyDayMessage::NewEvent => {
                let hour = if my_day.start == my_day.today {
                    (u32::from(Zoned::now().hour().unsigned_abs()) + 1).min(23)
                } else {
                    NEW_EVENT_DEFAULT_HOUR
                };
                let event = CalendarEventData::new_at(my_day.start, hour);
                self.handle_calendar(CalendarMessage::OpenEventEditor(Some(event)))
            }
            MyDayMessage::OpenEvent(event_id) => {
                self.handle_calendar(CalendarMessage::EventClicked(event_id))
            }
            MyDayMessage::Daily(event) => self.handle_daily(event),
            MyDayMessage::Loaded(generation, Ok(mut events)) => {
                events.retain(|event| self.sidebar.focus.allows(&event.account_id));
                my_day.finish_load(generation, events);
                Task::none()
            }
            MyDayMessage::Loaded(generation, Err(error)) => {
                if my_day.is_current(generation) {
                    log::error!("My Day: loading events failed: {error}");
                    self.status = t!("calendar.my_day.load_failed", error = error).into_owned();
                }
                Task::none()
            }
            MyDayMessage::Tick => {
                if my_day.roll_over(Zoned::now().date()) {
                    self.reload_my_day()
                } else {
                    self.reload_daily_items()
                }
            }
            MyDayMessage::ToggleCalendar(calendar_id, visible) => self.handle_calendar(
                CalendarMessage::ToggleCalendarVisibility(calendar_id, visible),
            ),
            // A calendar comes with its account: Outlook, Google and JMAP
            // sync theirs, and an IMAP account takes a CalDAV address.
            MyDayMessage::ConnectCalendar => self.handle_open_add_account_wizard(),
        }
    }

    /// Loads the templates when their list is on screen; nothing otherwise.
    pub(crate) fn reload_templates(&self) -> Task<Message> {
        if !self.window.extensions.enabled() || !self.side_panel.shows_templates() {
            return Task::none();
        }
        let db = Arc::clone(&self.db);
        Task::perform(
            async move {
                let rows =
                    rtsk::db::queries_extra::db_get_all_templates(&db.read_db_state()).await?;
                Ok(rows
                    .into_iter()
                    .map(|row| {
                        Template::new(row.id, row.account_id, row.name, row.subject, row.body_html)
                    })
                    .collect())
            },
            |result| templates_message(TemplatesMessage::Loaded(result)),
        )
    }

    fn handle_templates(&mut self, message: TemplatesMessage) -> Task<Message> {
        use crate::studio::Event;
        match &message {
            TemplatesMessage::Insert(id)
            | TemplatesMessage::Edit(id)
            | TemplatesMessage::Delete(id)
            | TemplatesMessage::ConfirmDelete(id)
                if !self
                    .side_panel
                    .templates
                    .find(id)
                    .is_some_and(|m| m.visible_for(self.template_account())) =>
            {
                return Task::none();
            }
            _ => {}
        }
        let templates = &mut self.side_panel.templates;
        match message {
            TemplatesMessage::Loaded(Ok(list)) => {
                if templates.templates == list {
                    return Task::none();
                }
                templates.templates = list;
                self.refresh_studio_templates()
            }
            TemplatesMessage::Loaded(Err(error)) => {
                log::error!("Templates: loading failed: {error}");
                self.status =
                    t!("main.side_panel.templates.load_failed", error = error).into_owned();
                Task::none()
            }
            TemplatesMessage::Studio(event) => self.handle_studio(event),
            TemplatesMessage::Favorite(id) => {
                self.window.extensions.favorite(id);
                self.settings.extensions = self.window.extensions.clone();
                self.schedule_window_save()
            }
            TemplatesMessage::New if cfg!(any(target_os = "macos", target_os = "windows")) => {
                self.handle_studio(Event::New)
            }
            TemplatesMessage::Edit(id) if cfg!(any(target_os = "macos", target_os = "windows")) => {
                self.handle_studio(Event::Edit(id))
            }
            TemplatesMessage::Query(query) => {
                templates.query = query;
                Task::none()
            }
            TemplatesMessage::New => {
                let default_account_id = self.template_account().map(str::to_owned);
                self.side_panel.templates.start_new(default_account_id);
                Task::none()
            }
            TemplatesMessage::Edit(id) => {
                templates.start_edit(&id);
                Task::none()
            }
            TemplatesMessage::Name(name) => {
                if let Some(editor) = templates.editor.as_mut() {
                    editor.name = name;
                }
                Task::none()
            }
            TemplatesMessage::ToggleScopeMenu => {
                if let Some(editor) = templates.editor.as_mut() {
                    editor.scope_open = !editor.scope_open;
                }
                Task::none()
            }
            TemplatesMessage::AccountScope(account_id) => {
                if let Some(editor) = templates.editor.as_mut() {
                    editor.account_id = account_id;
                    editor.scope_open = false;
                }
                Task::none()
            }
            TemplatesMessage::Subject(subject) => {
                if let Some(editor) = templates.editor.as_mut() {
                    editor.subject = subject;
                }
                Task::none()
            }
            TemplatesMessage::Body(action) => {
                if let Some(editor) = templates.editor.as_mut() {
                    // Only an edit closes the open menu: typing in a menu's
                    // field takes the focus away from the editor, which
                    // reports it here too.
                    if matches!(action, rte::Action::Edit(_)) {
                        editor.format_bar.close();
                    }
                    editor.body.perform(action);
                }
                Task::none()
            }
            TemplatesMessage::ToggleFormatMenu(menu) => {
                let Some(editor) = templates.editor.as_mut() else {
                    return Task::none();
                };
                editor.format_bar.toggle(menu);
                editor.format_bar.focus_field()
            }
            TemplatesMessage::FormatQuery(query) => {
                if let Some(editor) = templates.editor.as_mut() {
                    editor.format_bar.set_query(query);
                }
                Task::none()
            }
            TemplatesMessage::InstallFonts => {
                if let Some(editor) = templates.editor.as_mut() {
                    editor.format_bar.close();
                }
                Task::done(Message::InstallFonts(None))
            }
            TemplatesMessage::OpenFontManager => {
                if let Some(editor) = templates.editor.as_mut() {
                    editor.format_bar.close();
                }
                Task::done(Message::OpenFontManager(None))
            }
            TemplatesMessage::Cancel => {
                templates.editor = None;
                Task::none()
            }
            TemplatesMessage::Save => self.save_template(),
            TemplatesMessage::Saved(Ok(_)) => {
                templates.editor = None;
                self.reload_templates()
            }
            TemplatesMessage::Saved(Err(error)) => {
                if let Some(editor) = templates.editor.as_mut() {
                    editor.saving = false;
                }
                log::error!("Templates: saving failed: {error}");
                self.status =
                    t!("main.side_panel.templates.save_failed", error = error).into_owned();
                Task::none()
            }
            TemplatesMessage::Delete(id) => {
                templates.confirm_delete = Some(id);
                Task::none()
            }
            TemplatesMessage::CancelDelete => {
                templates.confirm_delete = None;
                Task::none()
            }
            TemplatesMessage::ConfirmDelete(id) => {
                templates.confirm_delete = None;
                self.delete_template(id)
            }
            TemplatesMessage::Deleted(Ok(())) => self.reload_templates(),
            TemplatesMessage::Deleted(Err(error)) => {
                log::error!("Templates: deleting failed: {error}");
                self.status =
                    t!("main.side_panel.templates.delete_failed", error = error).into_owned();
                self.reload_templates()
            }
            TemplatesMessage::Insert(id) => {
                self.window.extensions.used(id.clone());
                self.settings.extensions = self.window.extensions.clone();
                let action = if cfg!(any(target_os = "macos", target_os = "windows"))
                    && self.side_panel.templates.find(&id).is_some_and(|m| {
                        m.body_html.contains("{{")
                            || m.subject.as_deref().is_some_and(|s| s.contains("{{"))
                    }) {
                    self.handle_studio(Event::Fill(id))
                } else {
                    self.insert_template(&id)
                };
                Task::batch([self.schedule_window_save(), action])
            }
        }
    }

    fn save_template(&mut self) -> Task<Message> {
        let Some(editor) = self.side_panel.templates.editor.as_mut() else {
            return Task::none();
        };
        let Some(client) = self.service_client.clone() else {
            return Task::done(templates_message(TemplatesMessage::Saved(Err(t!(
                "main.side_panel.templates.service_unavailable"
            )
            .into_owned()))));
        };
        editor.saving = true;
        let params = service_api::TemplateSaveParams {
            expected_version: editor.version.clone(),
            id: editor.id.clone(),
            account_id: editor.account_id.clone(),
            name: editor.name.clone(),
            subject: Some(editor.subject.clone()),
            body_html: editor.body.to_html(),
        };
        Task::perform(
            async move {
                client
                    .save_template(params)
                    .await
                    .map_err(|e| e.to_string())
            },
            |result| templates_message(TemplatesMessage::Saved(result)),
        )
    }

    fn delete_template(&self, id: String) -> Task<Message> {
        let Some(client) = self.service_client.clone() else {
            return Task::done(templates_message(TemplatesMessage::Deleted(Err(t!(
                "main.side_panel.templates.service_unavailable"
            )
            .into_owned()))));
        };
        Task::perform(
            async move { client.delete_template(id).await.map_err(|e| e.to_string()) },
            |result| templates_message(TemplatesMessage::Deleted(result)),
        )
    }

    /// Puts a template into the message being written: the reply open
    /// beside the mail, else the compose window used last, else a new
    /// message. Its subject only fills an empty subject.
    fn insert_template(&mut self, id: &str) -> Task<Message> {
        let Some(template) = self.side_panel.templates.find(id).cloned() else {
            return Task::none();
        };
        if !rtsk::supported_template(&template.body_html) {
            self.status = t!("ext.unsupported").into_owned();
            return Task::none();
        }
        let Some(window_id) = self.template_target() else {
            return self
                .open_compose_from_template(template.subject.as_deref(), &template.body_html);
        };
        let Some(PopOutWindow::Compose(state)) = self.pop_out_windows.get_mut(&window_id) else {
            return Task::none();
        };
        state.body.insert_template(&template.body_html);
        state.draft_dirty = true;
        if state.subject.trim().is_empty()
            && let Some(subject) = template.subject
        {
            state.subject = subject;
        }
        let body_focus = Task::done(Message::PopOut(
            window_id,
            PopOutMessage::Compose(ComposeMessage::BodyChanged(rte::Action::Focus)),
        ));
        if self.inline_compose == Some(window_id) {
            body_focus
        } else {
            Task::batch([iced::window::gain_focus(window_id), body_focus])
        }
    }

    /// The sender wins over the folder. Never guess a mailbox in a unified view.
    pub(crate) fn template_account(&self) -> Option<&str> {
        if let Some(window) = self.template_target()
            && let Some(PopOutWindow::Compose(state)) = self.pop_out_windows.get(&window)
        {
            return state
                .from_account
                .as_ref()
                .map(|account| account.id.as_str());
        }
        if let Some(index) = self.sidebar.selected_account_index() {
            return Some(self.sidebar.accounts[index].id.as_str());
        }
        match self.sidebar.accounts.as_slice() {
            [only] => Some(only.id.as_str()),
            _ => None,
        }
    }

    pub(crate) fn template_target(&self) -> Option<iced::window::Id> {
        if let Some((id, _)) = self.inline_compose_for_selected_thread() {
            return Some(id);
        }
        self.last_compose_window
            .filter(|id| matches!(self.pop_out_windows.get(id), Some(PopOutWindow::Compose(_))))
    }
}

fn templates_message(message: TemplatesMessage) -> Message {
    Message::SidePanel(SidePanelMessage::Templates(message))
}
