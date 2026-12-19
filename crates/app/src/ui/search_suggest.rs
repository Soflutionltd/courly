//! Suggestions under the title-bar search field while typing: matching
//! people, then a row that saves the search. The list itself already shows
//! the messages live. Search operators (`from:`, `in:`…) list their values
//! instead. Clicked while empty, the field offers the recent searches.

use iced::widget::{Space, button, column, container, mouse_area, row, text, tooltip};
use iced::{Alignment, Element, Length};
use rust_i18n::t;

use crate::icon;
use crate::message::Message;
use crate::ui::layout::*;
use crate::ui::thread_list::{TypeaheadDirection, TypeaheadItem, TypeaheadState};
use crate::ui::{theme, widgets};

/// People shown in the menu.
pub const MAX_CONTACTS: usize = 8;

#[derive(Debug, Clone)]
pub enum SearchSuggestMessage {
    /// The typing pause: look up people for the query.
    Refresh,
    Loaded {
        generation: rtsk::generation::GenerationToken<rtsk::generation::Typeahead>,
        query: String,
        contacts: Vec<TypeaheadItem>,
    },
    Navigate(TypeaheadDirection),
    /// Enter in the search field: the highlighted row, or every result.
    Activate,
    PickContact(usize),
    /// A right click on a person: ask before taking them out of the
    /// suggestions.
    AskHide(usize),
    /// The answer to that question: stop suggesting the address.
    ConfirmHide(usize),
    CancelHide,
    ShowAll,
    Close,
    /// The cross on the sender pill.
    ClearSender,
    /// The star on the card of the person whose mail is shown.
    ToggleFavorite,
    /// The envelope on that card: a new message to the person.
    ComposeToSender,
    /// A press in the search field: with nothing typed, the recent
    /// searches open under it.
    FieldPressed,
    /// A recent search clicked: run it again.
    PickRecent(usize),
    /// The cross of a recent search: take it out of the history.
    ForgetRecent(usize),
    /// Clear all: empty the history.
    ClearHistory,
}

/// One line of the menu, in display order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SuggestRow {
    Contact(usize),
    ShowAll,
    Recent(usize),
}

#[derive(Debug, Default)]
pub struct SearchSuggest {
    pub open: bool,
    /// The query the people were found for.
    query: String,
    contacts: Vec<TypeaheadItem>,
    /// The recent searches, shown instead of people while nothing is typed.
    recent: Vec<String>,
    /// Highlighted row; none until an arrow key moves into the menu, so
    /// Enter alone searches for what was typed.
    selected: Option<usize>,
    /// The person whose row asks whether to stop suggesting them.
    asking_hide: Option<usize>,
}

impl SearchSuggest {
    /// Show the people found, unless the query changed since it was asked.
    /// With nobody to show the menu stays closed so the live list is not
    /// covered.
    pub fn load(&mut self, query: String, current: &str, contacts: Vec<TypeaheadItem>) {
        if query != current.trim() {
            return;
        }
        let mut seen = std::collections::HashSet::new();
        self.contacts = contacts
            .into_iter()
            .filter(|contact| seen.insert(contact.insert_value.to_lowercase()))
            .take(MAX_CONTACTS)
            .collect();
        self.query = query;
        self.recent.clear();
        self.selected = None;
        self.asking_hide = None;
        self.open = !self.contacts.is_empty();
    }

    /// Show the recent searches. With none the menu stays closed.
    pub fn show_recent(&mut self, entries: &[String]) {
        self.contacts.clear();
        self.query.clear();
        self.recent = entries.to_vec();
        self.selected = None;
        self.asking_hide = None;
        self.open = !self.recent.is_empty();
    }

    /// Whether the menu shows the recent searches.
    pub fn shows_recent(&self) -> bool {
        self.open && !self.recent.is_empty()
    }

    pub fn recent(&self, index: usize) -> Option<&str> {
        self.recent.get(index).map(String::as_str)
    }

    pub fn close(&mut self) {
        self.open = false;
        self.selected = None;
        self.asking_hide = None;
    }

    /// Turn the row of this person into the question, or back when `None`.
    pub fn ask_hide(&mut self, index: Option<usize>) {
        self.asking_hide = index.filter(|index| *index < self.contacts.len());
    }

    /// Take the person out of the menu and return their address.
    pub fn remove_contact(&mut self, index: usize) -> Option<String> {
        self.asking_hide = None;
        self.selected = None;
        if index >= self.contacts.len() {
            return None;
        }
        Some(self.contacts.remove(index).insert_value)
    }

