use iced::Task;
use iced::time::Instant;
use rust_i18n::t;

use crate::component::Component;
use crate::db::DateDisplay;

use crate::ui::settings::tabs::settings_view;
use crate::ui::settings::types::*;

mod accounts;
mod agents;
mod backup;
mod contacts_groups;
mod helpers;
mod list_drag;
mod migration;
mod rules;
mod signatures;
mod undo_redo;

impl Component for Settings {
    type Message = SettingsMessage;
    type Event = SettingsEvent;

    fn update(
        &mut self,
        message: SettingsMessage,
    ) -> (Task<SettingsMessage>, Option<SettingsEvent>) {
        use SignatureCommand as Command;
        if self.active_tab == Tab::Signatures {
            let leaving = matches!(
                &message,
                SettingsMessage::Close
                    | SettingsMessage::SelectTab(_)
                    | SettingsMessage::SignatureStudio(_)
                    | SettingsMessage::SignatureCreate
                    | SettingsMessage::SignatureEditorImportHtml
                    | SettingsMessage::SignatureEdit(_)
                    | SettingsMessage::SignaturePage(
                        Command::Account(_)
                            | Command::Duplicate
                            | Command::Import
                            | Command::Try
                            | Command::Default { .. }
                    )
            );
            if self.signature_page.saving
                || self.signature_page.waiting
                    && !matches!(
                        &message,
                        SettingsMessage::SignatureEditorHtmlPasted(_)
                            | SettingsMessage::SignatureEditorHtmlImported(_)
                            | SettingsMessage::SignatureEditorImagePicked(_)
                    )
            {
                return (Task::none(), None);
            }
            if matches!(&message,SettingsMessage::SignatureEdit(id) if self.signature_page.selected.as_ref()==Some(id))
            {
                return (Task::none(), None);
            }
            if leaving && self.signature_dirty() {
                self.signature_page.deferred = Some(Box::new(message));
                return (Task::none(), None);
            }
            if leaving {
                self.confirm_delete_signature = None;
                self.signature_page.choosing = false;
                self.signature_page.more = false;
                self.signature_page.notice = None;
                self.open_select = None;
            }
        }
        match message {
            SettingsMessage::SignatureDetails(request, answer) => {
                if self.signature_page.request == Some(request) {
                    self.signature_page.request = None;
                    match answer {
                        Ok(details) => self.signature_page.details = details,
                        Err(error) => self.signature_page.notice = Some(error),
                    }
                }
            }
            SettingsMessage::FilterSettings(query) => self.settings_filter = query,
            SettingsMessage::SearchIn(_)
            | SettingsMessage::CalendarShortcut(_)
            | SettingsMessage::VacationPortal(_) => {}
            SettingsMessage::SignaturePage(command) => return self.signature_command(command),
            SettingsMessage::Market(_) | SettingsMessage::MarketReady(_) => {}
            SettingsMessage::Extension(change) => self.extensions.apply(change),
            #[cfg(target_os = "macos")]
            SettingsMessage::SetDefaultMail => return (self.default_mail.request(), None),
            #[cfg(target_os = "macos")]
            SettingsMessage::DefaultMailFinished => {
                self.default_mail.finish();
            }
            SettingsMessage::Close => {
                self.commit_preferences();
                return (Task::none(), Some(SettingsEvent::Closed));
            }
            SettingsMessage::SavePreferences => {
                self.commit_preferences();
                return (Task::none(), Some(SettingsEvent::PreferencesCommitted));
            }
            SettingsMessage::CancelPreferences => {
                self.discard_preferences();
                return (Task::none(), Some(SettingsEvent::PreferencesDiscarded));
            }
            SettingsMessage::FocusInput(id) => {
                return (iced::widget::operation::focus(id), None);
            }
            SettingsMessage::CopyToClipboard(contents) => {
                return (iced::clipboard::write(contents).discard(), None);
            }
            SettingsMessage::DateDisplayChanged(v) => {
                self.date_display = match v.as_str() {
                    "Absolute" => DateDisplay::Absolute,
                    _ => DateDisplay::RelativeOffset,
                };
                if let Some(ref mut prefs) = self.editing_preferences {
                    prefs.date_display = self.date_display;
                }
                self.open_select = None;
                return (
                    Task::none(),
                    Some(SettingsEvent::DateDisplayChanged(self.date_display)),
                );
            }
            SettingsMessage::EmailZoomChanged(v) => {
                self.open_select = None;
                let Some(zoom) = email_zoom_factor(&v) else {
                    return (Task::none(), None);
                };
                self.email_zoom = v.clone();
                if let Some(ref mut prefs) = self.editing_preferences {
                    prefs.email_zoom = v;
                }
                crate::ui::mail_body::set_reading_zoom(zoom);
                return (Task::none(), Some(SettingsEvent::EmailZoomChanged(zoom)));
            }
            SettingsMessage::LinkCourly => {
                self.pairing_code = None;
                return (Task::none(), Some(SettingsEvent::LinkCourly));
            }
            SettingsMessage::PairingReady(digest) => {
                if let Some(value) = digest.filter(|value| value.len() == 80 && value.bytes().all(|byte| byte.is_ascii_hexdigit())) {
                    self.pairing_code = Some(value[74..].to_uppercase());
                    crate::ui::reading_pane::open_url_in_browser(&format!("https://courly-web.antoinep-templates.workers.dev/#mailboxes/Mac/{}", &value[..74]));
                } else {
                    self.pairing_code = Some(String::new());
                }
            }
            SettingsMessage::AddAccountFromSettings => {
                return (Task::none(), Some(SettingsEvent::OpenAddAccountWizard));
            }
            SettingsMessage::CheckForUpdates => {
                return (Task::none(), Some(SettingsEvent::CheckForUpdates));
            }
            SettingsMessage::RestoreHiddenAddress(address) => {
                self.hidden_addresses.retain(|hidden| *hidden != address);
                return (
                    Task::none(),
                    Some(SettingsEvent::RestoreHiddenAddress(address)),
                );
            }
            SettingsMessage::OpenGithub => {
                return (Task::none(), Some(SettingsEvent::OpenGithub));
            }
            // The font or size menu opens with the caret in its search
            // field.
            SettingsMessage::SignatureEditorToggleFormatMenu(menu) => {
                let Some(ref mut editor) = self.signature_editor else {
                    return (Task::none(), None);
                };
                editor.format_bar.toggle(menu);
                return (editor.format_bar.focus_field(), None);
            }
            SettingsMessage::MailFontToggleMenu(menu) => {
                self.mail_font_bar.toggle(menu);
                return (self.mail_font_bar.focus_field(), None);
            }
            SettingsMessage::MailFontChanged(change) => {
                self.mail_font_bar.close();
                return (Task::none(), Some(SettingsEvent::MailFontChanged(change)));
            }
            SettingsMessage::InstallFonts => {
                self.close_font_menus();
                return (Task::none(), Some(SettingsEvent::InstallFonts));
            }
            SettingsMessage::OpenFontManager => {
                self.close_font_menus();
                return (Task::none(), Some(SettingsEvent::OpenFontManager));
            }
            SettingsMessage::AccountCardClicked(id) => {
                self.open_account_editor(&id);
                return (Task::none(), None);
            }
            SettingsMessage::CloseAccountEditor => {
                self.editing_account = None;
                self.active_sheet = None;
                self.sheet_anim.go_mut(false, Instant::now());
                return (Task::none(), None);
            }
            SettingsMessage::SaveAccountEditor => {
                return self.handle_account_editor_save();
            }
            SettingsMessage::DeleteAccountRequested(id) => {
                if let Some(ref mut editor) = self.editing_account
                    && editor.account_id == id
                {
                    editor.show_delete_confirmation = true;
                }
                return (Task::none(), None);
            }
            SettingsMessage::DeleteAccountConfirmed(id) => {
                self.editing_account = None;
                self.active_sheet = None;
                self.sheet_anim.go_mut(false, Instant::now());
                return (Task::none(), Some(SettingsEvent::DeleteAccount(id)));
            }
            SettingsMessage::DeleteAccountCancelled => {
                if let Some(ref mut editor) = self.editing_account {
                    editor.show_delete_confirmation = false;
                }
                return (Task::none(), None);
            }
            SettingsMessage::ReauthenticateAccount(id) => {
                return (Task::none(), Some(SettingsEvent::ReauthenticateAccount(id)));
            }
            SettingsMessage::AuthorizeGraph(id, feature) => {
                return (
                    Task::none(),
                    Some(SettingsEvent::AuthorizeGraph(id, feature)),
                );
            }
            SettingsMessage::AuthorizeMailboxMoves(id) => {
                return (Task::none(), Some(SettingsEvent::AuthorizeMailboxMoves(id)));
            }
            SettingsMessage::ResyncAccount(id) => {
                return (Task::none(), Some(SettingsEvent::ResyncAccount(id)));
            }
            SettingsMessage::SignatureEditorSave => {
                return self.handle_signature_save();
            }
            // Resolve embedded mailbox images before inserting the formatted fragment.
            SettingsMessage::SignatureEditorPasteHtml(html)
                if crate::signature_html::is_laid_out(&html) =>
            {
                self.signature_page.waiting = true;
                return (
                    Task::none(),
                    Some(SettingsEvent::ImportPastedSignature(html)),
                );
            }
            SettingsMessage::SignatureEditorImportHtml
            | SettingsMessage::SignatureEditorHtmlImported(_)
            | SettingsMessage::SignatureEditorHtmlPasted(_)
            | SettingsMessage::SignatureEditorInsertImage
            | SettingsMessage::SignatureEditorImagePicked(_)
            | SettingsMessage::SignatureEditorPreviewResized(_)
            | SettingsMessage::SignatureEditorPreviewRendered { .. }
            | SettingsMessage::SignatureEditorPreviewShowRemote
            | SettingsMessage::SignatureEditorPreviewLink(_) => {
                return (self.handle_signature_html(message), None);
            }
            SettingsMessage::SignatureDelete(ref id) => {
                let need_open = self
                    .signature_editor
                    .as_ref()
                    .is_none_or(|e| e.signature_id.as_deref() != Some(id.as_str()));
                if need_open && let Some(sig) = self.signatures.iter().find(|s| s.id == *id) {
                    self.signature_editor = Some(SignatureEditorState::for_signature(sig));
                    self.active_sheet = Some(SettingsSheetPage::EditSignature {
                        signature_id: Some(sig.id.clone()),
                        account_id: Some(sig.account_id.clone()),
                    });
                    self.sheet_anim.go_mut(true, Instant::now());
                }
                self.confirm_delete_signature = Some(id.clone());
                return (Task::none(), None);
            }
            SettingsMessage::SignatureDeleteConfirmed(id) => {
                if self.confirm_delete_signature.as_ref() != Some(&id)
                    || !self.signature_editor.as_ref().is_some_and(|e| {
                        e.signature_id.as_ref() == Some(&id)
                            && e.account_id == self.signature_page.account
                    })
                {
                    return (Task::none(), None);
                }
                self.confirm_delete_signature = None;
                self.active_sheet = None;
                self.sheet_anim.go_mut(false, Instant::now());
                self.signature_page.saving = true;
                return (Task::none(), Some(SettingsEvent::DeleteSignature(id)));
            }
            SettingsMessage::SignatureDeleteCancelled => {
                self.confirm_delete_signature = None;
                return (Task::none(), None);
            }
            SettingsMessage::UnblockSender {
                account_id,
                address,
            } => {
                return (
                    Task::none(),
                    Some(SettingsEvent::UnblockSender {
                        account_id,
                        address,
                    }),
                );
            }
            SettingsMessage::ToggleAgentServer(enabled) => {
                // Show the new position at once; the Service's answer then
                // replaces the whole status (port in use, failure).
                if let Some(status) = self.agent_server.as_mut() {
                    status.enabled = enabled;
                }
                return (
                    Task::none(),
                    Some(SettingsEvent::SetAgentServerEnabled(enabled)),
                );
            }
            SettingsMessage::ToggleAiEnabled(enabled) => {
                self.ai_enabled = enabled;
                self.ai_saving = true;
                self.ai_status_note = None;
                let params = self.build_ai_config_update();
                return (Task::none(), Some(SettingsEvent::SaveAiConfig(params)));
            }
            SettingsMessage::SetAiProvider(provider) => {
                let old_default = default_ai_model(&self.ai_provider);
                self.ai_provider = provider;
                if self.ai_model.trim().is_empty() || self.ai_model.trim() == old_default {
                    self.ai_model = default_ai_model(&self.ai_provider).to_string();
                }
                self.ai_api_key_input.clear();
                self.ai_status_note = None;
                return (Task::none(), None);
            }
            SettingsMessage::SetAiModel(model) => {
                self.ai_model = model;
                self.ai_status_note = None;
                return (Task::none(), None);
            }
            SettingsMessage::SetAiServerUrl(url) => {
                self.ai_server_url = url;
                self.ai_status_note = None;
                return (Task::none(), None);
            }
            SettingsMessage::SetAiApiKey(key) => {
                self.ai_api_key_input = key;
                self.ai_status_note = None;
                return (Task::none(), None);
            }
            SettingsMessage::SaveAiConfig => {
                self.ai_saving = true;
                self.ai_status_note = None;
                let params = self.build_ai_config_update();
                return (Task::none(), Some(SettingsEvent::SaveAiConfig(params)));
            }
            SettingsMessage::SetCloudDefaultHost(host) => {
                self.cloud_default_host = host.clone();
                self.cloud_storage_status_note = None;
                return (
                    Task::none(),
                    Some(SettingsEvent::SetCloudStorageDefault(host)),
                );
            }
            SettingsMessage::ConnectCloudStorage(provider) => {
                self.cloud_storage_status_note = None;
                return (
                    Task::none(),
                    Some(SettingsEvent::ConnectCloudStorage {
                        provider,
                        google_client_id: self.cloud_storage_google_client_id.clone(),
                        google_client_secret: self.cloud_storage_google_client_secret.clone(),
                    }),
                );
            }
            SettingsMessage::DisconnectCloudStorage(storage_id) => {
                self.cloud_storage_status_note = None;
                return (
                    Task::none(),
                    Some(SettingsEvent::DisconnectCloudStorage(storage_id)),
                );
            }
            SettingsMessage::SetCloudGoogleClientId(v) => {
                self.cloud_storage_google_client_id = v;
                self.cloud_storage_status_note = None;
                return (Task::none(), None);
            }
            SettingsMessage::SetCloudGoogleClientSecret(v) => {
                self.cloud_storage_google_client_secret = v;
                self.cloud_storage_status_note = None;
                return (Task::none(), None);
            }
            SettingsMessage::CreateAgentAccess => {
                self.delete_access_armed = None;
                return (Task::none(), Some(SettingsEvent::CreateAgentAccess));
            }
            SettingsMessage::DeleteAgentAccess(id) => {
                if self.delete_access_armed.as_deref() != Some(id.as_str()) {
                    self.delete_access_armed = Some(id);
                    return (Task::none(), None);
                }
                self.delete_access_armed = None;
                return (Task::none(), Some(SettingsEvent::DeleteAgentAccess(id)));
            }
            SettingsMessage::ConnectAgent(agent) => {
                if self.connecting_agent.is_some() {
                    return (Task::none(), None);
                }
                self.restart_armed = None;
                self.connecting_agent = Some(agent);
                return (Task::none(), Some(SettingsEvent::ConnectAgent(agent)));
            }
            SettingsMessage::RestartAgent(agent) => {
                if self.connecting_agent.is_some() {
                    return (Task::none(), None);
                }
                if self.restart_armed != Some(agent) {
                    self.restart_armed = Some(agent);
                    return (Task::none(), None);
                }
                self.restart_armed = None;
                self.connecting_agent = Some(agent);
                return (Task::none(), Some(SettingsEvent::RestartAgent(agent)));
            }
            SettingsMessage::Rules(message) => {
                return (Task::none(), self.update_rules(message));
            }
            SettingsMessage::Agents(message) => {
                return (Task::none(), self.update_agents(message));
            }
            SettingsMessage::Migration(message) => {
                return (Task::none(), self.update_migration(message));
            }
            SettingsMessage::Backup(message) => {
                return self.update_backup(message);
            }
            SettingsMessage::SelectTab(Tab::AssistantLog) => {
                self.handle_simple_message(message);
                if self.active_tab == Tab::AssistantLog {
                    self.agents.menu = None;
                    return (Task::none(), self.update_agents(AgentsMsg::Refresh));
                }
            }
            SettingsMessage::SelectTab(Tab::Migration) => {
                if self.active_sheet.is_some() && self.any_editor_dirty() {
                    self.pending_discard = Some(PendingDiscard::SwitchTab(Tab::Migration));
                    return (Task::none(), None);
                }
                self.active_tab = Tab::Migration;
                self.hovered_help = None;
                self.active_sheet = None;
                self.sheet_anim.go_mut(false, Instant::now());
                return (Task::none(), Some(SettingsEvent::LoadMigrations));
            }
            SettingsMessage::LeaveList(account_id, message_id) => {
                use crate::unsubscribe::UnsubscribeStatus;

                let Some(subscription) = self.subscriptions.iter_mut().find(|subscription| {
                    subscription.account_id == account_id && subscription.message_id == message_id
                }) else {
                    return (Task::none(), None);
                };
                if matches!(
                    subscription.status,
                    UnsubscribeStatus::Working | UnsubscribeStatus::Done
                ) {
                    return (Task::none(), None);
                }
                subscription.status = UnsubscribeStatus::Working;
                return (
                    Task::none(),
                    Some(SettingsEvent::LeaveList {
                        message_id,
                        account_id: subscription.account_id.clone(),
                        method: subscription.method.clone(),
                    }),
                );
            }
            SettingsMessage::DownloadLanguage(code) => {
                if self.language_work.contains_key(&code) {
                    return (Task::none(), None);
                }
                self.language_error = None;
                self.language_work
                    .insert(code.clone(), LanguageWork::Downloading);
                let work = crate::translation_models::download(code.clone());
                return (
                    Task::perform(work, move |result| {
                        SettingsMessage::LanguageWorkDone(code.clone(), result)
                    }),
                    None,
                );
            }
            SettingsMessage::RemoveLanguage(code) => {
                if self.language_work.contains_key(&code) {
                    return (Task::none(), None);
                }
                self.language_error = None;
                self.language_work
                    .insert(code.clone(), LanguageWork::Removing);
                let work = crate::translation_models::remove(code.clone());
                return (
                    Task::perform(work, move |result| {
                        SettingsMessage::LanguageWorkDone(code.clone(), result)
                    }),
                    None,
                );
            }
            SettingsMessage::LanguageWorkDone(code, result) => {
                let work = self.language_work.remove(&code);
                if let Err(error) = result {
                    log::warn!("translation language {code}: {error}");
                    let language = crate::translation_models::language_name(&code);
                    self.language_error = Some(
                        match work {
                            Some(LanguageWork::Removing) => {
                                t!("settings.translator.remove_failed", language = language)
                            }
                            _ => t!("settings.translator.download_failed", language = language),
                        }
                        .into_owned(),
                    );
                }
                return (Task::none(), None);
            }
            SettingsMessage::ListDragMove(list_id, point) => {
                return (self.handle_drag_move(&list_id, point), None);
            }
            SettingsMessage::AccountDragMove(point) => {
                return self.handle_account_drag_move(point);
            }
            SettingsMessage::AccountDragEnd => {
                return self.handle_account_drag_end();
            }
            SettingsMessage::SelectTab(Tab::People) => {
                if self.active_sheet.is_some() && self.any_editor_dirty() {
                    self.pending_discard = Some(PendingDiscard::SwitchTab(Tab::People));
                    return (Task::none(), None);
                }
                self.active_tab = Tab::People;
                self.active_sheet = None;
                self.sheet_anim.go_mut(false, Instant::now());
                return (
                    Task::none(),
                    Some(SettingsEvent::LoadContacts(self.contact_filter.clone())),
                );
            }
            SettingsMessage::ContactEditorSave => {
                return self.handle_contact_save();
            }
            SettingsMessage::ContactEditorFieldChanged(_, _) => {
                self.handle_remaining_message(message);
                if let Some(ref editor) = self.contact_editor
                    && editor.contact_id.is_some()
                    && !editor.is_synced()
                {
                    return self.handle_contact_autosave();
                }
                return (Task::none(), None);
            }
            SettingsMessage::ContactDelete(id) => {
                self.confirm_delete_contact = Some(id);
                return (Task::none(), None);
            }
            SettingsMessage::ContactConfirmDelete(id) => {
                self.confirm_delete_contact = None;
                return self.handle_contact_delete(id);
            }
            SettingsMessage::ContactCancelDelete => {
                self.confirm_delete_contact = None;
                return (Task::none(), None);
            }
            SettingsMessage::ContactPhotoChoose => {
                return (self.handle_contact_photo_choose(), None);
            }
            SettingsMessage::ContactPhotoRemove => {
                self.handle_contact_photo_remove();
                return (Task::none(), None);
            }
            SettingsMessage::ContactPhotoChanged(outcome) => {
                self.handle_contact_photo_changed(outcome);
                return (Task::none(), None);
            }
            SettingsMessage::GroupEditorSave => {
                return self.handle_group_save();
            }
            SettingsMessage::GroupDelete(id) => {
                self.confirm_delete_group = Some(id);
                return (Task::none(), None);
            }
            SettingsMessage::GroupConfirmDelete(id) => {
                self.confirm_delete_group = None;
                return self.handle_group_delete(id);
            }
            SettingsMessage::GroupCancelDelete => {
                self.confirm_delete_group = None;
                return (Task::none(), None);
            }
            SettingsMessage::ImportContactsOpen => {
                self.import_wizard = Some(ImportWizardState::new());
                self.active_sheet = Some(SettingsSheetPage::ImportContacts);
                self.sheet_anim.go_mut(true, Instant::now());
                return (Task::none(), None);
            }
            SettingsMessage::ImportFileSelected(path, data) => {
                return (self.handle_import_file_selected(path, data), None);
            }
            SettingsMessage::ImportMappingChanged(index, field) => {
                if let Some(ref mut wizard) = self.import_wizard
                    && let Some(mapping) = wizard.mappings.get_mut(index)
                {
                    *mapping = field;
                }
                return (Task::none(), None);
            }
            SettingsMessage::ImportToggleHeader(has_header) => {
                return (self.handle_import_toggle_header(has_header), None);
            }
            SettingsMessage::ImportToggleUpdateExisting(update) => {
                if let Some(ref mut wizard) = self.import_wizard {
                    wizard.update_existing = update;
                }
                return (Task::none(), None);
            }
            SettingsMessage::ImportAccountChanged(account_id) => {
                if let Some(ref mut wizard) = self.import_wizard {
                    wizard.account_id = account_id;
                }
                return (Task::none(), None);
            }
            SettingsMessage::ImportExecute => {
                return self.handle_import_execute();
            }
            SettingsMessage::ImportExecuted(result) => {
                if let Some(ref mut wizard) = self.import_wizard {
                    match result {
                        Ok(import_result) => {
                            wizard.result = Some(import_result);
                            wizard.step = ImportStep::Summary;
                        }
                        Err(e) => {
                            log::error!("Import failed: {e}");
                            wizard.step = ImportStep::Summary;
                            wizard.result = Some(ImportResult {
                                imported: 0,
                                skipped_no_email: 0,
                                skipped_invalid_email: 0,
                                skipped_duplicate: 0,
                                updated: 0,
                                groups_created: 0,
                            });
                        }
                    }
                }
                return (Task::none(), None);
            }
            SettingsMessage::ImportBack => {
                if let Some(ref mut wizard) = self.import_wizard {
                    match wizard.step {
                        ImportStep::Mapping | ImportStep::VcfPreview => {
                            wizard.step = ImportStep::FileSelect;
                            wizard.source = None;
                            wizard.preview = None;
                            wizard.mappings.clear();
                        }
                        ImportStep::Summary => {
                            self.import_wizard = None;
                            self.active_sheet = None;
                            self.sheet_anim.go_mut(false, Instant::now());
                            return (
                                Task::none(),
                                Some(SettingsEvent::LoadContacts(self.contact_filter.clone())),
                            );
                        }
                        _ => {}
                    }
                }
                return (Task::none(), None);
            }
            SettingsMessage::ContactFilterChanged(v) => {
                self.contact_filter = v.clone();
                self.focused_filter = Some(FilterId::Contacts);
                return (Task::none(), Some(SettingsEvent::LoadContacts(v)));
            }
            SettingsMessage::ContactOriginFilterChanged(origin) => {
                self.contact_origin_filter = origin;
                return (
                    Task::none(),
                    Some(SettingsEvent::LoadContacts(self.contact_filter.clone())),
                );
            }
            SettingsMessage::GroupFilterChanged(v) => {
                self.group_filter = v.clone();
                self.focused_filter = Some(FilterId::Groups);
                return (Task::none(), Some(SettingsEvent::LoadGroups(v)));
            }
            SettingsMessage::FilterFocused(id) => {
                self.focused_filter = Some(id);
            }
            SettingsMessage::FilterFocusUpdated(maybe_id) => {
                self.focused_filter = maybe_id;
            }
            SettingsMessage::FilterCleared(id) => match id {
                FilterId::Contacts => {
                    self.contact_filter.clear();
                    if self.focused_filter == Some(FilterId::Contacts) {
                        self.focused_filter = None;
                    }
                    return (
                        Task::none(),
                        Some(SettingsEvent::LoadContacts(String::new())),
                    );
                }
                FilterId::Groups => {
                    self.group_filter.clear();
                    if self.focused_filter == Some(FilterId::Groups) {
                        self.focused_filter = None;
                    }
                    return (Task::none(), Some(SettingsEvent::LoadGroups(String::new())));
                }
                FilterId::GroupAddMembers => {
                    if let Some(ref mut editor) = self.group_editor {
                        editor.filter.clear();
                    }
                    if self.focused_filter == Some(FilterId::GroupAddMembers) {
                        self.focused_filter = None;
                    }
                }
                FilterId::GroupMembers => {
                    if let Some(ref mut editor) = self.group_editor {
                        editor.members_filter.clear();
                    }
                    if self.focused_filter == Some(FilterId::GroupMembers) {
                        self.focused_filter = None;
                    }
                }
            },
            SettingsMessage::GroupClick(id) => {
                self.open_group_editor(&id);
                return (Task::none(), Some(SettingsEvent::LoadGroupMembers(id)));
            }
            SettingsMessage::ListDragEnd(ref list_id) if list_id == "label-groups" => {
                let was_dragging = self
                    .drag_state
                    .as_ref()
                    .is_some_and(|d| d.is_dragging && d.list_id == "label-groups");
                self.drag_state = None;
                if was_dragging {
                    let orders: Vec<(i64, i64)> = self
                        .label_groups
                        .iter()
                        .enumerate()
                        .map(|(i, g)| {
                            #[allow(clippy::cast_possible_wrap)]
                            (g.id, i as i64)
                        })
                        .collect();
                    return (
                        Task::none(),
                        Some(SettingsEvent::ReorderLabelGroups(orders)),
                    );
                }
                return (Task::none(), None);
            }
            SettingsMessage::ToggleSidebarSection(section, shown) => {
                self.sidebar_hidden.set_shown(section, shown);
                return (
                    Task::none(),
                    Some(SettingsEvent::SidebarSectionsChanged(
                        self.sidebar_hidden.clone(),
                    )),
                );
            }
            SettingsMessage::ToggleSidebarItem(item, shown) => {
                self.sidebar_hidden.set_item_shown(&item, shown);
                return (
                    Task::none(),
                    Some(SettingsEvent::SidebarSectionsChanged(
                        self.sidebar_hidden.clone(),
                    )),
                );
            }
            SettingsMessage::ToggleConversations(conversations) => {
                self.message_grouping.set_everywhere(conversations);
                return (
                    Task::none(),
                    Some(SettingsEvent::MessageGroupingChanged(
                        self.message_grouping.clone(),
                    )),
                );
            }
            SettingsMessage::OpenLabelGroupEditor { group_id } => {
                self.open_label_group_editor(group_id);
                if let Some(id) = group_id {
                    return (Task::none(), Some(SettingsEvent::LoadLabelGroupMembers(id)));
                }
                return (Task::none(), None);
            }
            SettingsMessage::LabelEditorSave => return (Task::none(), self.label_save_event()),
            SettingsMessage::LabelEditorDelete => {
                return (Task::none(), self.label_delete_event());
            }
            SettingsMessage::LabelGroupEditorSave => {
                return (Task::none(), self.label_group_save_event());
            }
            SettingsMessage::LabelGroupEditorDelete => {
                return (Task::none(), self.label_group_delete_event());
            }
            _ => self.handle_simple_message(message),
        }
        (Task::none(), None)
    }

