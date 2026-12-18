use std::collections::HashMap;

use iced::widget::{button, column, container, row, text, text_input};
use iced::{Element, Length};
use rust_i18n::t;
use service_api::RedactedString;

use super::{SidePanelMessage, my_day::MyDayMessage};
use crate::message::Message;
use crate::ui::{
    commitment_list::CommitmentsLoaded, layout::*, settings::Subscription, sidebar::focus::Focus,
    theme, widgets,
};
use crate::unsubscribe::UnsubscribeStatus;

#[derive(Default)]
pub struct Daily {
    pub page: Option<Page>,
    pub generation: u64,
    pub commitments: Option<Result<CommitmentsLoaded, String>>,
    pub notes: HashMap<String, Note>,
    pub selected: Option<String>,
    pub confirm: Option<(String, String)>,
    pub news_loading: bool,
    pub news_failed: bool,
    pub no_thread: bool,
}

#[derive(Clone, Copy)]
pub enum Page {
    Note,
    News,
}

pub struct Note {
    pub subject: String,
    pub body: RedactedString,
    pub status: Status,
}

#[derive(PartialEq, Eq)]
pub enum Status {
    Loading,
    Ready,
    Edited,
    Saving,
    Saved,
    ReadFailed,
    WriteFailed,
}

#[derive(Debug, Clone)]
pub enum Event {
    Back,
    Note,
    Loaded(String, Result<RedactedString, ()>),
    Edit(String, RedactedString),
    Save(String),
    Saved(String, bool),
    News,
    Confirm(Option<(String, String)>),
    Leave((String, String)),
    All,
    Reply(String, String),
    Items(u64, Result<CommitmentsLoaded, String>),
}

pub fn message(event: Event) -> Message {
    Message::SidePanel(SidePanelMessage::MyDay(MyDayMessage::Daily(event)))
}

fn action<'a>(label: impl Into<String>, event: Event) -> Element<'a, Event> {
    button(text(label.into()).size(TEXT_SM))
        .padding(PAD_CHIP)
        .style(theme::ButtonClass::Chip { active: false }.style())
        .on_press(event)
        .into()
}

fn heading(label: impl Into<String>) -> Element<'static, Event> {
    text(label.into())
        .size(TEXT_MD)
        .font(crate::font::text_semibold())
        .into()
}

pub fn overview(state: &Daily, day: jiff::civil::Date) -> Element<'_, Event> {
    let date = day.to_string();
    let mut list = column![widgets::divider(), heading(t!("daily.due"))].spacing(SPACE_XS);
    match &state.commitments {
        Some(Ok(loaded)) => {
            let open = loaded
                .items
                .iter()
                .filter(|item| item.done_at.is_none() && !loaded.replies.contains_key(&item.id));
            let mut shown = 0;
            for item in open
                .clone()
                .filter(|item| {
                    item.direction == "owed"
                        && item.due_date.as_ref().is_none_or(|due| due <= &date)
                })
                .take(3)
            {
                list = list.push(action(&item.text, Event::All));
                shown += 1;
            }
            if shown == 0 {
                list = list.push(text(t!("daily.clear")).size(TEXT_SM).style(text::secondary));
            }
            list = list.push(heading(t!("daily.waiting")));
            let mut waiting = 0;
            for item in open.filter(|item| item.direction == "awaited").take(3) {
                list = list.push(action(&item.text, Event::All));
                waiting += 1;
            }
            if waiting == 0 {
                list = list.push(text(t!("daily.none")).size(TEXT_SM).style(text::secondary));
            }
            if !loaded.to_answer.is_empty() {
                list = list.push(heading(t!("main.commitment.to_answer")));
                for thread in loaded.to_answer.iter().take(3) {
                    list = list.push(action(
                        thread.subject.as_ref().unwrap_or(&thread.from_address),
                        Event::Reply(thread.account_id.clone(), thread.thread_id.clone()),
                    ));
                }
            }
        }
        Some(Err(_)) => list = list.push(text(t!("daily.error")).size(TEXT_SM).style(text::danger)),
        None => list = list.push(text(t!("daily.loading")).size(TEXT_SM)),
    }
    list = list
        .push(action(t!("daily.all"), Event::All))
        .push(widgets::divider())
        .push(action(t!("daily.note"), Event::Note));
    if state.no_thread {
        list = list.push(
            text(t!("daily.select"))
                .size(TEXT_SM)
                .style(text::secondary),
        );
    }
    container(
        list.push(action(t!("daily.news"), Event::News))
            .push(widgets::divider()),
    )
    .padding(PAD_SIDE_PANEL)
    .width(Length::Fill)
    .into()
}