    pub fn rows(&self) -> Vec<SuggestRow> {
        if !self.recent.is_empty() {
            return (0..self.recent.len()).map(SuggestRow::Recent).collect();
        }
        (0..self.contacts.len())
            .map(SuggestRow::Contact)
            .chain(std::iter::once(SuggestRow::ShowAll))
            .collect()
    }

    pub fn navigate(&mut self, direction: TypeaheadDirection) {
        let last = self.rows().len().saturating_sub(1);
        self.selected = match (direction, self.selected) {
            (TypeaheadDirection::Down, None) => Some(0),
            (TypeaheadDirection::Down, Some(i)) => Some((i + 1).min(last)),
            (TypeaheadDirection::Up, Some(0) | None) => None,
            (TypeaheadDirection::Up, Some(i)) => Some(i - 1),
        };
    }

    pub fn selected_row(&self) -> Option<SuggestRow> {
        self.rows().get(self.selected?).copied()
    }

    pub fn contact(&self, index: usize) -> Option<&TypeaheadItem> {
        self.contacts.get(index)
    }
}

/// The menu, or `None` when nothing should show.
pub fn view<'a>(
    suggest: &'a SearchSuggest,
    operators: &'a TypeaheadState,
) -> Option<Element<'a, Message>> {
    if operators.visible && !operators.items.is_empty() {
        return Some(operator_menu(operators));
    }
    if !suggest.open {
        return None;
    }

    let selected = suggest.selected_row();
    if !suggest.recent.is_empty() {
        return Some(recent_menu(suggest, selected));
    }
    let mut list = column![].spacing(SPACE_XXXS);
    if !suggest.contacts.is_empty() {
        list = list.push(section_title(t!("main.search.suggest.people")));
        for (i, contact) in suggest.contacts.iter().enumerate() {
            list = list.push(if suggest.asking_hide == Some(i) {
                hide_question_row(contact, i)
            } else {
                contact_row(contact, i, selected == Some(SuggestRow::Contact(i)))
            });
        }
    }
    list = list.push(widgets::divider());
    list = list.push(show_all_row(
        &suggest.query,
        selected == Some(SuggestRow::ShowAll),
    ));

    Some(
        container(list)
            .padding(PAD_DROPDOWN)
            .width(Length::Fill)
            .style(theme::ContainerClass::SelectMenu.style())
            .into(),
    )
}

fn section_title<'a>(label: impl Into<String>) -> Element<'a, Message> {
    container(
        text(label.into())
            .size(TEXT_SM)
            .style(theme::TextClass::Tertiary.style()),
    )
    .padding(ROW_MENU_ITEM_PADDING)
    .into()
}

fn suggestion_button<'a>(
    content: impl Into<Element<'a, Message>>,
    message: SearchSuggestMessage,
    selected: bool,
) -> Element<'a, Message> {
    button(content)
        .on_press(Message::SearchSuggest(message))
        .padding(ROW_MENU_ITEM_PADDING)
        .width(Length::Fill)
        .style(theme::ButtonClass::Dropdown { selected }.style())
        .into()
}

fn contact_row(contact: &TypeaheadItem, index: usize, selected: bool) -> Element<'_, Message> {
    let mut line = row![
        widgets::sender_avatar(
            &contact.label,
            Some(&contact.insert_value),
            AVATAR_DROPDOWN_TRIGGER,
        ),
        text(&contact.label)
            .size(TEXT_MD)
            .style(text::base)
            .wrapping(text::Wrapping::None)
            .ellipsis(text::Ellipsis::End),
    ]
    .spacing(SPACE_XS)
    .align_y(Alignment::Center);
    if contact.label != contact.insert_value {
        line = line.push(
            text(&contact.insert_value)
                .size(TEXT_SM)
                .style(theme::TextClass::Tertiary.style())
                .wrapping(text::Wrapping::None)
                .ellipsis(text::Ellipsis::End),
        );
    }
    if let Some(marks) = widgets::contact_origin_marks(contact.origins, ICON_MD) {
        line = line.push(Space::new().width(Length::Fill)).push(marks);
    }
    // A right click asks whether to stop suggesting the person. It takes
    // two deliberate gestures, so a hurried click never loses an address.
    mouse_area(suggestion_button(
        line,
        SearchSuggestMessage::PickContact(index),
        selected,
    ))
    .on_right_press(Message::SearchSuggest(SearchSuggestMessage::AskHide(index)))
    .into()
}