    fn view(&self) -> iced::Element<'_, SettingsMessage> {
        settings_view(self)
    }
}

impl Settings {
    /// Close the font lists of the writing font row and of the signature
    /// editor: an action at their bottom was picked.
    fn close_font_menus(&mut self) {
        self.mail_font_bar.close();
        if let Some(ref mut editor) = self.signature_editor {
            editor.format_bar.close();
        }
    }

    fn label_save_event(&mut self) -> Option<SettingsEvent> {
        let editor = self.editing_label.as_mut()?;
        if editor.pending {
            return None;
        }
        let (account_ids, label_id) = if editor.label_id.is_empty() {
            let ids = self.managed_accounts.iter().map(|a| a.id.clone()).collect();
            (ids, None)
        } else {
            (
                vec![editor.account_id.clone()],
                Some(editor.label_id.clone()),
            )
        };
        editor.pending = true;
        editor.error = None;
        Some(SettingsEvent::SaveLabel {
            account_ids,
            label_id,
            name: editor.name.trim().to_owned(),
            color: editor
                .has_override
                .then(|| (editor.color_bg.clone(), editor.color_fg.clone())),
        })
    }

    fn label_delete_event(&mut self) -> Option<SettingsEvent> {
        let editor = self.editing_label.as_mut()?;
        if editor.pending || editor.label_id.is_empty() {
            return None;
        }
        editor.pending = true;
        editor.error = None;
        Some(SettingsEvent::DeleteLabel {
            account_id: editor.account_id.clone(),
            label_id: editor.label_id.clone(),
        })
    }

