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
