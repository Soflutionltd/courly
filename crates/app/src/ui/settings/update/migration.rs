//! Settings > Migration: turn clicks into `migration.*` requests and the
//! Service's answers back into the screen.

use std::path::Path;

use service_api::{
    BackupPoint, ImportRefusal, ImportSource, MigrationImportAck, MigrationImportParams,
};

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
                state.import.target = Some(account_id);
                None
            }
            MigrationMsg::ImportApart(apart) => {
                state.import.apart = apart;
                None
            }
            MigrationMsg::Pick(pick) => {
                if state.import.busy {
                    return None;
                }
                state.import.busy = true;
                state.import.refused = None;
                Some(SettingsEvent::MigrationCall(MigrationCall::Pick(pick)))
            }
            MigrationMsg::PointSelected(index) => {
                state.import.point = Some(index);
                state.import.refused = None;
                None
            }
            MigrationMsg::PasswordChanged(password) => {
                state.import.password = (!password.expose().is_empty()).then_some(password);
                None
            }
            MigrationMsg::RestorePoint => {
                let point = state.import.chosen_point()?;
                let label = format!("{} ({})", point.label, point.to);
                let source = state.import.point_source()?;
                self.import_from(source, label)
            }
            MigrationMsg::CheckPoint => {
                let ImportSource::Backup { archives, password } = state.import.point_source()?
                else {
                    return None;
                };
                if self.backup.checking() {
                    return None;
                }
                Some(SettingsEvent::MigrationCall(MigrationCall::Check {
                    archives,
                    password,
                }))
            }
        }
    }

    /// The accounts mail can be imported into.
    #[must_use]
    pub fn import_accounts(&self) -> Vec<&ManagedAccount> {
        self.managed_accounts
            .iter()
            .filter(|account| WHOLE_MAILBOX_PROVIDERS.contains(&account.provider.as_str()))
            .collect()
    }

    /// Ask for `source` to be filed into the account chosen, `label` being
    /// what the list calls it.
    fn import_from(&mut self, source: ImportSource, label: String) -> Option<SettingsEvent> {
        if self.migration.import.busy {
            return None;
        }
        let eligible: Vec<&str> = self
            .import_accounts()
            .iter()
            .map(|account| account.id.as_str())
            .collect();
        let target_account_id = self.migration.import.target(&eligible)?.to_owned();
        let import = &mut self.migration.import;
        import.busy = true;
        import.refused = None;
        let under = import
            .apart
            .then(|| rust_i18n::t!("settings.migration.import_apart_folder").into_owned());
        Some(SettingsEvent::MigrationCall(MigrationCall::Import(
            MigrationImportParams {
                source,
                label,
                target_account_id,
                under,
            },
        )))
    }

    /// The picker closed; with a file or a folder of mail, ask for its
    /// import.
    pub fn import_picked(&mut self, path: Option<&Path>) -> Option<SettingsEvent> {
        self.migration.import.busy = false;
        let path = path?;
        let label = path.file_name().unwrap_or(path.as_os_str());
        let label = label.to_string_lossy().into_owned();
        let path = path.to_string_lossy().into_owned();
        self.import_from(ImportSource::Files { path }, label)
    }

    /// Take the restore points of the folder picked.
    pub fn apply_restore_points(&mut self, result: Result<Vec<BackupPoint>, String>) {
        let import = &mut self.migration.import;
        import.busy = false;
        import.ask_password = false;
        import.password = None;
        match result {
            Ok(points) => {
                import.point = (!points.is_empty()).then_some(0);
                import.points = Some(points);
            }
            Err(error) => {
                import.point = None;
                import.points = None;
                import.refused = Some(ImportRefusal::Unreadable(error));
            }
        }
    }

    /// Take the answer to an import: once accepted it is in the list below,
    /// and the form is ready for another.
    pub fn apply_import(&mut self, result: Result<MigrationImportAck, String>) {
        let import = &mut self.migration.import;
        import.busy = false;
        let refused = match result {
            Ok(ack) => ack.refused,
            Err(error) => Some(ImportRefusal::Unreadable(error)),
        };
        if refused.is_none() {
            import.points = None;
            import.point = None;
            import.ask_password = false;
            import.password = None;
        }
        import.ask_password |= refused == Some(ImportRefusal::WrongPassword);
        import.refused = refused;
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
    use service_api::{BackupPoint, ImportRefusal, ImportSource, MigrationImportAck};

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

    fn account(id: &str, provider: &str) -> ManagedAccount {
        ManagedAccount {
            id: id.into(),
            email: format!("{id}@example.com"),
            provider: provider.into(),
            account_name: None,
            account_color: None,
            display_name: None,
            last_sync_at: None,
            health: AccountHealth::Healthy,
        }
    }

    #[test]
    fn a_file_is_imported_only_once_its_account_is_certain() {
        let file = std::path::Path::new("/mail/old.pst");
        let mut settings = Settings {
            managed_accounts: vec![account("a", "imap"), account("j", "jmap")],
            ..Settings::default()
        };
        let Some(SettingsEvent::MigrationCall(MigrationCall::Import(params))) =
            settings.import_picked(Some(file))
        else {
            panic!("the only account that can take it is the target");
        };
        assert_eq!(params.target_account_id, "a");
        assert_eq!(params.label, "old.pst");
        assert_eq!(params.under, None);
        assert!(
            settings.import_from(params.source, params.label).is_none(),
            "one at a time"
        );

        settings.managed_accounts.push(account("g", "gmail_api"));
        assert!(
            settings.import_picked(Some(file)).is_none(),
            "two could take it"
        );
        let _ = settings.update(migration(MigrationMsg::ImportAccountSelected("g".into())));
        assert!(settings.import_picked(Some(file)).is_some());
    }

    #[test]
    fn a_password_is_asked_for_only_when_this_computers_own_fails() {
        let mut settings = Settings {
            managed_accounts: vec![account("a", "imap")],
            ..Settings::default()
        };
        settings.apply_restore_points(Ok(vec![BackupPoint {
            label: "me@example.com".into(),
            archives: vec!["/b/1.zip".into()],
            from: "2026-12-01 09:00".into(),
            to: "2026-12-02 09:00".into(),
            complete: true,
            bytes: 10,
        }]));
        let (_, event) = settings.update(migration(MigrationMsg::RestorePoint));
        assert!(matches!(
            event,
            Some(SettingsEvent::MigrationCall(MigrationCall::Import(ref params)))
                if params.source == ImportSource::Backup {
                    archives: vec!["/b/1.zip".into()],
                    password: None,
                }
        ));
        settings.apply_import(Ok(MigrationImportAck {
            migration_id: None,
            refused: Some(ImportRefusal::WrongPassword),
        }));
        assert!(settings.migration.import.ask_password);
        assert!(settings.migration.import.chosen_point().is_some());
        settings.apply_import(Ok(MigrationImportAck {
            migration_id: Some("m".into()),
            refused: None,
        }));
        assert!(settings.migration.import.points.is_none());
    }
}