    fn label_group_save_event(&mut self) -> Option<SettingsEvent> {
        let account_ids = self.managed_accounts.iter().map(|a| a.id.clone()).collect();
        let editor = self.editing_label_group.as_mut()?;
        let name = editor.name.trim().to_owned();
        if editor.pending || name.is_empty() {
            return None;
        }
        editor.pending = true;
        editor.error = None;
        Some(SettingsEvent::SaveLabelGroup {
            group_id: editor.group_id,
            name,
            color: (editor.color_bg.clone(), editor.color_fg.clone()),
            members: editor.members_loaded.then(|| editor.members.clone()),
            account_ids,
        })
    }

    fn label_group_delete_event(&mut self) -> Option<SettingsEvent> {
        let editor = self.editing_label_group.as_mut()?;
        let group_id = editor.group_id?;
        if editor.pending {
            return None;
        }
        editor.pending = true;
        editor.error = None;
        Some(SettingsEvent::DeleteLabelGroup(group_id))
    }

    /// Close the label editor, or the label-group editor, after a
    /// successful save or delete, or keep it open with the error. One of
    /// the two is open at a time, and only the one that sent the write is
    /// pending.
    pub(crate) fn finish_label_write(&mut self, result: Result<(), String>) {
        match result {
            Ok(()) => {
                let closed_label = self.editing_label.take().is_some();
                let closed_group = self
                    .editing_label_group
                    .take_if(|editor| editor.pending)
                    .is_some();
                if closed_label || closed_group {
                    self.active_sheet = None;
                    self.sheet_anim.go_mut(false, Instant::now());
                }
            }
            Err(error) => {
                if let Some(ref mut editor) = self.editing_label {
                    editor.pending = false;
                    editor.error = Some(error);
                } else if let Some(editor) = self
                    .editing_label_group
                    .as_mut()
                    .filter(|editor| editor.pending)
                {
                    editor.pending = false;
                    editor.show_delete_confirmation = false;
                    editor.error = Some(error);
                }
            }
        }
    }

