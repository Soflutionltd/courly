//! Keep the receiving address and the count together under the sender.
//! Small lists expand in the card. The conversation reader keeps the
//! searchable dialog for large mailing lists.

use iced::widget::{Space, button, column, container, row, scrollable, text, text_input};
use iced::{Alignment, Element, Length};
use rust_i18n::t;

use crate::ui::dialog::{DialogAction, form_dialog};
use crate::ui::layout::{
    DROPDOWN_ITEM_HEIGHT, PAD_INPUT, SCROLLBAR_SPACING, SPACE_SM, SPACE_XS, SPACE_XXS, TEXT_MD,
    TEXT_SM, TYPEAHEAD_MAX_HEIGHT,
};
use crate::ui::theme;

pub const SEARCH_INPUT_ID: &str = "recipients-dialog-search";

/// Characters of names a card's line spends before it counts the rest.
const LINE_BUDGET: usize = 60;
/// Rows the dialog draws at most: past it, the search narrows the list.
const MAX_ROWS: usize = 300;

/// One recipient, as an address header names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Person {
    pub name: String,
    /// The address, when the header gave a name as well.
    pub address: Option<String>,
}

impl Person {
    /// The address a new message to this person goes to, when the header
    /// gave one.
    pub fn write_address(&self) -> Option<&str> {
        self.address
            .as_deref()
            .or_else(|| Some(self.name.as_str()).filter(|name| name.contains('@')))
    }
}

/// The entries of an address header: "Ann <a@b>, c@d", or the
/// "Example, Ann; Other, Bob" Outlook writes in the header of a quote.
fn entries(raw: &str) -> impl Iterator<Item = &str> {
    // A header that uses semicolons keeps its commas for "Last, First".
    let by_semicolon = raw.contains(';');
    let mut quoted = false;
    let mut in_address = false;
    raw.split(move |c: char| match c {
        '"' => {
            quoted = !quoted;
            false
        }
        '<' if !quoted => {
            in_address = true;
            false
        }
        '>' if !quoted => {
            in_address = false;
            false
        }
        ';' => !quoted && !in_address,
        ',' => !by_semicolon && !quoted && !in_address,
        _ => false,
    })
    .map(str::trim)
    .filter(|entry| !entry.is_empty())
}

fn person(entry: &str) -> Person {
    let Some((name, address)) = entry.split_once('<') else {
        return Person {
            name: entry.trim_matches('"').trim().to_owned(),
            address: None,
        };
    };
    let name = name.trim().trim_matches('"').trim();
    let address = address.trim_end_matches('>').trim();
    if name.is_empty() || name.eq_ignore_ascii_case(address) {
        Person {
            name: address.to_owned(),
            address: None,
        }
    } else {
        Person {
            name: name.to_owned(),
            address: Some(address.to_owned()),
        }
    }
}

/// Everyone an address header names.
pub fn people(raw: Option<&str>) -> Vec<Person> {
    raw.map(|raw| entries(raw).map(person).collect())
        .unwrap_or_default()
}

/// The recipients a card names, and how many more it does not.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Summary {
    pub to: Vec<Person>,
    pub cc: Vec<Person>,
    pub hidden: usize,
}

impl Summary {
    pub fn is_empty(&self) -> bool {
        self.to.is_empty() && self.cc.is_empty() && self.hidden == 0
    }
}

/// Match only the mailbox that owns this copy, even in a unified inbox.
pub(crate) fn receiving_address<'a>(
    accounts: &'a [crate::db::Account],
    account_id: &str,
    sent: bool,
) -> Option<&'a str> {
    if sent {
        return None;
    }
    accounts
        .iter()
        .find(|account| account.id == account_id && !account.is_deleting)
        .map(|account| account.email.trim())
        .filter(|address| address.contains('@'))
}

/// Scan borrowed entries without allocating a Person for thousands of hidden recipients.
fn mailbox_entry(raw: Option<&str>, mailbox: &str) -> Option<usize> {
    entries(raw?).position(|entry| {
        let address = match entry.split_once('<') {
            Some((_, address)) => address.trim_end_matches('>').trim(),
            None => entry.trim_matches('"').trim(),
        };
        address.eq_ignore_ascii_case(mailbox)
    })
}

