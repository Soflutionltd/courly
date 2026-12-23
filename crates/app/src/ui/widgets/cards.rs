#![allow(dead_code)]

use std::borrow::Cow;

use iced::widget::{Space, button, column, container, mouse_area, row, text};
use iced::{Alignment, Element, Length, Theme};
use rust_i18n::t;

use crate::db::{DateDisplay, Thread, ThreadMessage};
use crate::font;
use crate::icon;
use crate::ui::label_paint::LabelPaint;
use crate::ui::layout::{
    AVATAR_MESSAGE_CARD, CONVERSATION_DATE_MAX_WIDTH, CONVERSATION_GAP, Density, ICON_SM, ICON_XS,
    MESSAGE_ACTION_LABEL_WIDTH, PAD_BADGE, PAD_BODY, PAD_CONVERSATION, PAD_HTML_BODY, PAD_ICON_BTN,
    PAD_REMOTE_BANNER, SPACE_SM, SPACE_XS, SPACE_XXS, SPACE_XXXS, TEXT_LG, TEXT_MD, TEXT_SM,
    TEXT_XS, THREAD_GROUP_CHEVRON_SLOT, UNREAD_DOT_GAP, UNREAD_DOT_SIZE,
};
use crate::ui::theme::{self, RowActionTone};

use super::ActionState;
use super::avatars::{label_dot, sender_avatar};

/// The host-zone wall clock for a stored message timestamp, which is Unix
/// milliseconds (`messages.date`, `threads.last_message_at`). Card timestamps
/// are labels a user reads against their own clock; the chrono-era UTC
/// rendering (an accidental missing `with_timezone(&Local)`) was off by the
/// UTC offset for every non-UTC user.
pub(crate) fn local_dt(millis: i64) -> Option<jiff::Zoned> {
    jiff::Timestamp::from_millisecond(millis)
        .ok()
        .map(|ts| ts.to_zoned(jiff::tz::TimeZone::system()))
}

/// "Mar 12", "12 mars"; "Mar 12, 2025", "12 mars 2025" before this year.
pub(crate) fn short_date(dt: &jiff::Zoned) -> String {
    let month = crate::i18n::month_short(dt.month());
    if dt.year() == jiff::Zoned::now().year() {
        t!("main.date.short", month = month, day = dt.day()).into_owned()
    } else {
        t!(
            "main.date.short_year",
            month = month,
            day = dt.day(),
            year = dt.year()
        )
        .into_owned()
    }
}

/// "Mar 12, 2026, 10:13 AM", "12 mars 2026, 10:13".
fn medium_date_time(dt: &jiff::Zoned) -> String {
    t!(
        "main.date.medium_time",
        month = crate::i18n::month_short(dt.month()),
        day = dt.day(),
        year = dt.year(),
        time = crate::i18n::time_of_day(dt)
    )
    .into_owned()
}

/// Sender shown when a message has neither a name nor an address.
fn sender_or_unknown<'a>(name: Option<&'a str>, address: Option<&'a str>) -> Cow<'a, str> {
    name.or(address)
        .map_or_else(|| t!("main.unknown_sender"), Cow::Borrowed)
}
/// Characters of an attachment name shown in front of the line a search
/// found in it: a longer name left no room for the line on the row.
const MATCH_FILENAME_CHARS: usize = 24;
/// Characters kept from the end of a shortened name, extension included.
const MATCH_FILENAME_TAIL_CHARS: usize = 8;

/// `name` with its middle cut out when it is too long for a row.
fn short_filename(name: &str) -> Cow<'_, str> {
    let length = name.chars().count();
    if length <= MATCH_FILENAME_CHARS {
        return Cow::Borrowed(name);
    }
    let head = MATCH_FILENAME_CHARS - MATCH_FILENAME_TAIL_CHARS - 1;
    let start: String = name.chars().take(head).collect();
    let end: String = name
        .chars()
        .skip(length - MATCH_FILENAME_TAIL_CHARS)
        .collect();
    Cow::Owned(format!("{start}\u{2026}{end}"))
}
use super::highlighted::highlighted_text_body;
use super::search_highlight::highlighted_line;

#[cfg_attr(feature = "hotpath", hotpath::measure)]
/// Pin, delete or flag, from the buttons kept visible on every row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThreadRowAction {
    Pin,
    Trash,
    Flag,
    CopyCode,
}

pub(crate) fn list_code(thread: &Thread) -> Option<String> {
    if thread.is_local_draft || thread.is_held_send() {
        return None;
    }
    crate::ui::reading_pane::fresh_verification_code(
        thread.last_message_at,
        thread.subject.as_deref(),
        thread.snippet.as_deref().unwrap_or_default(),
    )
}

/// What a thread row shows beyond the thread itself.
#[derive(Clone, Copy)]
pub struct ThreadCardMarks<'b> {
    pub code_copied: ActionState,
    pub label_paints: &'b [(String, LabelPaint)],
    /// Query words to highlight; empty outside search results.
    pub highlight_terms: &'b [String],
    /// Name the row by its recipients, as Sent and Drafts do.
    pub shows_recipients: bool,
    /// The row is in the Drafts folder: a draft can only be deleted there,
    /// whether or not it has reached the server yet.
    pub in_drafts: bool,
    pub density: Density,
    pub show_message_preview: bool,
}

/// The arrow at the left of a row of a list showing conversations, as in
/// Outlook. Every row keeps its place so the rows stay aligned; only a
/// conversation of several messages has the arrow.
pub enum ConversationFold<M> {
    /// A conversation of one message: the place stays empty.
    Single,
    /// A conversation of several messages: the arrow unfolds them under the
    /// row, or folds them back when `open`.
    Toggle { open: bool, on_press: M },
}

