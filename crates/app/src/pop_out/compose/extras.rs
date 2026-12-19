use super::{ComposeMessage, ComposeState, RecipientField, types::AccountInfo};
use crate::{
    Message, icon,
    pop_out::PopOutMessage,
    ui::{
        layout::*,
        theme::{ButtonClass, ContainerClass},
        widgets,
    },
};
use iced::widget::{
    Space, button, column, container, pick_list, row, scrollable, text, text_input,
};
use iced::{Alignment, Element, Length, window::Id};
use rust_i18n::t;
use std::sync::Arc;

pub(crate) mod tools;
pub(super) use tools::{Item, toolbar};

#[derive(Clone, Debug)]
pub struct Contact {
    pub(crate) name: String,
    pub(crate) email: String,
    pub(crate) company: String,
    pub(crate) phone: String,
    pub(crate) account: Option<String>,
    pub(crate) search: String,
}

type Entries = Result<Arc<Vec<Contact>>, String>;

pub(crate) async fn load_contacts(
    db: Arc<crate::db::Db>,
    hidden: crate::hidden_addresses::HiddenAddresses,
    accounts: std::collections::HashSet<String>,
) -> Entries {
    // Keep the address book independent of the settings list's 200-row limit.
    const CONTACTS: &str = "SELECT display_name, email, email2, company, phone, account_id
        FROM contacts WHERE source != 'seen'
        ORDER BY last_contacted_at DESC NULLS LAST, display_name, email";
    db.with_read(move |conn| {
        let mut query = conn.prepare(CONTACTS).map_err(|error| error.to_string())?;
        let mut rows = query.query([]).map_err(|error| error.to_string())?;
        let mut contacts = Vec::new();
        while let Some(row) = rows.next().map_err(|error| error.to_string())? {
            let value = |index: usize| {
                row.get::<_, Option<String>>(index)
                    .map_err(|error| error.to_string())
            };
            let account = value(5)?;
            if account.as_ref().is_some_and(|id| !accounts.contains(id)) {
                continue;
            }
            let name = value(0)?.unwrap_or_default();
            let company = value(3)?.unwrap_or_default();
            let phone = value(4)?.unwrap_or_default();
            let primary = value(1)?;
            let secondary = value(2)?;
            for address in [primary, secondary].into_iter().flatten() {
                let email = address.trim();
                if hidden.hides(email) || super::state::invalid_recipient(email) {
                    continue;
                }
                contacts.push(Contact {
                    name: name.clone(),
                    email: email.into(),
                    company: company.clone(),
                    phone: phone.clone(),
                    account: account.clone(),
                    search: format!("{name} {email} {company} {phone}").to_lowercase(),
                });
            }
        }
        Ok(Arc::new(contacts))
    })
    .await
}

#[derive(Debug, Clone)]
pub enum Event {
    PriorityMenu(bool),
    Priority(Option<types::ImportanceLevel>),
    OpenBook(RecipientField),
    Loaded(uuid::Uuid, Entries),
    Account(AccountInfo),
    Search(String),
    View(usize),
    Add(usize),
    Remove(usize),
    Target(RecipientField),
    More,
    Cancel,
    Done,
    Painter,
    ApplyPaint,
    Tools(tools::Change),
}

struct Book {
    request: uuid::Uuid,
    account: Option<AccountInfo>,
    entries: Option<Entries>,
    search: String,
    limit: usize,
    selected: Option<usize>,
    staged: Vec<(RecipientField, usize)>,
    field: RecipientField,
}

const PAGE: usize = 50;
impl Book {
    fn contacts(&self) -> &[Contact] {
        self.entries
            .as_ref()
            .and_then(|entries| entries.as_deref().ok())
            .map(Vec::as_slice)
            .unwrap_or_default()
    }
    fn visible(&self, contact: &Contact) -> bool {
        contact.account.as_ref().is_none_or(|id| {
            self.account
                .as_ref()
                .is_some_and(|account| &account.id == id)
        })
    }
    fn already_added(&self, state: &ComposeState, email: &str) -> bool {
        [&state.to, &state.cc, &state.bcc]
            .into_iter()
            .flat_map(|input| &input.tokens)
            .flat_map(crate::ui::token_input::Token::addresses)
            .any(|address| address.eq_ignore_ascii_case(email))
            || self
                .staged
                .iter()
                .any(|(_, index)| self.contacts()[*index].email.eq_ignore_ascii_case(email))
    }
}

