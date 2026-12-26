//! Settings > Backup and migration, migration half: move a whole mailbox
//! from one account to another, through an encrypted backup on this Mac,
//! with each folder counted at the end, import mail files, or restore a
//! backup. The recurring backup's section,
//! drawn first, lives in `backup.rs`.

use iced::widget::{Space, button, column, container, row, text};
use iced::{Alignment, Element, Length};
use rust_i18n::t;
use service_api::{
    BackupCheck, BackupPoint, ImportRefusal, MigrationErrorKind, MigrationFolderSummary,
    MigrationPhase, MigrationSummary, RedactedString,
};

use crate::ui::layout::*;
use crate::ui::settings::row_widgets::*;
use crate::ui::settings::types::*;
use crate::ui::theme;

const GIB: u64 = 1024 * 1024 * 1024;
const MIB: u64 = 1024 * 1024;

/// `bytes` in `unit`, to one decimal.
fn one_decimal(bytes: u64, unit: u64) -> String {
    let tenths = bytes.saturating_mul(10) / unit;
    format!("{}.{}", tenths / 10, tenths % 10)
}

pub(super) fn size_label(bytes: u64) -> String {
    if bytes >= GIB {
        t!("settings.migration.size_gb", size = one_decimal(bytes, GIB)).into_owned()
    } else {
        t!("settings.migration.size_mb", size = one_decimal(bytes, MIB)).into_owned()
    }
}

pub(super) fn account_email(accounts: &[ManagedAccount], account_id: &str) -> String {
    accounts
        .iter()
        .find(|account| account.id == account_id)
        .map_or_else(|| account_id.to_owned(), |account| account.email.clone())
}

fn send(message: MigrationMsg) -> SettingsMessage {
    SettingsMessage::Migration(message)
}

pub(super) fn migration_tab(state: &Settings) -> Element<'_, SettingsMessage> {
    let migration = &state.migration;
    let accounts = &state.managed_accounts;
    let mut col = column![]
        .spacing(SPACE_LG)
        .width(Length::Fill.max(SETTINGS_CONTENT_MAX_WIDTH));

    col = col.push(super::backup::backup_section(state));
    col = col.push(import_section(state));
    col = col.push(section_with_subtitle(
        tr(t!("settings.migration.new")),
        tr(t!("settings.migration.new_description")),
        new_migration_rows(migration, accounts),
    ));
    if let Some(error) = migration.error.as_ref() {
        col = col.push(build_row(note_row(error.clone(), NoteTone::Danger)));
    }
    for summary in &migration.migrations {
        col = col.push(migration_section(summary, migration, accounts));
    }
    col.into()
}

/// Restore points offered at once: the newest ones.
const POINTS_SHOWN: usize = 12;