    /// Open the label-group editor sheet. None = create new; Some(id) =
    /// edit existing. Members are loaded async by the caller via
    /// `SettingsEvent::LoadLabelGroupMembers` because we do not have DB
    /// access here.
    pub(super) fn open_label_group_editor(&mut self, group_id: Option<i64>) {
        let editor = match group_id {
            None => LabelGroupEditorState::new_create(),
            Some(id) => self
                .label_groups
                .iter()
                .find(|g| g.id == id)
                .map(LabelGroupEditorState::from_row)
                .unwrap_or_else(LabelGroupEditorState::new_create),
        };
        self.editing_label_group = Some(editor);
        self.active_sheet = Some(SettingsSheetPage::EditLabelGroup { group_id });
        self.sheet_anim.go_mut(true, Instant::now());
    }

    fn handle_simple_message(&mut self, message: SettingsMessage) {
        match message {
            SettingsMessage::Noop | SettingsMessage::SheetAnimTick(_) => {}
            SettingsMessage::UndoInput(field) => {
                self.undo_field(field);
            }
            SettingsMessage::RedoInput(field) => {
                self.redo_field(field);
            }
            SettingsMessage::HelpHover(id) => self.hovered_help = Some(id),
            SettingsMessage::HelpUnhover(id) => {
                if self.hovered_help.as_ref() == Some(&id) {
                    self.hovered_help = None;
                }
            }
            SettingsMessage::SelectTab(tab) => {
                if self.active_sheet.is_some() && self.any_editor_dirty() {
                    self.pending_discard = Some(PendingDiscard::SwitchTab(tab));
                    return;
                }
                self.active_tab = tab;
                self.open_select = None;
                if tab == Tab::Signatures {
                    self.refresh_signature_selection();
                }
                self.hovered_help = None;
                self.active_sheet = None;
                self.sheet_anim.go_mut(false, Instant::now());
            }
            SettingsMessage::ToggleSelect(field) => {
                self.open_select = if self.open_select == Some(field) {
                    None
                } else {
                    Some(field)
                };
            }
            SettingsMessage::ScaleDragged(v) => self.scale_preview = Some(v),
            SettingsMessage::ScaleReleased => {
                if let Some(v) = self.scale_preview.take() {
                    self.scale = v;
                    if let Some(ref mut prefs) = self.editing_preferences {
                        prefs.scale = v;
                    }
                }
            }
            SettingsMessage::EmailBodyBgChanged(v) => {
                let bg = EmailBodyBackground::from_label(&v);
                self.email_body_background = bg;
                if let Some(ref mut prefs) = self.editing_preferences {
                    prefs.email_body_background = bg;
                }
                crate::ui::theme::set_email_body_background(bg);
                self.open_select = None;
            }
            SettingsMessage::ThemeChanged(v) => {
                self.theme = v.clone();
                if let Some(ref mut prefs) = self.editing_preferences {
                    prefs.theme = v;
                }
                self.open_select = None;
            }
            SettingsMessage::DensityChanged(v) => {
                self.density = v.clone();
                if let Some(ref mut prefs) = self.editing_preferences {
                    prefs.density = v;
                }
                self.open_select = None;
            }
            SettingsMessage::FontSizeChanged(v) => {
                self.font_size = v.clone();
                if let Some(ref mut prefs) = self.editing_preferences {
                    prefs.font_size = v;
                }
                self.open_select = None;
            }
            SettingsMessage::ReadingPaneChanged(v) => {
                self.reading_pane_position = v.clone();
                if let Some(ref mut prefs) = self.editing_preferences {
                    prefs.reading_pane_position = v;
                }
                self.open_select = None;
            }
            SettingsMessage::MailCheckIntervalChanged(v) => {
                self.mail_check_interval = v.clone();
                if let Some(ref mut prefs) = self.editing_preferences {
                    prefs.mail_check_interval = v;
                }
                self.open_select = None;
            }
            SettingsMessage::SyncVaultAccountChanged(v) => {
                self.sync_vault_account_id = v.clone();
                if let Some(ref mut prefs) = self.editing_preferences {
                    prefs.sync_vault_account_id = v;
                }
                self.open_select = None;
            }
            SettingsMessage::ThemeSelected(i) => {
                self.selected_theme = Some(i);
                self.theme = "Theme".into();
                if let Some(ref mut prefs) = self.editing_preferences {
                    prefs.theme = "Theme".into();
                    prefs.selected_theme = Some(i);
                }
            }
            SettingsMessage::ToggleThreadDateGroups(v) => {
                self.thread_date_groups = v;
                if let Some(ref mut prefs) = self.editing_preferences {
                    prefs.thread_date_groups = v;
                }
            }
            SettingsMessage::ToggleMessagePreview(v) => {
                self.show_message_preview = v;
                if let Some(ref mut prefs) = self.editing_preferences {
                    prefs.show_message_preview = v;
                }
            }
            SettingsMessage::ToggleSenderLogos(v) => {
                self.sender_logos = v;
                crate::sender_logos::set_enabled(v);
                if let Some(ref mut prefs) = self.editing_preferences {
                    prefs.sender_logos = v;
                }
            }
            SettingsMessage::ToggleDomainExpiryAlerts(v) => {
                self.domain_expiry_alerts = v;
                if let Some(ref mut prefs) = self.editing_preferences {
                    prefs.domain_expiry_alerts = v;
                }
            }
            SettingsMessage::ToggleAutoTranslate(v) => {
                self.auto_translate = v;
                if let Some(ref mut prefs) = self.editing_preferences {
                    prefs.auto_translate = v;
                }
            }
            SettingsMessage::ToggleSearchHistory(v) => {
                self.search_history = v;
                if let Some(ref mut prefs) = self.editing_preferences {
                    prefs.search_history = v;
                }
            }
            SettingsMessage::ToggleComposeAlwaysShowCc(v) => {
                self.compose_always_show_cc = v;
                if let Some(ref mut prefs) = self.editing_preferences {
                    prefs.compose_always_show_cc = v;
                }
            }
            SettingsMessage::ToggleComposeRequestReadReceipt(v) => {
                self.compose_request_read_receipt = v;
                if let Some(ref mut prefs) = self.editing_preferences {
                    prefs.compose_request_read_receipt = v;
                }
            }
            SettingsMessage::ToggleComposeSendCheck(v) => {
                self.compose_send_check = v;
                if let Some(ref mut prefs) = self.editing_preferences {
                    prefs.compose_send_check = v;
                }
            }
            SettingsMessage::ToggleProofread(v) => {
                self.proofread_enabled = v;
                if let Some(ref mut prefs) = self.editing_preferences {
                    prefs.proofread_enabled = v;
                }
            }
            SettingsMessage::ToggleProofreadAutocorrect(v) => {
                self.proofread_autocorrect = v;
                if let Some(ref mut prefs) = self.editing_preferences {
                    prefs.proofread_autocorrect = v;
                }
            }
            SettingsMessage::ToggleAutoCapitalize(v) => {
                self.auto_capitalize = v;
                rte::capitalize::set_enabled(v);
                if let Some(ref mut prefs) = self.editing_preferences {
                    prefs.auto_capitalize = v;
                }
            }
            SettingsMessage::ProofreadLanguageChanged(v) => {
                if let Some(ref mut prefs) = self.editing_preferences {
                    prefs.proofread_language.clone_from(&v);
                }
                self.proofread_language = v;
                self.open_select = None;
            }
            SettingsMessage::ToggleSyncStatusBar(v) => {
                self.sync_status_bar = v;
                if let Some(ref mut prefs) = self.editing_preferences {
                    prefs.sync_status_bar = v;
                }
            }
            SettingsMessage::ToggleAutoUpdate(v) => {
                self.auto_update = v;
                if let Some(ref mut prefs) = self.editing_preferences {
                    prefs.auto_update = v;
                }
            }
            #[cfg(target_os = "macos")]
            SettingsMessage::ToggleMenuBarIcon(visible) => {
                self.show_menu_bar_icon = visible;
                if let Some(prefs) = &mut self.editing_preferences {
                    prefs.show_menu_bar_icon = visible;
                }
            }
            SettingsMessage::ToggleKeepRunning(v) => {
                self.keep_running = v;
                if let Some(ref mut prefs) = self.editing_preferences {
                    prefs.keep_running = v;
                }
            }
            SettingsMessage::ToggleBlockRemoteImages(v) => {
                self.block_remote_images = v;
                crate::ui::mail_body::set_remote_content_allowed(!v);
                if let Some(ref mut prefs) = self.editing_preferences {
                    prefs.block_remote_images = v;
                }
            }
            SettingsMessage::TogglePhishingDetection(v) => {
                self.phishing_detection = v;
                if let Some(ref mut prefs) = self.editing_preferences {
                    prefs.phishing_detection = v;
                }
            }
            SettingsMessage::PhishingSensitivityChanged(v) => {
                self.phishing_sensitivity = v.clone();
                if let Some(ref mut prefs) = self.editing_preferences {
                    prefs.phishing_sensitivity = v;
                }
            }
            SettingsMessage::UndoDelayChanged(v) => {
                if let Some(ref mut prefs) = self.editing_preferences {
                    prefs.undo_delay.clone_from(&v);
                }
                self.undo_delay = v;
                self.open_select = None;
            }
            SettingsMessage::MarkAsReadChanged(v) => {
                if let Some(ref mut prefs) = self.editing_preferences {
                    prefs.mark_as_read.clone_from(&v);
                }
                self.mark_as_read = v;
                self.open_select = None;
            }
            _ => self.handle_remaining_message(message),
        }
    }