pub fn thread_card<'a, M: Clone + 'a>(
    thread: &'a Thread,
    index: usize,
    selected: bool,
    fold: Option<ConversationFold<M>>,
    marks: ThreadCardMarks<'_>,
    (on_press, on_release, on_exit): (
        impl Fn(usize) -> M,
        impl Fn(usize) -> M,
        impl Fn(usize) -> M,
    ),
    on_action: impl Fn(usize, ThreadRowAction) -> M,
) -> Element<'a, M> {
    let ThreadCardMarks {
        code_copied,
        label_paints,
        highlight_terms,
        shows_recipients,
        in_drafts,
        density,
        show_message_preview,
    } = marks;
    let recipients = if shows_recipients {
        crate::ui::invite_card::display_names(thread.to_addresses.as_deref()).join(", ")
    } else {
        String::new()
    };
    let sender = if recipients.is_empty() {
        sender_or_unknown(thread.from_name.as_deref(), thread.from_address.as_deref())
    } else {
        Cow::Owned(recipients)
    };

    // The reply and forward marks piled up in front of a subject are not
    // shown: one arrow says what the message is.
    let (subject_kind, bare_subject) =
        crate::subject::split(thread.subject.as_deref().unwrap_or(""));
    let subject = if bare_subject.is_empty() {
        t!("main.no_subject")
    } else {
        Cow::Borrowed(bare_subject)
    };
    // Phase 7-8: when the search hit's primary match was an attachment,
    // surface that fact in the snippet slot so the user sees "matched in
    // <filename>" rather than an unrelated body snippet. Otherwise show
    // the message snippet as before.
    let attachment_match = thread.match_kind.as_ref().and_then(|mk| match mk {
        rtsk::search::MatchKind::Attachment {
            filename, snippet, ..
        } => Some((filename.as_str(), snippet.as_str())),
        _ => None,
    });
    let snippet = thread.snippet.as_deref().unwrap_or("");

    let date_str = list_date(thread.last_message_at);

    // The dot and font weight keep unread rows distinct in every palette.
    let emphasis_font = if thread.is_read {
        font::text()
    } else {
        font::text_semibold()
    };

    let subject_style: fn(&Theme) -> text::Style = if thread.is_read {
        theme::TextClass::Muted.style()
    } else {
        |theme| {
            if theme::azur::active(theme) {
                text::base(theme)
            } else {
                theme::TextClass::Accent.style()(theme)
            }
        }
    };
    let date_style: fn(&Theme) -> text::Style = if thread.is_read {
        theme::TextClass::Tertiary.style()
    } else {
        |theme| {
            if theme::azur::active(theme) {
                theme::TextClass::Tertiary.style()(theme)
            } else {
                theme::TextClass::Accent.style()(theme)
            }
        }
    };

    let mut indicators = row![].spacing(SPACE_XXS).align_y(Alignment::Center);
    if thread.is_local_draft {
        let badge = if thread.is_held_send() {
            t!("main.thread_list.sending_badge")
        } else {
            t!("main.thread_list.draft_badge")
        };
        indicators = indicators.push(
            container(
                text(badge)
                    .size(TEXT_XS)
                    .style(theme::TextClass::Accent.style()),
            )
            .padding(PAD_BADGE)
            .style(theme::ContainerClass::KeyBadge.style()),
        );
    }
    let named = if show_message_preview && snippet.is_empty() && attachment_match.is_none() {
        label_paints.len().min(2)
    } else {
        0
    };
    for (_, paint) in &label_paints[named..] {
        indicators = indicators.push(label_dot(*paint));
    }
    if thread.is_undelivered {
        indicators = indicators.push(icon::x().size(ICON_XS).style(text::danger));
    }
    if thread.is_replied {
        indicators = indicators.push(
            icon::reply()
                .size(ICON_XS)
                .style(theme::TextClass::Tertiary.style()),
        );
    }
    if thread.is_forwarded {
        indicators = indicators.push(
            icon::forward()
                .size(ICON_XS)
                .style(theme::TextClass::Tertiary.style()),
        );
    }
    if thread.has_attachments {
        indicators = indicators.push(
            icon::paperclip()
                .size(ICON_XS)
                .style(theme::TextClass::Tertiary.style()),
        );
    }
    // A thread flagged again after completion shows the flag, not the check,
    // as Outlook does.
    if thread.is_flag_complete && !thread.is_starred {
        indicators = indicators.push(icon::check().size(ICON_XS).style(text::success));
    }
    if let Some(folder) = thread.folder_name.as_deref() {
        indicators = indicators.push(
            container(
                text(folder)
                    .size(TEXT_XS)
                    .style(theme::TextClass::Tertiary.style())
                    .wrapping(text::Wrapping::None),
            )
            .padding(PAD_BADGE)
            .style(theme::ContainerClass::KeyBadge.style()),
        );
    }

    // Keep status marks visible when the third line is hidden.
    let (header_marks, preview_marks) = if show_message_preview {
        (None, Some(indicators))
    } else {
        (Some(indicators), None)
    };
    let top_row = row![
        container(highlighted_line(
            sender.clone(),
            highlight_terms,
            crate::ui::layout::TEXT_XL,
            if thread.is_read {
                font::text()
            } else {
                font::text_bold()
            },
            text::base,
        ))
        .width(Length::Fill)
        .clip(true),
        header_marks,
        container(
            text(date_str)
                .wrapping(text::Wrapping::None)
                .size(TEXT_SM)
                .font(font::text())
                .style(date_style)
        ),
    ]
    .spacing(SPACE_XS)
    .align_y(Alignment::Center);

    let trash = row_action(
        icon::trash(),
        RowActionTone::Danger,
        false,
        on_action(index, ThreadRowAction::Trash),
    );
    // A draft can only be deleted: pinning or flagging is for received and
    // sent conversations. Every row of Drafts shows the same single action,
    // so a draft already on the server does not grow two more buttons than
    // its neighbours.
    let actions = if thread.is_held_send() {
        // Not a stored message yet: opening the row takes it back, and
        // nothing else can act on it.
        row![]
    } else if thread.is_local_draft || in_drafts {
        row![trash]
    } else {
        row![
            row_action(
                icon::pin(),
                RowActionTone::Accent,
                thread.is_pinned,
                on_action(index, ThreadRowAction::Pin),
            ),
            trash,
            row_action(
                icon::flag(),
                RowActionTone::Warning,
                thread.is_starred,
                on_action(index, ThreadRowAction::Flag),
            ),
        ]
    }
    .spacing(SPACE_XXXS)
    .align_y(Alignment::Center);

    let subject_row = row![
        subject_mark(subject_kind, ICON_XS),
        container(highlighted_line(
            subject,
            highlight_terms,
            crate::ui::layout::TEXT_XL,
            emphasis_font,
            subject_style,
        ))
        .width(Length::Fill)
        .clip(true),
        actions,
    ]
    .spacing(SPACE_XS)
    .align_y(Alignment::Center);

    // Phase 7-8: branch the snippet slot. Attachment matches show
    // "in {filename}: {fragment}" (filename italicised, fragment plain)
    // so the user can connect the search hit to the matching file.
    // Other matches show the message snippet as before.
    let snippet_slot: Element<'_, _> = if !show_message_preview {
        Space::new().into()
    } else if named > 0 {
        let mut pills = row![].spacing(SPACE_XXS);
        for (name, paint) in &label_paints[..named] {
            let paint = *paint;
            pills = pills.push(
                container(
                    row![
                        icon::folder().size(ICON_XS).color(paint.fg()),
                        text(name.clone())
                            .size(TEXT_SM)
                            .wrapping(text::Wrapping::None)
                            .color(paint.fg())
                    ]
                    .align_y(Alignment::Center)
                    .spacing(SPACE_XXS),
                )
                .padding(PAD_BADGE)
                .style(move |_| container::Style {
                    background: Some(paint.bg().into()),
                    border: iced::border::rounded(crate::ui::layout::RADIUS_SM),
                    ..Default::default()
                }),
            );
        }
        container(pills).width(Length::Fill).clip(true).into()
    } else if let Some((filename, attachment_snippet)) = attachment_match {
        container(
            row![
                text(t!(
                    "main.search.attachment_match",
                    filename = short_filename(filename)
                ))
                .size(TEXT_SM)
                .style(text::secondary)
                .font(font::text_italic())
                .wrapping(text::Wrapping::None),
                highlighted_line(
                    Cow::Borrowed(attachment_snippet),
                    highlight_terms,
                    TEXT_SM,
                    font::text(),
                    text::secondary,
                ),
            ]
            .align_y(Alignment::Center),
        )
        .width(Length::Fill)
        .clip(true)
        .into()
    } else {
        container(highlighted_line(
            Cow::Borrowed(snippet),
            highlight_terms,
            TEXT_LG,
            font::text(),
            text::secondary,
        ))
        .width(Length::Fill)
        .clip(true)
        .into()
    };

    let snippet_slot = if show_message_preview
        && !in_drafts
        && !shows_recipients
        && let Some(code) = list_code(thread)
    {
        container(
            button(
                row![
                    if code_copied == ActionState::Confirmed {
                        icon::check()
                    } else {
                        icon::copy()
                    }
                    .size(ICON_SM),
                    text(match code_copied {
                        ActionState::Confirmed => t!("main.reading_pane.code_copied"),
                        ActionState::Failed => t!("main.reading_pane.copy_failed"),
                        ActionState::Idle => Cow::Owned(code),
                    })
                    .size(TEXT_MD)
                ]
                .spacing(SPACE_XXS)
                .align_y(Alignment::Center),
            )
            .style(
                if code_copied == ActionState::Confirmed {
                    theme::ButtonClass::Confirmed
                } else {
                    theme::ButtonClass::Chip { active: true }
                }
                .style(),
            )
            .padding(PAD_BADGE)
            .on_press(on_action(index, ThreadRowAction::CopyCode)),
        )
        .width(Length::Fill)
        .into()
    } else {
        snippet_slot
    };
    let snippet_row = preview_marks.map(|marks| {
        row![snippet_slot, marks]
            .spacing(SPACE_XS)
            .align_y(Alignment::Center)
    });

    let text_content = column![top_row, subject_row, snippet_row]
        .spacing(density.thread_card_line_gap())
        .width(Length::Fill);

    // A row that names its recipients has no single address to picture.
    let pictured_address = if shows_recipients {
        None
    } else {
        thread.from_address.as_deref()
    };
    let avatar = sender_avatar(&sender, pictured_address, density.thread_card_avatar());

    let unread_dot: Element<'a, M> = if thread.is_read {
        Space::new().width(UNREAD_DOT_SIZE).into()
    } else {
        container(Space::new())
            .width(UNREAD_DOT_SIZE)
            .height(UNREAD_DOT_SIZE)
            .style(theme::ContainerClass::UnreadDot.style())
            .into()
    };

    let fold_slot: Option<Element<'a, M>> = fold.map(|fold| {
        let slot = container(match fold {
            ConversationFold::Single => Element::from(Space::new()),
            ConversationFold::Toggle { open, on_press } => {
                let chevron = if open {
                    icon::chevron_down()
                } else {
                    icon::chevron_right()
                };
                button(
                    chevron
                        .size(ICON_XS)
                        .style(theme::TextClass::Tertiary.style()),
                )
                .on_press(on_press)
                .padding(0)
                .style(theme::ButtonClass::Ghost.style())
                .into()
            }
        })
        .width(THREAD_GROUP_CHEVRON_SLOT)
        .align_x(Alignment::Center);
        slot.into()
    });

    let content = row![
        row![fold_slot, unread_dot, avatar]
            .spacing(UNREAD_DOT_GAP)
            .align_y(Alignment::Center),
        text_content
    ]
    .spacing(SPACE_SM)
    .align_y(Alignment::Center);

    // The press goes to the inner area, so a row can start a drag; a click
    // is a release on the row pressed. The button only gives the styling.
    let card_padding = density.thread_card_padding();
    let hit = mouse_area(
        container(content)
            .padding(iced::Padding {
                left: UNREAD_DOT_GAP,
                ..card_padding
            })
            .align_y(if show_message_preview {
                Alignment::Start
            } else {
                Alignment::Center
            })
            .height(density.thread_card_height())
            .width(Length::Fill),
    )
    .on_press(on_press(index))
    .on_release(on_release(index))
    .on_exit(on_exit(index));
    let tile = button(hit)
        .on_press(on_release(index))
        .padding(0)
        .style(
            theme::ButtonClass::ThreadCard {
                selected,
                starred: thread.is_starred,
            }
            .style(),
        )
        .width(Length::Fill);
    tile.into()
}

