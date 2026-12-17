//! Scope pill at the left of the title-bar search field: the active
//! folder, one added mailbox, or every mailbox. Every mailbox is the
//! default, opening a folder leaves the chosen scope alone, and a
//! narrowed scope reverts to every mailbox after five minutes without
//! search activity or on restart.

use std::time::Duration;

use iced::widget::{Space, button, column, container, row, rule, text};
use iced::{Alignment, Element, Length};
use rust_i18n::t;
use serde::{Deserialize, Serialize};

/// How long a manually narrowed search scope stays active without search
/// activity before reverting to every mailbox.
pub const RESET_AFTER_INACTIVITY: Duration = Duration::from_secs(5 * 60);

/// How often the inactivity deadline is checked while a narrowed scope is set.
pub const RESET_POLL_INTERVAL: Duration = Duration::from_secs(10);

use crate::db::Account;
use crate::icon;
use crate::message::Message;
use crate::ui::anchored_overlay::anchored_overlay;
use crate::ui::layout::{
    ICON_MD, ICON_SM, ICON_XS, PAD_DROPDOWN, PAD_ICON_BTN, PAD_NAV_ITEM, PAD_SEARCH_SCOPE_PILL,
    SEARCH_SCOPE_MENU_WIDTH, SPACE_XS, SPACE_XXS, SPACE_XXXS, TEXT_MD, TEXT_SM,
};
use crate::ui::search_suggest::SearchSuggestMessage;
use crate::ui::theme;

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SearchScopeChoice {
    /// The folder selected in the sidebar, in the account it is shown for.
    ActiveFolder,
    /// Every folder of one added account.
    Mailbox { account_id: String },
    /// Every folder of every account.
    #[default]
    AllMailboxes,
}

impl SearchScopeChoice {
    pub fn parse(json: Option<&str>) -> Self {
        let Some(json) = json else {
            return Self::default();
        };
        serde_json::from_str(json).unwrap_or_else(|e| {
            log::warn!("search_scope unreadable, searching every mailbox: {e}");
            Self::default()
        })
    }

    pub fn to_json(&self) -> String {
        serde_json::json!(self).to_string()
    }

    /// The choice in effect: a mailbox that is no longer set up widens to
    /// every mailbox.
    pub fn effective(&self, accounts: &[Account]) -> Self {
        match self {
            Self::Mailbox { account_id }
                if !accounts.iter().any(|account| account.id == *account_id) =>
            {
                Self::AllMailboxes
            }
            other => other.clone(),
        }
    }
}

#[derive(Debug, Default)]
pub struct SearchScopeState {
    /// Active scope choice; defaults to every mailbox and reverts to it
    /// after `RESET_AFTER_INACTIVITY` without search activity or on restart.
    pub choice: SearchScopeChoice,
    /// When a narrowed choice expires back to every mailbox.
    pub reset_deadline: Option<iced::time::Instant>,
    pub menu_open: bool,
    before_filter: Option<(SearchScopeChoice, Option<iced::time::Instant>)>,
}

impl SearchScopeState {
    /// The scope the search covers.
    pub fn in_effect(&self, accounts: &[Account]) -> SearchScopeChoice {
        self.choice.effective(accounts)
    }

    pub(crate) fn filter_inbox(&mut self, now: iced::time::Instant) {
        let saved = self
            .before_filter
            .take()
            .unwrap_or_else(|| (self.choice.clone(), self.reset_deadline));
        self.set_choice(SearchScopeChoice::ActiveFolder, now);
        self.before_filter = Some(saved);
    }

    pub(crate) fn finish_filter(&mut self, now: iced::time::Instant) {
        if let Some((choice, deadline)) = self.before_filter.take() {
            self.choice = choice;
            self.reset_deadline = deadline;
            self.reset_if_expired(now);
        }
    }

    /// Update the scope and arm or clear the inactivity reset deadline.
    pub fn set_choice(&mut self, choice: SearchScopeChoice, now: iced::time::Instant) {
        self.before_filter = None;
        self.choice = choice;
        self.reset_deadline = if self.choice == SearchScopeChoice::AllMailboxes {
            None
        } else {
            Some(now + RESET_AFTER_INACTIVITY)
        };
    }

