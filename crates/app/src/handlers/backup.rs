//! Settings > Backup and migration, backup half: the recurring backup runs
//! in the Service; these handlers read its state, save its settings, start
//! a run and copy the archives' password.

use iced::Task;
use rust_i18n::t;

use crate::ui::settings::BackupCall;
use crate::{Message, ReadyApp};

impl ReadyApp {
    /// Ask the Service for the backup's settings and last runs. Silent when
    /// the Service is not up yet: opening the tab again asks again.
    pub(crate) fn load_backup(&self) -> Task<Message> {
        let Some(client) = self.service_client.clone() else {
            return Task::none();
        };
        Task::perform(
            async move {
                client
                    .backup_status()
                    .await
                    .map_err(|error| error.to_string())
            },
            Message::BackupLoaded,
        )
    }

    pub(crate) fn backup_call(&mut self, call: BackupCall) -> Task<Message> {
        let Some(client) = self.service_client.clone() else {
            return Task::done(Message::BackupCallDone(Err(t!(
                "main.side_panel.templates.service_unavailable"
            )
            .into_owned())));
        };
        match call {
            BackupCall::SetConfig(config) => Task::perform(
                async move {
                    client
                        .backup_set_config(config)
                        .await
                        .map(|_| ())
                        .map_err(|error| error.to_string())
                },
                Message::BackupCallDone,
            ),
            BackupCall::RunNow => Task::perform(
                async move {
                    client
                        .backup_run_now()
                        .await
                        .map(|_| ())
                        .map_err(|error| error.to_string())
                },
                Message::BackupCallDone,
            ),
            BackupCall::Check { archives, password } => Task::perform(
                async move {
                    client
                        .backup_verify(archives, password)
                        .await
                        .map(|_| ())
                        .map_err(|error| error.to_string())
                },
                Message::BackupCallDone,
            ),
            BackupCall::CopyPassword => Task::perform(
                async move {
                    client
                        .backup_password()
                        .await
                        .map(|ack| ack.password)
                        .map_err(|error| error.to_string())
                },
                Message::BackupPasswordLoaded,
            ),
        }
    }

    pub(crate) fn handle_backup_call_done(&mut self, result: Result<(), String>) -> Task<Message> {
        if let Err(error) = result.as_ref() {
            self.status_bar
                .show_confirmation(t!("settings.backup.call_failed", error = error).into_owned());
        }
        self.settings.apply_backup_call(result);
        self.load_backup()
    }

    /// Put the password on the clipboard, never on screen nor in a log.
    pub(crate) fn handle_backup_password_loaded(
        &mut self,
        result: Result<service_api::RedactedString, String>,
    ) -> Task<Message> {
        match result {
            Ok(password) => {
                self.status_bar
                    .show_confirmation(t!("settings.backup.password_copied").into_owned());
                self.settings.apply_backup_call(Ok(()));
                iced::clipboard::write(password.into_inner()).discard()
            }
            Err(error) => {
                self.status_bar.show_confirmation(
                    t!("settings.backup.call_failed", error = error).into_owned(),
                );
                self.settings.apply_backup_call(Err(error));
                Task::none()
            }
        }
    }
}