/// The date of a row of the mail list: the time today, the day this week,
/// the date before.
fn list_date(millis: Option<i64>) -> String {
    millis
        .and_then(|ts| {
            local_dt(ts).map(|dt| {
                let diff = jiff::Timestamp::now().duration_since(dt.timestamp());
                if diff.as_hours() < 24 {
                    crate::i18n::time_of_day(&dt)
                } else if diff.as_hours() < 24 * 7 {
                    crate::i18n::weekday_short(dt.weekday().to_monday_zero_offset().unsigned_abs())
                } else {
                    short_date(&dt)
                }
            })
        })
        .unwrap_or_default()
}

/// One message of a conversation, unfolded under the conversation's row as
/// in Outlook: smaller, its text aligned with the row's, its sender and
/// date, the start of its text and, when it is filed in another folder than
/// the one open, that folder. `message` is a row standing for that message.
pub fn conversation_message_row<'a, M: Clone + 'a>(
    message: &'a Thread,
    selected: bool,
    density: Density,
    show_message_preview: bool,
    on_press: M,
) -> Element<'a, M> {
    let sender = sender_or_unknown(
        message.from_name.as_deref(),
        message.from_address.as_deref(),
    );
    let emphasis_font = if message.is_read {
        font::text()
    } else {
        font::text_bold()
    };
    let folder = message.folder_name.as_deref().map(|folder| {
        container(
            text(folder)
                .size(TEXT_XS)
                .style(theme::TextClass::Tertiary.style())
                .wrapping(text::Wrapping::None),
        )
        .padding(PAD_BADGE)
        .style(theme::ContainerClass::KeyBadge.style())
    });
    let top_row = row![
        container(
            text(sender.into_owned())
                .size(TEXT_SM)
                .font(emphasis_font)
                .style(text::base)
                .wrapping(text::Wrapping::None),
        )
        .width(Length::Fill)
        .clip(true),
        container(
            text(list_date(message.last_message_at))
                .size(TEXT_XS)
                .style(theme::TextClass::Tertiary.style()),
        ),
    ]
    .spacing(SPACE_XS)
    .align_y(Alignment::Center);
    let snippet_row = row![
        container(
            text(if show_message_preview {
                Cow::Borrowed(message.snippet.as_deref().unwrap_or_default())
            } else {
                message
                    .subject
                    .as_deref()
                    .filter(|subject| !subject.is_empty())
                    .map_or_else(|| t!("main.no_subject"), Cow::Borrowed)
            })
            .size(TEXT_SM)
            .style(text::secondary)
            .wrapping(text::Wrapping::None),
        )
        .width(Length::Fill)
        .clip(true),
        folder,
    ]
    .spacing(SPACE_XS)
    .align_y(Alignment::Center);

    // The text starts where the conversation row's text does: after the
    // arrow, the unread dot and the avatar.
    let indent = THREAD_GROUP_CHEVRON_SLOT
        + UNREAD_DOT_GAP
        + UNREAD_DOT_SIZE
        + UNREAD_DOT_GAP
        + density.thread_card_avatar()
        + SPACE_SM;
    let card_padding = density.thread_card_padding();
    button(
        container(
            column![top_row, snippet_row]
                .spacing(SPACE_XXXS)
                .width(Length::Fill),
        )
        .padding(iced::Padding {
            left: UNREAD_DOT_GAP + indent,
            top: SPACE_XXS,
            bottom: SPACE_XXS,
            ..card_padding
        })
        .width(Length::Fill),
    )
    .on_press(on_press)
    .padding(0)
    .style(
        theme::ButtonClass::ThreadCard {
            selected,
            starred: false,
        }
        .style(),
    )
    .width(Length::Fill)
    .into()
}

/// One of the pin, delete and flag buttons kept visible on every row.
fn row_action<'a, M: Clone + 'a>(
    ico: iced::widget::Text<'a>,
    tone: RowActionTone,
    active: bool,
    on_press: M,
) -> Element<'a, M> {
    button(container(ico.size(ICON_SM)))
        .on_press(on_press)
        .padding(SPACE_XXXS)
        .style(theme::ButtonClass::RowAction { tone, active }.style())
        .into()
}

pub fn folded_message_card<'a, M: Clone + 'a>(msg: &'a ThreadMessage, toggle: M) -> Element<'a, M> {
    let sender = sender_or_unknown(msg.from_name.as_deref(), msg.from_address.as_deref());
    let avatar = sender_avatar(&sender, msg.from_address.as_deref(), AVATAR_MESSAGE_CARD);
    folded_card(
        avatar,
        sender,
        msg.snippet.as_deref(),
        list_date(msg.date),
        toggle,
    )
}

fn folded_card<'a, M: Clone + 'a>(
    avatar: Element<'a, M>,
    sender: Cow<'a, str>,
    snippet: Option<&'a str>,
    date: String,
    toggle: M,
) -> Element<'a, M> {
    // Let long names and dates compete for the summary, never the chevron.
    let summary = row![
        text(sender)
            .size(TEXT_LG)
            .font(font::text_semibold())
            .width(Length::Shrink.max(180))
            .wrapping(text::Wrapping::None)
            .ellipsis(text::Ellipsis::End),
        text(snippet.unwrap_or_default())
            .size(TEXT_LG)
            .style(text::secondary)
            .width(Length::Fill)
            .wrapping(text::Wrapping::None)
            .ellipsis(text::Ellipsis::End),
        text(date)
            .width(Length::Shrink.max(CONVERSATION_DATE_MAX_WIDTH))
            .wrapping(text::Wrapping::None)
            .ellipsis(text::Ellipsis::End)
            .size(TEXT_MD)
            .style(text::secondary),
    ]
    .spacing(SPACE_SM)
    .align_y(Alignment::Center);
    let line = row![
        avatar,
        container(summary).width(Length::Fill).clip(true),
        container(icon::chevron_down().size(ICON_SM)).padding(PAD_ICON_BTN),
    ]
    .spacing(SPACE_SM)
    .align_y(Alignment::Center);
    button(message_card_frame(line.into()))
        .padding(0)
        .width(Length::Fill)
        .style(theme::ButtonClass::BareTransparent.style())
        .on_press(toggle)
        .into()
}