/// Reserve space for the receiving address before applying the preview budget.
/// Keep it in its actual field and leave the original headers untouched.
fn summary(to: Option<&str>, cc: Option<&str>, mailbox: Option<&str>) -> Summary {
    let mut summary = Summary::default();
    let mut spent = 0;
    let mut skip_to = None;
    let mut skip_cc = None;
    if let Some(mailbox) = mailbox
        && to.into_iter().chain(cc).flat_map(entries).nth(1).is_some()
    {
        skip_to = mailbox_entry(to, mailbox);
        if skip_to.is_none() {
            skip_cc = mailbox_entry(cc, mailbox);
        }
        if skip_to.is_some() || skip_cc.is_some() {
            let shown = if skip_to.is_some() {
                &mut summary.to
            } else {
                &mut summary.cc
            };
            shown.push(Person {
                name: mailbox.to_owned(),
                address: None,
            });
            spent = mailbox.chars().count() + 2;
        }
    }
    let mut full = false;
    for (raw, shown, skip) in [
        (to, &mut summary.to, skip_to),
        (cc, &mut summary.cc, skip_cc),
    ] {
        for (index, entry) in raw.into_iter().flat_map(entries).enumerate() {
            if Some(index) == skip {
                continue;
            }
            if full {
                summary.hidden += 1;
                continue;
            }
            let person = person(entry);
            let cost = person.name.chars().count() + 2;
            let first_to_before_copy = skip_cc.is_some() && shown.is_empty();
            if spent > 0 && !first_to_before_copy && spent + cost > LINE_BUDGET {
                full = true;
                summary.hidden += 1;
                continue;
            }
            spent += cost;
            shown.push(person);
        }
    }
    summary
}

fn more_label(hidden: usize) -> String {
    if hidden == 1 {
        t!("main.recipients.more_one")
    } else {
        t!("main.recipients.more_other", count = hidden)
    }
    .into_owned()
}

/// A recipient's name on a card's line, pressable when it has an address.
fn name_on_line<'a, M: Clone + 'a>(
    person: &Person,
    last: bool,
    on_write: &dyn Fn(String) -> M,
) -> Element<'a, M> {
    let name = text(person.name.clone()).size(TEXT_SM).style(text::base);
    let name = if last {
        name.wrapping(text::Wrapping::None)
            .ellipsis(text::Ellipsis::End)
    } else {
        name
    };
    let name: Element<'a, M> = match person.write_address() {
        Some(address) => button(name)
            .on_press(on_write(address.to_owned()))
            .padding(0)
            .style(theme::ButtonClass::BareTransparent.style())
            .into(),
        None => name.into(),
    };
    if last {
        return name;
    }
    row![name, text(",").size(TEXT_SM).style(text::base)].into()
}

/// Keep large lists searchable instead of rebuilding thousands of buttons.
pub(crate) fn needs_dialog(to: Option<&str>, cc: Option<&str>) -> bool {
    to.into_iter().chain(cc).flat_map(entries).nth(12).is_some()
}

fn label<'a>(copy: bool) -> iced::widget::Text<'a> {
    text(if copy {
        t!("main.recipients.cc")
    } else {
        t!("main.reading_pane.to")
    })
    .size(TEXT_SM)
    .style(theme::TextClass::Tertiary.style())
}

fn details<'a, M: Clone + 'a>(
    to: Option<&str>,
    cc: Option<&str>,
    toggle: M,
    on_write: &dyn Fn(String) -> M,
) -> Element<'a, M> {
    let mut content = column![
        button(
            row![
                text(t!("main.recipients.hide"))
                    .size(TEXT_SM)
                    .style(theme::TextClass::Accent.style()),
                crate::icon::chevron_up().size(crate::ui::layout::ICON_XS)
            ]
            .spacing(SPACE_XXS)
            .align_y(Alignment::Center)
        )
        .on_press(toggle)
        .padding(0)
        .style(theme::ButtonClass::BareTransparent.style())
    ]
    .spacing(SPACE_XXS);
    for (copy, raw) in [(false, to), (true, cc)] {
        let recipients = people(raw);
        if recipients.is_empty() {
            continue;
        }
        let mut addresses = row![].spacing(SPACE_SM);
        for recipient in recipients {
            let display = recipient.address.as_ref().map_or_else(
                || recipient.name.clone(),
                |address| format!("{} <{}>", recipient.name, address),
            );
            let entry = text(display).size(TEXT_SM);
            let item: Element<'a, M> = if let Some(address) = recipient.write_address() {
                button(entry.style(theme::TextClass::Accent.style()))
                    .on_press(on_write(address.to_owned()))
                    .padding(0)
                    .style(theme::ButtonClass::BareTransparent.style())
                    .into()
            } else {
                entry.into()
            };
            addresses = addresses.push(item);
        }
        content = content.push(
            row![label(copy), container(addresses.wrap()).width(Length::Fill)].spacing(SPACE_XS),
        );
    }
    if needs_dialog(to, cc) {
        scrollable(content)
            .height(Length::Shrink.max(TYPEAHEAD_MAX_HEIGHT))
            .into()
    } else {
        content.into()
    }
}