#[derive(Default)]
pub(crate) struct Extras {
    pub(crate) priority_open: bool,
    book: Option<Book>,
    editor: Option<tools::Editor>,
    pub(super) painter: Option<(rte::InlineStyle, rte::RunFormat)>,
}
impl Extras {
    pub(crate) fn dialog_open(&self) -> bool {
        self.book.is_some() || self.editor.is_some()
    }
    pub(crate) fn cancel(&mut self) {
        self.priority_open = false;
        self.book = None;
        self.editor = None;
    }
}

pub(crate) fn open_book(state: &mut ComposeState, field: RecipientField) -> uuid::Uuid {
    let request = uuid::Uuid::new_v4();
    state.autocomplete.results.clear();
    state.autocomplete.highlighted = None;
    let _invalidated = state.autocomplete.search_generation.next();
    state.format_bar.close();
    state.extras.book = Some(Book {
        request,
        field,
        account: state.from_account.clone(),
        entries: None,
        search: String::new(),
        limit: PAGE,
        selected: None,
        staged: Vec::new(),
    });
    request
}

pub(crate) fn update(state: &mut ComposeState, event: Event) {
    match event {
        Event::Cancel => state.extras.cancel(),
        Event::PriorityMenu(open) => {
            state.extras.priority_open = open;
            if open {
                state.format_bar.close();
                state.emoji_picker_open = false;
            }
        }
        Event::Priority(priority) => {
            state.extras.priority_open = false;
            if state.importance != priority {
                state.importance = priority;
                state.draft_dirty = true;
            }
        }
        Event::Painter => {
            state.format_bar.close();
            if state.extras.painter.is_none() {
                state.extras.painter =
                    Some((state.body.current_style(), state.body.current_format()));
            } else if state.body.selection.is_collapsed() {
                state.extras.painter = None;
            } else {
                update(state, Event::ApplyPaint);
            }
        }
        Event::ApplyPaint => {
            if !state.body.selection.is_collapsed()
                && let Some((style, format)) = state.extras.painter.take()
            {
                state
                    .body
                    .perform(rte::Action::Edit(rte::EditAction::Paint(style, format)));
                state.draft_dirty = true;
            }
        }
        Event::Tools(change) => tools::update(state, change),
        Event::Done if state.extras.editor.is_some() => tools::save(state),
        Event::Done => {
            let Some(book) = state.extras.book.take() else {
                return;
            };
            for &(field, index) in &book.staged {
                let contact = &book.contacts()[index];
                let input = match field {
                    RecipientField::To => &mut state.to,
                    RecipientField::Cc => {
                        state.show_cc = true;
                        &mut state.cc
                    }
                    RecipientField::Bcc => {
                        state.show_bcc = true;
                        &mut state.bcc
                    }
                };
                super::state::push_recipient(
                    input,
                    Some(contact.name.clone()),
                    contact.email.clone(),
                );
                state.draft_dirty = true;
                state.recipients_error = None;
            }
        }
        Event::Add(index) => {
            if let Some(book) = &state.extras.book
                && let Some(contact) = book.contacts().get(index)
                && book.visible(contact)
                && !book.already_added(state, &contact.email)
                && let Some(book) = &mut state.extras.book
            {
                book.staged.push((book.field, index));
            }
        }
        other => {
            let Some(book) = &mut state.extras.book else {
                return;
            };
            match other {
                Event::Loaded(request, entries)
                    if request == book.request && book.entries.is_none() =>
                {
                    book.entries = Some(entries);
                }
                Event::Account(account) => {
                    book.account = Some(account);
                    book.selected = None;
                    book.limit = PAGE;
                }
                Event::Search(query) => {
                    book.search = query;
                    book.selected = None;
                    book.limit = PAGE;
                }
                Event::Target(field) => book.field = field,
                Event::More => book.limit += PAGE,
                Event::View(index)
                    if book
                        .contacts()
                        .get(index)
                        .is_some_and(|contact| book.visible(contact)) =>
                {
                    book.selected = Some(index);
                }
                Event::Remove(index) if index < book.staged.len() => {
                    book.staged.remove(index);
                }
                _ => {}
            }
        }
    }
}

fn message(id: Id, event: Event) -> Message {
    Message::PopOut(id, PopOutMessage::Compose(ComposeMessage::Extras(event)))
}
pub(super) fn importance(id: Id, state: &ComposeState) -> Element<'static, Message> {
    widgets::importance_picker(
        state.importance,
        state.extras.priority_open,
        move |open| message(id, Event::PriorityMenu(open)),
        move |priority| message(id, Event::Priority(priority)),
    )
}