fn rarely_read(total: i64, read: i64) -> bool {
    total >= 5 && read <= total / 5
}

pub fn page<'a>(
    state: &'a Daily,
    page: Page,
    subscriptions: &'a [Subscription],
    focus: &Focus,
) -> Element<'a, Event> {
    let mut list = column![action(t!("daily.back"), Event::Back)]
        .spacing(SPACE_SM)
        .padding(PAD_SIDE_PANEL)
        .width(Length::Fill);
    match page {
        Page::Note => {
            list = list.push(heading(t!("daily.note")));
            if let Some(key) = &state.selected
                && let Some(note) = state.notes.get(key)
            {
                list = list
                    .push(text(&note.subject).size(TEXT_MD))
                    .push(text(t!("daily.local")).size(TEXT_SM).style(text::secondary));
                match note.status {
                    Status::Loading => list = list.push(text(t!("daily.loading"))),
                    Status::ReadFailed => {
                        list = list.push(text(t!("daily.error")).style(text::danger));
                    }
                    _ => {
                        let mut input =
                            text_input(t!("daily.write"), note.body.expose()).size(TEXT_MD);
                        if note.status != Status::Saving {
                            input = input
                                .on_input(move |value| {
                                    Event::Edit(key.clone(), RedactedString::new(value))
                                })
                                .on_submit(Event::Save(key.clone()));
                        }
                        list = list.push(input);
                        match note.status {
                            Status::Saving => list = list.push(text(t!("daily.saving"))),
                            Status::Saved => list = list.push(text(t!("daily.saved"))),
                            Status::Edited | Status::WriteFailed => {
                                if note.status == Status::WriteFailed {
                                    list = list.push(text(t!("daily.error")).style(text::danger));
                                }
                                list =
                                    list.push(action(t!("daily.save"), Event::Save(key.clone())));
                            }
                            _ => {}
                        }
                    }
                }
            }
        }
        Page::News => {
            list = list.push(heading(t!("daily.news"))).push(
                text(t!("daily.threshold"))
                    .size(TEXT_SM)
                    .style(text::secondary),
            );
            if state.news_loading {
                return list.push(text(t!("daily.loading"))).into();
            }
            if state.news_failed {
                return list
                    .push(text(t!("daily.error")).style(text::danger))
                    .into();
            }
            let mut candidates: Vec<_> = subscriptions
                .iter()
                .filter(|item| {
                    focus.allows(&item.account_id) && rarely_read(item.count, item.read_count)
                })
                .collect();
            candidates.sort_by_key(|item| {
                (
                    item.read_count * 1000 / item.count,
                    std::cmp::Reverse(item.count),
                )
            });
            if candidates.is_empty() {
                list = list.push(text(t!("daily.no_lists")).size(TEXT_SM));
            }
            for item in candidates {
                let id = (item.account_id.clone(), item.message_id.clone());
                list = list
                    .push(widgets::divider())
                    .push(heading(&item.address))
                    .push(
                        text(&item.account_email)
                            .size(TEXT_SM)
                            .style(text::secondary),
                    )
                    .push(
                        text(t!("daily.read", read = item.read_count, total = item.count))
                            .size(TEXT_SM),
                    );
                list = match item.status {
                    UnsubscribeStatus::Working => {
                        list.push(text(t!("settings.general.subscription_working")))
                    }
                    UnsubscribeStatus::Requested => {
                        list.push(text(t!("settings.general.subscription_requested")))
                    }
                    UnsubscribeStatus::Done => {
                        list.push(text(t!("settings.general.subscription_done")))
                    }
                    _ if state.confirm.as_ref() == Some(&id) => {
                        list.push(text(t!("daily.confirm")).size(TEXT_SM)).push(
                            row![
                                action(t!("daily.yes"), Event::Leave(id)),
                                action(t!("daily.cancel"), Event::Confirm(None))
                            ]
                            .spacing(SPACE_XS),
                        )
                    }
                    _ => list.push(action(
                        if matches!(item.status, UnsubscribeStatus::Failed(_)) {
                            t!("main.reading_pane.unsubscribe_retry")
                        } else {
                            t!("main.reading_pane.unsubscribe")
                        },
                        Event::Confirm(Some(id)),
                    )),
                };
            }
        }
    }
    list.into()
}

#[test]
fn newsletter_suggestions_require_enough_mail_and_low_read_share() {
    assert!(!rarely_read(4, 0));
    assert!(rarely_read(5, 1));
    assert!(!rarely_read(9, 2));
    assert!(rarely_read(10, 2));
}
