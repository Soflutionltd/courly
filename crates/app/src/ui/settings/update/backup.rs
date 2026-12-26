//! Settings > Backup and migration, backup half: turn clicks into
//! `backup.*` requests and the Service's answers back into the screen.

use std::path::PathBuf;

use iced::Task;
use service_api::{BackupConfig, BackupStatusAck};

use crate::ui::settings::types::*;

/// `~/Documents/<localized folder name>`, the home folder when the system
/// names no documents folder.
fn default_destination() -> String {
    dirs::document_dir()
        .or_else(dirs::home_dir)
        .unwrap_or_else(|| PathBuf::from("/"))
        .join(rust_i18n::t!("settings.backup.default_folder").as_ref())
        .to_string_lossy()
        .into_owned()
}

async fn pick_destination(current: String) -> Option<String> {
    rfd::AsyncFileDialog::new()
        .set_directory(current)
        .pick_folder()
        .await
        .map(|folder| folder.path().to_string_lossy().into_owned())
}

impl Settings {
    pub(super) fn update_backup(
        &mut self,
        message: BackupMsg,
    ) -> (Task<SettingsMessage>, Option<SettingsEvent>) {
        let state = &mut self.backup;
        let mut change = |edit: &dyn Fn(&mut BackupConfig)| {
            let mut config = state.config_or_default(default_destination);
            edit(&mut config);
            state.config = Some(config.clone());
            Some(SettingsEvent::BackupCall(BackupCall::SetConfig(config)))
        };
        match message {
            BackupMsg::SetEnabled(enabled) => {
                (Task::none(), change(&|config| config.enabled = enabled))
            }
            BackupMsg::ToggleAccount { account_id, label } => {
                let mut config = state.config_or_default(default_destination);
                config = toggle_account(config, account_id, label);
                state.config = Some(config.clone());
                (
                    Task::none(),
                    Some(SettingsEvent::BackupCall(BackupCall::SetConfig(config))),
                )
            }
            BackupMsg::SetKeepFull(keep) => {
                (Task::none(), change(&|config| config.keep_full = keep))
            }
            BackupMsg::ChooseDestination => {
                let current = state.config_or_default(default_destination).destination;
                (
                    Task::perform(pick_destination(current), |chosen| {
                        SettingsMessage::Backup(BackupMsg::DestinationChosen(chosen))
                    }),
                    None,
                )
            }
            BackupMsg::DestinationChosen(None) => (Task::none(), None),
            BackupMsg::DestinationChosen(Some(folder)) => (
                Task::none(),
                change(&|config| config.destination.clone_from(&folder)),
            ),
            BackupMsg::RunNow => {
                let ready = state
                    .config
                    .as_ref()
                    .is_some_and(|config| !config.accounts.is_empty());
                if !ready || state.running() {
                    return (Task::none(), None);
                }
                (
                    Task::none(),
                    Some(SettingsEvent::BackupCall(BackupCall::RunNow)),
                )
            }
            BackupMsg::CopyPassword => (
                Task::none(),
                Some(SettingsEvent::BackupCall(BackupCall::CopyPassword)),
            ),
        }
    }

    /// Take the Service's backup state. Before the backup is set up the
    /// Service has no settings, and the screen keeps what it shows.
    pub fn apply_backup_status(&mut self, result: Result<BackupStatusAck, String>) {
        match result {
            Ok(status) => {
                if status.config.is_some() {
                    self.backup.config.clone_from(&status.config);
                }
                let refused = status
                    .check
                    .as_ref()
                    .and_then(|check| check.refused.as_ref());
                self.migration.import.ask_password |=
                    refused == Some(&service_api::ImportRefusal::WrongPassword);
                self.backup.status = Some(status);
            }
            Err(error) => self.backup.error = Some(error),
        }
    }

    /// Take the answer to a settings change, run-now or password copy.
    pub fn apply_backup_call(&mut self, result: Result<(), String>) {
        self.backup.error = result.err();
    }
}

#[cfg(test)]
mod tests {
    use crate::component::Component;
    use crate::ui::settings::types::*;

    fn backup(message: BackupMsg) -> SettingsMessage {
        SettingsMessage::Backup(message)
    }

    #[test]
    fn choosing_an_account_saves_the_settings_and_a_second_click_removes_it() {
        let mut settings = Settings::default();
        let toggle = || {
            backup(BackupMsg::ToggleAccount {
                account_id: "a".into(),
                label: "me@example.com".into(),
            })
        };
        let (_, event) = settings.update(toggle());
        let Some(SettingsEvent::BackupCall(BackupCall::SetConfig(config))) = event else {
            panic!("expected the settings to be sent");
        };
        assert_eq!(config.accounts.len(), 1);
        assert!(
            !config.enabled,
            "choosing an account does not switch the schedule on"
        );
        assert_eq!(config.keep_full, BACKUP_KEEP_DEFAULT);
        assert!(settings.backup.includes("a"));

        let (_, event) = settings.update(toggle());
        assert!(matches!(
            event,
            Some(SettingsEvent::BackupCall(BackupCall::SetConfig(ref config)))
                if config.accounts.is_empty()
        ));
    }

    #[test]
    fn back_up_now_needs_an_account_and_no_run_under_way() {
        let mut settings = Settings::default();
        let (_, nothing) = settings.update(backup(BackupMsg::RunNow));
        assert!(nothing.is_none(), "no account chosen yet");

        let _ = settings.update(backup(BackupMsg::ToggleAccount {
            account_id: "a".into(),
            label: "me@example.com".into(),
        }));
        let (_, event) = settings.update(backup(BackupMsg::RunNow));
        assert!(matches!(
            event,
            Some(SettingsEvent::BackupCall(BackupCall::RunNow))
        ));

        settings.apply_backup_status(Ok(service_api::BackupStatusAck {
            config: settings.backup.config.clone(),
            running: true,
            runs: Vec::new(),
            check: None,
        }));
        let (_, busy) = settings.update(backup(BackupMsg::RunNow));
        assert!(busy.is_none(), "a run is under way");
    }
}
