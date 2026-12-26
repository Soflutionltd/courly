//! Settings > Migration: the mailbox migration runs in the Service; these
//! handlers start, import, file, pause, resume and discard it, and read its state
//! back into the Settings panel.

use iced::Task;
use rust_i18n::t;
use service_api::{
    MigrationImportAck, MigrationImportParams, MigrationRestoreParams, MigrationStartParams,
};

use crate::ui::settings::{BackupCall, ImportPick, MigrationCall};
use crate::{Message, ReadyApp};

fn unavailable() -> String {
    t!("main.side_panel.templates.service_unavailable").into_owned()
}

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
            MigrationCall::Pick(pick) => self.pick_import(pick),
            MigrationCall::Import(params) => self.start_import(params),
            MigrationCall::Check { archives, password } => {
                self.backup_call(BackupCall::Check { archives, password })
            }
            call => self.change_migration(call),
        }
    }

    /// Open the picker for `pick`, the backups' one where they are kept.
    fn pick_import(&self, pick: ImportPick) -> Task<Message> {
        let backups = self
            .settings
            .backup
            .config
            .as_ref()
            .map(|config| config.destination.clone());
        Task::perform(
            async move {
                let dialog = rfd::AsyncFileDialog::new();
                let picked = match pick {
                    ImportPick::File => {
                        dialog
                            .add_filter("Mail", &["pst", "ost", "mbox", "mbx", "eml", "emlx"])
                            .pick_file()
                            .await
                    }
                    ImportPick::Folder => dialog.pick_folder().await,
                    ImportPick::Backups => match backups {
                        Some(folder) => dialog.set_directory(folder).pick_folder().await,
                        None => dialog.pick_folder().await,
                    },
                };
                picked.map(|picked| picked.path().to_path_buf())
            },
            move |path| Message::ImportPicked { pick, path },
        )
    }

    pub(crate) fn handle_import_picked(
        &mut self,
        pick: ImportPick,
        path: Option<std::path::PathBuf>,
    ) -> Task<Message> {
        let folder = match (pick, path) {
            (ImportPick::Backups, Some(folder)) => folder,
            (_, path) => {
                return match self.settings.import_picked(path.as_deref()) {
                    Some(event) => self.handle_settings_event(event),
                    None => Task::none(),
                };
            }
        };
        let Some(client) = self.service_client.clone() else {
            self.settings.apply_restore_points(Err(unavailable()));
            return Task::none();
        };
        Task::perform(
            async move {
                client
                    .backup_inspect(folder.to_string_lossy().into_owned())
                    .await
                    .map(|ack| ack.points)
                    .map_err(|error| error.to_string())
            },
            Message::RestorePointsLoaded,
        )
    }

    fn start_import(&self, params: MigrationImportParams) -> Task<Message> {
        let Some(client) = self.service_client.clone() else {
            return Task::done(Message::ImportStarted(Err(unavailable())));
        };
        Task::perform(
            async move {
                client
                    .migration_import(params)
                    .await
                    .map_err(|error| error.to_string())
            },
            Message::ImportStarted,
        )
    }

    pub(crate) fn handle_import_started(
        &mut self,
        result: Result<MigrationImportAck, String>,
    ) -> Task<Message> {
        self.settings.apply_import(result);
        self.load_migrations()
    }

    fn change_migration(&self, call: MigrationCall) -> Task<Message> {
        let Some(client) = self.service_client.clone() else {
            return Task::done(Message::MigrationCallDone(Err(unavailable())));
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
                    // Answered by `migration_call` itself.
                    MigrationCall::Pick(_)
                    | MigrationCall::Import(_)
                    | MigrationCall::Check { .. } => Ok(()),
                }
                .map_err(|error| error.to_string())
            },
            Message::MigrationCallDone,
        )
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
