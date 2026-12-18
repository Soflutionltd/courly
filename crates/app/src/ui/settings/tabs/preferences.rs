use super::{behavior, general};
use crate::ui::calendar::{CalendarMessage, CalendarView};
use crate::ui::layout::*;
use crate::ui::search_scope::SearchScopeChoice;
use crate::ui::settings::{row_widgets::*, types::*};
use iced::{Element, Length, widget::column};
use rust_i18n::t;

pub(super) fn panel(state: &Settings) -> Element<'_, SettingsMessage> {
    let tab = state.active_tab;
    let title = tab.label();
    let mut panel = column![]
        .spacing(SPACE_LG)
        .width(Length::Fill.max(SETTINGS_CONTENT_MAX_WIDTH));
    match tab {
        Tab::Profiles | Tab::Vacation => {
            let profiles = tab == Tab::Profiles;
            let mut rows = Vec::new();
            let mut providers = std::collections::BTreeSet::new();
            for account in &state.managed_accounts {
                if profiles {
                    rows.push(action_row(
                        account
                            .account_name
                            .as_deref()
                            .or(account.display_name.as_deref())
                            .unwrap_or(&account.email),
                        Some(&account.email),
                        None,
                        ActionKind::InApp,
                        SettingsMessage::AccountCardClicked(account.id.clone()),
                    ));
                } else if matches!(account.provider.as_str(), "graph" | "gmail_api") {
                    if !providers.insert(account.provider.as_str()) {
                        continue;
                    }
                    rows.push(action_row(
                        if account.provider == "graph" {
                            "Microsoft 365"
                        } else {
                            "Gmail"
                        },
                        None,
                        None,
                        ActionKind::Url,
                        SettingsMessage::VacationPortal(account.provider.clone()),
                    ));
                } else {
                    rows.push(static_row(
                        iced::widget::text(format!(
                            "{}  {}",
                            account.email,
                            t!("settings.prefs.other")
                        ))
                        .size(TEXT_MD),
                    ));
                }
            }
            if rows.is_empty() {
                rows.push(static_row(
                    iced::widget::text(t!("settings.signatures.no_accounts")).size(TEXT_MD),
                ));
            }
            let description = if profiles {
                tr(t!("settings.prefs.identity"))
            } else {
                tr(t!("settings.prefs.vacation"))
            };
            panel = panel.push(section_with_subtitle(title, description, rows));
        }
        Tab::Storage => {
            panel = panel
                .push(behavior::cloud_links_section(state))
                .push(super::backup::backup_section(state));
        }
        Tab::System => {
            panel = panel.push(general::appearance_section(state)).push(section(
                title,
                vec![toggle_row(
                    tr(t!("settings.general.show_status_bar")),
                    t!("settings.general.show_status_bar_description"),
                    state.sync_status_bar,
                    SettingsMessage::ToggleSyncStatusBar,
                )],
            ));
        }
        Tab::Spelling => {
            panel = panel
                .push(behavior::proofreading_section(state))
                .push(section(
                    title,
                    vec![toggle_row(
                        tr(t!("settings.behavior.auto_capitalize")),
                        t!("settings.behavior.auto_capitalize_description"),
                        state.auto_capitalize,
                        SettingsMessage::ToggleAutoCapitalize,
                    )],
                ));
        }
        Tab::Search => {
            let mut rows = vec![];
            let mut choice = |label, scope| {
                let icon = (state.preferred_scope == scope).then(crate::icon::check);
                rows.push(action_row(
                    label,
                    None,
                    icon,
                    ActionKind::InApp,
                    SettingsMessage::SearchIn(scope),
                ));
            };
            choice(
                tr(t!("settings.prefs.all")),
                SearchScopeChoice::AllMailboxes,
            );
            choice(
                tr(t!("settings.prefs.current")),
                SearchScopeChoice::ActiveFolder,
            );
            for account in &state.managed_accounts {
                choice(
                    &account.email,
                    SearchScopeChoice::Mailbox {
                        account_id: account.id.clone(),
                    },
                );
            }
            panel = panel
                .push(section(tr(t!("settings.prefs.scope")), rows))
                .push(section(
                    title,
                    vec![toggle_row(
                        tr(t!("settings.general.search_history")),
                        t!("settings.general.search_history_description"),
                        state.search_history,
                        SettingsMessage::ToggleSearchHistory,
                    )],
                ));
        }
        Tab::Calendar | Tab::Work | Tab::Day | Tab::Events => {
            let mut rows = vec![];
            let mut action = |label, msg| {
                rows.push(action_row(
                    label,
                    None,
                    None,
                    ActionKind::InApp,
                    SettingsMessage::CalendarShortcut(Box::new(msg)),
                ));
            };
            if tab == Tab::Events {
                action(
                    tr(t!("settings.prefs.newEvent")),
                    CalendarMessage::OpenEventEditor(None),
                );
            }
            if tab == Tab::Day {
                action(tr(t!("settings.prefs.today")), CalendarMessage::Today);
            }
            for (name, view) in [
                (tr(t!("calendar.view.day")), CalendarView::Day),
                (tr(t!("settings.prefs.workweek")), CalendarView::WorkWeek),
                (tr(t!("settings.prefs.week")), CalendarView::Week),
                (tr(t!("calendar.view.month")), CalendarView::Month),
            ] {
                if tab == Tab::Calendar
                    || tab == Tab::Work
                        && matches!(view, CalendarView::Week | CalendarView::WorkWeek)
                    || tab == Tab::Day && view == CalendarView::Day
                {
                    action(name, CalendarMessage::SetView(view));
                }
            }
            panel = panel.push(section(title, rows));
        }
        _ => unreachable!("Only preference panels are routed here"),
    }
    panel.into()
}