pub fn message_card<'a, M: 'a>(thread: &'a Thread) -> Element<'a, M> {
    let sender = sender_or_unknown(thread.from_name.as_deref(), thread.from_address.as_deref());

    let avatar = sender_avatar(&sender, thread.from_address.as_deref(), AVATAR_MESSAGE_CARD);
    let date_str = thread
        .last_message_at
        .and_then(|ts| {
            local_dt(ts).map(|dt| {
                t!(
                    "main.date.full_time",
                    weekday = crate::i18n::weekday_short(
                        dt.weekday().to_monday_zero_offset().unsigned_abs()
                    ),
                    month = crate::i18n::month_short(dt.month()),
                    day = dt.day(),
                    year = dt.year(),
                    time = crate::i18n::time_of_day(&dt)
                )
                .into_owned()
            })
        })
        .unwrap_or_default();

    let header = row![
        avatar,
        column![
            row![
                text(sender).size(TEXT_LG).style(text::base),
                Space::new().width(Length::Fill),
                text(date_str)
                    .size(TEXT_SM)
                    .style(theme::TextClass::Tertiary.style()),
            ],
            text(thread.from_address.as_deref().unwrap_or(""))
                .size(TEXT_SM)
                .style(theme::TextClass::Tertiary.style()),
        ]
        .spacing(SPACE_XXXS)
        .width(Length::Fill),
    ]
    .spacing(SPACE_SM)
    .align_y(Alignment::Start);

    let body_text = thread
        .snippet
        .as_deref()
        .map_or_else(|| t!("main.no_preview"), Cow::Borrowed);
    let body = container(text(body_text).size(TEXT_LG).style(text::secondary)).padding(PAD_BODY);

    container(column![header, body].spacing(SPACE_XS))
        .padding(PAD_CONVERSATION)
        .width(Length::Fill)
        .style(theme::ContainerClass::MessageCard.style())
        .into()
}

#[cfg_attr(feature = "hotpath", hotpath::measure)]
#[allow(clippy::too_many_arguments)]
pub fn conversation_cards<'a, M: Clone + 'a>(
    folded: Option<Element<'a, M>>,
    msg: &'a ThreadMessage,
    mailbox: Option<&str>,
    index: usize,
    date_display: DateDisplay,
    compact: bool,
    first_message_date: Option<i64>,
    search_highlight_terms: &'a [String],
    // The state of leaving the list, the address a mail goes to when the
    // list is left by mail, and the message that leaves it.
    unsubscribe: Option<UnsubscribeButton<M>>,
    verification_code: Option<Element<'a, M>>,
    // What says the sender or a clicked link is not what it seems.
    security: Vec<Element<'a, M>>,
    invite: Option<Element<'a, M>>,
    attachments: Option<Element<'a, M>>,
    html_body: Option<crate::ui::mail_body::BodyCards<'a, M>>,
    quoted_senders: Vec<Option<QuotedSender>>,
    // The attachments of each quoted message, by its position, when known.
    quoted_attachments: Vec<Option<Element<'a, M>>>,
    body_tone: Option<(bool, M)>,
    translate: Option<TranslateButton<M>>,
    on_link: impl Fn(String) -> M + 'a,
    on_write: impl Fn(String) -> M,
    on_pop_out: impl Fn(usize) -> M,
    on_reply: impl Fn(usize) -> M,
    on_reply_all: impl Fn(usize) -> M,
    on_forward: impl Fn(usize) -> M,
    on_edit_contact: impl Fn(String) -> M + 'a,
    on_create_event: impl Fn(usize) -> M,
    on_note_commitment: impl Fn(usize) -> M,
    on_recipients: impl Fn(usize, Option<usize>) -> (bool, M),
    on_quote_action: impl Fn(usize, usize, QuoteAction) -> M,
    quote_state: impl Fn(usize) -> (bool, M, Option<crate::ui::motion::Slide>),
    motion: Option<crate::ui::motion::Slide>,
    toggle: M,
) -> Element<'a, M> {
    let (html_message, quoted) = match html_body {
        Some(cards) => (Some(cards.message), cards.quoted),
        None => (None, Vec::new()),
    };
    let showing_original = body_tone.as_ref().is_some_and(|(original, _)| *original);
    let body_class = if showing_original {
        theme::ContainerClass::EmailBodyOriginal
    } else {
        theme::ContainerClass::EmailBody
    };
    // A transfer belongs to the message that carried it. Earlier replies
    // are independent cards even when this message is folded.
    let shown = quotes_shown(&quoted_senders, quoted.len());
    let mut forwards = Vec::new();
    let mut history = Vec::new();
    let mut senders = quoted_senders.into_iter();
    let mut quoted_attachments = quoted_attachments.into_iter();
    for (position, quoted_message) in quoted.into_iter().enumerate().take(shown) {
        let sender = senders.next().flatten();
        let attachments = quoted_attachments.next().flatten();
        let forwarded = quoted_message
            .header
            .is_some_and(|header| header.forwarded_subject.is_some());
        let view = foldable_quote(
            sender,
            attachments,
            quoted_message,
            body_class,
            quote_state(position),
            &on_write,
            || {
                let actions = QuoteActions {
                    compact,
                    reply: on_quote_action(index, position, QuoteAction::Reply),
                    reply_all: on_quote_action(index, position, QuoteAction::ReplyAll),
                    forward: on_quote_action(index, position, QuoteAction::Forward),
                    create_event: on_quote_action(index, position, QuoteAction::CreateEvent),
                    note_commitment: on_quote_action(index, position, QuoteAction::NoteCommitment),
                    pop_out: on_quote_action(index, position, QuoteAction::PopOut),
                };
                (Some(on_recipients(index, Some(position))), Some(actions))
            },
        );
        if forwarded && history.is_empty() {
            forwards.push(view);
        } else {
            history.push(if forwarded {
                message_card_frame(view)
            } else {
                view
            });
        }
    }
    let with_history = |card: Element<'a, M>| -> Element<'a, M> {
        if history.is_empty() {
            card
        } else {
            column![card]
                .extend(history)
                .spacing(CONVERSATION_GAP)
                .width(Length::Fill)
                .into()
        }
    };
    if let Some(card) = folded {
        return with_history(card);
    }

    let sender_name = sender_or_unknown(msg.from_name.as_deref(), msg.from_address.as_deref());
    let sender_email_str = msg.from_address.as_deref().unwrap_or("");

    let avatar = sender_avatar(
        &sender_name,
        msg.from_address.as_deref(),
        AVATAR_MESSAGE_CARD,
    );
    let date_str = format_message_date(msg.date, first_message_date, date_display);

    let pop_out_btn = button(icon::external_link().size(ICON_SM).style(text::secondary))
        .on_press(on_pop_out(index))
        .padding(PAD_ICON_BTN)
        .style(theme::ButtonClass::Ghost.style());

    let sender_element = sender_identity(
        sender_name,
        sender_email_str,
        Some(on_edit_contact(sender_email_str.to_owned())),
        &on_write,
    );
    let tone_button = body_tone.map(|(original, on_press)| {
        let ico = if original { icon::moon() } else { icon::sun() };
        header_icon_button(ico, on_press)
    });
    let translate_button = translate.map(|translate| {
        let globe = icon::globe().size(ICON_SM);
        let globe = if translate.showing_translation {
            globe.style(theme::TextClass::Accent.style())
        } else {
            globe.style(text::secondary)
        };
        let pressable = button(globe)
            .on_press_maybe(translate.on_press)
            .padding(PAD_ICON_BTN)
            .style(theme::ButtonClass::Ghost.style());
        // A right click opens the menu of the other languages. No tooltip:
        // a click translates and a second click brings the original back.
        let trigger: Element<'a, M> = match translate.on_right_press {
            Some(on_right_press) => iced::widget::mouse_area(pressable)
                .on_right_press(on_right_press)
                .into(),
            None => pressable.into(),
        };
        match translate.menu {
            Some(menu) => {
                let languages = super::format_menus::language_menu(
                    &crate::translate::menu_languages(),
                    menu.suggested.as_deref().map(|code| {
                        (
                            code,
                            t!("main.reading_pane.translate_your_language").into_owned(),
                        )
                    }),
                    menu.checked.as_deref(),
                    move |code| (menu.on_choose)(code),
                    menu.on_download,
                );
                crate::ui::anchored_overlay::anchored_overlay(trigger)
                    .popup(languages)
                    .on_dismiss(menu.on_dismiss)
                    .popup_width(crate::ui::layout::SIDEBAR_MIN_WIDTH)
                    .into()
            }
            None => trigger,
        }
    });
    let message_actions = row![
        translate_button,
        tone_button,
        header_icon_button(icon::reply(), on_reply(index)),
        header_icon_button(icon::reply_all(), on_reply_all(index)),
        header_icon_button(icon::forward(), on_forward(index)),
        header_icon_button(icon::calendar(), on_create_event(index)),
        header_icon_button(icon::check(), on_note_commitment(index)),
    ]
    .spacing(SPACE_XXXS)
    .align_y(Alignment::Center);

    let mut state_indicators = row![].spacing(SPACE_XXS).align_y(Alignment::Center);
    if msg.is_replied {
        state_indicators = state_indicators.push(
            icon::reply()
                .size(ICON_XS)
                .style(theme::TextClass::Tertiary.style()),
        );
    }
    if msg.is_forwarded {
        state_indicators = state_indicators.push(
            icon::forward()
                .size(ICON_XS)
                .style(theme::TextClass::Tertiary.style()),
        );
    }

    let to_row = crate::ui::recipients::line(
        msg.to_addresses.as_deref(),
        msg.cc_addresses.as_deref(),
        mailbox,
        Some(on_recipients(index, None)),
        &on_write,
    );
    let date = text(date_str)
        .width(Length::Shrink.max(CONVERSATION_DATE_MAX_WIDTH))
        .wrapping(text::Wrapping::None)
        .ellipsis(text::Ellipsis::End)
        .size(TEXT_SM)
        .style(theme::TextClass::Tertiary.style());
    let mut name_row = row![
        container(sender_element).width(Length::Fill).clip(true),
        state_indicators
    ]
    .align_y(Alignment::Center)
    .spacing(SPACE_XS);
    let mut below = None;
    if compact {
        below = Some(
            row![date, message_actions]
                .spacing(SPACE_XS)
                .align_y(Alignment::Center)
                .wrap(),
        );
    } else {
        name_row = name_row.push(date).push(message_actions);
    }
    let name_row = name_row
        .push(pop_out_btn)
        .push(header_icon_button(icon::chevron_up(), toggle.clone()));
    let header = row![
        avatar,
        column![name_row, to_row, below]
            .spacing(SPACE_XXXS)
            .width(Length::Fill)
    ]
    .spacing(SPACE_SM)
    .align_y(Alignment::Start);

    let body_inner: Element<'_, M> = if let Some(rendered) = html_message {
        container(rendered).padding(PAD_HTML_BODY).into()
    } else if let Some(display) = msg.body_text.as_deref().or(msg.snippet.as_deref()) {
        if search_highlight_terms.is_empty() {
            container(super::linked_text(display, TEXT_LG, on_link))
                .padding(PAD_BODY)
                .into()
        } else {
            container(highlighted_text_body::<M>(display, search_highlight_terms))
                .padding(PAD_BODY)
                .into()
        }
    } else {
        container(text(t!("main.no_preview")).size(TEXT_LG))
            .padding(PAD_BODY)
            .into()
    };

    let body: Element<'_, M> = container(body_inner)
        .width(Length::Fill)
        .style(body_class.style())
        .into();

    let mut card_content = column![].spacing(SPACE_XS);
    for banner in security {
        card_content = card_content.push(banner);
    }
    if let Some(action) = unsubscribe {
        card_content = card_content.push(unsubscribe_button(action));
    }
    if let Some(verification_code) = verification_code {
        card_content = card_content.push(verification_code);
    }
    if let Some(invite) = invite {
        card_content = card_content.push(invite);
    }
    if let Some(attachments) = attachments {
        card_content = card_content.push(attachments);
    }
    card_content = card_content.push(body).extend(forwards);

    with_history(sliding_frame(
        header.into(),
        toggle,
        card_content.into(),
        motion,
    ))
}

