use crate::ui::undoable::UndoableText;
use iced::Task;
use rust_i18n::t;

use crate::ui::settings::types::*;

impl Settings {
    pub(super) fn handle_signature_save(
        &mut self,
    ) -> (Task<SettingsMessage>, Option<SettingsEvent>) {
        let Some(mut body_html) = self.signature_output() else {
            return (Task::none(), None);
        };
        let Some(ref mut editor) = self.signature_editor else {
            return (Task::none(), None);
        };
        let name = editor.name.text().trim().to_string();
        // Save stays clickable so that a missing field is named instead of
        // leaving a dead button.
        if editor.account_id.is_empty() {
            editor.save_error = Some(t!("settings.signatures.account_required").into_owned());
            return (Task::none(), None);
        }
        if name.is_empty() {
            editor.save_error = Some(t!("settings.signatures.name_required").into_owned());
            return (iced::widget::operation::focus("sig-name".to_string()), None);
        }
        if body_html.trim().is_empty()
            || body_html.len() > 2 * 1024 * 1024
            || self.signature_page.source.is_some()
                && editor.body_changed
                && !rtsk::provider::html_sanitizer::supported_template(&body_html)
        {
            editor.save_error = Some(t!("settings.prefs.invalid").into_owned());
            return (Task::none(), None);
        }
        if let Some(id) = &editor.signature_id {
            let Some(sig) = self
                .signatures
                .iter()
                .find(|s| s.id == *id && s.account_id == editor.account_id)
            else {
                editor.save_error = Some(t!("settings.prefs.conflict").into_owned());
                return (Task::none(), None);
            };
            if editor.original.as_ref() != Some(&sig.revision()) {
                editor.save_error = Some(t!("settings.prefs.conflict").into_owned());
                return (Task::none(), None);
            }
            let route = sig.body_html.len() - rte::mail_html::strip_route(&sig.body_html).len();
            body_html.insert_str(0, &sig.body_html[..route]);
        }
        let request = SignatureSaveRequest {
            id: editor.signature_id.clone(),
            account_id: editor.account_id.clone(),
            name,
            body_html,
            is_default: editor.is_default,
            is_reply_default: editor.is_reply_default,
        };
        self.signature_page.saving = true;
        self.signature_page.notice = None;
        (Task::none(), Some(SettingsEvent::SaveSignature(request)))
    }
}

impl Settings {
    /// Importing an HTML signature and keeping its rendered preview current.
    pub(super) fn handle_signature_html(&mut self, msg: SettingsMessage) -> Task<SettingsMessage> {
        match &msg {
            SettingsMessage::SignatureEditorImportHtml
            | SettingsMessage::SignatureEditorInsertImage => self.signature_page.waiting = true,
            SettingsMessage::SignatureEditorHtmlImported(_)
            | SettingsMessage::SignatureEditorImagePicked(_)
            | SettingsMessage::SignatureEditorHtmlPasted(_) => self.signature_page.waiting = false,
            _ => {}
        }
        let Some(editor) = self.signature_editor.as_mut() else {
            return Task::none();
        };
        let start = match msg {
            SettingsMessage::SignatureEditorImportHtml => {
                return Task::perform(
                    pick_signature_file(),
                    SettingsMessage::SignatureEditorHtmlImported,
                );
            }
            SettingsMessage::SignatureEditorHtmlImported(Ok(None)) => false,
            SettingsMessage::SignatureEditorHtmlImported(Ok(Some(html))) => {
                editor.import_error = None;
                editor.dirty = true;
                self.signature_page.source = None;
                editor.body_changed = true;
                editor.set_body(html)
            }
            SettingsMessage::SignatureEditorInsertImage => {
                return Task::perform(
                    crate::ui::widgets::pick_image(),
                    SettingsMessage::SignatureEditorImagePicked,
                );
            }
            SettingsMessage::SignatureEditorImagePicked(Ok(Some(action))) => {
                editor.body_changed = true;
                editor.body_editor.perform(rte::Action::Edit(action));
                editor.import_error = None;
                editor.dirty = true;
                false
            }
            SettingsMessage::SignatureEditorImagePicked(Ok(None)) => false,
            SettingsMessage::SignatureEditorImagePicked(Err(error)) => {
                editor.import_error = Some(error);
                false
            }
            SettingsMessage::SignatureEditorHtmlImported(Err(error)) => {
                editor.import_error =
                    Some(t!("settings.signatures.import_failed", error = error).into_owned());
                false
            }
            SettingsMessage::SignatureEditorHtmlPasted(Ok(pasted)) => {
                editor.import_error = (pasted.missing_images > 0).then(|| {
                    t!(
                        "settings.signatures.images_missing",
                        count = pasted.missing_images
                    )
                    .into_owned()
                });
                editor.dirty = true;
                editor.body_changed = true;
                if editor.body_editor.document.flattened_text().is_empty()
                    && !crate::signature_html::is_laid_out(&editor.body_editor.to_html())
                {
                    editor.set_body(pasted.html)
                } else {
                    editor.body_editor.insert_html(&pasted.html);
                    false
                }
            }
            SettingsMessage::SignatureEditorHtmlPasted(Err(error)) => {
                editor.import_error =
                    Some(t!("settings.signatures.paste_failed", error = error).into_owned());
                false
            }
            SettingsMessage::SignatureEditorPreviewResized(width) => {
                editor.preview.set_width(width)
            }
            SettingsMessage::SignatureEditorPreviewShowRemote => editor.preview.allow_remote(),
            SettingsMessage::SignatureEditorPreviewRendered { inputs, body } => {
                editor.preview.finish(inputs, body)
            }
            SettingsMessage::SignatureEditorPreviewLink(url) => {
                crate::ui::reading_pane::open_url_in_browser(&url);
                false
            }
            _ => false,
        };
        if !start {
            return Task::none();
        }
        start_signature_preview(editor)
    }