/// The count stays next to the first address. Each header owns its disclosure.
pub fn line<'a, M: Clone + 'a>(
    to: Option<&str>,
    cc: Option<&str>,
    mailbox: Option<&str>,
    disclosure: Option<(bool, M)>,
    on_write: &dyn Fn(String) -> M,
) -> Option<Element<'a, M>> {
    let summary = summary(to, cc, mailbox);
    if summary.is_empty() {
        return None;
    }
    let mut parts = row![].spacing(SPACE_XXS).align_y(Alignment::Center);
    if let Some((expanded, toggle)) = disclosure {
        let copy = summary.cc.first().filter(|person| {
            summary.to.is_empty()
                || mailbox.is_some_and(|address| person.name.eq_ignore_ascii_case(address))
        });
        let first = copy.or_else(|| summary.to.first())?;
        let hidden = summary.to.len() + summary.cc.len() + summary.hidden - 1;
        if expanded && hidden > 0 {
            return Some(details(to, cc, toggle, on_write));
        }
        let name = name_on_line(first, true, on_write);
        parts = parts.push(label(copy.is_some()));
        if hidden == 0 {
            return Some(parts.push(name).into());
        }
        let more = button(
            row![
                text(more_label(hidden))
                    .wrapping(text::Wrapping::None)
                    .size(TEXT_SM)
                    .style(theme::TextClass::Accent.style()),
                crate::icon::chevron_down()
                    .size(crate::ui::layout::ICON_XS)
                    .style(theme::TextClass::Accent.style())
            ]
            .align_y(Alignment::Center),
        )
        .on_press(toggle)
        .padding(0)
        .style(theme::ButtonClass::BareTransparent.style());
        return Some(
            parts
                .push(
                    container(name)
                        .width(
                            Length::Shrink.max(crate::ui::layout::CONVERSATION_RECIPIENT_MAX_WIDTH),
                        )
                        .clip(true),
                )
                .push(more)
                .wrap()
                .into(),
        );
    }
    if !summary.to.is_empty() {
        parts = parts.push(label(false));
    }
    for (place, person) in summary.to.iter().enumerate() {
        let last = place + 1 == summary.to.len();
        parts = parts.push(name_on_line(person, last, on_write));
    }
    if !summary.cc.is_empty() {
        parts = parts.push(label(true));
        for (place, person) in summary.cc.iter().enumerate() {
            let last = place + 1 == summary.cc.len();
            parts = parts.push(name_on_line(person, last, on_write));
        }
    }
    if summary.hidden > 0 {
        let more = text(more_label(summary.hidden))
            .size(TEXT_SM)
            .style(theme::TextClass::Accent.style());
        parts = parts.push(more);
    }
    Some(parts.wrap().into())
}

/// The dialog listing everyone a message was sent to.
#[derive(Debug, Clone)]
pub struct RecipientsDialog {
    to: Vec<Person>,
    cc: Vec<Person>,
    query: String,
}

#[derive(Debug, Clone)]
pub enum RecipientsMessage {
    Query(String),
    /// A new message to the recipient pressed in the list.
    Write(String),
    Close,
}

impl RecipientsDialog {
    pub fn new(to: Option<&str>, cc: Option<&str>) -> Self {
        Self {
            to: people(to),
            cc: people(cc),
            query: String::new(),
        }
    }

    pub fn set_query(&mut self, query: String) {
        self.query = query;
    }

    /// The people of `list` the search keeps.
    fn matching<'a>(&'a self, list: &'a [Person]) -> impl Iterator<Item = &'a Person> {
        let needle = self.query.trim().to_lowercase();
        list.iter().filter(move |person| {
            needle.is_empty()
                || person.name.to_lowercase().contains(&needle)
                || person
                    .address
                    .as_deref()
                    .is_some_and(|address| address.to_lowercase().contains(&needle))
        })
    }