/// The same foldable quote in a conversation, a reader tab or a separate window.
pub(crate) fn foldable_quote<'a, M: Clone + 'a>(
    sender: Option<QuotedSender>,
    attachments: Option<Element<'a, M>>,
    quoted_message: crate::ui::mail_body::QuotedCard<'a, M>,
    body_class: theme::ContainerClass,
    (open, toggle_quote, slide): (bool, M, Option<crate::ui::motion::Slide>),
    on_write: &dyn Fn(String) -> M,
    controls: impl FnOnce() -> (Option<(bool, M)>, Option<QuoteActions<M>>),
) -> Element<'a, M> {
    if let Some(subject) = quoted_message
        .header
        .and_then(|header| header.forwarded_subject.as_deref())
        && let Some(author) = sender.as_ref()
    {
        let summary = if subject.is_empty() {
            author.name.clone()
        } else {
            format!("{} · {subject}", author.name)
        };
        let full_header = match &author.date {
            Some(date) => format!("{summary}\n{date}"),
            None => summary.clone(),
        };
        let chevron = if open {
            icon::chevron_up()
        } else {
            icon::chevron_down()
        };
        let bar = button(
            row![
                icon::forward()
                    .size(ICON_SM)
                    .style(theme::TextClass::Accent.style()),
                text(t!("main.reading_pane.forwarded"))
                    .size(TEXT_MD)
                    .style(theme::TextClass::Accent.style()),
                text(summary)
                    .style(text::base)
                    .width(Length::FillPortion(3))
                    .size(TEXT_MD)
                    .wrapping(text::Wrapping::None)
                    .ellipsis(text::Ellipsis::End),
                author.date.clone().map(|date| text(date)
                    .align_x(Alignment::End)
                    .width(Length::FillPortion(1))
                    .size(TEXT_SM)
                    .wrapping(text::Wrapping::None)
                    .ellipsis(text::Ellipsis::End)
                    .style(text::secondary)),
                chevron.size(ICON_SM).style(text::secondary),
            ]
            .align_y(Alignment::Center)
            .spacing(SPACE_XS),
        )
        .width(Length::Fill)
        .padding(SPACE_XS)
        .on_press(toggle_quote)
        .style(theme::ButtonClass::Nav { active: open }.style());
        let bar = iced::widget::tooltip(
            bar,
            container(text(full_header).size(TEXT_SM))
                .width(Length::Shrink.max(crate::ui::layout::HELP_TOOLTIP_WIDTH))
                .padding(PAD_BADGE)
                .style(theme::ContainerClass::MessageCard.style()),
            iced::widget::tooltip::Position::Bottom,
        );
        let mut content = column![
            iced::widget::rule::horizontal(1).style(theme::RuleClass::Subtle.style()),
            bar
        ]
        .spacing(SPACE_XS);
        if open {
            let identity = sender_identity(
                author.name.clone().into(),
                author.address.as_deref().unwrap_or_default(),
                None,
                on_write,
            );
            let recipients = crate::ui::recipients::line(
                author.recipients.as_deref(),
                author.copies.as_deref(),
                None,
                controls().0,
                on_write,
            );
            let body = container(container(quoted_message.body).padding(PAD_HTML_BODY))
                .width(Length::Fill)
                .style(body_class.style());
            content = content
                .push(column![identity, recipients].spacing(SPACE_XXXS))
                .push(attachments)
                .push(body);
        }
        return content.into();
    }
    if !open && slide.is_none() {
        let name = sender
            .as_ref()
            .map(|s| s.name.clone())
            .unwrap_or_else(|| sender_or_unknown(None, None).into_owned());
        let address = sender.as_ref().and_then(|s| s.address.as_deref());
        return folded_card(
            sender_avatar(&name, address, AVATAR_MESSAGE_CARD),
            name.into(),
            quoted_message.snippet,
            sender.and_then(|s| s.date).unwrap_or_default(),
            toggle_quote,
        );
    }
    let header: Element<'a, M> = match sender {
        Some(author) => {
            let (recipients, actions) = controls();
            quoted_header(
                author,
                recipients,
                on_write,
                actions,
                Some(toggle_quote.clone()),
            )
        }
        None => row![
            text(sender_or_unknown(None, None))
                .width(Length::Fill)
                .size(TEXT_LG),
            header_icon_button(icon::chevron_up(), toggle_quote.clone()),
        ]
        .align_y(Alignment::Center)
        .into(),
    };
    let body = container(container(quoted_message.body).padding(PAD_HTML_BODY))
        .width(Length::Fill)
        .style(body_class.style());
    sliding_frame(
        header,
        toggle_quote,
        column![attachments, body].spacing(SPACE_XS).into(),
        slide,
    )
}

// Buttons inside the header consume their own clicks first. The remaining
// surface, including its padding, toggles this card only.
fn sliding_frame<'a, M: Clone + 'a>(
    header: Element<'a, M>,
    toggle: M,
    content: Element<'a, M>,
    slide: Option<crate::ui::motion::Slide>,
) -> Element<'a, M> {
    let header = button(header)
        .on_press(toggle)
        .width(Length::Fill)
        .padding(iced::Padding {
            bottom: SPACE_XS,
            ..PAD_CONVERSATION
        })
        .style(theme::ButtonClass::BareTransparent.style());
    let body = container(content)
        .width(Length::Fill)
        .padding(iced::Padding {
            top: 0.,
            ..PAD_CONVERSATION
        });
    let content = column![header, body].width(Length::Fill).into();
    let height = AVATAR_MESSAGE_CARD + PAD_CONVERSATION.top + PAD_CONVERSATION.bottom;
    container(match slide {
        Some(slide) => slide.vertical(content, height),
        None => content,
    })
    .width(Length::Fill)
    .style(theme::ContainerClass::MessageCard.style())
    .into()
}

/// How many of a message's quotes get a card under it: the ones before the
/// first the conversation holds. That message has its own card further
/// down, and the older ones it quotes in turn are shown under that card;
/// left under this one, they would sit above a message written after them.
fn quotes_shown(senders: &[Option<QuotedSender>], quotes: usize) -> usize {
    senders
        .iter()
        .position(|sender| {
            sender
                .as_ref()
                .is_some_and(|sender| sender.message.is_some())
        })
        .unwrap_or(quotes)
}

/// A click on the sender address starts a message to it.
pub fn sender_address<'a, M: Clone + 'a>(
    address: &str,
    on_write: &dyn Fn(String) -> M,
) -> Element<'a, M> {
    let label = text(address.to_owned())
        .wrapping(text::Wrapping::None)
        .ellipsis(text::Ellipsis::End)
        .size(TEXT_SM)
        .style(theme::TextClass::Tertiary.style());
    if address.is_empty() {
        return label.into();
    }
    iced::widget::tooltip(
        button(label)
            .on_press(on_write(address.to_owned()))
            .padding(0)
            .style(theme::ButtonClass::BareTransparent.style()),
        container(text(address.to_owned()).size(TEXT_SM))
            .padding(PAD_BADGE)
            .style(theme::ContainerClass::MessageCard.style()),
        iced::widget::tooltip::Position::Bottom,
    )
    .into()
}

pub fn sender_identity<'a, M: Clone + 'a>(
    name: Cow<'a, str>,
    address: &str,
    contact: Option<M>,
    on_write: &dyn Fn(String) -> M,
) -> Element<'a, M> {
    let repeated = name.eq_ignore_ascii_case(address);
    let action = if repeated && !address.is_empty() {
        Some(on_write(address.to_owned()))
    } else {
        contact
    };
    let label = text(name)
        .wrapping(text::Wrapping::None)
        .ellipsis(text::Ellipsis::End)
        .size(TEXT_LG)
        .font(font::text_semibold())
        .style(text::base);
    let name: Element<'a, M> = match action {
        Some(action) => button(label)
            .on_press(action)
            .padding(0)
            .style(theme::ButtonClass::BareTransparent.style())
            .into(),
        None => label.into(),
    };
    if repeated || address.is_empty() {
        return name;
    }
    row![
        container(name).width(Length::Shrink.max(crate::ui::layout::CONVERSATION_NAME_MAX_WIDTH)),
        sender_address(address, on_write)
    ]
    .spacing(SPACE_XS)
    .align_y(Alignment::Center)
    .into()
}