fn import_section(state: &Settings) -> Element<'_, SettingsMessage> {
    let import = &state.migration.import;
    let accounts = state.import_accounts();
    let ids: Vec<&str> = accounts.iter().map(|account| account.id.as_str()).collect();
    let target = import.target(&ids);
    let mut rows: Vec<RowBuilder<'_>> = Vec::new();
    if accounts.is_empty() {
        rows.push(note_row(
            t!("settings.migration.import_no_accounts").into_owned(),
            NoteTone::Muted,
        ));
    } else {
        rows.push(choice_row(
            tr(t!("settings.migration.import_account")),
            accounts
                .iter()
                .map(|account| {
                    (
                        account.email.clone(),
                        target == Some(account.id.as_str()),
                        send(MigrationMsg::ImportAccountSelected(account.id.clone())),
                    )
                })
                .collect(),
        ));
        rows.push(choice_row(
            tr(t!("settings.migration.import_placement")),
            [
                (t!("settings.migration.import_keep_folders"), false),
                (t!("settings.migration.import_apart"), true),
            ]
            .into_iter()
            .map(|(label, apart)| {
                (
                    label.into_owned(),
                    import.apart == apart,
                    send(MigrationMsg::ImportApart(apart)),
                )
            })
            .collect(),
        ));
        if import.busy {
            rows.push(note_row(
                t!("settings.migration.import_running").into_owned(),
                NoteTone::Muted,
            ));
        } else if target.is_none() {
            rows.push(note_row(
                t!("settings.migration.import_choose_account").into_owned(),
                NoteTone::Muted,
            ));
        } else {
            for (label, description, pick) in [
                (
                    t!("settings.migration.import_pick_file"),
                    t!("settings.migration.import_pick_file_description"),
                    ImportPick::File,
                ),
                (
                    t!("settings.migration.import_pick_folder"),
                    t!("settings.migration.import_pick_folder_description"),
                    ImportPick::Folder,
                ),
                (
                    t!("settings.migration.import_pick_backups"),
                    t!("settings.migration.import_pick_backups_description"),
                    ImportPick::Backups,
                ),
            ] {
                rows.push(action_row(
                    tr(label),
                    Some(tr(description)),
                    None,
                    ActionKind::InApp,
                    send(MigrationMsg::Pick(pick)),
                ));
            }
        }
        if let Some(points) = import.points.as_deref() {
            rows.extend(restore_rows(state, points, target.is_some()));
        }
    }
    if let Some(refused) = import.refused.as_ref() {
        rows.push(note_row(refusal_label(refused), NoteTone::Danger));
    }
    section_with_subtitle(
        tr(t!("settings.migration.import_title")),
        tr(t!("settings.migration.import_description")),
        rows,
    )
}

fn refusal_label(refused: &ImportRefusal) -> String {
    match refused {
        ImportRefusal::WrongPassword => t!("settings.migration.import_wrong_password"),
        ImportRefusal::NoMail => t!("settings.migration.import_empty"),
        ImportRefusal::Unreadable(detail) => {
            t!("settings.migration.import_unreadable", detail = detail)
        }
    }
    .into_owned()
}

/// The restore points found, and what to do with the chosen one.
fn restore_rows<'a>(
    state: &'a Settings,
    points: &'a [BackupPoint],
    has_target: bool,
) -> Vec<RowBuilder<'a>> {
    let import = &state.migration.import;
    if points.is_empty() {
        return vec![note_row(
            t!("settings.migration.restore_none").into_owned(),
            NoteTone::Muted,
        )];
    }
    let mut rows = vec![choice_row(
        tr(t!("settings.migration.restore_points")),
        points
            .iter()
            .take(POINTS_SHOWN)
            .enumerate()
            .map(|(index, point)| {
                (
                    t!(
                        "settings.migration.restore_point",
                        account = point.label,
                        date = point.to,
                        size = size_label(point.bytes)
                    )
                    .into_owned(),
                    import.point == Some(index),
                    send(MigrationMsg::PointSelected(index)),
                )
            })
            .collect(),
    )];
    let Some(point) = import.chosen_point() else {
        return rows;
    };
    if !point.complete {
        rows.push(note_row(
            t!("settings.migration.restore_incomplete").into_owned(),
            NoteTone::Warning,
        ));
    }
    rows.push(note_row(
        t!("settings.migration.restore_note").into_owned(),
        NoteTone::Muted,
    ));
    if import.ask_password {
        rows.push(input_row_secure(
            "restore-password",
            tr(t!("settings.migration.restore_password")),
            tr(t!("settings.migration.restore_password_placeholder")),
            import
                .password
                .as_ref()
                .map(RedactedString::expose)
                .unwrap_or_default(),
            |typed| send(MigrationMsg::PasswordChanged(RedactedString::new(typed))),
            InputField::BackupPassword,
        ));
    }
    let checking = state.backup.checking();
    let check = state
        .backup
        .status
        .as_ref()
        .and_then(|status| status.check.as_ref())
        .filter(|check| check.archives == point.archives);
    if let Some(check) = check {
        let (label, tone) = check_label(check);
        rows.push(note_row(label, tone));
    }
    rows.push(button_row(
        t!("settings.migration.restore_check").into_owned(),
        (!checking).then(|| send(MigrationMsg::CheckPoint)),
        theme::ButtonClass::Secondary,
    ));
    rows.push(button_row(
        t!("settings.migration.restore_start").into_owned(),
        (has_target && !import.busy).then(|| send(MigrationMsg::RestorePoint)),
        theme::ButtonClass::Primary,
    ));
    rows
}

