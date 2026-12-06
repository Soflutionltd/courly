//! Settings > Migration: turn clicks into `migration.*` requests and the
//! Service's answers back into the screen.

use crate::ui::settings::types::*;

impl Settings {
    pub(super) fn update_migration(&mut self, message: MigrationMsg) -> Option<SettingsEvent> {
        let state = &mut self.migration;
        if !matches!(message, MigrationMsg::Discard(_)) {
            state.discard_armed = None;
        }
        match message {
            MigrationMsg::SourceSelected(account_id) => {
                if state.target.as_deref() == Some(account_id.as_str()) {
                    state.target = None;
                }
                state.source = Some(account_id);
                None
            }
            MigrationMsg::TargetSelected(account_id) => {
                state.target = account_id;
                None
            }
            MigrationMsg::RestoreTargetSelected(account_id) => {
                state.restore_target = Some(account_id);
                None
            }
            MigrationMsg::Start => {
                let source = state.source.clone()?;
                if state.busy || state.source_busy(&source) {
                    return None;
                }
                state.busy = true;
                Some(SettingsEvent::MigrationCall(MigrationCall::Start {
                    source_account_id: source,
                    target_account_id: state.target.clone(),
                }))
            }
            MigrationMsg::Restore(migration_id) => {
                let target = state.restore_target.clone()?;
                if state.busy {
                    return None;
                }
                state.busy = true;
                Some(SettingsEvent::MigrationCall(MigrationCall::Restore {
                    migration_id,
                    target_account_id: target,
                }))
            }
            MigrationMsg::Pause(migration_id) => Some(SettingsEvent::MigrationCall(
                MigrationCall::Pause(migration_id),
            )),
            MigrationMsg::Resume(migration_id) => Some(SettingsEvent::MigrationCall(
                MigrationCall::Resume(migration_id),
            )),
            MigrationMsg::Discard(migration_id) => {
                if state.discard_armed.as_deref() != Some(migration_id.as_str()) {
                    state.discard_armed = Some(migration_id);
                    return None;
                }
                state.discard_armed = None;
                state.busy = true;
                Some(SettingsEvent::MigrationCall(MigrationCall::Discard(
                    migration_id,
                )))
            }
            MigrationMsg::Refresh => Some(SettingsEvent::LoadMigrations),
            MigrationMsg::ImportAccountSelected(account_id) => {
                state.import_target = Some(account_id);
                state.import_error = None;
                None
            }
            MigrationMsg::ImportFolderSelected(folder_id) => {
                state.import_folder = folder_id;
                state.import_error = None;
                None
            }
            MigrationMsg::PickImportFile => {
                if state.import_running {
                    return None;
                }
                let account_id = state
                    .import_target
                    .clone()
                    .or_else(|| self.managed_accounts.first().map(|a| a.id.clone()))?;
                let folder_id = if state.import_folder.is_empty() {
                    "INBOX".to_string()
                } else {
                    state.import_folder.clone()
                };
                state.import_running = true;
                state.import_error = None;
                state.import_result = None;
                Some(SettingsEvent::MigrationCall(
                    MigrationCall::PickImportFile {
                        account_id,
                        folder_id,
                    },
                ))
            }
            MigrationMsg::PickImportFolder => {
                if state.import_running {
                    return None;
                }
                let account_id = state
                    .import_target
                    .clone()
                    .or_else(|| self.managed_accounts.first().map(|a| a.id.clone()))?;
                let folder_id = if state.import_folder.is_empty() {
                    "INBOX".to_string()
                } else {
                    state.import_folder.clone()
                };
                state.import_running = true;
                state.import_error = None;
                state.import_result = None;
                Some(SettingsEvent::MigrationCall(
                    MigrationCall::PickImportFolder {
                        account_id,
                        folder_id,
                    },
                ))
            }
        }
    }

    pub fn apply_mail_archive_import(
        &mut self,
        result: Result<service_api::MailArchiveImportAck, String>,
    ) {
        self.migration.import_running = false;
        match result {
            Ok(ack) => {
                self.migration.import_result = Some(ack);
                self.migration.import_error = None;
            }
            Err(err) => {
                self.migration.import_error = Some(err);
            }
        }
    }

    /// Take the Service's list of migrations.
    pub fn apply_migrations(&mut self, result: Result<Vec<service_api::MigrationSummary>, String>) {
        match result {
            Ok(migrations) => {
                let state = &mut self.migration;
                if let Some(armed) = state.discard_armed.as_deref()
                    && !migrations.iter().any(|m| m.migration_id == armed)
                {
                    state.discard_armed = None;
                }
                state.migrations = migrations;
            }
            Err(error) => self.migration.error = Some(error),
        }
    }

    /// Take the answer to a start, restore, pause, resume or discard.
    pub fn apply_migration_call(&mut self, result: Result<(), String>) {
        let state = &mut self.migration;
        state.busy = false;
        match result {
            Ok(()) => {
                state.error = None;
                state.source = None;
                state.target = None;
            }
            Err(error) => state.error = Some(error),
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::component::Component;
    use crate::ui::settings::types::*;

    fn migration(message: MigrationMsg) -> SettingsMessage {
        SettingsMessage::Migration(message)
    }

    #[test]
    fn a_migration_starts_once_with_the_chosen_accounts() {
        let mut settings = Settings::default();
        let (_, nothing) = settings.update(migration(MigrationMsg::Start));
        assert!(nothing.is_none(), "no source chosen yet");

        let _ = settings.update(migration(MigrationMsg::SourceSelected("old".into())));
        let _ = settings.update(migration(MigrationMsg::TargetSelected(Some("new".into()))));
        let (_, event) = settings.update(migration(MigrationMsg::Start));
        assert!(matches!(
            event,
            Some(SettingsEvent::MigrationCall(MigrationCall::Start {
                ref source_account_id,
                target_account_id: Some(ref target),
            })) if source_account_id == "old" && target == "new"
        ));
        let (_, again) = settings.update(migration(MigrationMsg::Start));
        assert!(again.is_none(), "a second click waits for the answer");
    }

    #[test]
    fn choosing_the_target_as_source_clears_the_target() {
        let mut settings = Settings::default();
        let _ = settings.update(migration(MigrationMsg::TargetSelected(Some("a".into()))));
        let _ = settings.update(migration(MigrationMsg::SourceSelected("a".into())));
        assert_eq!(settings.migration.target, None);
    }

    #[test]
    fn discarding_a_backup_takes_two_clicks() {
        let mut settings = Settings::default();
        let (_, first) = settings.update(migration(MigrationMsg::Discard("m".into())));
        assert!(first.is_none());
        let (_, second) = settings.update(migration(MigrationMsg::Discard("m".into())));
        assert!(matches!(
            second,
            Some(SettingsEvent::MigrationCall(MigrationCall::Discard(ref id))) if id == "m"
        ));
        let _ = settings.update(migration(MigrationMsg::Discard("m".into())));
        let _ = settings.update(migration(MigrationMsg::Refresh));
        assert_eq!(
            settings.migration.discard_armed, None,
            "another click disarms"
        );
    }
}