/// The frame and padding every message of a conversation is shown in.
pub fn message_card_frame<'a, M: 'a>(content: Element<'a, M>) -> Element<'a, M> {
    container(content)
        .padding(PAD_CONVERSATION)
        .width(Length::Fill)
        .style(theme::ContainerClass::MessageCard.style())
        .into()
}

/// The card of a quoted message: its header when it is known, then its
/// body on the page colour `body_class` paints. With `on_recipients` the
/// count of the recipients not named opens their full list, and a press on
/// an address writes to it through `on_write`. `attachments` are the
/// files that message carried, shown under its header as on a message.
/// With `actions` its header carries, next to the date, the same buttons as
/// a message of the conversation.
pub fn quoted_message_card<'a, M: Clone + 'a>(
    sender: Option<QuotedSender>,
    attachments: Option<Element<'a, M>>,
    body: Element<'a, M>,
    body_class: theme::ContainerClass,
    on_recipients: Option<(bool, M)>,
    on_write: &dyn Fn(String) -> M,
    actions: Option<QuoteActions<M>>,
) -> Element<'a, M> {
    let body = container(container(body).padding(PAD_HTML_BODY))
        .width(Length::Fill)
        .style(body_class.style());
    let header = sender.map(|sender| quoted_header(sender, on_recipients, on_write, actions, None));
    message_card_frame(column![header, attachments, body].spacing(SPACE_XS).into())
}

/// What a button of a quoted message's card does to that message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuoteAction {
    Reply,
    ReplyAll,
    Forward,
    /// Create a calendar event from it.
    CreateEvent,
    /// Write a commitment down from it.
    NoteCommitment,
    /// Open it in a window of its own.
    PopOut,
}

/// What each button of a quoted message's card sends.
pub struct QuoteActions<M> {
    pub compact: bool,
    pub reply: M,
    pub reply_all: M,
    pub forward: M,
    pub create_event: M,
    pub note_commitment: M,
    pub pop_out: M,
}

/// The arrow that stands for the reply or forward marks of a subject, which
/// are not shown: nothing for a subject that had none.
pub fn subject_mark<'a, M: 'a>(
    kind: crate::subject::SubjectKind,
    size: f32,
) -> Option<Element<'a, M>> {
    use crate::subject::SubjectKind;
    let arrow = match kind {
        SubjectKind::Plain => return None,
        SubjectKind::Reply => icon::reply(),
        SubjectKind::Forward => icon::forward(),
    };
    Some(
        container(arrow.size(size).style(theme::TextClass::Tertiary.style()))
            .align_y(Alignment::Center)
            .into(),
    )
}

/// Who wrote a quoted message, when and to whom, as its card shows it.
pub struct QuotedSender {
    pub name: String,
    pub address: Option<String>,
    pub date: Option<String>,
    pub recipients: Option<String>,
    /// Who it was copied to.
    pub copies: Option<String>,
    /// Its place in the conversation, when the conversation holds it.
    pub message: Option<usize>,
}

impl QuotedSender {
    /// The header as the mail quoting the message wrote it.
    pub fn from_header(header: &mail_html::QuoteHeader) -> Self {
        Self {
            name: header
                .name
                .clone()
                .or_else(|| header.address.clone())
                .unwrap_or_default(),
            address: header.address.clone(),
            date: header.date.clone(),
            recipients: header.to.clone(),
            copies: header.cc.clone(),
            message: None,
        }
    }
}

/// The header of the `position`-th message quoted by message `index` of a
/// conversation, newest first.
///
/// A reply quotes the messages before it in order, so that quote is the
/// message `position + 1` places further down: when its sender is the one
/// the quote names, the conversation's own record is shown, complete and
/// dated like every other message. Otherwise, as for a message the
/// conversation does not hold, the header is what the quoting mail wrote.
pub fn quoted_sender(
    messages: &[ThreadMessage],
    index: usize,
    position: usize,
    header: &mail_html::QuoteHeader,
    date_display: DateDisplay,
) -> QuotedSender {
    if header.forwarded_subject.is_some() {
        return QuotedSender::from_header(header);
    }
    let next = index + position + 1;
    // The message the quote most likely is, one place down per quote. When
    // the conversation holds other messages in between (the reader's own
    // replies, a message filed elsewhere), the quote is looked for among
    // all the older ones, by its sender and the time its header gives.
    let place = if messages
        .get(next)
        .is_some_and(|message| wrote_the_quote(message, header))
    {
        Some(next)
    } else {
        messages
            .iter()
            .enumerate()
            .skip(index + 1)
            .find(|(_, message)| {
                wrote_the_quote(message, header)
                    && written_then(header.date.as_deref(), message.date)
            })
            .map(|(place, _)| place)
    };
    match place.and_then(|place| Some((place, messages.get(place)?))) {
        Some((place, message)) => QuotedSender {
            name: sender_or_unknown(
                message.from_name.as_deref(),
                message.from_address.as_deref(),
            )
            .into_owned(),
            address: message.from_address.clone(),
            date: Some(format_message_date(
                message.date,
                messages.last().and_then(|first| first.date),
                date_display,
            )),
            recipients: message.to_addresses.clone(),
            copies: message.cc_addresses.clone(),
            message: Some(place),
        },
        None => {
            let mut sender = QuotedSender::from_header(header);
            // The quote is not the next message down, but its writer may
            // have written another message of the conversation: that one
            // gives the address the quote leaves out.
            if sender.address.is_none() {
                sender.address = messages
                    .iter()
                    .find(|message| wrote_the_quote(message, header))
                    .and_then(|message| message.from_address.clone());
            }
            sender
        }
    }
}

/// Whether `message` is the one a quote names as its sender: by address
/// when the quote gives one, otherwise by name. Outlook leaves the address
/// out of the header of a quoted message, and a card told apart from its
/// own message would show the name alone, in another colour and without
/// the address the conversation knows.
fn wrote_the_quote(message: &ThreadMessage, header: &mail_html::QuoteHeader) -> bool {
    match (header.address.as_deref(), header.name.as_deref()) {
        (Some(quoted), _) => message
            .from_address
            .as_deref()
            .is_some_and(|known| known.eq_ignore_ascii_case(quoted)),
        (None, Some(quoted)) => message
            .from_name
            .as_deref()
            .is_some_and(|known| same_name(known, quoted)),
        (None, None) => false,
    }
}

/// Whether the date a quote header writes, in whatever language and order,
/// can be the moment `millis` of a stored message: it gives the same minute
/// of the hour, and the day of the month or one next to it, in the year it
/// writes when it writes one. The hour is left out, since the header was
/// written in its writer's time zone, which also moves the day by one at
/// most.
pub fn written_then(header_date: Option<&str>, millis: Option<i64>) -> bool {
    let (Some(header_date), Some(when)) = (header_date, millis.and_then(local_dt)) else {
        return false;
    };
    if !header_date.contains(&format!(":{:02}", when.minute())) {
        return false;
    }
    let numbers: Vec<i64> = header_date
        .split(|c: char| !c.is_ascii_digit())
        .filter_map(|digits| digits.parse().ok())
        .collect();
    let years: Vec<i64> = numbers
        .iter()
        .copied()
        .filter(|number| (1970..=2200).contains(number))
        .collect();
    [-1, 0, 1].into_iter().any(|shift| {
        when.checked_add(jiff::Span::new().days(shift))
            .is_ok_and(|day| {
                numbers.contains(&i64::from(day.day()))
                    && (years.is_empty() || years.contains(&i64::from(day.year())))
            })
    })
}

/// Two names that read the same, whatever their case and the blanks
/// between their words.
fn same_name(left: &str, right: &str) -> bool {
    let words =
        |name: &str| -> Vec<String> { name.split_whitespace().map(str::to_lowercase).collect() };
    let (left, right) = (words(left), words(right));
    !left.is_empty() && left == right
}

/// The header of a quoted message's card: the same lines as a message of
/// the conversation, with the same buttons when `actions` is given, laid
/// out as on that message's card. The conversation does not hold that
/// message: a button looks for it in the mailbox, and acts on the quote
/// itself when it is gone.
fn quoted_header<'a, M: Clone + 'a>(
    sender: QuotedSender,
    on_recipients: Option<(bool, M)>,
    on_write: &dyn Fn(String) -> M,
    actions: Option<QuoteActions<M>>,
    toggle: Option<M>,
) -> Element<'a, M> {
    let compact = actions.as_ref().is_some_and(|group| group.compact);
    let (actions, pop_out) = actions
        .map(|actions| {
            (
                row![
                    header_icon_button(icon::reply(), actions.reply),
                    header_icon_button(icon::reply_all(), actions.reply_all),
                    header_icon_button(icon::forward(), actions.forward),
                    header_icon_button(icon::calendar(), actions.create_event),
                    header_icon_button(icon::check(), actions.note_commitment),
                ]
                .spacing(SPACE_XXXS)
                .align_y(Alignment::Center),
                header_icon_button(icon::external_link(), actions.pop_out),
            )
        })
        .unzip();
    let avatar = sender_avatar(&sender.name, sender.address.as_deref(), AVATAR_MESSAGE_CARD);
    let date = sender.date.map(|date| {
        container(
            text(date)
                .width(Length::Shrink.max(CONVERSATION_DATE_MAX_WIDTH))
                .wrapping(text::Wrapping::None)
                .ellipsis(text::Ellipsis::End)
                .size(TEXT_SM)
                .style(theme::TextClass::Tertiary.style()),
        )
        .align_y(Alignment::Center)
    });
    let identity = sender_identity(
        sender.name.into(),
        sender.address.as_deref().unwrap_or_default(),
        None,
        on_write,
    );
    let mut top = row![container(identity).width(Length::Fill).clip(true)]
        .align_y(Alignment::Center)
        .spacing(SPACE_XS);
    let mut below = None;
    if compact {
        below = Some(
            row![date, actions]
                .align_y(Alignment::Center)
                .spacing(SPACE_XS)
                .wrap(),
        );
    } else {
        top = top.push(date).push(actions);
    }
    top = top
        .push(pop_out)
        .push(toggle.map(|toggle| header_icon_button(icon::chevron_up(), toggle)));
    let recipients = crate::ui::recipients::line(
        sender.recipients.as_deref(),
        sender.copies.as_deref(),
        None,
        on_recipients,
        on_write,
    );
    row![
        avatar,
        column![top, recipients, below]
            .spacing(SPACE_XXXS)
            .width(Length::Fill)
    ]
    .spacing(SPACE_SM)
    .align_y(Alignment::Start)
    .into()
}