fn check_label(check: &BackupCheck) -> (String, NoteTone) {
    if let Some(refused) = check.refused.as_ref() {
        return (refusal_label(refused), NoteTone::Danger);
    }
    if check.running {
        let label = t!(
            "settings.migration.check_running",
            done = check.done,
            total = check.total
        );
        return (label.into_owned(), NoteTone::Base);
    }
    if check.damaged > 0 {
        let label = t!("settings.migration.check_damaged", count = check.damaged);
        return (label.into_owned(), NoteTone::Danger);
    }
    let label = t!("settings.migration.check_intact", total = check.total);
    (label.into_owned(), NoteTone::Base)
}

fn new_migration_rows<'a>(
    migration: &'a MigrationState,
    accounts: &'a [ManagedAccount],
) -> Vec<RowBuilder<'a>> {
    let source = migration.source.as_deref();
    let mut rows = vec![choice_row(
        tr(t!("settings.migration.from")),
        accounts
            .iter()
            .map(|account| {
                (
                    account.email.clone(),
                    source == Some(account.id.as_str()),
                    send(MigrationMsg::SourceSelected(account.id.clone())),
                )
            })
            .collect(),
    )];

    let target = migration.target.as_deref();
    let mut targets = vec![(
        t!("settings.migration.backup_only").into_owned(),
        target.is_none(),
        send(MigrationMsg::TargetSelected(None)),
    )];
    targets.extend(
        accounts
            .iter()
            .filter(|account| Some(account.id.as_str()) != source)
            .map(|account| {
                (
                    account.email.clone(),
                    target == Some(account.id.as_str()),
                    send(MigrationMsg::TargetSelected(Some(account.id.clone()))),
                )
            }),
    );
    rows.push(choice_row(tr(t!("settings.migration.to")), targets));

    let explanation = if target.is_some() {
        t!("settings.migration.direct_explanation")
    } else {
        t!("settings.migration.backup_explanation")
    };
    rows.push(note_row(explanation.into_owned(), NoteTone::Muted));

    let ready = source.is_some_and(|id| !migration.source_busy(id)) && !migration.busy;
    if source.is_some_and(|id| migration.source_busy(id)) {
        rows.push(note_row(
            t!("settings.migration.source_busy").into_owned(),
            NoteTone::Warning,
        ));
    }
    rows.push(button_row(
        t!("settings.migration.start").into_owned(),
        ready.then(|| send(MigrationMsg::Start)),
        theme::ButtonClass::Primary,
    ));
    rows
}

/// Where an import stands: its messages come straight from the files, and
/// some may have been in the mailbox before.
fn import_label(summary: &MigrationSummary) -> String {
    let messages = summary.messages();
    let known = summary.already_there();
    match summary.phase {
        MigrationPhase::Restored if summary.verified() => t!(
            "settings.migration.phase_imported",
            total = summary.filed(),
            known = known
        ),
        MigrationPhase::Restored => t!("settings.migration.phase_import_short"),
        _ if messages == 0 => t!("settings.migration.phase_import_reading"),
        _ => t!(
            "settings.migration.phase_importing",
            done = summary.filed() + summary.skipped() + known,
            total = messages
        ),
    }
    .into_owned()
}