/// The row of a person, turned into the question a right click asks.
fn hide_question_row(contact: &TypeaheadItem, index: usize) -> Element<'_, Message> {
    let answer = |label: String, message: SearchSuggestMessage, class: theme::ButtonClass| {
        button(text(label).size(TEXT_SM))
            .on_press(Message::SearchSuggest(message))
            .padding(PAD_ICON_BTN)
            .style(class.style())
    };
    container(
        row![
            text(t!(
                "main.search.suggest.hide_question",
                address = contact.insert_value.as_str()
            ))
            .size(TEXT_MD)
            .style(text::base)
            .wrapping(text::Wrapping::None)
            .ellipsis(text::Ellipsis::End)
            .width(Length::Fill),
            answer(
                t!("main.search.suggest.hide_cancel").into_owned(),
                SearchSuggestMessage::CancelHide,
                theme::ButtonClass::Ghost,
            ),
            answer(
                t!("main.search.suggest.hide_confirm").into_owned(),
                SearchSuggestMessage::ConfirmHide(index),
                theme::ButtonClass::Primary,
            ),
        ]
        .spacing(SPACE_XS)
        .align_y(Alignment::Center),
    )
    .padding(ROW_MENU_ITEM_PADDING)
    .width(Length::Fill)
    .into()
}

fn show_all_row(query: &str, selected: bool) -> Element<'_, Message> {
    let line = row![
        container(icon::search().size(ICON_MD).style(text::secondary))
            .width(AVATAR_DROPDOWN_TRIGGER)
            .align_x(Alignment::Center),
        text(t!("main.search.suggest.show_all", query = query))
            .size(TEXT_MD)
            .style(text::base)
            .wrapping(text::Wrapping::None)
            .ellipsis(text::Ellipsis::End),
    ]
    .spacing(SPACE_XS)
    .align_y(Alignment::Center);
    suggestion_button(line, SearchSuggestMessage::ShowAll, selected)
}

/// The recent searches: a title with Clear all, then one row each with a
/// cross that forgets it.
fn recent_menu(suggest: &SearchSuggest, selected: Option<SuggestRow>) -> Element<'_, Message> {
    let header = row![
        text(t!("main.search.suggest.recent"))
            .size(TEXT_SM)
            .style(theme::TextClass::Tertiary.style()),
        Space::new().width(Length::Fill),
        button(text(t!("main.search.suggest.clear_history")).size(TEXT_SM))
            .on_press(Message::SearchSuggest(SearchSuggestMessage::ClearHistory))
            .padding(PAD_ICON_BTN)
            .style(theme::ButtonClass::Ghost.style()),
    ]
    .align_y(Alignment::Center);
    let mut list =
        column![container(header).padding([0.0, ROW_MENU_ITEM_PADDING.left]),].spacing(SPACE_XXXS);
    for (i, query) in suggest.recent.iter().enumerate() {
        list = list.push(recent_row(
            query,
            i,
            selected == Some(SuggestRow::Recent(i)),
        ));
    }
    container(list)
        .padding(PAD_DROPDOWN)
        .width(Length::Fill)
        .style(theme::ContainerClass::SelectMenu.style())
        .into()
}

fn recent_row(query: &str, index: usize, selected: bool) -> Element<'_, Message> {
    let forget = tooltip(
        button(
            container(icon::x().size(ICON_SM).style(text::secondary))
                .align_x(Alignment::Center)
                .align_y(Alignment::Center),
        )
        .on_press(Message::SearchSuggest(SearchSuggestMessage::ForgetRecent(
            index,
        )))
        .padding(PAD_ICON_BTN)
        .style(theme::ButtonClass::BareIcon.style()),
        container(
            text(t!("main.search.suggest.forget"))
                .size(TEXT_XS)
                .style(theme::TextClass::OnPrimary.style()),
        )
        .padding(PAD_BADGE)
        .style(theme::ContainerClass::Floating.style()),
        tooltip::Position::Bottom,
    );
    let line = row![
        container(icon::clock().size(ICON_MD).style(text::secondary))
            .width(AVATAR_DROPDOWN_TRIGGER)
            .align_x(Alignment::Center),
        text(query)
            .size(TEXT_MD)
            .style(text::base)
            .wrapping(text::Wrapping::None)
            .ellipsis(text::Ellipsis::End)
            .width(Length::Fill),
        forget,
    ]
    .spacing(SPACE_XS)
    .align_y(Alignment::Center);
    suggestion_button(line, SearchSuggestMessage::PickRecent(index), selected)
}