    /// Re-render the signature preview on a new page appearance.
    pub fn set_signature_preview_appearance(
        &mut self,
        appearance: mail_html::Appearance,
    ) -> Task<SettingsMessage> {
        let Some(editor) = self.signature_editor.as_mut() else {
            return Task::none();
        };
        if !editor.preview.set_appearance(appearance) {
            return Task::none();
        }
        start_signature_preview(editor)
    }
}

fn start_signature_preview(editor: &mut SignatureEditorState) -> Task<SettingsMessage> {
    let Some(html) = editor.raw_html.as_deref() else {
        return Task::none();
    };
    let Some(inputs) = editor.preview.start() else {
        return Task::none();
    };
    let html =
        crate::signature_html::with_mail_font(html, crate::ui::widgets::mail_font_defaults());
    Task::perform(
        crate::ui::mail_body::render(html, inputs, Default::default()),
        move |body| SettingsMessage::SignatureEditorPreviewRendered { inputs, body },
    )
}

/// `Ok(None)` when the picker is cancelled.
async fn pick_signature_file() -> Result<Option<String>, String> {
    let Some(file) = rfd::AsyncFileDialog::new()
        .add_filter("HTML", &["htm", "html"])
        .pick_file()
        .await
    else {
        return Ok(None);
    };
    let path = file.path().to_path_buf();
    tokio::task::spawn_blocking(move || crate::signature_html::import_signature_file(&path))
        .await
        .map_err(|e| e.to_string())?
        .map(Some)
}