fn footer(id: Id, enabled: bool) -> Element<'static, Message> {
    row![
        Space::new().width(Length::Fill),
        button(text(t!("compose.cancel")).size(TEXT_MD))
            .style(ButtonClass::Secondary.style())
            .on_press(message(id, Event::Cancel)),
        button(text(t!("compose.extra.done")).size(TEXT_MD))
            .style(ButtonClass::Primary.style())
            .on_press_maybe(enabled.then(|| message(id, Event::Done)))
    ]
    .spacing(SPACE_SM)
    .align_y(Alignment::Center)
    .into()
}
pub(super) fn dialog(id: Id, state: &ComposeState) -> Option<Element<'_, Message>> {
    let content = if let Some(book) = &state.extras.book {
        book_view(id, state, book)
    } else {
        tools::editor(id, state.extras.editor.as_ref()?)
    };
    Some(
        container(content)
            .padding(SPACE_LG)
            .width(Length::Fill.max(780))
            .height(Length::Fill.max(560))
            .style(ContainerClass::DialogCard.style())
            .into(),
    )
}

fn destination(field: RecipientField) -> String {
    match field {
        RecipientField::To => t!("compose.to"),
        RecipientField::Cc => t!("compose.cc"),
        RecipientField::Bcc => t!("compose.bcc"),
    }
    .to_string()
}