    pub fn view(&self) -> Element<'_, RecipientsMessage> {
        let total = self.to.len() + self.cc.len();
        let search = text_input(t!("main.recipients.search"), &self.query)
            .id(SEARCH_INPUT_ID)
            .on_input(RecipientsMessage::Query)
            .size(TEXT_MD)
            .padding(PAD_INPUT);

        let mut list = column![].spacing(SPACE_XXS);
        let mut drawn = 0;
        let mut left_out = 0;
        for (label, people) in [
            (t!("main.reading_pane.to"), &self.to),
            (t!("main.recipients.cc"), &self.cc),
        ] {
            let mut labelled = false;
            for person in self.matching(people) {
                if drawn == MAX_ROWS {
                    left_out += 1;
                    continue;
                }
                if !labelled {
                    labelled = true;
                    list = list.push(
                        text(label.clone())
                            .size(TEXT_SM)
                            .style(theme::TextClass::Tertiary.style()),
                    );
                }
                drawn += 1;
                list = list.push(person_row(person));
            }
        }
        if drawn == 0 {
            list = list.push(
                text(t!("main.recipients.none"))
                    .size(TEXT_MD)
                    .style(text::secondary),
            );
        }
        if left_out > 0 {
            list = list.push(
                text(t!("main.recipients.truncated", count = left_out))
                    .size(TEXT_SM)
                    .style(theme::TextClass::Tertiary.style()),
            );
        }

        let body = column![
            search,
            container(
                scrollable(list)
                    .spacing(SCROLLBAR_SPACING)
                    .height(Length::Shrink)
            )
            .height(Length::Fit.max(TYPEAHEAD_MAX_HEIGHT))
            .width(Length::Fill),
        ]
        .spacing(SPACE_SM);

        form_dialog(
            t!("main.recipients.title", count = total),
            body,
            vec![DialogAction::default_action(
                t!("main.recipients.close"),
                RecipientsMessage::Close,
            )],
            None,
        )
    }
}

