//! Settings > Migration: the mailbox migration runs in the Service; these
//! handlers start, file, pause, resume and discard it, and read its state
//! back into the Settings panel.

use iced::Task;
use rust_i18n::t;
use service_api::{MigrationRestoreParams, MigrationStartParams};

use crate::ui::settings::MigrationCall;
use crate::{Message, ReadyApp};

impl ReadyApp {
    /// Ask the Service for every migration's state. Silent when the Service
    /// is not up yet: opening the tab again asks again.
    pub(crate) fn load_migrations(&self) -> Task<Message> {
        let Some(client) = self.service_client.clone() else {
            return Task::none();
        };
        Task::perform(
            async move {
                client
                    .migration_status()
                    .await
                    .map(|ack| ack.migrations)
                    .map_err(|error| error.to_string())
            },
            Message::MigrationsLoaded,
        )
    }

    pub(crate) fn migration_call(&mut self, call: MigrationCall) -> Task<Message> {
        match call {
            MigrationCall::PickImportFile {
                account_id,
                folder_id,
            } => {
                return Task::perform(
                    async move {
                        let picked = rfd::AsyncFileDialog::new()
                            .add_filter("Mail archives", &["eml", "emlx", "mbox", "mbx"])
                            .pick_file()
                            .await
                            .map(|h| h.path().to_path_buf());
                        (account_id, folder_id, picked)
                    },
                    |(account_id, folder_id, path)| Message::MailArchivePathPicked {
                        account_id,
                        folder_id,
                        path,
                    },
                );
            }
            MigrationCall::PickImportFolder {
                account_id,
                folder_id,
            } => {
                return Task::perform(
                    async move {
                        let picked = rfd::AsyncFileDialog::new()
                            .pick_folder()
                            .await
                            .map(|h| h.path().to_path_buf());
                        (account_id, folder_id, picked)
                    },
                    |(account_id, folder_id, path)| Message::MailArchivePathPicked {
                        account_id,
                        folder_id,
                        path,
                    },
                );
            }
            _ => {}
        }

        let Some(client) = self.service_client.clone() else {
            return Task::done(Message::MigrationCallDone(Err(t!(
                "main.side_panel.templates.service_unavailable"
            )
            .into_owned())));
        };
        Task::perform(
            async move {
                match call {
                    MigrationCall::Start {
                        source_account_id,
                        target_account_id,
                    } => client
                        .migration_start(MigrationStartParams {
                            source_account_id,
                            target_account_id,
                        })
                        .await
                        .map(|_| ()),
                    MigrationCall::Restore {
                        migration_id,
                        target_account_id,
                    } => client
                        .migration_restore(MigrationRestoreParams {
                            migration_id,
                            target_account_id,
                        })
                        .await
                        .map(|_| ()),
                    MigrationCall::Pause(migration_id) => {
                        client.migration_pause(migration_id).await.map(|_| ())
                    }
                    MigrationCall::Resume(migration_id) => {
                        client.migration_resume(migration_id).await.map(|_| ())
                    }
                    MigrationCall::Discard(migration_id) => {
                        client.migration_discard(migration_id).await.map(|_| ())
                    }
                    MigrationCall::PickImportFile { .. }
                    | MigrationCall::PickImportFolder { .. } => Ok(()),
                }
                .map_err(|error| error.to_string())
            },
            Message::MigrationCallDone,
        )
    }

    pub(crate) fn handle_mail_archive_path_picked(
        &mut self,
        account_id: String,
        folder_id: String,
        path: Option<std::path::PathBuf>,
    ) -> Task<Message> {
        let Some(path) = path else {
            self.settings.migration.import_running = false;
            return Task::none();
        };
        let Some(client) = self.service_client.clone() else {
            self.settings.apply_mail_archive_import(Err(t!(
                "main.side_panel.templates.service_unavailable"
            )
            .into_owned()));
            return Task::none();
        };
        let params = service_api::MailArchiveImportParams {
            source_path: path.to_string_lossy().to_string(),
            account_id,
            folder_id,
        };
        Task::perform(
            async move {
                client
                    .mail_import_archive(params)
                    .await
                    .map_err(|e| e.to_string())
            },
            Message::MailArchiveImportDone,
        )
    }

    pub(crate) fn handle_mail_archive_import_done(
        &mut self,
        result: Result<service_api::MailArchiveImportAck, String>,
    ) -> Task<Message> {
        if let Ok(ref ack) = result
            && ack.imported > 0
        {
            self.status_bar.show_confirmation(
                t!(
                    "settings.migration.import_toast",
                    imported = ack.imported,
                    skipped = ack.skipped_duplicates
                )
                .into_owned(),
            );
        }
        self.settings.apply_mail_archive_import(result);
        Task::none()
    }

    pub(crate) fn handle_migration_call_done(
        &mut self,
        result: Result<(), String>,
    ) -> Task<Message> {
        if let Err(error) = result.as_ref() {
            self.status_bar.show_confirmation(
                t!("settings.migration.call_failed", error = error).into_owned(),
            );
        }
        self.settings.apply_migration_call(result);
        self.load_migrations()
    }
}