    fn handle_remaining_message(&mut self, message: SettingsMessage) {
        match message {
            SettingsMessage::ToggleNotifications(v) => {
                self.notifications_enabled = v;
                if let Some(ref mut prefs) = self.editing_preferences {
                    prefs.notifications_enabled = v;
                }
            }
            SettingsMessage::ToggleSmartNotifications(v) => {
                self.smart_notifications = v;
                if let Some(ref mut prefs) = self.editing_preferences {
                    prefs.smart_notifications = v;
                }
            }
            SettingsMessage::ToggleAutoCopyCodes(v) => {
                self.auto_copy_codes = v;
                if let Some(ref mut prefs) = self.editing_preferences {
                    prefs.auto_copy_codes = v;
                }
            }
            SettingsMessage::ToggleNotifyCategory(cat) => {
                if let Some(pos) = self.notify_categories.iter().position(|c| c == &cat) {
                    self.notify_categories.remove(pos);
                } else {
                    self.notify_categories.push(cat);
                }
                if let Some(ref mut prefs) = self.editing_preferences {
                    prefs.notify_categories.clone_from(&self.notify_categories);
                }
            }
            SettingsMessage::VipEmailChanged(v) => self.vip_email_input.set_text(v),
            SettingsMessage::AddVipSender => {
                let email = self.vip_email_input.text().trim().to_lowercase();
                if email.contains('@') && !self.vip_senders.contains(&email) {
                    self.vip_senders.push(email);
                    self.vip_email_input.set_text(String::new());
                    if let Some(ref mut prefs) = self.editing_preferences {
                        prefs.vip_senders.clone_from(&self.vip_senders);
                    }
                }
            }
            SettingsMessage::RemoveVipSender(email) => {
                self.vip_senders.retain(|e| e != &email);
                if let Some(ref mut prefs) = self.editing_preferences {
                    prefs.vip_senders.clone_from(&self.vip_senders);
                }
            }
            SettingsMessage::BlockedSendersLoaded(senders) => self.blocked_senders = senders,
            SettingsMessage::ListGripPress(list_id, index) => {
                self.drag_state = Some(DragState {
                    list_id,
                    dragging_index: index,
                    start_y: -1.0,
                    is_dragging: false,
                });
            }
            SettingsMessage::AccountGripPress(index) => {
                self.account_drag = Some(AccountDragState {
                    dragging_index: index,
                    start_y: -1.0,
                    is_dragging: false,
                });
            }
            SettingsMessage::ListDragEnd(_) => self.drag_state = None,
            SettingsMessage::AccountNameEditorChanged(v) => {
                if let Some(ref mut editor) = self.editing_account {
                    editor.account_name.set_text(v);
                    editor.dirty = true;
                }
            }
            SettingsMessage::DisplayNameEditorChanged(v) => {
                if let Some(ref mut editor) = self.editing_account {
                    editor.display_name.set_text(v);
                    editor.dirty = true;
                }
            }
            SettingsMessage::AccountColorEditorChanged(idx) => {
                if let Some(ref mut editor) = self.editing_account {
                    editor.account_color_index = Some(idx);
                    editor.dirty = true;
                }
            }
            SettingsMessage::CaldavUrlChanged(v) => {
                if let Some(ref mut editor) = self.editing_account {
                    editor.caldav_url.set_text(v);
                    editor.dirty = true;
                }
            }
            SettingsMessage::CaldavUsernameChanged(v) => {
                if let Some(ref mut editor) = self.editing_account {
                    editor.caldav_username.set_text(v);
                    editor.dirty = true;
                }
            }
            SettingsMessage::CaldavPasswordChanged(v) => {
                if let Some(ref mut editor) = self.editing_account {
                    editor.caldav_password.set_text(v);
                    editor.dirty = true;
                }
            }
            SettingsMessage::SignatureStudio(_) => {} // Handled by ReadyApp after package verification.
            SettingsMessage::SignatureEdit(sig_id) => {
                if self
                    .signatures
                    .iter()
                    .any(|s| s.id == sig_id && s.account_id == self.signature_page.account)
                {
                    self.signature_page.selected = Some(sig_id);
                    self.refresh_signature_selection();
                }
            }
            SettingsMessage::SignatureCreate => {
                self.new_signature();
            }
            SettingsMessage::SignatureEditorAccountChanged(account_id) => {
                if let Some(ref mut editor) = self.signature_editor {
                    self.signature_page.account = account_id.clone();
                    editor.account_id = account_id;
                    editor.save_error = None;
                    editor.dirty = true;
                }
            }
            SettingsMessage::SignatureEditorNameChanged(v) => {
                if let Some(ref mut editor) = self.signature_editor {
                    editor.name.set_text(v);
                    editor.save_error = None;
                    editor.dirty = true;
                }
            }
            SettingsMessage::SignatureEditorBodyChanged(_) => {}
            SettingsMessage::SignatureEditorAction(action) => {
                if let Some(ref mut editor) = self.signature_editor {
                    // Only an edit closes the open menu: typing in a menu's
                    // field takes the focus away from the editor, which
                    // reports it here too.
                    if matches!(action, rte::Action::Edit(_)) {
                        editor.format_bar.close();
                    }
                    if matches!(
                        action,
                        rte::Action::Edit(_)
                            | rte::Action::Paste(_)
                            | rte::Action::Undo
                            | rte::Action::Redo
                            | rte::Action::Cut
                    ) {
                        editor.dirty = true;
                        editor.body_changed = true;
                        self.signature_page.notice = None;
                    }
                    editor.body_editor.perform(action);
                }
            }
            SettingsMessage::SignatureEditorFormatQuery(query) => {
                if let Some(ref mut editor) = self.signature_editor {
                    editor.format_bar.set_query(query);
                }
            }
            SettingsMessage::MailFontQuery(query) => {
                self.mail_font_bar.set_query(query);
            }
            SettingsMessage::SignatureEditorPasteHtml(html) => {
                if let Some(ref mut editor) = self.signature_editor {
                    editor.body_editor.insert_html(&html);
                    editor.body_changed = true;
                    editor.dirty = true;
                }
            }
            SettingsMessage::SignatureEditorToggleDefault(v) => {
                if let Some(ref mut editor) = self.signature_editor {
                    editor.is_default = v;
                    editor.dirty = true;
                }
            }
            SettingsMessage::SignatureEditorToggleReplyDefault(v) => {
                if let Some(ref mut editor) = self.signature_editor {
                    editor.is_reply_default = v;
                    editor.dirty = true;
                }
            }
            SettingsMessage::OpenSheet(sheet) => {
                self.active_sheet = Some(sheet);
                self.sheet_anim.go_mut(true, Instant::now());
            }
            SettingsMessage::CloseSheet => {
                self.try_dismiss_editor(PendingDiscard::CloseSheet);
            }
            SettingsMessage::ConfirmDiscardEditorChanges => {
                if let Some(target) = self.pending_discard.take() {
                    self.apply_dismissal(target);
                }
            }
            SettingsMessage::CancelDiscardEditorChanges => {
                self.pending_discard = None;
            }
            SettingsMessage::ContactsLoaded(Ok(contacts)) => {
                self.contacts = contacts;
            }
            SettingsMessage::ContactsLoaded(Err(e)) => {
                log::error!("Failed to load contacts: {e}");
            }
            SettingsMessage::GroupsLoaded(Ok(groups)) => {
                self.groups = groups;
            }
            SettingsMessage::GroupsLoaded(Err(e)) => {
                log::error!("Failed to load groups: {e}");
            }
            SettingsMessage::GroupMembersLoaded(group_id, Ok(members)) => {
                if let Some(ref mut editor) = self.group_editor
                    && editor.group_id.as_deref() == Some(group_id.as_str())
                {
                    editor.members = members;
                }
            }
            SettingsMessage::GroupMembersLoaded(_, Err(e)) => {
                log::error!("Failed to load group members: {e}");
            }
            SettingsMessage::ContactClick(id) => {
                self.open_contact_editor(&id);
            }
            SettingsMessage::ContactCreate => {
                self.open_new_contact_editor();
            }
            SettingsMessage::ContactEditorFieldChanged(field, value) => {
                if let Some(ref mut editor) = self.contact_editor {
                    match field {
                        ContactField::DisplayName => editor.display_name.set_text(value),
                        ContactField::Email => editor.email.set_text(value),
                        ContactField::Email2 => editor.email2.set_text(value),
                        ContactField::Phone => editor.phone.set_text(value),
                        ContactField::Company => editor.company.set_text(value),
                        ContactField::Notes => editor.notes.set_text(value),
                    }
                    editor.dirty = true;
                }
            }
            SettingsMessage::ContactEditorAccountChanged(account_id) => {
                if let Some(ref mut editor) = self.contact_editor {
                    editor.account_id = account_id;
                    editor.dirty = true;
                }
            }
            SettingsMessage::ContactEditorDestinationChanged(destination) => {
                if let Some(ref mut editor) = self.contact_editor {
                    editor.destination = destination;
                    editor.dirty = true;
                }
            }
            SettingsMessage::ContactSaved(Ok(())) | SettingsMessage::ContactDeleted(Ok(())) => {}
            SettingsMessage::ContactSaved(Err(reason))
            | SettingsMessage::ContactDeleted(Err(reason)) => {
                self.contact_issue = Some(reason);
            }
            SettingsMessage::ContactWriteIncomplete(contacts, reason) => {
                self.contact_issue = Some(reason);
                match contacts {
                    Ok(contacts) => self.contacts = contacts,
                    Err(e) => log::error!("Failed to load contacts: {e}"),
                }
            }
            SettingsMessage::DismissContactIssue => {
                self.contact_issue = None;
            }
            SettingsMessage::GroupCreate => {
                self.open_new_group_editor();
            }
            SettingsMessage::GroupEditorNameChanged(v) => {
                if let Some(ref mut editor) = self.group_editor {
                    editor.name.set_text(v);
                    editor.dirty = true;
                }
            }
            SettingsMessage::GroupEditorRemoveMember(email) => {
                if let Some(ref mut editor) = self.group_editor {
                    editor.members.retain(|m| m != &email);
                    editor.dirty = true;
                }
            }
            SettingsMessage::GroupEditorAddMember(email) => {
                if let Some(ref mut editor) = self.group_editor
                    && !editor.members.contains(&email)
                {
                    editor.members.push(email);
                    editor.dirty = true;
                }
            }
            SettingsMessage::GroupEditorFilterChanged(v) => {
                if let Some(ref mut editor) = self.group_editor {
                    editor.filter = v;
                }
                self.focused_filter = Some(FilterId::GroupAddMembers);
            }
            SettingsMessage::GroupEditorMembersFilterChanged(v) => {
                if let Some(ref mut editor) = self.group_editor {
                    editor.members_filter = v;
                }
                self.focused_filter = Some(FilterId::GroupMembers);
            }
            SettingsMessage::GroupSaved(Ok(())) | SettingsMessage::GroupDeleted(Ok(())) => {}
            SettingsMessage::GroupSaved(Err(_)) | SettingsMessage::GroupDeleted(Err(_)) => {}

            // ── Label editor ────────────────────────────
            SettingsMessage::OpenLabelEditor {
                account_id,
                label_id,
            } => {
                let editor = if account_id.is_empty() && label_id.is_empty() {
                    LabelEditorState::new_create()
                } else {
                    self.labels_by_account
                        .iter()
                        .flat_map(|g| g.labels.iter())
                        .find(|l| l.account_id == account_id && l.label_id == label_id)
                        .map(LabelEditorState::from_row)
                        .unwrap_or_else(LabelEditorState::new_create)
                };
                self.editing_label = Some(editor);
                self.active_sheet = Some(SettingsSheetPage::EditLabel {
                    account_id,
                    label_id,
                });
                self.sheet_anim.go_mut(true, Instant::now());
            }
            SettingsMessage::LabelEditorNameChanged(v) => {
                if let Some(ref mut editor) = self.editing_label {
                    editor.name = v;
                    editor.dirty = true;
                }
            }
            SettingsMessage::LabelEditorColorChanged(idx) => {
                let presets = label_colors::preset_colors::all_presets();
                if let Some(ref mut editor) = self.editing_label
                    && let Some((_, bg, fg)) = presets.get(idx)
                {
                    editor.color_bg = (*bg).to_owned();
                    editor.color_fg = (*fg).to_owned();
                    editor.has_override = true;
                    editor.color_index = Some(idx);
                    editor.dirty = true;
                }
            }
            SettingsMessage::LabelEditorOpenCustomColor => {
                // Stub: custom-colour picker not yet implemented.
            }
            SettingsMessage::LabelGroupEditorOpenCustomColor => {
                // Stub: custom-colour picker not yet implemented.
            }
            SettingsMessage::LabelEditorColorReset => {
                if let Some(ref mut editor) = self.editing_label {
                    editor.has_override = false;
                    editor.dirty = true;
                }
            }
            SettingsMessage::LabelEditorConfirmDelete => {
                if let Some(ref mut editor) = self.editing_label {
                    editor.show_delete_confirmation = true;
                }
            }
            SettingsMessage::LabelEditorCancelDelete => {
                if let Some(ref mut editor) = self.editing_label {
                    editor.show_delete_confirmation = false;
                }
            }
            SettingsMessage::LabelEditorCancel => {
                self.editing_label = None;
                self.active_sheet = None;
                self.sheet_anim.go_mut(false, Instant::now());
            }

            // ── Label group editor ──────────────────────
            SettingsMessage::LabelGroupEditorNameChanged(v) => {
                if let Some(ref mut editor) = self.editing_label_group {
                    editor.name = v;
                    editor.dirty = true;
                }
            }
            SettingsMessage::LabelGroupEditorColorChanged(idx) => {
                let presets = label_colors::preset_colors::all_presets();
                if let Some(ref mut editor) = self.editing_label_group
                    && let Some((_, bg, fg)) = presets.get(idx)
                {
                    editor.color_bg = (*bg).to_owned();
                    editor.color_fg = (*fg).to_owned();
                    editor.color_index = Some(idx);
                    editor.dirty = true;
                }
            }
            SettingsMessage::LabelGroupEditorConfirmDelete => {
                if let Some(ref mut editor) = self.editing_label_group {
                    editor.show_delete_confirmation = true;
                }
            }
            SettingsMessage::LabelGroupMembersLoaded(group_id, Ok(members)) => {
                if let Some(ref mut editor) = self.editing_label_group
                    && editor.group_id == Some(group_id)
                {
                    editor.members = members;
                    editor.members_loaded = true;
                }
            }
            SettingsMessage::LabelGroupMembersLoaded(_, Err(e)) => {
                log::error!("Failed to load label group members: {e}");
            }
            SettingsMessage::LabelGroupEditorAddMember(account_id, label_id) => {
                if let Some(ref mut editor) = self.editing_label_group {
                    let key = (account_id, label_id);
                    if !editor.members.contains(&key) {
                        editor.members.push(key);
                        editor.dirty = true;
                    }
                }
            }
            SettingsMessage::LabelGroupEditorRemoveMember(account_id, label_id) => {
                if let Some(ref mut editor) = self.editing_label_group {
                    let key = (account_id, label_id);
                    if let Some(pos) = editor.members.iter().position(|m| m == &key) {
                        editor.members.remove(pos);
                        editor.dirty = true;
                    }
                }
            }
            SettingsMessage::LabelGroupEditorCancelDelete => {
                if let Some(ref mut editor) = self.editing_label_group {
                    editor.show_delete_confirmation = false;
                }
            }
            SettingsMessage::LabelGroupEditorCancel => {
                self.editing_label_group = None;
                self.active_sheet = None;
                self.sheet_anim.go_mut(false, Instant::now());
            }
            _ => {}
        }
    }

