//! The list of commitments: what the reader owes, what they are waiting
//! for, and what was closed lately, each a click away from its mail.

use iced::widget::{button, checkbox, column, container, row, scrollable, text};
use iced::{Alignment, Element, Length};
use jiff::civil::Date;
use rtsk::db::queries_extra::ReplyNeededRow;
use rtsk::db::types::DbCommitment;
use rust_i18n::t;
use std::collections::HashMap;

use crate::icon;
use crate::ui::commitment_dialog::Direction;
use crate::ui::dialog::{DialogAction, form_dialog};
use crate::ui::layout::{
    ICON_SM, PAD_ICON_BTN, SCROLLBAR_SPACING, SPACE_SM, SPACE_XS, SPACE_XXS, TEXT_LG, TEXT_MD,
    TEXT_SM, TYPEAHEAD_MAX_HEIGHT,
};
use crate::ui::theme;

/// How long a closed commitment stays listed (seconds): a week.
pub const CLOSED_SHOWN_FOR: i64 = 7 * 24 * 60 * 60;

/// How far back a mail still counts as waiting for an answer (seconds):
/// two weeks.
pub const TO_ANSWER_WINDOW: i64 = 14 * 24 * 60 * 60;

/// How many mails waiting for an answer the list shows at most.
pub const TO_ANSWER_LIMIT: i64 = 30;

/// What the list shows, as read from the database in one go.
#[derive(Debug, Clone, Default)]
pub struct CommitmentsLoaded {
    pub items: Vec<DbCommitment>,
    /// For an awaited commitment that got an answer, when it came (unix
    /// milliseconds).
    pub replies: HashMap<String, i64>,
    /// Inbox mails the reader has not answered.
    pub to_answer: Vec<ReplyNeededRow>,
}

#[derive(Debug, Clone)]
pub struct CommitmentList {
    items: Vec<DbCommitment>,
    replies: HashMap<String, i64>,
    to_answer: Vec<ReplyNeededRow>,
    today: Date,
    /// The list has not been read yet.
    loading: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone)]
pub enum CommitmentListMessage {
    Loaded(Result<CommitmentsLoaded, String>),
    SetDone(String, bool),
    Edit(String),
    Delete(String),
    OpenMail(String),
    /// Open the mail waiting for an answer whose message has this id.
    OpenToAnswer(String),
    /// The mail waiting for an answer whose message has this id is dealt
    /// with: no answer is owed any more.
    Answered(String),
    Written(Result<(), String>),
    Close,
}

/// The day `iso` (`YYYY-MM-DD`) as the list shows it: day and month, and
/// the year when it is not `today`'s.
fn shown_day(iso: &str, today: Date) -> String {
    match iso.parse::<Date>() {
        Ok(day) if day.year() == today.year() => format!("{:02}/{:02}", day.day(), day.month()),
        Ok(day) => format!("{:02}/{:02}/{}", day.day(), day.month(), day.year()),
        Err(_) => iso.to_owned(),
    }
}

/// Whether an open commitment due on `iso` is late on `today`.
fn is_late(iso: &str, today: Date) -> bool {
    iso.parse::<Date>().is_ok_and(|day| day < today)
}

/// The local day of the instant `millis` (unix milliseconds), as
/// `YYYY-MM-DD`.
fn day_of(millis: i64) -> Option<String> {
    let instant = jiff::Timestamp::from_millisecond(millis).ok()?;
    Some(
        instant
            .to_zoned(jiff::tz::TimeZone::system())
            .date()
            .to_string(),
    )
}

impl CommitmentList {
    pub fn new(today: Date) -> Self {
        Self {
            items: Vec::new(),
            replies: HashMap::new(),
            to_answer: Vec::new(),
            today,
            loading: true,
            error: None,
        }
    }

    pub fn set_loaded(&mut self, loaded: CommitmentsLoaded) {
        self.items = loaded.items;
        self.replies = loaded.replies;
        self.to_answer = loaded.to_answer;
        self.loading = false;
        self.error = None;
    }