    /// Postpone the inactivity reset while the user is actively searching.
    pub fn touch_activity(&mut self, now: iced::time::Instant) {
        if self.choice != SearchScopeChoice::AllMailboxes {
            self.reset_deadline = Some(now + RESET_AFTER_INACTIVITY);
        }
    }

    /// Revert to every mailbox immediately.
    pub fn reset(&mut self) {
        self.before_filter = None;
        self.choice = SearchScopeChoice::AllMailboxes;
        self.reset_deadline = None;
    }

    /// Revert to every mailbox if the inactivity deadline has passed.
    pub fn reset_if_expired(&mut self, now: iced::time::Instant) -> bool {
        if self.reset_deadline.is_some_and(|deadline| now >= deadline) {
            self.reset();
            true
        } else {
            false
        }
    }
}

#[derive(Debug, Clone)]
pub enum SearchScopeMessage {
    ToggleMenu,
    CloseMenu,
    Select(SearchScopeChoice),
    CheckInactivityTimeout,
}

pub fn mailbox_label(account: &Account) -> &str {
    account
        .account_name
        .as_deref()
        .or(account.display_name.as_deref())
        .filter(|name| !name.trim().is_empty())
        .unwrap_or(&account.email)
}

fn choice_label(choice: &SearchScopeChoice, accounts: &[Account]) -> String {
    match choice {
        SearchScopeChoice::ActiveFolder => t!("main.search.scope_active_folder").into_owned(),
        SearchScopeChoice::Mailbox { account_id } => accounts
            .iter()
            .find(|account| account.id == *account_id)
            .map_or_else(
                || t!("main.search.scope_all_mailboxes").into_owned(),
                |account| mailbox_label(account).to_owned(),
            ),
        SearchScopeChoice::AllMailboxes => t!("main.search.scope_all_mailboxes").into_owned(),
    }
}

/// The search box: scope pill showing `current`, the picked sender if any,
/// `input`, then a cross that empties the search when there is one.
pub fn search_field<'a>(
    state: &SearchScopeState,
    current: &SearchScopeChoice,
    accounts: &'a [Account],
    sender: Option<&'a str>,
    input: Element<'a, Message>,
    clearable: bool,
) -> Element<'a, Message> {
    let pill = scope_button(state, current, accounts, false);
    field(pill, sender, input, clearable)
}
pub(crate) fn scope_button<'a>(
    state: &SearchScopeState,
    current: &SearchScopeChoice,
    accounts: &'a [Account],
    azur: bool,
) -> Element<'a, Message> {
    let pill = button(
        row![
            text(
                if azur && matches!(current, SearchScopeChoice::AllMailboxes) {
                    t!("main.sidebar.all_accounts").into_owned()
                } else {
                    choice_label(current, accounts)
                }
            )
            .size(if azur { TEXT_MD } else { TEXT_SM })
            .wrapping(text::Wrapping::None)
            .ellipsis(text::Ellipsis::End),
            icon::chevron_down().size(ICON_SM),
        ]
        .spacing(SPACE_XXS)
        .align_y(Alignment::Center),
    )
    .on_press(Message::SearchScope(SearchScopeMessage::ToggleMenu))
    .padding(if azur {
        crate::ui::layout::PAD_CHIP
    } else {
        PAD_SEARCH_SCOPE_PILL
    })
    .style(|theme, status| {
        if theme::azur::active(theme) {
            let mut style = theme::ButtonClass::Nav { active: true }.style()(theme, status);
            style.border.radius = crate::ui::layout::RADIUS_MD.into();
            style.background = Some(theme::azur::HOVER.into());
            style.text_color = theme::azur::INK;
            style
        } else {
            theme::ButtonClass::Primary.style()(theme, status)
        }
    });

    let pill: Element<'a, Message> = if state.menu_open {
        anchored_overlay(pill)
            .popup(menu(current, accounts))
            .popup_width(SEARCH_SCOPE_MENU_WIDTH)
            .on_dismiss(Message::SearchScope(SearchScopeMessage::CloseMenu))
            .into()
    } else {
        pill.into()
    };

    pill
}
pub(crate) fn field<'a>(
    pill: Element<'a, Message>,
    sender: Option<&'a str>,
    input: Element<'a, Message>,
    clearable: bool,
) -> Element<'a, Message> {
    // The slot is always present so the field keeps its place in the
    // widget tree, and with it the keyboard focus.
    let sender: Element<'a, Message> = match sender {
        Some(email) => container(sender_chip(email))
            .padding(iced::Padding::from([0.0, SPACE_XXS]))
            .into(),
        None => Space::new().width(SPACE_XXS).into(),
    };

    // Kept in the tree when empty, like the sender slot, so the field keeps
    // its focus as the cross comes and goes.
    let clear: Element<'a, Message> = if clearable {
        button(
            container(icon::x().size(ICON_SM).style(text::secondary))
                .align_x(Alignment::Center)
                .align_y(Alignment::Center),
        )
        .on_press(Message::SearchClear)
        .padding(PAD_ICON_BTN)
        .style(theme::ButtonClass::BareIcon.style())
        .into()
    } else {
        Space::new().width(0).into()
    };

    container(
        row![
            pill,
            sender,
            container(icon::search().size(ICON_SM).style(text::secondary))
                .padding(iced::Padding::ZERO.left(crate::ui::layout::SPACE_XS)),
            container(input).width(Length::Fill),
            clear
        ]
        .align_y(Alignment::Center),
    )
    .padding(iced::Padding::from([0.0, SPACE_XXS]))
    .align_y(Alignment::Center)
    .style(theme::ContainerClass::TitleSearchField.style())
    .into()
}