    pub fn build_ai_config_update(&self) -> service_api::AiConfigUpdateParams {
        let api_key = if self.ai_api_key_input.trim().is_empty() {
            None
        } else {
            Some(self.ai_api_key_input.trim().to_string())
        };
        service_api::AiConfigUpdateParams {
            enabled: self.ai_enabled,
            provider: self.ai_provider.clone(),
            model: self.ai_model.trim().to_string(),
            server_url: if self.ai_provider == "ollama" {
                Some(self.ai_server_url.trim().to_string())
            } else {
                None
            },
            api_key,
        }
    }

    pub fn apply_ai_config(&mut self, summary: service_api::AiConfigSummary) {
        self.ai_enabled = summary.enabled;
        self.ai_provider = summary.provider;
        self.ai_model = summary.model;
        self.ai_server_url = summary.server_url;
        self.ai_has_api_key = summary.has_api_key;
        self.ai_api_key_input.clear();
        self.ai_saving = false;
    }

    pub fn apply_cloud_storage_config(&mut self, summary: service_api::CloudStorageConfigSummary) {
        self.cloud_default_host = summary.default_host;
        self.cloud_storage_accounts = summary.storage_accounts;
        self.cloud_storage_has_google_client = summary.has_google_oauth_client;
        if summary.has_google_oauth_client {
            self.cloud_storage_show_google_client_fields = false;
        }
        self.cloud_storage_busy = false;
    }
}