fn person_row(person: &Person) -> Element<'_, RecipientsMessage> {
    let write = person
        .write_address()
        .map(|address| RecipientsMessage::Write(address.to_owned()));
    let address = person.address.as_deref().map(|address| {
        text(address)
            .size(TEXT_SM)
            .style(theme::TextClass::Tertiary.style())
    });
    let content = container(
        row![
            text(person.name.as_str()).size(TEXT_MD).style(text::base),
            Space::new().width(Length::Fill),
            address,
        ]
        .spacing(SPACE_XS)
        .align_y(Alignment::Center),
    )
    .height(DROPDOWN_ITEM_HEIGHT)
    .align_y(Alignment::Center)
    .width(Length::Fill);
    button(content)
        .on_press_maybe(write)
        .padding(0)
        .width(Length::Fill)
        .style(theme::ButtonClass::BareTransparent.style())
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn named(name: &str, address: Option<&str>) -> Person {
        Person {
            name: name.to_owned(),
            address: address.map(str::to_owned),
        }
    }

    fn names(people: &[Person]) -> String {
        people
            .iter()
            .map(|person| person.name.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    }

    #[test]
    fn a_recipient_is_written_to_at_the_address_the_header_gave() {
        assert_eq!(
            named("Ann", Some("ann@example.com")).write_address(),
            Some("ann@example.com")
        );
        assert_eq!(
            named("bob@example.com", None).write_address(),
            Some("bob@example.com")
        );
        assert_eq!(named("Example, Ann", None).write_address(), None);
    }

    #[test]
    fn a_header_is_read_name_by_name() {
        assert_eq!(
            people(Some(
                "Ann Example <ann@example.com>, bob@example.com, \"Example, Carl\" <carl@example.com>"
            )),
            vec![
                named("Ann Example", Some("ann@example.com")),
                named("bob@example.com", None),
                named("Example, Carl", Some("carl@example.com")),
            ]
        );
        assert_eq!(people(Some("  ")), Vec::new());
        assert_eq!(people(None), Vec::new());
    }

    #[test]
    fn semicolons_keep_the_commas_of_last_name_first() {
        assert_eq!(
            people(Some("Example, Ann; Other, Bob <bob@example.com>")),
            vec![
                named("Example, Ann", None),
                named("Other, Bob", Some("bob@example.com")),
            ]
        );
    }

    #[test]
    fn a_name_that_is_its_address_is_shown_once() {
        assert_eq!(
            people(Some("ann@example.com <ann@example.com>, <bob@example.com>")),
            vec![
                named("ann@example.com", None),
                named("bob@example.com", None)
            ]
        );
    }

    #[test]
    fn a_short_list_is_shown_whole() {
        let shown = summary(
            Some("Ann Example <ann@example.com>, bob@example.com"),
            Some("Carl <carl@example.com>"),
            None,
        );
        assert_eq!(names(&shown.to), "Ann Example, bob@example.com");
        assert_eq!(names(&shown.cc), "Carl");
        assert_eq!(shown.hidden, 0);
    }

    #[test]
    fn a_long_list_names_the_first_and_counts_the_rest() {
        let to = (0..3000)
            .map(|index| format!("Person Number {index} <p{index}@example.com>"))
            .collect::<Vec<_>>()
            .join(", ");
        let shown = summary(Some(&to), Some("Carl <carl@example.com>"), None);
        assert_eq!(
            names(&shown.to),
            "Person Number 0, Person Number 1, Person Number 2"
        );
        assert_eq!(names(&shown.cc), "");
        // The 2 997 others and the one in copy.
        assert_eq!(shown.hidden, 2998);
    }

    #[test]
    fn receiving_mailbox_is_visible_even_at_the_end_of_a_large_group() {
        let to = format!(
            "{}, Team <TEAM@example.com>",
            (0..32)
                .map(|i| format!("recipient{i}@example.com"))
                .collect::<Vec<_>>()
                .join(", ")
        );
        let shown = summary(Some(&to), None, Some("team@example.com"));
        assert_eq!(names(&shown.to), "team@example.com, recipient0@example.com");
        assert_eq!(shown.to[0].write_address(), Some("team@example.com"));
        assert_eq!(shown.hidden, 31);
        assert_eq!(people(Some(&to))[0].name, "recipient0@example.com");
    }

    #[test]
    fn priority_is_an_exact_address_and_preserves_every_other_recipient() {
        let to = Some(r#""Doe, Jo" <jo@example.com>; Team <team@example.com>; Lee"#);
        let shown = summary(to, None, Some("team@example.com"));
        assert_eq!(names(&shown.to), "team@example.com, Doe, Jo, Lee");
        assert_eq!(shown.hidden, 0);
        let absent = Some("team@example.com <other@example.com>, subteam@example.com");
        assert_eq!(
            summary(absent, None, Some("team@example.com")),
            summary(absent, None, None)
        );
        let direct = Some("Team <team@example.com>");
        assert_eq!(
            names(&summary(direct, None, Some("team@example.com")).to),
            "Team"
        );
    }

    #[test]
    fn copied_mailbox_stays_in_copy_even_when_the_to_line_is_full() {
        let to =
            Some("first-recipient@example.com, second-recipient@example.com, third@example.com");
        let cc = Some("another@example.com, Team <team@example.com>");
        let shown = summary(to, cc, Some("team@example.com"));
        assert_eq!(names(&shown.to), "first-recipient@example.com");
        assert_eq!(names(&shown.cc), "team@example.com");
        assert_eq!(shown.hidden, 3);
    }

    #[test]
    fn the_first_name_is_shown_however_long() {
        let long = "A".repeat(200);
        let shown = summary(Some(&format!("{long}, bob@example.com")), None, None);
        assert_eq!(names(&shown.to), long);
        assert_eq!(shown.hidden, 1);
    }

    #[test]
    fn no_recipient_is_no_line() {
        assert!(summary(None, Some(" "), None).is_empty());
    }

    #[test]
    fn the_search_reads_names_and_addresses() {
        let mut dialog = RecipientsDialog::new(
            Some("Ann Example <ann@example.com>, Bob <bob@other.org>"),
            None,
        );
        dialog.set_query("OTHER".into());
        let found: Vec<_> = dialog.matching(&dialog.to).collect();
        assert_eq!(found, vec![&named("Bob", Some("bob@other.org"))]);
        dialog.set_query("ann".into());
        assert_eq!(dialog.matching(&dialog.to).count(), 1);
    }
}