/// The picked address, in one pill: pressing the address writes to that
/// person, and the small cross at the end of the pill takes it out of the
/// search.
fn sender_chip<'a>(email: &'a str) -> Element<'a, Message> {
    let write = button(text(email).size(TEXT_SM))
        .on_press(Message::SearchSuggest(
            SearchSuggestMessage::ComposeToSender,
        ))
        .padding(0)
        .style(theme::ButtonClass::BareTransparent.style());
    let remove = button(icon::x().size(ICON_XS))
        .on_press(Message::SearchSuggest(SearchSuggestMessage::ClearSender))
        .padding(0)
        .style(theme::ButtonClass::BareTransparent.style());
    container(
        row![write, remove]
            .spacing(SPACE_XXS)
            .align_y(Alignment::Center),
    )
    .padding(PAD_SEARCH_SCOPE_PILL)
    .style(theme::ContainerClass::SearchChip.style())
    .into()
}

/// The mailboxes, then below a rule the two choices that stay put however
/// many mailboxes there are.
fn menu<'a>(current: &SearchScopeChoice, accounts: &'a [Account]) -> Element<'a, Message> {
    let mut entries: Vec<Element<'a, Message>> = accounts
        .iter()
        .filter(|account| !account.is_deleting)
        .map(|account| {
            entry(
                mailbox_label(account).to_owned(),
                SearchScopeChoice::Mailbox {
                    account_id: account.id.clone(),
                },
                current,
            )
        })
        .collect();
    if !entries.is_empty() {
        entries.push(
            container(rule::horizontal(1).style(theme::RuleClass::Subtle.style()))
                .padding(iced::Padding::from([SPACE_XXS, 0.0]))
                .into(),
        );
    }
    entries.push(entry(
        t!("main.search.scope_active_folder").into_owned(),
        SearchScopeChoice::ActiveFolder,
        current,
    ));
    entries.push(entry(
        t!("main.search.scope_all_mailboxes").into_owned(),
        SearchScopeChoice::AllMailboxes,
        current,
    ));
    container(column(entries).spacing(SPACE_XXXS))
        .padding(PAD_DROPDOWN)
        .style(theme::ContainerClass::SelectMenu.style())
        .into()
}