fn default_ai_model(provider: &str) -> &'static str {
    match provider {
        "openai" => "gpt-4o-mini",
        "claude" => "claude-haiku-4-5-20251001",
        "gemini" => "gemini-2.5-flash",
        _ => "llama3.2",
    }
}

#[cfg(test)]
mod label_editor_tests {
    use super::*;

    fn account(id: &str) -> ManagedAccount {
        ManagedAccount {
            id: id.to_owned(),
            email: format!("{id}@example.com"),
            provider: "graph".to_owned(),
            account_name: None,
            account_color: None,
            display_name: None,
            last_sync_at: None,
            health: AccountHealth::default(),
        }
    }

    #[test]
    fn create_fans_out_to_every_account_once() {
        let mut editor = LabelEditorState::new_create();
        editor.name = "  À traiter ".to_owned();
        editor.has_override = true;
        let mut settings = Settings {
            managed_accounts: vec![account("a"), account("b")],
            editing_label: Some(editor),
            ..Default::default()
        };

        let (_, event) = settings.update(SettingsMessage::LabelEditorSave);
        let Some(SettingsEvent::SaveLabel {
            account_ids,
            label_id,
            name,
            color,
        }) = event
        else {
            panic!("expected SaveLabel");
        };
        assert_eq!(account_ids, vec!["a".to_owned(), "b".to_owned()]);
        assert_eq!(label_id, None);
        assert_eq!(name, "À traiter");
        assert!(color.is_some());

        let (_, again) = settings.update(SettingsMessage::LabelEditorSave);
        assert!(
            again.is_none(),
            "a second click while pending must not resend"
        );
    }