pub struct UnsubscribeButton<M> {
    pub status: crate::unsubscribe::UnsubscribeStatus,
    pub mail_to: Option<String>,
    pub highlighted: bool,
    pub on_press: M,
}

fn message_action<'a, M: Clone + 'a>(
    label: Cow<'static, str>,
    on_press: Option<M>,
    confirmed: bool,
    notice: Option<String>,
) -> Element<'a, M> {
    let settled = on_press.is_none();
    let action = button(
        text(label)
            .size(TEXT_MD)
            .width(Length::Shrink.min(MESSAGE_ACTION_LABEL_WIDTH))
            .center(),
    )
    .on_press_maybe(on_press)
    .padding(PAD_ICON_BTN)
    .style(
        if confirmed {
            theme::ButtonClass::Confirmed
        } else if settled {
            theme::ButtonClass::Settled
        } else {
            theme::ButtonClass::Secondary
        }
        .style(),
    );
    let Some(notice) = notice else {
        return container(action).align_right(Length::Fill).into();
    };
    let details = text(notice)
        .size(TEXT_SM)
        .style(theme::TextClass::Muted.style());
    row![container(details).width(Length::Fill), action]
        .spacing(SPACE_XS)
        .align_y(Alignment::Center)
        .into()
}

fn unsubscribe_button<'a, M: Clone + 'a>(action: UnsubscribeButton<M>) -> Element<'a, M> {
    use crate::unsubscribe::UnsubscribeStatus;
    let confirmed = action.highlighted && action.status == UnsubscribeStatus::Done;
    let (label, press, notice) = match action.status {
        // A mail request goes out under the user's name. Keep its recipient visible.
        UnsubscribeStatus::Ready => (
            t!("main.reading_pane.unsubscribe"),
            Some(action.on_press),
            action.mail_to.map(|address| {
                t!(
                    "main.reading_pane.unsubscribe_offer_mail",
                    address = address
                )
                .into_owned()
            }),
        ),
        UnsubscribeStatus::Working => (t!("main.reading_pane.unsubscribing"), None, None),
        UnsubscribeStatus::Done => (t!("main.action.unsubscribed"), None, None),
        UnsubscribeStatus::Requested => (
            t!("settings.general.subscription_requested"),
            None,
            Some(t!("main.reading_pane.unsubscribe_requested").into_owned()),
        ),
        UnsubscribeStatus::Failed(error) => (
            t!("main.reading_pane.unsubscribe_retry"),
            Some(action.on_press),
            Some(t!("main.reading_pane.unsubscribe_failed", error = error).into_owned()),
        ),
    };
    message_action(label, press, confirmed, notice)
}

pub fn verification_code_button<'a, M: Clone + 'a>(
    code: &str,
    state: ActionState,
    on_copy: M,
) -> Element<'a, M> {
    let label = match state {
        ActionState::Confirmed => t!("main.reading_pane.code_copied"),
        ActionState::Failed => t!("main.reading_pane.copy_failed"),
        ActionState::Idle => t!("main.reading_pane.copy_value", code = code),
    };
    message_action(label, Some(on_copy), state == ActionState::Confirmed, None)
}

/// The translate button in the header of a received message. It sits with
/// the other message actions, so the bars above a message stay for what the
/// reader must not miss (leaving a list, a suspect sender).
pub struct TranslateButton<M> {
    /// The translation is on screen: the button is tinted, and pressing
    /// it goes back to the original.
    pub showing_translation: bool,
    /// `None` while a translation is running.
    pub on_press: Option<M>,
    /// What a right click sends: the menu of the other languages.
    pub on_right_press: Option<M>,
    /// The menu of the languages to translate into, dropped under the
    /// button while open.
    pub menu: Option<TranslateMenu<M>>,
}

/// What the menu of languages under a translate button offers and sends.
pub struct TranslateMenu<M> {
    /// The language offered first, by its code: the reader's.
    pub suggested: Option<String>,
    /// The language ticked, by its code: the one the message is shown in,
    /// or else the one a click translates into.
    pub checked: Option<String>,
    /// A language was picked, by its code.
    pub on_choose: Box<dyn Fn(String) -> M>,
    /// The way to the system settings where languages are downloaded.
    pub on_download: M,
    /// A click away closes the menu.
    pub on_dismiss: M,
}

/// A native banner above the body, outside the sender's HTML.
pub fn junk_banner<'a, M: Clone + 'a>(sender: Option<&str>, restore: M) -> Element<'a, M> {
    let details = match sender {
        Some(address) => t!("main.reading_pane.junk_future", address = address),
        None => t!("main.reading_pane.junk_once"),
    };
    let label = if sender.is_some() {
        t!("main.reading_pane.junk_restore")
    } else {
        t!("main.row_menu.not_junk")
    };
    container(
        column![
            row![
                icon::alert_triangle()
                    .size(ICON_SM)
                    .style(theme::TextClass::Warning.style()),
                text(t!("main.reading_pane.junk_title"))
                    .size(TEXT_MD)
                    .font(font::text_semibold())
            ]
            .spacing(SPACE_SM)
            .align_y(Alignment::Center),
            text(details.into_owned()).size(TEXT_SM),
            button(text(label.into_owned()).size(TEXT_SM))
                .style(theme::ButtonClass::Primary.style())
                .on_press(restore)
        ]
        .spacing(SPACE_SM),
    )
    .width(Length::Fill)
    .padding(PAD_REMOTE_BANNER)
    .style(theme::ContainerClass::Badge.style())
    .into()
}

/// The bar above a message whose sender should not be taken at its word:
/// what was found, in plain words.
pub fn sender_warning_banner<'a, M: Clone + 'a>(
    warning: &rtsk::phishing::SenderWarning,
) -> Element<'a, M> {
    use rtsk::phishing::SenderWarning;

    let message = match warning {
        SenderWarning::Lookalike { domain, resembles } => t!(
            "main.reading_pane.warning_lookalike",
            domain = domain,
            resembles = resembles
        ),
        SenderWarning::NameShowsOtherAddress { shown, actual } => t!(
            "main.reading_pane.warning_name_address",
            shown = shown,
            actual = actual
        ),
        SenderWarning::Unverified { domain } => {
            t!("main.reading_pane.warning_unverified", domain = domain)
        }
    };
    warning_bar(message.into_owned())
}

fn warning_bar<'a, M: Clone + 'a>(message: String) -> Element<'a, M> {
    container(
        row![
            container(
                icon::alert_triangle()
                    .size(ICON_SM)
                    .style(theme::TextClass::Warning.style()),
            )
            .align_x(Alignment::Center)
            .align_y(Alignment::Center),
            container(
                text(message)
                    .size(TEXT_SM)
                    .style(theme::TextClass::Warning.style()),
            )
            .width(Length::Fill)
            .align_y(Alignment::Center),
        ]
        .spacing(SPACE_XS)
        .align_y(Alignment::Center),
    )
    .padding(PAD_REMOTE_BANNER)
    .width(Length::Fill)
    .style(theme::ContainerClass::Badge.style())
    .into()
}

/// Icon-only action in a message header.
fn header_icon_button<'a, M: Clone + 'a>(
    ico: iced::widget::Text<'a>,
    on_press: M,
) -> Element<'a, M> {
    button(ico.size(ICON_SM).style(text::secondary))
        .on_press(on_press)
        .padding(PAD_ICON_BTN)
        .style(theme::ButtonClass::Ghost.style())
        .into()
}

fn format_message_date(
    timestamp: Option<i64>,
    first_message_timestamp: Option<i64>,
    display: DateDisplay,
) -> String {
    let Some(ts) = timestamp else {
        return String::new();
    };
    let Some(dt) = local_dt(ts) else {
        return String::new();
    };

    match display {
        DateDisplay::RelativeOffset => {
            let abs = medium_date_time(&dt);
            match first_message_timestamp.and_then(local_dt) {
                Some(first_dt) => {
                    let days = dt
                        .timestamp()
                        .duration_since(first_dt.timestamp())
                        .as_hours()
                        / 24;
                    if days == 0 {
                        abs
                    } else {
                        t!("main.date.relative_offset", date = abs, days = days).into_owned()
                    }
                }
                None => abs,
            }
        }
        DateDisplay::Absolute => medium_date_time(&dt),
    }
}