fn entry<'a>(
    label: String,
    choice: SearchScopeChoice,
    current: &SearchScopeChoice,
) -> Element<'a, Message> {
    let selected = choice == *current;
    let mark: Element<'a, Message> = if selected {
        icon::check().size(ICON_MD).into()
    } else {
        Space::new().width(ICON_MD).into()
    };
    button(
        row![mark, text(label).size(TEXT_MD)]
            .spacing(SPACE_XS)
            .align_y(Alignment::Center),
    )
    .on_press(Message::SearchScope(SearchScopeMessage::Select(choice)))
    .padding(PAD_NAV_ITEM)
    .width(Length::Fill)
    .style(theme::ButtonClass::Dropdown { selected }.style())
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn account(id: &str) -> Account {
        Account {
            id: id.to_owned(),
            email: format!("{id}@example.com"),
            display_name: None,
            provider: "imap".to_owned(),
            account_name: None,
            account_color: None,
            last_sync_at: None,
            token_expires_at: None,
            is_active: true,
            sort_order: 0,
            is_deleting: false,
        }
    }

    #[test]
    fn quick_filters_restore_scope_unless_explicitly_changed() {
        let now = iced::time::Instant::now();
        let mut scope = SearchScopeState::default();
        scope.filter_inbox(now);
        scope.filter_inbox(now);
        assert_eq!(scope.choice, SearchScopeChoice::ActiveFolder);
        scope.finish_filter(now);
        assert_eq!(scope.choice, SearchScopeChoice::AllMailboxes);
        scope.filter_inbox(now);
        scope.set_choice(SearchScopeChoice::ActiveFolder, now);
        scope.finish_filter(now);
        assert_eq!(scope.choice, SearchScopeChoice::ActiveFolder);
    }

    #[test]
    fn every_mailbox_is_the_default() {
        assert_eq!(
            SearchScopeChoice::parse(None),
            SearchScopeChoice::AllMailboxes
        );
        assert_eq!(
            SearchScopeChoice::parse(Some("not json")),
            SearchScopeChoice::AllMailboxes
        );
    }

    #[test]
    fn every_choice_survives_a_restart() {
        for choice in [
            SearchScopeChoice::ActiveFolder,
            SearchScopeChoice::Mailbox {
                account_id: "acc1".to_owned(),
            },
            SearchScopeChoice::AllMailboxes,
        ] {
            assert_eq!(SearchScopeChoice::parse(Some(&choice.to_json())), choice);
        }
    }

    #[test]
    fn default_scope_stays_all_mailboxes_until_changed_manually() {
        let accounts = [account("acc1")];
        let now = iced::time::Instant::now();
        let mut state = SearchScopeState::default();
        assert_eq!(state.in_effect(&accounts), SearchScopeChoice::AllMailboxes);
        assert!(state.reset_deadline.is_none());

        state.set_choice(SearchScopeChoice::ActiveFolder, now);
        assert_eq!(state.in_effect(&accounts), SearchScopeChoice::ActiveFolder);
        assert_eq!(state.reset_deadline, Some(now + RESET_AFTER_INACTIVITY));

        state.set_choice(SearchScopeChoice::AllMailboxes, now);
        assert!(state.reset_deadline.is_none());
    }

    #[test]
    fn narrowed_scope_resets_after_inactivity_and_extends_on_activity() {
        let start = iced::time::Instant::now();
        let mut state = SearchScopeState::default();
        state.set_choice(SearchScopeChoice::ActiveFolder, start);

        let before_expiry = start + RESET_AFTER_INACTIVITY - Duration::from_secs(1);
        assert!(!state.reset_if_expired(before_expiry));
        assert_eq!(state.choice, SearchScopeChoice::ActiveFolder);

        // Activity pushes the deadline out by another full inactivity window.
        let activity_at = start + Duration::from_secs(120);
        state.touch_activity(activity_at);
        assert!(!state.reset_if_expired(start + RESET_AFTER_INACTIVITY));
        assert_eq!(state.choice, SearchScopeChoice::ActiveFolder);

        let after_extended_expiry = activity_at + RESET_AFTER_INACTIVITY;
        assert!(state.reset_if_expired(after_extended_expiry));
        assert_eq!(state.choice, SearchScopeChoice::AllMailboxes);
        assert!(state.reset_deadline.is_none());
    }

    #[test]
    fn a_removed_mailbox_widens_to_every_mailbox() {
        let choice = SearchScopeChoice::Mailbox {
            account_id: "gone".to_owned(),
        };
        assert_eq!(
            choice.effective(&[account("acc1")]),
            SearchScopeChoice::AllMailboxes
        );
        let kept = SearchScopeChoice::Mailbox {
            account_id: "acc1".to_owned(),
        };
        assert_eq!(kept.effective(&[account("acc1")]), kept);
    }
}