fn phase_label(summary: &MigrationSummary) -> String {
    if summary.imported_from.is_some() {
        return import_label(summary);
    }
    let messages = summary.messages();
    match summary.phase {
        MigrationPhase::BackingUp if summary.direct => t!(
            "settings.migration.phase_moving",
            done = summary.filed() + summary.skipped(),
            total = messages
        ),
        MigrationPhase::BackingUp => t!(
            "settings.migration.phase_backing_up",
            done = summary.saved(),
            total = messages,
            size = size_label(summary.saved_bytes),
            total_size = size_label(summary.total_bytes)
        ),
        MigrationPhase::BackedUp => t!(
            "settings.migration.phase_backed_up",
            total = summary.saved(),
            size = size_label(summary.saved_bytes)
        ),
        MigrationPhase::Restoring => t!(
            "settings.migration.phase_restoring",
            done = summary.filed() + summary.skipped(),
            total = summary.saved()
        ),
        MigrationPhase::Restored if summary.verified() => {
            t!("settings.migration.phase_verified", total = summary.filed())
        }
        MigrationPhase::Restored => t!("settings.migration.phase_short"),
    }
    .into_owned()
}

fn error_label(summary: &MigrationSummary, accounts: &[ManagedAccount]) -> Option<String> {
    let kind = summary.error_kind?;
    let detail = summary.error.clone().unwrap_or_default();
    let source = account_email(accounts, &summary.source_account_id);
    let target = summary
        .target_account_id
        .as_deref()
        .map(|id| account_email(accounts, id))
        .unwrap_or_default();
    Some(
        match kind {
            MigrationErrorKind::Source => {
                t!(
                    "settings.migration.error_source",
                    account = source,
                    detail = detail
                )
            }
            MigrationErrorKind::Target => {
                t!(
                    "settings.migration.error_target",
                    account = target,
                    detail = detail
                )
            }
            MigrationErrorKind::SourceNeedsAccess => {
                t!("settings.migration.error_needs_access", account = source)
            }
            MigrationErrorKind::TargetNeedsAccess => {
                t!("settings.migration.error_needs_access", account = target)
            }
            MigrationErrorKind::DiskFull => t!(
                "settings.migration.error_disk_full",
                free = size_label(summary.disk_free_bytes.unwrap_or_default())
            ),
            MigrationErrorKind::Retrying => {
                t!("settings.migration.error_retrying", detail = detail)
            }
            MigrationErrorKind::Local => t!("settings.migration.error_local", detail = detail),
            MigrationErrorKind::Files => t!("settings.migration.error_files", detail = detail),
        }
        .into_owned(),
    )
}