#[cfg(test)]
mod tests {
    use super::{QuotedSender, local_dt, quoted_sender, quotes_shown, short_date, short_filename};

    #[test]
    fn a_long_attachment_name_keeps_its_start_and_its_extension() {
        assert_eq!(short_filename("terms.pdf"), "terms.pdf");
        assert_eq!(
            short_filename("Compte_20250131_00258_0025800020.pdf"),
            "Compte_20250131\u{2026}0020.pdf"
        );
    }

    fn quote_card(message: Option<usize>) -> Option<QuotedSender> {
        Some(QuotedSender {
            name: String::new(),
            address: None,
            date: None,
            recipients: None,
            copies: None,
            message,
        })
    }

    #[test]
    fn quotes_older_than_a_message_of_the_conversation_stay_under_that_message() {
        // A reply quoting today's message, then one of two weeks ago the
        // conversation does not hold: neither gets a card under the reply,
        // or the older one would sit above today's message.
        assert_eq!(quotes_shown(&[quote_card(Some(1)), quote_card(None)], 2), 0);
        assert_eq!(quotes_shown(&[quote_card(None), quote_card(Some(2))], 2), 1);
        assert_eq!(quotes_shown(&[quote_card(None), None], 2), 2);
        assert_eq!(quotes_shown(&[], 3), 3);
    }
    use crate::db::{DateDisplay, ThreadMessage};

    fn message(from_name: &str, from_address: &str, to: &str) -> ThreadMessage {
        ThreadMessage {
            id: from_address.to_owned(),
            thread_id: "thread".to_owned(),
            account_id: "account".to_owned(),
            from_name: Some(from_name.to_owned()),
            from_address: Some(from_address.to_owned()),
            to_addresses: Some(to.to_owned()),
            cc_addresses: None,
            date: Some(1_760_000_000_000),
            subject: None,
            message_id_header: None,
            snippet: None,
            body_html: None,
            body_text: None,
            is_read: true,
            is_starred: false,
            is_replied: false,
            is_forwarded: false,
            has_meeting_invite: false,
            meeting_invite_method: None,
            meeting_invite_uid: None,
            list_unsubscribe: None,
            list_unsubscribe_post: None,
            auth_results: None,
            in_junk: false,
            is_own_message: false,
        }
    }

    fn quote(name: &str, address: &str) -> mail_html::QuoteHeader {
        mail_html::QuoteHeader {
            name: Some(name.to_owned()),
            address: Some(address.to_owned()),
            date: Some("Monday at 10:02".to_owned()),
            to: None,
            forwarded_subject: None,
            cc: None,
        }
    }

    #[test]
    fn a_quote_of_a_message_of_the_conversation_shows_that_message() {
        // Newest first: Ann's reply quotes Bob's message, which quotes Ann's.
        let conversation = [
            message("Ann Example", "ann@example.com", "bob@example.com"),
            message("Bob Example", "bob@example.com", "ann@example.com"),
            message("Ann Example", "ann@example.com", "team@example.com"),
        ];
        let first = quoted_sender(
            &conversation,
            0,
            0,
            &quote("Bob", "BOB@example.com"),
            DateDisplay::Absolute,
        );
        assert_eq!(first.name, "Bob Example");
        assert_eq!(first.recipients.as_deref(), Some("ann@example.com"));
        // It is a message of the conversation: its card can answer it.
        assert_eq!(first.message, Some(1));
        assert_ne!(first.date.as_deref(), Some("Monday at 10:02"));
        let second = quoted_sender(
            &conversation,
            0,
            1,
            &quote("Ann", "ann@example.com"),
            DateDisplay::Absolute,
        );
        assert_eq!(second.recipients.as_deref(), Some("team@example.com"));
    }

    #[test]
    fn a_quote_the_conversation_does_not_hold_shows_what_the_mail_wrote() {
        let conversation = [
            message("Ann Example", "ann@example.com", "bob@example.com"),
            message("Bob Example", "bob@example.com", "ann@example.com"),
        ];
        // Another sender than the message one place down, then no message.
        for position in [0, 1] {
            let shown = quoted_sender(
                &conversation,
                0,
                position,
                &quote("Cy", "cy@example.com"),
                DateDisplay::Absolute,
            );
            assert_eq!(shown.name, "Cy");
            assert_eq!(shown.address.as_deref(), Some("cy@example.com"));
            assert_eq!(shown.date.as_deref(), Some("Monday at 10:02"));
            assert_eq!(shown.recipients, None);
            // Not a message the conversation holds: nothing to answer.
            assert_eq!(shown.message, None);
        }
    }

    #[test]
    fn a_quote_that_names_its_sender_without_an_address_is_matched_by_name() {
        // Outlook writes "De : Bob Example", with no address.
        let named = |name: &str| mail_html::QuoteHeader {
            name: Some(name.to_owned()),
            address: None,
            date: Some("Monday at 10:02".to_owned()),
            to: None,
            forwarded_subject: None,
            cc: None,
        };
        let conversation = [
            message("Ann Example", "ann@example.com", "bob@example.com"),
            message("Bob Example", "bob@example.com", "ann@example.com"),
            message("Ann Example", "ann@example.com", "team@example.com"),
        ];
        // One place down: the message itself, whatever the case and blanks.
        let next = quoted_sender(
            &conversation,
            0,
            0,
            &named("bob  example"),
            DateDisplay::Absolute,
        );
        assert_eq!(next.name, "Bob Example");
        assert_eq!(next.address.as_deref(), Some("bob@example.com"));
        assert_eq!(next.message, Some(1));

        // Not the next one down, but written by someone of the
        // conversation: the header as written, with the address known.
        let elsewhere = quoted_sender(
            &conversation,
            1,
            0,
            &named("Bob Example"),
            DateDisplay::Absolute,
        );
        assert_eq!(elsewhere.message, None);
        assert_eq!(elsewhere.date.as_deref(), Some("Monday at 10:02"));
        assert_eq!(elsewhere.address.as_deref(), Some("bob@example.com"));

        // Nobody of the conversation: no address is made up.
        let stranger = quoted_sender(
            &conversation,
            0,
            0,
            &named("Cy Example"),
            DateDisplay::Absolute,
        );
        assert_eq!(stranger.address, None);
        assert_eq!(stranger.message, None);
    }

    #[test]
    fn a_quote_further_down_the_conversation_is_found_by_sender_and_time() {
        // Newest first: Bob writes again, quoting his own first message,
        // with the reader's reply in between.
        let mut first = message("Bob Example", "bob@example.com", "ann@example.com");
        first.date = Some(1_793_615_520_000);
        let conversation = [
            message("Bob Example", "bob@example.com", "ann@example.com"),
            message("Ann Example", "ann@example.com", "bob@example.com"),
            first,
        ];
        let when = local_dt(1_793_615_520_000).expect("a date");
        let written = |minute: i8| mail_html::QuoteHeader {
            name: Some("Bob Example".to_owned()),
            address: None,
            date: Some(format!(
                "lundi {} novembre {} {}:{minute:02}",
                when.day(),
                when.year(),
                when.hour()
            )),
            to: None,
            forwarded_subject: None,
            cc: None,
        };

        let found = quoted_sender(
            &conversation,
            0,
            0,
            &written(when.minute()),
            DateDisplay::Absolute,
        );
        // The message itself: its card can answer and forward it.
        assert_eq!(found.message, Some(2));
        assert_eq!(found.address.as_deref(), Some("bob@example.com"));

        // Same sender at another minute: another message, which the
        // conversation does not hold. Nothing to answer.
        let other = quoted_sender(
            &conversation,
            0,
            0,
            &written((when.minute() + 7) % 60),
            DateDisplay::Absolute,
        );
        assert_eq!(other.message, None);
        assert_eq!(other.address.as_deref(), Some("bob@example.com"));
    }

    #[test]
    fn short_date_shows_the_year_only_before_this_year() {
        let last_year = jiff::Zoned::now()
            .checked_sub(jiff::Span::new().years(1))
            .expect("a year ago");
        assert!(short_date(&last_year).contains(&last_year.year().to_string()));
        let today = jiff::Zoned::now();
        assert!(!short_date(&today).contains(&today.year().to_string()));
    }

    #[test]
    fn local_dt_reads_stored_milliseconds() {
        let dt = local_dt(1_793_308_640_000).expect("stored message timestamp renders");
        assert_eq!(dt.year(), 2026);
    }

    #[test]
    fn a_quote_dated_another_year_is_not_the_stored_message() {
        let millis = 1_793_308_640_000;
        let when = local_dt(millis).expect("stored message timestamp renders");
        let header = |year: i16| {
            format!(
                "on {} of the month {year} at {:02}:{:02}",
                when.day(),
                when.hour(),
                when.minute()
            )
        };
        assert!(super::written_then(
            Some(&header(when.year())),
            Some(millis)
        ));
        assert!(!super::written_then(
            Some(&header(when.year() - 1)),
            Some(millis)
        ));
        // A header without a year still matches on the day and the minute.
        let no_year = format!("{} at {:02}:{:02}", when.day(), when.hour(), when.minute());
        assert!(super::written_then(Some(&no_year), Some(millis)));
    }
}