    pub fn find(&self, id: &str) -> Option<&DbCommitment> {
        self.items.iter().find(|item| item.id == id)
    }

    pub fn find_to_answer(&self, message_id: &str) -> Option<&ReplyNeededRow> {
        self.to_answer
            .iter()
            .find(|mail| mail.message_id == message_id)
    }

    fn open(&self, direction: Direction) -> impl Iterator<Item = &DbCommitment> {
        self.items
            .iter()
            .filter(move |item| item.done_at.is_none() && item.direction == direction.as_stored())
    }

    fn row<'a>(&self, item: &'a DbCommitment) -> Element<'a, CommitmentListMessage> {
        let done = item.done_at.is_some();
        let id = item.id.clone();
        let tick = checkbox(done)
            .on_toggle(move |checked| CommitmentListMessage::SetDone(id.clone(), checked));

        let mut detail: Vec<String> = Vec::new();
        if let Some(person) = item
            .person_name
            .as_deref()
            .or(item.person_address.as_deref())
        {
            detail.push(person.to_owned());
        }
        // An answer that came settles the wait: the commitment is no longer
        // late, it is the reader's turn to tick it.
        let answered_on = if done {
            None
        } else {
            self.replies.get(&item.id).copied().and_then(day_of)
        };
        let late = !done
            && answered_on.is_none()
            && item
                .due_date
                .as_deref()
                .is_some_and(|day| is_late(day, self.today));
        if let Some(day) = item.due_date.as_deref() {
            detail.push(shown_day(day, self.today));
        }
        if let Some(day) = &answered_on {
            detail.push(
                t!(
                    "main.commitment.answer_came",
                    day = shown_day(day, self.today)
                )
                .into_owned(),
            );
        } else if late && item.direction == Direction::Awaited.as_stored() {
            detail.push(t!("main.commitment.no_answer").into_owned());
        }
        let mut words = column![text(item.text.as_str()).size(TEXT_LG)].spacing(SPACE_XXS);
        if !detail.is_empty() {
            let line = text(detail.join("  ·  ")).size(TEXT_SM);
            words = words.push(if late {
                line.style(text::danger)
            } else if answered_on.is_some() {
                line.style(text::success)
            } else {
                line.style(theme::TextClass::Tertiary.style())
            });
        }

        let small = |ico: iced::widget::Text<'a>, message: CommitmentListMessage| {
            button(ico.size(ICON_SM).style(text::secondary))
                .on_press(message)
                .padding(PAD_ICON_BTN)
                .style(theme::ButtonClass::Ghost.style())
        };
        let mut actions = row![].spacing(SPACE_XXS).align_y(Alignment::Center);
        if item.thread_id.is_some() {
            actions = actions.push(small(
                icon::mail(),
                CommitmentListMessage::OpenMail(item.id.clone()),
            ));
        }
        actions = actions
            .push(small(
                icon::pencil(),
                CommitmentListMessage::Edit(item.id.clone()),
            ))
            .push(small(
                icon::trash(),
                CommitmentListMessage::Delete(item.id.clone()),
            ));

        row![tick, container(words).width(Length::Fill), actions]
            .spacing(SPACE_SM)
            .align_y(Alignment::Center)
            .into()
    }

    /// A mail waiting for an answer: ticking it says no answer is owed any
    /// more, the envelope opens it.
    fn to_answer_row<'a>(&self, mail: &'a ReplyNeededRow) -> Element<'a, CommitmentListMessage> {
        let id = mail.message_id.clone();
        let tick = checkbox(false).on_toggle(move |_| CommitmentListMessage::Answered(id.clone()));
        let subject = match mail.subject.as_deref().map(str::trim) {
            Some(subject) if !subject.is_empty() => subject.to_owned(),
            _ => t!("main.commitment.no_subject").into_owned(),
        };
        let mut detail = vec![
            mail.from_name
                .as_deref()
                .map(str::trim)
                .filter(|name| !name.is_empty())
                .unwrap_or(mail.from_address.as_str())
                .to_owned(),
        ];
        if let Some(day) = day_of(mail.date) {
            detail.push(shown_day(&day, self.today));
        }
        let words = column![
            text(subject).size(TEXT_LG),
            text(detail.join("  ·  "))
                .size(TEXT_SM)
                .style(theme::TextClass::Tertiary.style()),
        ]
        .spacing(SPACE_XXS);
        let open = button(icon::mail().size(ICON_SM).style(text::secondary))
            .on_press(CommitmentListMessage::OpenToAnswer(mail.message_id.clone()))
            .padding(PAD_ICON_BTN)
            .style(theme::ButtonClass::Ghost.style());
        row![tick, container(words).width(Length::Fill), open]
            .spacing(SPACE_SM)
            .align_y(Alignment::Center)
            .into()
    }

    fn titled<'a>(
        title: std::borrow::Cow<'a, str>,
        rows: impl Iterator<Item = Element<'a, CommitmentListMessage>>,
    ) -> Option<Element<'a, CommitmentListMessage>> {
        let mut section = column![
            text(title)
                .size(TEXT_MD)
                .style(theme::TextClass::Muted.style())
        ]
        .spacing(SPACE_XS);
        let mut any = false;
        for row in rows {
            section = section.push(row);
            any = true;
        }
        any.then(|| section.into())
    }

    fn section<'a>(
        &self,
        title: std::borrow::Cow<'a, str>,
        items: impl Iterator<Item = &'a DbCommitment>,
    ) -> Option<Element<'a, CommitmentListMessage>> {
        Self::titled(title, items.map(|item| self.row(item)))
    }

    pub fn view(&self) -> Element<'_, CommitmentListMessage> {
        let sections = [
            Self::titled(
                t!("main.commitment.to_answer"),
                self.to_answer.iter().map(|mail| self.to_answer_row(mail)),
            ),
            self.section(t!("main.commitment.owed"), self.open(Direction::Owed)),
            self.section(t!("main.commitment.awaited"), self.open(Direction::Awaited)),
            self.section(
                t!("main.commitment.done_lately"),
                self.items.iter().filter(|item| item.done_at.is_some()),
            ),
        ];
        let mut list = column![].spacing(SPACE_SM);
        let mut any = false;
        for section in sections.into_iter().flatten() {
            list = list.push(section);
            any = true;
        }
        if !any && !self.loading {
            list = list.push(
                text(t!("main.commitment.none"))
                    .size(TEXT_MD)
                    .style(theme::TextClass::Muted.style()),
            );
        }
        let mut body = column![
            container(
                scrollable(list)
                    .spacing(SCROLLBAR_SPACING)
                    .height(Length::Shrink)
            )
            .height(Length::Fit.max(TYPEAHEAD_MAX_HEIGHT))
            .width(Length::Fill)
        ]
        .spacing(SPACE_SM);
        if let Some(error) = &self.error {
            body = body.push(
                text(t!("main.commitment.failed", error = error))
                    .size(TEXT_SM)
                    .style(text::danger),
            );
        }
        form_dialog(
            t!("main.commitment.list_title"),
            body,
            vec![DialogAction::default_action(
                t!("main.commitment.close"),
                CommitmentListMessage::Close,
            )],
            None,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jiff::civil::date;

    #[test]
    fn a_day_shows_its_year_only_when_it_is_another_one() {
        let today = date(2026, 12, 2);
        assert_eq!(shown_day("2026-12-04", today), "04/12");
        assert_eq!(shown_day("2027-01-03", today), "03/01/2027");
        assert_eq!(shown_day("someday", today), "someday");
    }

    #[test]
    fn an_instant_gives_its_day_and_an_impossible_one_gives_none() {
        let day = day_of(1_796_126_400_000).expect("a day");
        assert!(day.parse::<Date>().is_ok(), "{day}");
        assert_eq!(day_of(i64::MAX), None);
    }

    #[test]
    fn a_commitment_is_late_the_day_after_it_was_due() {
        let today = date(2026, 12, 2);
        assert!(is_late("2026-12-01", today));
        assert!(!is_late("2026-12-02", today));
        assert!(!is_late("2026-12-03", today));
    }
}