fn migration_section<'a>(
    summary: &'a MigrationSummary,
    migration: &'a MigrationState,
    accounts: &'a [ManagedAccount],
) -> Element<'a, SettingsMessage> {
    let source = summary
        .imported_from
        .clone()
        .unwrap_or_else(|| account_email(accounts, &summary.source_account_id));
    let imported = summary.imported_from.is_some();
    let title = match summary.target_account_id.as_deref() {
        Some(target) => t!(
            "settings.migration.title_to",
            source = source,
            target = account_email(accounts, target)
        ),
        None => t!("settings.migration.title_backup", source = source),
    }
    .into_owned();
    let id = summary.migration_id.clone();

    let mut rows: Vec<RowBuilder<'a>> = vec![note_row(phase_label(summary), NoteTone::Base)];
    if let Some(error) = error_label(summary, accounts) {
        let tone = if summary.error_kind == Some(MigrationErrorKind::Retrying) {
            NoteTone::Warning
        } else {
            NoteTone::Danger
        };
        rows.push(note_row(error, tone));
    }
    let needs_access = match summary.error_kind {
        Some(MigrationErrorKind::SourceNeedsAccess) => Some(summary.source_account_id.clone()),
        Some(MigrationErrorKind::TargetNeedsAccess) => summary.target_account_id.clone(),
        _ => None,
    };
    if let Some(account_id) = needs_access {
        rows.push(action_row(
            tr(t!("settings.accounts.mailbox_access")),
            Some(tr(t!("settings.migration.grant_access_description"))),
            None,
            ActionKind::InApp,
            SettingsMessage::AuthorizeMailboxMoves(account_id),
        ));
    }

    for folder in &summary.folders {
        rows.push(folder_row(folder, summary.phase));
    }

    let unfinished = matches!(
        summary.phase,
        MigrationPhase::BackingUp | MigrationPhase::Restoring
    );
    if unfinished && summary.running {
        rows.push(action_row(
            tr(t!("settings.migration.pause")),
            None,
            None,
            ActionKind::InApp,
            send(MigrationMsg::Pause(id.clone())),
        ));
    } else if unfinished {
        rows.push(action_row(
            tr(t!("settings.migration.resume")),
            None,
            None,
            ActionKind::InApp,
            send(MigrationMsg::Resume(id.clone())),
        ));
    }

    if summary.phase == MigrationPhase::BackedUp {
        rows.push(note_row(
            t!("settings.migration.switch_now").into_owned(),
            NoteTone::Muted,
        ));
        let chosen = migration.restore_target.as_deref();
        rows.push(choice_row(
            tr(t!("settings.migration.restore_into")),
            accounts
                .iter()
                .filter(|account| account.id != summary.source_account_id)
                .map(|account| {
                    (
                        account.email.clone(),
                        chosen == Some(account.id.as_str()),
                        send(MigrationMsg::RestoreTargetSelected(account.id.clone())),
                    )
                })
                .collect(),
        ));
        let ready =
            chosen.is_some_and(|target| target != summary.source_account_id) && !migration.busy;
        rows.push(button_row(
            t!("settings.migration.restore").into_owned(),
            ready.then(|| send(MigrationMsg::Restore(id.clone()))),
            theme::ButtonClass::Primary,
        ));
    }

    if !summary.running {
        let armed = migration.discard_armed.as_deref() == Some(id.as_str());
        let label = match (armed, summary.verified()) {
            (true, _) if imported => t!("settings.migration.discard_import_confirm"),
            (true, _) => t!("settings.migration.discard_confirm"),
            (false, _) if imported => t!("settings.migration.discard_import"),
            (false, true) => t!("settings.migration.discard_done"),
            (false, false) => t!("settings.migration.discard"),
        };
        let description = if summary.verified() {
            None
        } else if imported {
            Some(tr(t!("settings.migration.discard_import_description")))
        } else {
            Some(tr(t!("settings.migration.discard_description")))
        };
        rows.push(action_row(
            tr(label),
            description,
            None,
            ActionKind::Danger,
            send(MigrationMsg::Discard(id)),
        ));
    }

    section_dynamic_with_subtitle(
        title,
        t!(
            "settings.migration.started",
            date = crate::i18n::format_quote_date(summary.created_at.saturating_mul(1000))
                .unwrap_or_default()
        )
        .into_owned(),
        rows,
    )
}