    #[test]
    fn delete_targets_the_edited_label_and_failure_keeps_the_sheet_open() {
        let mut editor = LabelEditorState::new_create();
        editor.account_id = "a".to_owned();
        editor.label_id = "cat:À traiter".to_owned();
        let mut settings = Settings {
            editing_label: Some(editor),
            ..Default::default()
        };

        let (_, event) = settings.update(SettingsMessage::LabelEditorDelete);
        assert!(matches!(
            event,
            Some(SettingsEvent::DeleteLabel { ref account_id, ref label_id })
                if account_id == "a" && label_id == "cat:À traiter"
        ));

        settings.finish_label_write(Err("Server rejected".to_owned()));
        let editor = settings.editing_label.as_ref().expect("sheet stays open");
        assert!(!editor.pending);
        assert_eq!(editor.error.as_deref(), Some("Server rejected"));

        settings.finish_label_write(Ok(()));
        assert!(settings.editing_label.is_none());
    }

    #[test]
    fn a_new_label_group_is_created_on_every_account_once() {
        let mut editor = LabelGroupEditorState::new_create();
        editor.name = "  À traiter ".to_owned();
        let mut settings = Settings {
            managed_accounts: vec![account("a"), account("b")],
            editing_label_group: Some(editor),
            ..Default::default()
        };

        let (_, event) = settings.update(SettingsMessage::LabelGroupEditorSave);
        let Some(SettingsEvent::SaveLabelGroup {
            group_id,
            name,
            members,
            account_ids,
            ..
        }) = event
        else {
            panic!("expected SaveLabelGroup");
        };
        assert_eq!(group_id, None);
        assert_eq!(name, "À traiter");
        assert_eq!(members, Some(Vec::new()));
        assert_eq!(account_ids, vec!["a".to_owned(), "b".to_owned()]);

        let (_, again) = settings.update(SettingsMessage::LabelGroupEditorSave);
        assert!(
            again.is_none(),
            "a second click while pending must not resend"
        );
    }

    #[test]
    fn a_label_group_saved_before_its_members_arrive_keeps_them() {
        let mut editor = LabelGroupEditorState::new_create();
        editor.group_id = Some(7);
        editor.name = "Urgent".to_owned();
        editor.members_loaded = false;
        let mut settings = Settings {
            editing_label_group: Some(editor),
            ..Default::default()
        };

        let (_, event) = settings.update(SettingsMessage::LabelGroupEditorSave);
        assert!(matches!(
            event,
            Some(SettingsEvent::SaveLabelGroup {
                group_id: Some(7),
                members: None,
                ..
            })
        ));
    }

    #[test]
    fn a_label_group_delete_that_fails_keeps_the_sheet_open() {
        let mut editor = LabelGroupEditorState::new_create();
        editor.group_id = Some(7);
        editor.show_delete_confirmation = true;
        let mut settings = Settings {
            editing_label_group: Some(editor),
            ..Default::default()
        };

        let (_, event) = settings.update(SettingsMessage::LabelGroupEditorDelete);
        assert!(matches!(event, Some(SettingsEvent::DeleteLabelGroup(7))));

        settings.finish_label_write(Err("Server rejected".to_owned()));
        let editor = settings
            .editing_label_group
            .as_ref()
            .expect("sheet stays open");
        assert!(!editor.pending);
        assert!(!editor.show_delete_confirmation);
        assert_eq!(editor.error.as_deref(), Some("Server rejected"));

        let _ = settings.update(SettingsMessage::LabelGroupEditorDelete);
        settings.finish_label_write(Ok(()));
        assert!(settings.editing_label_group.is_none());
    }

    #[test]
    fn a_label_write_leaves_an_idle_label_group_sheet_alone() {
        let mut settings = Settings {
            editing_label_group: Some(LabelGroupEditorState::new_create()),
            ..Default::default()
        };
        settings.finish_label_write(Ok(()));
        assert!(settings.editing_label_group.is_some());
    }

    #[test]
    fn outlook_category_names_are_locked() {
        let mut editor = LabelEditorState::new_create();
        assert!(!editor.name_is_locked());
        editor.label_id = "cat:À traiter".to_owned();
        assert!(editor.name_is_locked());
        editor.label_id = "Label_12".to_owned();
        assert!(!editor.name_is_locked());
    }
}

#[test]
fn leaving_one_list_does_not_target_a_matching_id_in_another_account() {
    use crate::unsubscribe::{UnsubscribeMethod, UnsubscribeStatus};
    let mut settings = Settings::default();
    for account in ["home", "work"] {
        settings.subscriptions.push(Subscription {
            account_id: account.into(),
            account_email: format!("{account}@example.org"),
            address: "list@example.org".into(),
            name: None,
            count: 10,
            read_count: 0,
            message_id: "shared".into(),
            method: UnsubscribeMethod::Page {
                url: format!("https://example.org/{account}"),
            },
            status: UnsubscribeStatus::Ready,
        });
    }
    let (_, event) = settings.update(SettingsMessage::LeaveList("work".into(), "shared".into()));
    assert!(matches!(event,Some(SettingsEvent::LeaveList {account_id,..}) if account_id=="work"));
    assert_eq!(settings.subscriptions[0].status, UnsubscribeStatus::Ready);
    assert_eq!(settings.subscriptions[1].status, UnsubscribeStatus::Working);
}

#[test]
fn opening_the_assistant_log_refreshes_it_and_preserves_account_details_on_return() {
    let mut settings = Settings {
        active_tab: Tab::Ai,
        ..Settings::default()
    };
    settings.agents.mailbox = Some("demo".into());
    settings.agents.access = Some("individual".into());
    settings.agents.menu = Some(AgentMenu::Level("demo".into()));

    let (_, event) = settings.update(SettingsMessage::SelectTab(Tab::AssistantLog));
    assert_eq!(settings.active_tab, Tab::AssistantLog);
    assert!(matches!(
        event,
        Some(SettingsEvent::AgentCall(service_api::AgentParams::Overview))
    ));
    assert!(settings.agents.menu.is_none());

    let (_, event) = settings.update(SettingsMessage::SelectTab(Tab::Ai));
    assert_eq!(settings.active_tab, Tab::Ai);
    assert_eq!(settings.agents.mailbox.as_deref(), Some("demo"));
    assert_eq!(settings.agents.access.as_deref(), Some("individual"));
    assert!(event.is_none());
}