impl Settings {
    pub(super) fn new_signature(&mut self) {
        let Some(account) = self.signature_account().map(|a| a.id.clone()) else {
            return;
        };
        let mut editor = SignatureEditorState::blank();
        editor.account_id = account.clone();
        let first = !self.signatures.iter().any(|s| s.account_id == account);
        editor.is_default = first;
        editor.is_reply_default = first;
        self.signature_page = SignaturePage {
            account,
            ..Default::default()
        };
        self.signature_editor = Some(editor);
        self.confirm_delete_signature = None;
        self.open_select = None;
    }
    pub(super) fn signature_command(
        &mut self,
        command: SignatureCommand,
    ) -> (Task<SettingsMessage>, Option<SettingsEvent>) {
        use SignatureCommand as Command;
        match command {
            Command::Link => {
                if self.signature_page.link.take().is_none()
                    && let Some(editor) = &self.signature_editor
                {
                    self.signature_page.link =
                        Some((editor.body_editor.selection_text(), String::new()));
                }
            }
            Command::LinkText(s) => {
                if let Some(link) = &mut self.signature_page.link {
                    link.0 = s;
                }
            }
            Command::LinkUrl(s) => {
                if let Some(link) = &mut self.signature_page.link {
                    link.1 = s;
                }
            }
            Command::InsertLink => {
                if let (Some((label, raw)), Some(editor)) =
                    (&self.signature_page.link, &mut self.signature_editor)
                {
                    let url = raw.trim();
                    if url::Url::parse(url)
                        .is_ok_and(|u| matches!(u.scheme(), "https" | "http" | "mailto" | "tel"))
                        && !url.chars().any(char::is_control)
                    {
                        editor
                            .body_editor
                            .insert_link(if label.trim().is_empty() { url } else { label }, url);
                        editor.body_changed = true;
                        editor.dirty = true;
                        editor.save_error = None;
                        self.signature_page.link = None;
                    } else {
                        editor.save_error = Some(t!("settings.prefs.linkError").into_owned());
                    }
                }
            }
            Command::Choose => self.signature_page.choosing = !self.signature_page.choosing,
            Command::More => self.signature_page.more = !self.signature_page.more,
            Command::Mobile(mobile) => self.signature_page.mobile = mobile,
            Command::Cancel => self.signature_page.deferred = None,
            Command::Discard => {
                if let Some(next) = self.signature_page.deferred.take() {
                    self.signature_editor = None;
                    self.signature_page.source = None;
                    self.refresh_signature_selection();
                    return (Task::done(*next), None);
                }
            }
            Command::SaveAndContinue => {
                let next = self.signature_page.deferred.take();
                let save = self.handle_signature_save();
                if save.1.is_some() {
                    self.signature_page.after_save = next;
                }
                return save;
            }
            Command::Import => {
                self.new_signature();
                return (
                    self.handle_signature_html(SettingsMessage::SignatureEditorImportHtml),
                    None,
                );
            }
            Command::Duplicate => {
                let html = self.signature_output();
                if let Some(editor) = &mut self.signature_editor {
                    if let Some(html) = html {
                        editor.set_body(html);
                    }
                    editor.signature_id = None;
                    editor.original = None;
                    editor.name = UndoableText::with_initial(&t!(
                        "settings.prefs.example",
                        name = editor.name.text()
                    ));
                    editor.is_default = false;
                    editor.is_reply_default = false;
                    editor.dirty = true;
                    self.signature_page.selected = None;
                }
            }
            Command::Account(id) => {
                if self.managed_accounts.iter().any(|a| a.id == id) {
                    self.signature_page = SignaturePage {
                        account: id,
                        ..Default::default()
                    };
                    self.refresh_signature_selection();
                }
            }
            Command::Default { account, reply, id } => {
                if account != self.signature_page.account {
                    return (Task::none(), None);
                }
                let enabled = !id.is_empty();
                let Some(sig) = self.signatures.iter().find(|s| {
                    s.account_id == account
                        && if enabled {
                            s.id == id
                        } else if reply {
                            s.is_reply_default
                        } else {
                            s.is_default
                        }
                }) else {
                    return (Task::none(), None);
                };
                self.signature_page.saving = true;
                return (
                    Task::none(),
                    Some(SettingsEvent::SignatureDefault {
                        id: sig.id.clone(),
                        reply,
                        enabled,
                    }),
                );
            }
            Command::Source => {
                self.signature_page.link = None;
                if let Some(code) = self.signature_page.source.as_ref() {
                    let html = code.text();
                    if let Some(editor) = &mut self.signature_editor {
                        if editor.body_changed
                            && !rtsk::provider::html_sanitizer::supported_template(&html)
                        {
                            editor.save_error = Some(t!("settings.prefs.invalid").into_owned());
                            return (Task::none(), None);
                        }
                        self.signature_page.source = None;
                        if editor.body_changed && editor.set_body(html) {
                            return (start_signature_preview(editor), None);
                        }
                    }
                } else if let Some(html) = self.signature_output() {
                    self.signature_page.source =
                        Some(iced::widget::text_editor::Content::with_text(&html));
                }
            }
            Command::SourceEdit(action) => {
                if let (Some(code), Some(editor)) =
                    (&mut self.signature_page.source, &mut self.signature_editor)
                {
                    if action.is_edit() {
                        editor.dirty = true;
                        editor.body_changed = true;
                        editor.save_error = None;
                    }
                    code.perform(action);
                }
            }
            Command::Copy | Command::Try => {
                if let Some(html) = self.signature_output() {
                    if self.signature_page.source.is_some()
                        && self
                            .signature_editor
                            .as_ref()
                            .is_some_and(|e| e.body_changed)
                        && !rtsk::provider::html_sanitizer::supported_template(&html)
                    {
                        self.signature_page.notice =
                            Some(t!("settings.prefs.invalid").into_owned());
                        return (Task::none(), None);
                    }
                    if matches!(command, Command::Copy) {
                        return (
                            iced::clipboard::write(iced::advanced::clipboard::Content::Html(html))
                                .discard(),
                            None,
                        );
                    }
                    return (
                        Task::none(),
                        Some(SettingsEvent::TrySignature {
                            account: self.signature_page.account.clone(),
                            body: html,
                        }),
                    );
                }
            }
        }
        (Task::none(), None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::component::Component;
    use crate::ui::settings::{SettingsMessage as Msg, SignatureCommand as Command};
    fn settings() -> Settings {
        let mut settings = Settings {
            active_tab: Tab::Signatures,
            ..Default::default()
        };
        for id in ["one", "two"] {
            settings.managed_accounts.push(ManagedAccount {
                id: id.into(),
                email: format!("{id}@example.com"),
                provider: "imap".into(),
                account_name: None,
                account_color: None,
                display_name: None,
                last_sync_at: None,
                health: Default::default(),
            });
            settings.signatures.push(SignatureEntry {
                id: id.into(),
                account_id: id.into(),
                name: "MonApp".into(),
                body_html: "<div><b>MonApp</b></div>".into(),
                body_text: None,
                is_default: true,
                is_reply_default: true,
            });
        }
        settings.refresh_signature_selection();
        settings
    }
    #[test]
    fn both_defaults_can_pin_the_same_signature_and_only_act_in_the_active_mailbox() {
        for reply in [false, true] {
            let mut state = settings();
            let select = |id: &str| {
                Msg::SignaturePage(Command::Default {
                    account: "one".into(),
                    reply,
                    id: id.into(),
                })
            };
            assert!(state.update(select("two")).1.is_none());
            assert!(
                matches!(state.update(select("one")).1,Some(SettingsEvent::SignatureDefault{id,reply:kind,enabled:true}) if id=="one" && reply==kind)
            );
        }
    }
    #[test]
    fn switching_mailbox_respects_dirty_text_and_failed_writes() {
        let mut state = settings();
        let _task = state.update(Msg::SignatureEditorNameChanged("Edited".into()));
        let _task = state.update(Msg::SignaturePage(Command::Account("two".into())));
        assert!(state.signature_page.deferred.is_some());
        assert_eq!(state.signature_page.account, "one");
        let _task = state.update(Msg::SignaturePage(Command::Cancel));
        let (_, save) = state.update(Msg::SignatureEditorSave);
        assert!(
            matches!(save,Some(SettingsEvent::SaveSignature(s)) if s.body_html=="<div><b>MonApp</b></div>" && s.is_default && s.is_reply_default)
        );
        assert!(state.signature_dirty());
    }
    #[test]
    fn paste_keeps_rich_links_and_a_duplicate_does_not_take_over_defaults() {
        let mut state = settings();
        let _task = state.update(Msg::SignatureCreate);
        let _task = state.update(Msg::SignatureEditorPasteHtml(
            "<p><strong>MonApp</strong> <a href=\"https://example.com\">Site</a></p>".into(),
        ));
        let html = state.signature_output().expect("pasted signature");
        assert!(html.contains("https://example.com") && html.contains("MonApp"));
        let mut state = settings();
        let _task = state.update(Msg::SignaturePage(Command::Duplicate));
        let editor = state.signature_editor.expect("duplicate");
        assert!(editor.signature_id.is_none() && !editor.is_default && !editor.is_reply_default);
    }
    #[test]
    fn import_protects_edits_and_a_copy_cannot_delete_the_original() {
        let mut state = settings();
        let _task = state.update(Msg::SignatureEditorNameChanged("Changed".into()));
        let _task = state.update(Msg::SignatureEditorImportHtml);
        assert!(state.signature_page.deferred.is_some());
        assert!(!state.signature_page.waiting);
        let mut state = settings();
        let _task = state.update(Msg::SignatureDelete("one".into()));
        let _task = state.update(Msg::SignaturePage(Command::Duplicate));
        assert!(state.confirm_delete_signature.is_none());
        assert!(
            state
                .update(Msg::SignatureDeleteConfirmed("one".into()))
                .1
                .is_none()
        );
    }
    #[test]
    fn privacy_is_last_and_every_tab_is_listed_once() {
        let tabs: Vec<_> = Tab::GROUPS
            .iter()
            .flat_map(|(_, tabs)| tabs.iter().copied())
            .collect();
        assert_eq!(tabs.last(), Some(&Tab::Privacy));
        for (index, tab) in tabs.iter().enumerate() {
            assert!(!tabs[..index].contains(tab));
        }
    }
    #[test]
    fn synced_changes_are_not_overwritten_by_stale_edits() {
        let mut state = settings();
        let _task = state.update(Msg::SignatureEditorNameChanged("Renamed".into()));
        state.signatures[0].body_html = "<p>Updated</p>".into();
        assert!(state.update(Msg::SignatureEditorSave).1.is_none());
        assert!(state.signature_dirty());
    }
}