fn book_view<'a>(id: Id, state: &'a ComposeState, book: &'a Book) -> Element<'a, Message> {
    let send = move |event| message(id, event);
    let add = |index, contact: &Contact| {
        let added = book.already_added(state, &contact.email);
        button(
            text(if added {
                t!("compose.book.added")
            } else {
                t!("compose.book.add")
            })
            .size(TEXT_SM),
        )
        .style(ButtonClass::Nav { active: !added }.style())
        .on_press_maybe((!added).then(|| send(Event::Add(index))))
    };
    let query = book.search.trim().to_lowercase();
    let mut list = column![].spacing(SPACE_XXS);
    let mut empty = true;
    for (count, (index, contact)) in book
        .contacts()
        .iter()
        .enumerate()
        .filter(|(_, contact)| book.visible(contact) && contact.search.contains(&query))
        .enumerate()
    {
        if count == book.limit {
            list = list.push(
                button(text(t!("compose.book.more")).size(TEXT_SM)).on_press(send(Event::More)),
            );
            break;
        }
        empty = false;
        let label = if contact.name.is_empty() {
            &contact.email
        } else {
            &contact.name
        };
        let initial = label
            .chars()
            .next()
            .unwrap_or_default()
            .to_uppercase()
            .to_string();
        let card = row![
            container(text(initial).font(crate::font::text_bold()).size(TEXT_MD))
                .center_x(28)
                .center_y(28)
                .style(ContainerClass::Badge.style()),
            column![
                text(label).size(TEXT_MD).wrapping(text::Wrapping::None),
                text(&contact.email)
                    .size(TEXT_SM)
                    .style(text::secondary)
                    .wrapping(text::Wrapping::None)
            ]
            .clip(true)
            .width(Length::Fill)
        ]
        .spacing(SPACE_XS)
        .align_y(Alignment::Center);
        list = list.push(
            row![
                button(card)
                    .width(Length::Fill)
                    .on_press(send(Event::View(index)))
                    .style(
                        ButtonClass::Dropdown {
                            selected: book.selected == Some(index)
                        }
                        .style()
                    ),
                add(index, contact)
            ]
            .align_y(Alignment::Center),
        );
    }
    if empty {
        let label = match &book.entries {
            None => t!("compose.book.loading"),
            Some(Err(_)) => t!("compose.book.error"),
            Some(Ok(_)) => t!("compose.book.empty"),
        };
        list = list.push(text(label).size(TEXT_MD));
    }
    let left = column![
        pick_list(
            book.account.clone(),
            state.from_accounts.as_slice(),
            |account: &AccountInfo| account.email.clone()
        )
        .on_select(move |account| send(Event::Account(account)))
        .width(Length::Fill)
        .text_size(TEXT_SM),
        text_input(t!("compose.book.search"), &book.search)
            .id(book.request.to_string())
            .on_input(move |query| send(Event::Search(query)))
            .size(TEXT_MD),
        scrollable(list).height(Length::Fill)
    ]
    .spacing(SPACE_SM)
    .width(Length::FillPortion(5));
    let details = if let Some(index) = book.selected {
        let contact = &book.contacts()[index];
        column![
            icon::user().size(32),
            text(&contact.name)
                .font(crate::font::text_bold())
                .size(TEXT_TITLE),
            text(&contact.email).size(TEXT_MD),
            text(&contact.company).size(TEXT_MD),
            text(&contact.phone).size(TEXT_MD),
            add(index, contact)
        ]
    } else {
        column![
            icon::users().size(36),
            text(t!("compose.book.select"))
                .size(TEXT_MD)
                .style(text::secondary)
        ]
    }
    .spacing(SPACE_SM)
    .align_x(Alignment::Center)
    .width(Length::Fill);
    let mut recipients = row![].spacing(SPACE_XS);
    for (index, (field, entry)) in book.staged.iter().enumerate() {
        recipients = recipients.push(
            button(
                row![
                    text(format!(
                        "{} · {}",
                        destination(*field),
                        book.contacts()[*entry].email
                    ))
                    .size(TEXT_SM),
                    icon::x().size(12)
                ]
                .spacing(SPACE_XS),
            )
            .on_press(send(Event::Remove(index)))
            .style(ButtonClass::Secondary.style()),
        );
    }
    let mut targets = row![].spacing(SPACE_XXS);
    for field in [RecipientField::To, RecipientField::Cc, RecipientField::Bcc] {
        targets = targets.push(
            button(text(destination(field)).size(TEXT_MD))
                .style(
                    ButtonClass::Nav {
                        active: field == book.field,
                    }
                    .style(),
                )
                .on_press(send(Event::Target(field))),
        );
    }
    column![
        container(
            text(t!("compose.book.title"))
                .font(crate::font::text_bold())
                .size(TEXT_TITLE)
        )
        .center_x(Length::Fill),
        row![
            left,
            container(scrollable(details))
                .center_y(Length::Fill)
                .width(Length::FillPortion(6))
        ]
        .spacing(SPACE_MD)
        .height(Length::Fill),
        widgets::divider(),
        row![
            targets,
            scrollable(recipients.wrap())
                .height(Length::Shrink.max(80))
                .width(Length::Fill)
        ]
        .spacing(SPACE_SM)
        .align_y(Alignment::Center),
        footer(id, !book.staged.is_empty())
    ]
    .spacing(SPACE_MD)
    .height(Length::Fill)
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn painter_applies_once_and_undo_restores_the_destination() {
        let mut state = ComposeState::new(&[]);
        state.body = rte::EditorState::from_html("<p><strong>A</strong> B</p>");
        state.body.perform(rte::Action::SelectAll);
        update(&mut state, Event::Painter);
        assert!(state.extras.painter.is_some());
        update(&mut state, Event::ApplyPaint);
        assert!(state.extras.painter.is_none());
        assert!(state.body.to_html().contains("B</strong>"));
        state.body.perform(rte::Action::Undo);
        assert!(!state.body.to_html().contains("B</strong>"));
    }

    #[test]
    fn contacts_are_scoped_staged_and_deduplicated_across_fields() {
        let mut state = ComposeState::new(&[]);
        let contacts = Arc::new(
            [("a", None), ("b", None), ("c", Some("other"))]
                .map(|(name, account)| Contact {
                    name: name.into(),
                    email: format!("{name}@example.org"),
                    account: account.map(String::from),
                    company: String::new(),
                    phone: String::new(),
                    search: name.into(),
                })
                .to_vec(),
        );
        let stale = open_book(&mut state, RecipientField::To);
        update(&mut state, Event::Loaded(stale, Ok(Arc::clone(&contacts))));
        update(&mut state, Event::Add(0));
        update(&mut state, Event::Cancel);
        assert!(state.to.tokens.is_empty());
        let request = open_book(&mut state, RecipientField::Cc);
        assert!(state.has_open_dialog() && !state.can_send_from_keyboard());
        update(&mut state, Event::Loaded(stale, Ok(Arc::new(vec![]))));
        update(&mut state, Event::Loaded(request, Ok(contacts)));
        update(&mut state, Event::Add(0));
        update(&mut state, Event::Target(RecipientField::Bcc));
        for index in 0..3 {
            update(&mut state, Event::Add(index));
        }
        update(&mut state, Event::Done);
        assert_eq!(state.cc.tokens.len(), 1);
        assert_eq!(state.bcc.tokens.len(), 1);
        assert_eq!(state.bcc.tokens[0].email, "b@example.org");
        assert!(state.show_cc && state.show_bcc && state.draft_dirty && !state.has_open_dialog());
    }

    #[test]
    fn priority_menu_applies_only_the_selected_level() {
        use types::ImportanceLevel::{High, Low};
        let mut state = ComposeState::new(&[]);
        for level in [Some(High), Some(Low), None] {
            state.draft_dirty = false;
            update(&mut state, Event::PriorityMenu(true));
            assert!(state.extras.priority_open);
            update(&mut state, Event::Priority(level));
            assert_eq!(state.importance, level);
            assert!(state.draft_dirty);
            assert!(!state.extras.priority_open);

            state.draft_dirty = false;
            update(&mut state, Event::PriorityMenu(true));
            update(&mut state, Event::PriorityMenu(false));
            assert_eq!(state.importance, level);
            assert!(!state.draft_dirty);
        }
    }
}
