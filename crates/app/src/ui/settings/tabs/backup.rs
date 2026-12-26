//! Settings > Backup and migration, backup half: the recurring encrypted
//! zip backup of chosen accounts into a folder on this computer.

use iced::Element;
use rust_i18n::t;
use service_api::{BackupKind, BackupRun};

use super::migration::{NoteTone, account_email, button_row, choice_row, note_row, size_label};
use crate::ui::settings::row_widgets::*;
use crate::ui::settings::types::*;
use crate::ui::theme;

fn send(message: BackupMsg) -> SettingsMessage {
    SettingsMessage::Backup(message)
}

fn date_label(seconds: i64) -> String {
    crate::i18n::format_quote_date(seconds.saturating_mul(1000)).unwrap_or_default()
}

fn run_label(run: &BackupRun, accounts: &[ManagedAccount]) -> (String, NoteTone) {
    let account = account_email(accounts, &run.account_id);
    let date = date_label(run.started_at);
    if run.finished_at.is_none() {
        return (
            t!("settings.backup.run_running", account = account).into_owned(),
            NoteTone::Base,
        );
    }
    if let Some(error) = run.error.as_deref() {
        return (
            t!(
                "settings.backup.run_failed",
                account = account,
                date = date,
                detail = error
            )
            .into_owned(),
            NoteTone::Danger,
        );
    }
    let kind = match run.kind {
        BackupKind::Full => t!("settings.backup.kind_full"),
        BackupKind::Incremental => t!("settings.backup.kind_incremental"),
    };
    let label = if run.archive.is_some() {
        t!(
            "settings.backup.run_done",
            account = account,
            date = date,
            kind = kind,
            count = run.messages,
            size = size_label(run.bytes)
        )
    } else {
        t!(
            "settings.backup.run_nothing_new",
            account = account,
            date = date
        )
    };
    (label.into_owned(), NoteTone::Muted)
}

pub(super) fn backup_section(state: &Settings) -> Element<'_, SettingsMessage> {
    let backup = &state.backup;
    let accounts = &state.managed_accounts;
    let config = backup.config.as_ref();
    let enabled = config.is_some_and(|config| config.enabled);

    let mut rows: Vec<RowBuilder<'_>> = vec![toggle_row(
        tr(t!("settings.backup.enabled")),
        t!("settings.backup.enabled_description"),
        enabled,
        |on| send(BackupMsg::SetEnabled(on)),
    )];

    let eligible: Vec<&ManagedAccount> = accounts
        .iter()
        .filter(|account| WHOLE_MAILBOX_PROVIDERS.contains(&account.provider.as_str()))
        .collect();
    if eligible.is_empty() {
        rows.push(note_row(
            t!("settings.backup.no_account").into_owned(),
            NoteTone::Muted,
        ));
    } else {
        rows.push(choice_row(
            tr(t!("settings.backup.accounts")),
            eligible
                .iter()
                .map(|account| {
                    (
                        account.email.clone(),
                        backup.includes(&account.id),
                        send(BackupMsg::ToggleAccount {
                            account_id: account.id.clone(),
                            label: account.email.clone(),
                        }),
                    )
                })
                .collect(),
        ));
    }

    let destination = config.map_or_else(
        || tr(t!("settings.backup.destination_default")),
        |config| config.destination.as_str(),
    );
    rows.push(action_row(
        tr(t!("settings.backup.destination")),
        Some(destination),
        None,
        ActionKind::InApp,
        send(BackupMsg::ChooseDestination),
    ));

    let keep = config.map_or(BACKUP_KEEP_DEFAULT, |config| config.keep_full);
    rows.push(choice_row(
        tr(t!("settings.backup.keep")),
        BACKUP_KEEP_CHOICES
            .iter()
            .map(|months| {
                (
                    t!("settings.backup.keep_months", count = months).into_owned(),
                    keep == *months,
                    send(BackupMsg::SetKeepFull(*months)),
                )
            })
            .collect(),
    ));

    rows.push(action_row(
        tr(t!("settings.backup.copy_password")),
        Some(tr(t!("settings.backup.copy_password_description"))),
        None,
        ActionKind::InApp,
        send(BackupMsg::CopyPassword),
    ));

    let chosen: Vec<&str> = config
        .map(|config| {
            config
                .accounts
                .iter()
                .map(|account| account.account_id.as_str())
                .collect()
        })
        .unwrap_or_default();
    if let Some(status) = backup.status.as_ref() {
        for run in status
            .runs
            .iter()
            .filter(|run| chosen.contains(&run.account_id.as_str()))
        {
            let (label, tone) = run_label(run, accounts);
            rows.push(note_row(label, tone));
        }
    }
    if let Some(error) = backup.error.as_ref() {
        rows.push(note_row(error.clone(), NoteTone::Danger));
    }

    let running = backup.running();
    rows.push(note_row(
        t!("settings.backup.open_hint").into_owned(),
        NoteTone::Muted,
    ));
    rows.push(button_row(
        if running {
            t!("settings.backup.running").into_owned()
        } else {
            t!("settings.backup.run_now").into_owned()
        },
        (!chosen.is_empty() && !running).then(|| send(BackupMsg::RunNow)),
        theme::ButtonClass::Primary,
    ));

    section_with_subtitle(
        tr(t!("settings.backup.title")),
        tr(t!("settings.backup.description")),
        rows,
    )
}