fn folder_row<'a>(folder: &MigrationFolderSummary, phase: MigrationPhase) -> RowBuilder<'a> {
    let counts = match phase {
        MigrationPhase::BackingUp | MigrationPhase::BackedUp => t!(
            "settings.migration.folder_saved",
            done = folder.saved,
            total = folder.messages
        ),
        _ if folder.nothing_to_file() => t!("settings.migration.folder_known_all"),
        MigrationPhase::Restoring | MigrationPhase::Restored => match folder.verified() {
            Some(true) => t!("settings.migration.folder_verified", total = folder.filed),
            Some(false) => t!(
                "settings.migration.folder_short",
                filed = folder.filed,
                before = folder.target_count_before.unwrap_or_default(),
                after = folder.target_count_after.unwrap_or_default()
            ),
            None => t!(
                "settings.migration.folder_filed",
                done = folder.filed,
                total = folder.to_file()
            ),
        },
    }
    .into_owned();
    let skipped = (folder.skipped > 0)
        .then(|| t!("settings.migration.folder_skipped", count = folder.skipped).into_owned());
    let known = (folder.already_there > 0 && !folder.nothing_to_file()).then(|| {
        t!(
            "settings.migration.folder_known",
            count = folder.already_there
        )
        .into_owned()
    });
    let short = folder.verified() == Some(false);
    let name = folder.name.clone();
    Box::new(move |_position| {
        let mut details = column![text(counts).size(TEXT_SM).style(if short {
            text::danger
        } else {
            text::secondary
        })];
        if let Some(known) = known {
            details = details.push(text(known).size(TEXT_SM).style(text::secondary));
        }
        if let Some(skipped) = skipped {
            details = details.push(
                text(skipped)
                    .size(TEXT_SM)
                    .style(theme::TextClass::Warning.style()),
            );
        }
        container(
            row![
                container(text(name).size(TEXT_LG).style(text::base)).width(Length::Fill),
                container(details).align_x(Alignment::End),
            ]
            .spacing(SPACE_SM)
            .align_y(Alignment::Center),
        )
        .padding(PAD_SETTINGS_ROW)
        .width(Length::Fill)
        .into()
    })
}

/// How a line of text in a section reads.
#[derive(Clone, Copy)]
pub(super) enum NoteTone {
    Base,
    Muted,
    Warning,
    Danger,
}

/// A line of text that wraps, inside a section.
pub(super) fn note_row<'a>(note: String, tone: NoteTone) -> RowBuilder<'a> {
    Box::new(move |_position| {
        let style: fn(&iced::Theme) -> text::Style = match tone {
            NoteTone::Base => text::base,
            NoteTone::Muted => theme::TextClass::Tertiary.style(),
            NoteTone::Warning => theme::TextClass::Warning.style(),
            NoteTone::Danger => text::danger,
        };
        let size = match tone {
            NoteTone::Base => TEXT_LG,
            NoteTone::Muted | NoteTone::Warning | NoteTone::Danger => TEXT_SM,
        };
        container(text(note).size(size).style(style))
            .padding(PAD_SETTINGS_ROW)
            .width(Length::Fill)
            .into()
    })
}

/// A label over a row of buttons, the chosen one highlighted.
pub(super) fn choice_row<'a>(
    label: &'a str,
    choices: Vec<(String, bool, SettingsMessage)>,
) -> RowBuilder<'a> {
    Box::new(move |_position| {
        let mut buttons = row![].spacing(SPACE_XS).align_y(Alignment::Center);
        for (choice, chosen, message) in choices {
            let style = if chosen {
                theme::ButtonClass::Primary
            } else {
                theme::ButtonClass::Ghost
            };
            buttons = buttons.push(
                button(text(choice).size(TEXT_SM))
                    .style(style.style())
                    .on_press(message)
                    .padding(PAD_ICON_BTN),
            );
        }
        container(column![
            text(label)
                .size(TEXT_SM)
                .style(theme::TextClass::Tertiary.style()),
            Space::new().height(SPACE_XXXS),
            buttons.wrap(),
        ])
        .padding(PAD_SETTINGS_ROW)
        .width(Length::Fill)
        .into()
    })
}

/// A button on the right of its own row; without a message it is shown
/// disabled.
pub(super) fn button_row<'a>(
    label: String,
    on_press: Option<SettingsMessage>,
    class: theme::ButtonClass,
) -> RowBuilder<'a> {
    Box::new(move |_position| {
        container(
            button(container(text(label).size(TEXT_LG)).center_x(Length::Fill))
                .on_press_maybe(on_press)
                .padding(PAD_BUTTON)
                .style(class.style())
                .width(Length::Fixed(EDITOR_BUTTON_WIDTH)),
        )
        .width(Length::Fill)
        .align_x(Alignment::End)
        .padding(PAD_SETTINGS_ROW)
        .into()
    })
}