fn operator_menu(operators: &TypeaheadState) -> Element<'_, Message> {
    let mut list = column![].spacing(SPACE_XXXS);
    for (i, item) in operators.items.iter().enumerate() {
        let mut line = row![
            text(&item.label)
                .size(TEXT_MD)
                .style(text::base)
                .wrapping(text::Wrapping::None)
                .ellipsis(text::Ellipsis::End),
        ]
        .spacing(SPACE_XS)
        .align_y(Alignment::Center);
        if let Some(detail) = &item.detail {
            line = line.push(Space::new().width(Length::Fill)).push(
                text(detail)
                    .size(TEXT_SM)
                    .style(theme::TextClass::Tertiary.style())
                    .wrapping(text::Wrapping::None)
                    .ellipsis(text::Ellipsis::End),
            );
        }
        list = list.push(
            button(line)
                .on_press(Message::ThreadList(
                    crate::ui::thread_list::ThreadListMessage::TypeaheadSelect(i),
                ))
                .padding(ROW_MENU_ITEM_PADDING)
                .width(Length::Fill)
                .style(
                    theme::ButtonClass::Dropdown {
                        selected: i == operators.selected,
                    }
                    .style(),
                ),
        );
    }
    container(list)
        .padding(PAD_DROPDOWN)
        .width(Length::Fill)
        .style(theme::ContainerClass::SelectMenu.style())
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn contact(email: &str) -> TypeaheadItem {
        TypeaheadItem {
            label: email.to_owned(),
            detail: None,
            insert_value: email.to_owned(),
            origins: rtsk::contacts::search::ContactOrigins::default(),
        }
    }

    #[test]
    fn results_for_an_older_query_are_dropped() {
        let mut suggest = SearchSuggest::default();
        suggest.load("jul".into(), "julie", vec![contact("a@x.fr")]);
        assert!(!suggest.open);
        suggest.load("julie".into(), " julie ", vec![contact("a@x.fr")]);
        assert!(suggest.open);
        assert_eq!(
            suggest.rows(),
            [SuggestRow::Contact(0), SuggestRow::ShowAll]
        );
    }

    #[test]
    fn a_person_shows_once_and_the_list_is_capped() {
        let mut suggest = SearchSuggest::default();
        // The same person twice, in two cases, then more people than fit.
        let addresses: Vec<String> = ["a@x.fr".to_owned(), "A@x.fr".to_owned()]
            .into_iter()
            .chain((0..MAX_CONTACTS + 2).map(|number| format!("p{number}@x.fr")))
            .collect();
        let people = addresses.iter().map(|address| contact(address)).collect();
        suggest.load("x".into(), "x", people);
        let emails: Vec<&str> = suggest
            .contacts
            .iter()
            .map(|c| c.insert_value.as_str())
            .collect();
        assert_eq!(emails.len(), MAX_CONTACTS);
        assert_eq!(emails[..3], ["a@x.fr", "p0@x.fr", "p1@x.fr"]);
    }

    #[test]
    fn arrows_walk_the_rows_and_up_from_the_top_leaves_the_menu() {
        let mut suggest = SearchSuggest::default();
        suggest.load("x".into(), "x", vec![contact("a@x.fr")]);
        assert_eq!(suggest.selected_row(), None);
        suggest.navigate(TypeaheadDirection::Down);
        assert_eq!(suggest.selected_row(), Some(SuggestRow::Contact(0)));
        suggest.navigate(TypeaheadDirection::Down);
        suggest.navigate(TypeaheadDirection::Down);
        assert_eq!(suggest.selected_row(), Some(SuggestRow::ShowAll));
        suggest.navigate(TypeaheadDirection::Up);
        suggest.navigate(TypeaheadDirection::Up);
        assert_eq!(suggest.selected_row(), None);
    }

    #[test]
    fn the_recent_searches_replace_the_people_until_something_is_typed() {
        let mut suggest = SearchSuggest::default();
        suggest.show_recent(&["facture".to_owned(), "Nathalie".to_owned()]);
        assert!(suggest.shows_recent());
        assert_eq!(
            suggest.rows(),
            [SuggestRow::Recent(0), SuggestRow::Recent(1)]
        );
        suggest.navigate(TypeaheadDirection::Down);
        suggest.navigate(TypeaheadDirection::Down);
        assert_eq!(suggest.selected_row(), Some(SuggestRow::Recent(1)));
        suggest.load("x".into(), "x", vec![contact("a@x.fr")]);
        assert!(!suggest.shows_recent());
        assert_eq!(
            suggest.rows(),
            [SuggestRow::Contact(0), SuggestRow::ShowAll]
        );
        suggest.show_recent(&[]);
        assert!(!suggest.open);
    }

    #[test]
    fn nobody_found_keeps_the_menu_closed() {
        let mut suggest = SearchSuggest::default();
        suggest.load("zzz".into(), "zzz", Vec::new());
        assert!(!suggest.open);
    }
}
