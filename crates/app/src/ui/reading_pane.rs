use std::collections::HashMap;

use iced::widget::{Space, button, column, container, row, scrollable, text};
use iced::{Alignment, Element, Length, Padding, Task};
use rust_i18n::t;

use cmdk::{BindingTable, CommandContext, CommandId, CommandRegistry};

use super::mail_body;
use crate::Message;
use crate::component::Component;
use crate::db::{
    AppThreadDetail, DateDisplay, ResolvedLabel, Thread, ThreadAttachment, ThreadMessage,
};
use crate::icon;
use crate::ui::layout::*;
use crate::ui::theme;
use crate::ui::widgets;

// ── Messages & Events ──────────────────────────────────

#[derive(Debug, Clone)]
pub enum ReadingPaneMessage {
    /// Unfold or fold the Preview / Open / Download menu of the attachment
    /// with this id.
    ToggleAttachmentMenu(String),
    RestoreJunk {
        account: String,
        thread: String,
        message: String,
    },
    CloseAttachmentMenu,
    /// Quick-look the attachment with this id.
    PreviewAttachment(String),
    /// Open the attachment with this id in the system default handler.
    OpenAttachment(String),
    /// Save the attachment with this id through a file picker.
    SaveAttachment(String),
    /// Save every attachment of the message with this id into one folder.
    SaveAllAttachments(String),
    /// The attachment with this id is being dragged out of the window.
    DragAttachment(String),
    /// The button that started an attachment drag came up.
    ReleaseAttachmentDrag,
    PopOut(usize),
    /// Reply to the message at the given index.
    Reply(usize),
    /// Summarize the current thread and suggest short replies via built-in AI.
    SummarizeThread,
    /// Hide the AI summary card for the current thread.
    DismissAiSummary,
    /// Open a reply pre-filled with one of the AI-suggested replies.
    UseSuggestedReply(String),
    /// Reply All to the message at the given index.
    ReplyAll(usize),
    /// Forward the message at the given index.
    Forward(usize),
    /// Act on the message quoted at a position of the message at an index.
    ActOnQuote(usize, usize, widgets::QuoteAction),
    /// The stored message a quote stands for was found, with the
    /// attachments its card shows: the quote's card shows them too.
    QuoteOriginalFound {
        quoting_id: String,
        position: usize,
        message_id: String,
        attachments: Vec<ThreadAttachment>,
    },
    /// Open the inline contact editor popover for the given email address.
    EditContact(String),
    /// Create a calendar event from this message (calendar button).
    CreateEventFromEmail(usize),
    /// Write a commitment down from this message: its selected text, or
    /// its subject when nothing is selected.
    NoteCommitment(usize),
    /// Edit or answer the invite card of the message with this id.
    Invite(String, super::invite_card::InviteMessage),
    /// The invite of the message with this id resolved against the calendar.
    InviteLoaded(
        String,
        Result<Option<Box<super::invite_card::InviteDetails>>, String>,
    ),
    /// Navigate to the next message in the thread (expand it).
    NextMessage,
    /// Navigate to the previous message in the thread (expand it).
    PrevMessage,
    ToggleStar,
    ToggleMessage(String),
    ToggleQuote(String, usize),
    /// User clicked a hyperlink in the HTML body; open it in the system browser.
    LinkClicked(String),
    /// A link in the HTML body of the message at this index.
    BodyLink(usize, super::mail_body::LinkAction),
    /// Copy the one-time code of the message with this id.
    CopyCode(String),
    CopyFeedback(crate::ui::widgets::FeedbackChange),
    UnsubscribeFeedback(crate::ui::widgets::FeedbackChange),
    /// The text selection in the HTML body of the message at this index.
    BodySelect(usize, super::mail_selection::SelectAction),
    /// The HTML body of the message at this index was laid out at a new width.
    HtmlBodyResized(usize, f32),
    Outgoing(uuid::Uuid, OutgoingEvent),
    /// A background HTML render finished.
    HtmlBodyRendered {
        index: usize,
        inputs: super::mail_body::RenderInputs,
        body: Option<super::mail_body::PreparedBody>,
    },
    /// The same render without its remote content finished: what a mail
    /// shows while its images are still on their way.
    HtmlBodyPreviewed {
        index: usize,
        ticket: u64,
        body: Option<std::sync::Arc<super::mail_body::RenderedBody>>,
    },
    /// Load remote images for the message at this index.
    ShowRemoteImages(usize),
    /// Switch a dark-recoloured HTML body to the email as sent, and back.
    ToggleOriginalTone(usize),
    /// Leave the mailing list the message with this id came from.
    Unsubscribe(String),
    /// List everyone the message at this index was sent to, or the message
    /// it quotes at this position when one is given.
    ShowRecipients(usize, Option<usize>),
    /// The language of the message with this id was recognized.
    LanguageDetected(String, crate::translate::Detection),
    /// The translation of the message with this id kept on disk was looked
    /// for: there when it was translated earlier or as it arrived.
    KeptTranslation(String, Option<String>),
    /// The message with this id stayed open long enough to be translated
    /// ahead of a click.
    PrefetchDue(String),
    /// Show the message with this id in the reader's language.
    Translate(String),
    /// The translated HTML body of the message with this id came back.
    /// Its second field is the request it answers: see `Translation::Running`.
    Translated(String, u64, Result<String, String>),
    /// Show the message with this id as it was written.
    ShowUntranslated(String),
    /// Open the system settings where translation languages are downloaded.
    OpenTranslationLanguages,
    /// Open or close the menu of the languages the message with this id
    /// can be translated into.
    ToggleTranslateMenu(String),
    /// Translate the message with this id into the language with this code.
    TranslateInto(String, String),
    /// The translation of the message with this id into a chosen language
    /// came back, for the request with this number.
    TranslatedInto(
        String,
        u64,
        Result<String, crate::translate::WritingTranslationError>,
    ),
    /// Take back the sent message with this send id, still in its undo
    /// delay, into its compose.
    CancelSend(String),
    HoverSend(String, bool),
    Noop,
}

/// Where the translation of one message stands.
#[derive(Debug, Clone)]
enum Translation {
    /// Written in another language, which can be translated.
    Offered(crate::translate::Language),
    /// Written in a language whose models were not on this machine when
    /// the message opened. A click looks again, since the reader may have
    /// downloaded them since.
    NeedsDownload(crate::translate::Language),
    /// The number is the request in flight: the helper is not stopped when
    /// the reader leaves a conversation, so an answer to an earlier request
    /// for the same message can still arrive, and is ignored. The whole
    /// translation shows at once when it comes, never piece by piece.
    Running(crate::translate::Language, u64),
    /// Being translated ahead of a click, for the request with this
    /// number, with the original on screen: a click then shows the
    /// translation at once, or as soon as it is done.
    Prefetching(crate::translate::Language, u64),
    /// The translated body is on screen.
    Shown(crate::translate::Language, String),
    /// Translated earlier, with the original back on screen.
    SetAside(crate::translate::Language, String),
    Failed(crate::translate::Language),
    /// In the reader's language, or in one not recognized: it can be
    /// translated into a language picked from a menu.
    Choosable,
    /// Being translated into the language with this code, for the request
    /// with this number.
    RunningInto(String, u64),
    /// Its translation into the language with this code is on screen.
    ShownInto(String, String),
}

/// A message quoted at the end of another, as its card shows it: who wrote
/// it and when, to find it in the mailbox, and its text, to answer the
/// quote itself when the mailbox no longer holds it.
#[derive(Debug, Clone, Default)]
pub struct QuotedOriginal {
    /// Its place in the conversation, when the conversation holds it.
    pub message: Option<usize>,
    pub name: Option<String>,
    pub address: Option<String>,
    /// The date as the quote header writes it.
    pub date: Option<String>,
    pub to: Option<String>,
    pub cc: Option<String>,
    /// It and the older messages it quotes, as text.
    pub text: Option<String>,
    /// The account of the message quoting it.
    pub account_id: String,
    /// When the message quoting it was written, Unix milliseconds.
    pub quoted_at: Option<i64>,
}

/// A quote of the open conversation to look for in the mailbox, for the
/// attachments of the stored message it stands for.
#[derive(Debug, Clone)]
pub struct QuoteLookUp {
    /// The message quoting it.
    pub quoting_id: String,
    /// Its position among that message's quotes.
    pub position: usize,
    pub quote: QuotedOriginal,
}

/// The mailbox searched for a quoted message the reader acts on.
#[derive(Debug, Clone)]
pub struct QuoteLookup {
    pub quote: QuotedOriginal,
    pub action: widgets::QuoteAction,
    /// The stored message, with the inline images of its conversation by
    /// content id, when the mailbox still holds it.
    pub found: Option<(ThreadMessage, HashMap<String, iced::widget::image::Handle>)>,
}

/// Events the reading pane emits upward to the App.
#[derive(Debug, Clone)]
pub enum ReadingPaneEvent {
    SaveCard(service_api::ThreadUiStateSetParams),
    RestoreJunk {
        account: String,
        thread: String,
        message: String,
        sender: Option<String>,
    },
    /// User clicked the pop-out button on a message; open it in a new window.
    OpenMessagePopOut {
        message_index: usize,
    },
    /// User clicked Reply on a specific message.
    ReplyToMessage {
        message_index: usize,
    },
    /// User asked built-in AI to summarize this thread and suggest replies.
    SummarizeThread,
    /// User clicked an AI-suggested reply chip.
    ReplyWithSuggestedText(String),
    /// User clicked Reply All on a specific message.
    ReplyAllToMessage {
        message_index: usize,
    },
    /// User clicked Forward on a specific message.
    ForwardMessage {
        message_index: usize,
    },
    /// Quotes of the open conversation that its messages do not hold: the
    /// app looks for the stored message each stands for, to show its
    /// attachments on the quote's card.
    LookUpQuotes(Vec<QuoteLookUp>),
    /// User clicked a button on the card of a message quoted at `position`
    /// of message `message_index`.
    ActOnQuote {
        message_index: usize,
        position: usize,
        action: widgets::QuoteAction,
    },
    /// User clicked a sender/recipient to edit their contact info.
    EditContact {
        email: String,
    },
    /// Start a new message to this address, from a link's menu.
    ComposeTo {
        address: String,
    },
    /// List everyone a message was sent to and copied to.
    ShowRecipients {
        to: Option<String>,
        cc: Option<String>,
    },
    /// User clicked the calendar button on a message to create a calendar event.
    CreateEventFromEmail {
        message_index: usize,
    },
    /// Write the selected text of a message down as a commitment.
    NoteCommitment {
        message_index: usize,
        text: String,
        direction: super::commitment_dialog::Direction,
    },
    /// Answer a synced meeting invite. Unsynced invites deliberately have
    /// no standalone iMIP mail-reply path.
    RespondToMeetingInvite {
        message_id: String,
        account_id: String,
        event_id: String,
        response: service_api::RsvpResponse,
        reply: service_api::WireRsvpReply,
    },
    /// User toggled the star on the thread.
    ToggleStar,
    /// Leave the mailing list a message came from. The pane already shows
    /// it as in progress; `ReadingPane::finish_unsubscribe` settles it.
    Unsubscribe {
        message_id: String,
        account_id: String,
        method: crate::unsubscribe::UnsubscribeMethod,
    },
    /// User asked for a quick look at an attachment.
    PreviewAttachment(crate::handlers::attachments::OpenAttachmentParams),
    /// User clicked Open on an attachment chip.
    OpenAttachment(crate::handlers::attachments::OpenAttachmentParams),
    /// User clicked Download on an attachment chip.
    SaveAttachment(crate::handlers::attachments::SaveAttachmentParams),
    SaveAllAttachments(crate::handlers::attachments::SaveAllAttachmentsParams),
    /// User started dragging an attachment chip out of the window.
    DragAttachment(crate::handlers::attachments::OpenAttachmentParams),
    /// The button that started an attachment drag came up.
    ReleaseAttachmentDrag,
    /// Take back the sent message with this send id into its compose.
    CancelSend(String),
    HoverSend(String, bool),
    /// Open the settings where translation languages are downloaded.
    OpenTranslator,
}

// ── State ──────────────────────────────────────────────

/// Id of the scrollable that holds the messages of the open conversation.
pub(crate) const MESSAGE_LIST_ID: &str = "reading-pane-messages";

/// How long the view keeps following the matched message after a
/// conversation opens. The mails above it are drawn one after the other
/// and each one moves it; past this delay the scroll position is the
/// reader's own.
const MATCH_FOLLOW: std::time::Duration = std::time::Duration::from_secs(3);

/// Id of the card of the message at `index` in the list.
pub(crate) fn message_card_id(index: usize) -> iced::advanced::widget::Id {
    iced::advanced::widget::Id::from(format!("reading-pane-message-{index}"))
}

/// Where the view of the open conversation scrolls to, and until when it
/// keeps going back there as the mails are drawn.
struct MatchTarget {
    aim: Aim,
    until: std::time::Instant,
}

enum Aim {
    /// The message at this index brought to the top, so many pixels down
    /// into it.
    Card(usize, f32),
    /// This offset from the top: where the reader was before a relaunch,
    /// when no message held the place.
    Offset(f32),
}

impl MatchTarget {
    /// Whether drawing the mail at `index` can move what the view aims at.
    fn moved_by(&self, index: usize) -> bool {
        match self.aim {
            Aim::Card(card, _) => index <= card,
            Aim::Offset(_) => true,
        }
    }
}

/// How long the view keeps going back to where the reader was before a
/// relaunch. The mails are drawn later at startup, while the stores open.
const RESUME_FOLLOW: std::time::Duration = std::time::Duration::from_secs(10);

/// How long a message in another language stays open before it is
/// translated in the background: long enough to skip the ones only
/// glanced at, short enough to be done before most clicks.
const PREFETCH_DELAY: std::time::Duration = std::time::Duration::from_millis(500);

pub struct ReadingPane {
    pub thread_messages: Vec<ThreadMessage>,
    fold_motion: super::motion::Motion<(String, Option<usize>)>,
    folded_messages: std::collections::HashSet<String>,
    expanded_recipients: std::collections::HashSet<(String, Option<usize>)>,
    // A position flips its default, so an automatically opened transfer
    // stays closed after a click. An empty entry remembers a folded card: restore its
    // history even after a new reply moves it down the conversation.
    open_quotes: std::collections::HashMap<String, std::collections::HashSet<usize>>,
    pub thread_attachments: Vec<ThreadAttachment>,
    /// The attachments of messages quoted at the end of the conversation's
    /// messages but stored outside it, found in the mailbox. Kept apart: a
    /// reload of the conversation replaces `thread_attachments` alone.
    quote_attachments: Vec<ThreadAttachment>,
    /// The stored message each quote stands for, by the id of the message
    /// quoting it and the quote's position in it.
    quote_originals: HashMap<(String, usize), String>,
    /// The quotes already looked for in the mailbox, found or not, by the
    /// same key: each is looked for once.
    quotes_looked_up: std::collections::HashSet<(String, usize)>,
    pub thread_labels: Vec<ResolvedLabel>,
    /// Index of the currently focused message (for keyboard navigation).
    pub focused_message: Option<usize>,
    pub date_display: DateDisplay,
    /// The currently viewed thread (set by App when a thread is selected).
    current_thread: Option<ThreadRef>,
    /// Search terms to highlight in message bodies. Empty when not in search mode.
    pub search_highlight_terms: Vec<String>,
    /// The message a search result was found through, shown at the top of
    /// the view when the conversation opens.
    match_target: Option<MatchTarget>,
    /// Attachment whose Preview / Open / Download menu is unfolded.
    attachment_menu: Option<String>,
    /// HTML render state, one per message.
    html_bodies: Vec<super::mail_body::HtmlBodyState>,
    /// Inline images for CID resolution in HTML bodies, keyed by Content-ID.
    inline_image_bytes: HashMap<String, mail_html::Bytes>,
    /// True when `inline_image_bytes` was evicted during a background memory
    /// trim and must be reloaded from `InlineImageStore` on restore.
    inline_images_evicted: bool,
    /// Meeting request cards, keyed by message id.
    invites: HashMap<String, super::invite_card::InviteCard>,
    /// How each open message lets its reader leave its list, by message id.
    unsubscribe_methods: HashMap<String, crate::unsubscribe::UnsubscribeMethod>,
    /// Lists left or being left this session, by message id. Kept across
    /// threads so reopening a message still shows it as done.
    unsubscribe_status: HashMap<(String, String), crate::unsubscribe::UnsubscribeStatus>,
    /// The one-time code of each recent verification email, by message id.
    verification_codes: HashMap<String, String>,
    /// The message whose code was just copied, for the button's feedback.
    copied_code: widgets::ButtonFeedback<String>,
    just_unsubscribed: widgets::ButtonFeedback<(String, String)>,
    /// Whether suspect senders are reported (the setting).
    pub phishing_detection: bool,
    /// The domains of the reader's own addresses, for the lookalike check.
    pub own_domains: Vec<String>,
    /// Why not to take a sender at its word, by message id.
    sender_warnings: HashMap<String, rtsk::phishing::SenderWarning>,
    /// Translate a message in another language as soon as it opens,
    /// instead of offering to (the setting).
    pub auto_translate: bool,
    /// Whether the built-in AI assistant is enabled in Settings > AI.
    pub ai_enabled: bool,
    ai_summary: Option<String>,
    ai_replies: Vec<String>,
    ai_loading: bool,
    ai_error: Option<String>,
    /// Where the translation of each message stands, by message id. A
    /// message in the reader's language has no entry.
    translations: HashMap<String, Translation>,
    /// The messages whose language was asked for, so each is asked once.
    language_asked: std::collections::HashSet<String>,
    /// How many translations were asked for: each request takes the next
    /// number, so a late answer is told from the current one.
    translation_requests: u64,
    /// The translations under way, by message id. Dropping a handle stops
    /// its translation, so leaving the conversation frees the translator
    /// for the next one.
    translation_tasks: HashMap<String, iced::task::Handle>,
    /// The message whose menu of languages to translate into is open.
    translate_menu: Option<String>,
    /// A sent message the app still holds, shown instead of a conversation
    /// when its outbox row is opened.
    pub held_send: Option<HeldSendPreview>,
    outgoing: Vec<OutgoingReply>,
}

/// A sent message that has not left yet, as the reading pane shows it:
/// opening it in the outbox reads it, it does not take it back.
#[derive(Debug, Clone)]
pub struct HeldSendPreview {
    pub send_id: String,
    pub subject: Option<String>,
    pub to: Option<String>,
    pub body: OutgoingBody,
    /// Still in its undo delay: it can be taken back. Once the Service
    /// sends it, it cannot.
    pub cancellable: bool,
}

/// A one-time code is useless long before this, so older emails get no
/// copy button.
const VERIFICATION_CODE_MAX_AGE_MS: i64 = 24 * 60 * 60 * 1000;

/// The one-time code of an email received recently enough to still matter.
/// `date` is the message date in Unix milliseconds.
pub(crate) fn fresh_verification_code(
    date: Option<i64>,
    subject: Option<&str>,
    body: &str,
) -> Option<String> {
    let age = jiff::Timestamp::now().as_millisecond() - date?;
    if !(0..=VERIFICATION_CODE_MAX_AGE_MS).contains(&age) {
        return None;
    }
    rtsk::verification_code::find(&format!("{}\n{body}", subject.unwrap_or_default()))
}

#[derive(Debug, Clone)]
pub enum OutgoingEvent {
    Width(f32),
    Remote,
    Local(u64, Option<std::sync::Arc<mail_body::RenderedBody>>),
    Rendered(
        mail_body::RenderInputs,
        Option<std::sync::Arc<mail_body::RenderedBody>>,
    ),
}

/// One immutable copy of the message, independent of the editable undo draft.
/// Outbox and conversation can display the same send at different widths.
#[derive(Debug, Clone)]
pub struct OutgoingBody {
    id: uuid::Uuid,
    html: String,
    plain: String,
    state: mail_body::HtmlBodyState,
}

impl From<(String, String)> for OutgoingBody {
    fn from((html, plain): (String, String)) -> Self {
        Self {
            id: uuid::Uuid::new_v4(),
            html,
            plain,
            state: mail_body::HtmlBodyState::for_message(true),
        }
    }
}

impl OutgoingBody {
    fn view(&self, stable: bool) -> Element<'_, ReadingPaneMessage> {
        let id = self.id;
        let body = mail_body::view_cards(
            Some(&self.state),
            Some(&self.plain),
            stable.then_some(move |width| {
                ReadingPaneMessage::Outgoing(id, OutgoingEvent::Width(width))
            }),
            ReadingPaneMessage::LinkClicked,
            ReadingPaneMessage::Outgoing(id, OutgoingEvent::Remote),
        )
        .stacked();
        iced::widget::keyed_column(vec![(id, body)]).into()
    }

    fn update(&mut self, event: OutgoingEvent) -> Task<ReadingPaneMessage> {
        let start = match event {
            OutgoingEvent::Width(width) => self.state.set_width(width),
            OutgoingEvent::Remote => self.state.allow_remote(),
            OutgoingEvent::Local(ticket, page) => {
                self.state.preview(ticket, page);
                false
            }
            OutgoingEvent::Rendered(inputs, page) => self.state.finish(inputs, page),
        };
        if start { self.render() } else { Task::none() }
    }

    fn render(&mut self) -> Task<ReadingPaneMessage> {
        let Some(inputs) = self.state.start() else {
            return Task::none();
        };
        let id = self.id;
        // Never hold the signature and local images back for a remote logo.
        let local = if inputs.allow_remote && self.state.awaits_first_render() {
            let offline = mail_body::RenderInputs {
                allow_remote: false,
                ..inputs
            };
            Task::perform(
                mail_body::render(self.html.clone(), offline, HashMap::new()),
                move |page| {
                    ReadingPaneMessage::Outgoing(id, OutgoingEvent::Local(inputs.ticket, page))
                },
            )
        } else {
            Task::none()
        };
        let full = Task::perform(
            self.state
                .render_for_width(self.html.clone(), inputs, HashMap::new()),
            move |page| ReadingPaneMessage::Outgoing(id, OutgoingEvent::Rendered(inputs, page)),
        );
        Task::batch([local, full])
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReplyStage {
    Waiting,
    Sending,
    Sent(std::time::Instant),
}

#[derive(Debug, Clone)]
struct OutgoingReply {
    draft: String,
    send_id: String,
    account: String,
    thread: String,
    sender: String,
    body: OutgoingBody,
    authored_prefix: String,
    created: i64,
    stage: ReplyStage,
    existing: Vec<String>,
}

impl OutgoingReply {
    fn matches(&self, message: &ThreadMessage) -> bool {
        if self.stage == ReplyStage::Waiting
            || self.account != message.account_id
            || self.thread != message.thread_id
            || !message.is_own_message
            || self.existing.contains(&message.id)
            || !message
                .from_address
                .as_deref()
                .is_some_and(|from| from.eq_ignore_ascii_case(&self.sender))
            || !message
                .date
                .is_some_and(|date| date >= self.created - 60_000)
        {
            return false;
        }
        let mut words = self.authored_prefix.split_whitespace().peekable();
        if words.peek().is_none() {
            return true;
        }
        [message.body_text.as_deref(), message.snippet.as_deref()]
            .into_iter()
            .flatten()
            .any(|body| {
                let mut actual = body.split_whitespace();
                words.clone().all(|word| actual.next() == Some(word))
            })
    }

    fn visible(&self) -> bool {
        !matches!(self.stage, ReplyStage::Sent(at) if at.elapsed().as_secs() >= 120)
    }
}

/// Minimal reference to the currently selected thread for display purposes.
#[derive(Debug, Clone)]
struct ThreadRef {
    account_id: String,
    id: String,
    subject: Option<String>,
    is_starred: bool,
}

/// Attachments roadmap Phase 5: which event variant to build inside
/// `build_attachment_event` for a single attachment chip click.
#[derive(Debug, Clone, Copy)]
enum AttachmentAction {
    Preview,
    Open,
    Save,
    Drag,
}

impl ReadingPane {
    /// A suspicious or unidentified sender can be rescued once, but
    /// should never gain a permanent exception through this button.
    fn wanted_sender<'a>(&self, msg: &'a ThreadMessage) -> Option<&'a str> {
        if msg.is_own_message || self.sender_warnings.contains_key(&msg.id) {
            return None;
        }
        if let Some(auth) = &msg.auth_results {
            let verdict = auth
                .to_ascii_lowercase()
                .replace(|c: char| c.is_ascii_whitespace(), "");
            if verdict.contains("dmarc=fail") || verdict.contains("compauth=fail") {
                return None;
            }
        }
        let address = msg.from_address.as_deref()?.trim();
        let (local, domain) = address.split_once('@')?;
        (!local.is_empty()
            && !domain.is_empty()
            && !domain.contains('@')
            && !address.contains(char::is_whitespace)
            && !address.contains(['<', '>', ',', ';']))
        .then_some(address)
    }

    /// Every attachment the open conversation shows: its messages' own,
    /// then those of the stored messages its quotes stand for.
    fn attachments(&self) -> impl Iterator<Item = &ThreadAttachment> {
        self.thread_attachments
            .iter()
            .chain(self.quote_attachments.iter())
    }

    /// Forget the stored messages found for the quotes of the conversation
    /// that was open.
    fn forget_quote_originals(&mut self) {
        self.quote_attachments.clear();
        self.quote_originals.clear();
        self.quotes_looked_up.clear();
    }

    /// The quotes of message `index` not yet looked for in the mailbox, now
    /// that its body is drawn and their headers read: those the
    /// conversation does not hold. Each is marked looked for.
    fn quotes_to_look_up(&mut self, index: usize) -> Vec<QuoteLookUp> {
        let Some(quoting) = self.thread_messages.get(index) else {
            return Vec::new();
        };
        let quoting_id = quoting.id.clone();
        let count = self
            .html_bodies
            .get(index)
            .map_or(0, super::mail_body::HtmlBodyState::quote_count);
        let mut wanted = Vec::new();
        for position in 0..count {
            let key = (quoting_id.clone(), position);
            if self.quotes_looked_up.contains(&key) {
                continue;
            }
            let Some(quote) = self
                .quoted_original(index, position)
                .filter(|quote| quote.message.is_none())
            else {
                continue;
            };
            self.quotes_looked_up.insert(key);
            wanted.push(QuoteLookUp {
                quoting_id: quoting_id.clone(),
                position,
                quote,
            });
        }
        wanted
    }

    /// Resolve an attachment id to a `ReadingPaneEvent`. Returns
    /// `None` if there's no current thread (nothing's loaded) or the
    /// id is unknown (defensive - the UI should only emit ids that
    /// exist in `thread_attachments`).
    fn build_attachment_event(
        &self,
        attachment_id: &str,
        action: AttachmentAction,
    ) -> Option<ReadingPaneEvent> {
        let thread = self.current_thread.as_ref()?;
        let row = self.attachments().find(|a| a.id == attachment_id)?;
        let item = crate::handlers::attachments::AttachmentRef {
            account_id: thread.account_id.clone(),
            message_id: row.message_id.clone(),
            attachment_id: row.id.clone(),
            filename: row.filename.clone(),
            mime_type: row.mime_type.clone(),
        };
        Some(match action {
            AttachmentAction::Preview => ReadingPaneEvent::PreviewAttachment(
                crate::handlers::attachments::OpenAttachmentParams { item },
            ),
            AttachmentAction::Open => ReadingPaneEvent::OpenAttachment(
                crate::handlers::attachments::OpenAttachmentParams { item },
            ),
            AttachmentAction::Drag => ReadingPaneEvent::DragAttachment(
                crate::handlers::attachments::OpenAttachmentParams { item },
            ),
            AttachmentAction::Save => ReadingPaneEvent::SaveAttachment(
                crate::handlers::attachments::SaveAttachmentParams {
                    thread_id: thread.id.clone(),
                    item,
                },
            ),
        })
    }

    /// Every attachment of one message of the open conversation, to save
    /// them into one folder. `None` when nothing is loaded or it has none.
    fn build_save_all_event(&self, message_id: &str) -> Option<ReadingPaneEvent> {
        let thread = self.current_thread.as_ref()?;
        let items: Vec<_> = self
            .attachments()
            .filter(|attachment| attachment.message_id == message_id)
            .map(|attachment| crate::handlers::attachments::AttachmentRef {
                account_id: thread.account_id.clone(),
                message_id: attachment.message_id.clone(),
                attachment_id: attachment.id.clone(),
                filename: attachment.filename.clone(),
                mime_type: attachment.mime_type.clone(),
            })
            .collect();
        (!items.is_empty()).then(|| {
            ReadingPaneEvent::SaveAllAttachments(
                crate::handlers::attachments::SaveAllAttachmentsParams {
                    thread_id: thread.id.clone(),
                    subject: thread.subject.clone(),
                    items,
                },
            )
        })
    }

    /// The attachments of one message of the open conversation, as the
    /// chips its card shows: `None` when it has none or is not in it.
    pub fn attachments_of(&self, message_id: &str) -> Option<Element<'_, ReadingPaneMessage>> {
        message_attachments(self, message_id)
    }

    /// The inline images of the open conversation, by content id.
    pub fn inline_images(&self) -> &HashMap<String, mail_html::Bytes> {
        &self.inline_image_bytes
    }

    /// The message quoted at `position` of the message at `index`, as its
    /// card shows it: what answering it needs.
    pub fn quoted_original(&self, index: usize, position: usize) -> Option<QuotedOriginal> {
        let quoting = self.thread_messages.get(index)?;
        let state = self.html_bodies.get(index)?;
        let header = state.quote_header(position)?;
        let sender = widgets::quoted_sender(
            &self.thread_messages,
            index,
            position,
            header,
            self.date_display,
        );
        Some(QuotedOriginal {
            message: sender.message,
            name: header.name.clone(),
            address: sender.address,
            date: header.date.clone(),
            to: header.to.clone(),
            cc: header.cc.clone(),
            text: state.quote_text(position),
            account_id: quoting.account_id.clone(),
            quoted_at: quoting.date,
        })
    }

    /// Who the message at `index` was sent and copied to, or the message it
    /// quotes at position `quoted`: the same record its card shows.
    fn recipients_of(
        &self,
        index: usize,
        quoted: Option<usize>,
    ) -> Option<(Option<String>, Option<String>)> {
        let Some(position) = quoted else {
            let message = self.thread_messages.get(index)?;
            return Some((message.to_addresses.clone(), message.cc_addresses.clone()));
        };
        let header = self.html_bodies.get(index)?.quote_header(position)?;
        let sender = widgets::quoted_sender(
            &self.thread_messages,
            index,
            position,
            header,
            self.date_display,
        );
        Some((sender.recipients, sender.copies))
    }

    /// Start a background render of the HTML body at `index` when `start`
    /// is set and the body has a known width.
    fn start_html_render(&mut self, index: usize, start: bool) -> Task<ReadingPaneMessage> {
        let folded = self.thread_messages.get(index).is_some_and(|msg| {
            self.folded_messages.contains(&msg.id)
                && self.open_quotes.get(&msg.id).is_none_or(|positions| {
                    positions.iter().all(|&position| {
                        self.html_bodies
                            .get(index)
                            .is_some_and(|body| body.quote_opens_by_default(position))
                    })
                })
        });
        if !start
            && (folded
                || !self
                    .html_bodies
                    .get(index)
                    .is_some_and(mail_body::HtmlBodyState::has_deferred_pictures))
        {
            return Task::none();
        }
        let Some(html) = self.thread_messages.get(index).and_then(|msg| {
            // A translated message is drawn from its translated body.
            match self.translations.get(&msg.id) {
                Some(Translation::Shown(_, translated) | Translation::ShownInto(_, translated)) => {
                    Some(translated.clone())
                }
                _ => msg.body_html.clone(),
            }
        }) else {
            return Task::none();
        };
        let Some(state) = self.html_bodies.get_mut(index) else {
            return Task::none();
        };
        let nothing_shown = state.awaits_first_render();
        let Some(mut inputs) = state.start() else {
            return Task::none();
        };
        inputs.set_subject(self.thread_messages[index].subject.as_deref());
        // Measuring a saved fold to recover its history must not fetch
        // remote images while every card is closed.
        if folded {
            inputs.allow_remote = false;
        }
        let inline_images = self.inline_image_bytes.clone();
        // A render waits for every remote image, up to ten seconds when a
        // host is slow, and the mail stayed blank meanwhile. With nothing
        // on screen yet, the same mail is also rendered without its remote
        // content, which is immediate, and shown until the full one lands.
        let preview = if inputs.allow_remote && nothing_shown {
            let local = super::mail_body::RenderInputs {
                allow_remote: false,
                ..inputs
            };
            Task::perform(
                super::mail_body::render(html.clone(), local, inline_images.clone()),
                move |body| ReadingPaneMessage::HtmlBodyPreviewed {
                    index,
                    ticket: inputs.ticket,
                    body,
                },
            )
        } else {
            Task::none()
        };
        // A remote render can also replace a fast local preview.
        let replacement = (!nothing_shown || inputs.allow_remote).then(|| {
            self.open_quotes
                .get(&self.thread_messages[index].id)
                .cloned()
                .unwrap_or_default()
        });
        let full = Task::perform(
            state.render_for_width(html, inputs, inline_images),
            std::convert::identity,
        )
        .then(move |body| super::mail_body::prepare_body(body, replacement.as_ref()))
        .map(move |body| ReadingPaneMessage::HtmlBodyRendered {
            index,
            inputs,
            body,
        });
        Task::batch([preview, full])
    }

    /// Ask which language the message at `index` is written in, once its
    /// text is on screen. Own messages are not asked about.
    fn detect_language(&mut self, index: usize) -> Task<ReadingPaneMessage> {
        let Some(msg) = self.thread_messages.get(index) else {
            return Task::none();
        };
        if msg.is_own_message || self.language_asked.contains(&msg.id) {
            return Task::none();
        }
        let Some(text) = self
            .html_bodies
            .get(index)
            .and_then(super::mail_body::HtmlBodyState::rendered_text)
        else {
            return Task::none();
        };
        let id = msg.id.clone();
        self.language_asked.insert(id.clone());
        Task::perform(crate::translate::detect(text), move |detection| {
            ReadingPaneMessage::LanguageDetected(id.clone(), detection)
        })
    }

    /// Start translating the message with this id, or bring back the
    /// translation made earlier.
    fn translate(&mut self, message_id: &str) -> Task<ReadingPaneMessage> {
        let Some(index) = self
            .thread_messages
            .iter()
            .position(|msg| msg.id == message_id)
        else {
            return Task::none();
        };
        let language = match self.translations.remove(message_id) {
            Some(Translation::SetAside(language, translated)) => {
                self.translations.insert(
                    message_id.to_owned(),
                    Translation::Shown(language, translated),
                );
                return self.redraw_body(index);
            }
            // Already being translated ahead: shown as soon as it is done.
            Some(Translation::Prefetching(language, request)) => {
                self.translations.insert(
                    message_id.to_owned(),
                    Translation::Running(language, request),
                );
                return Task::none();
            }
            Some(Translation::Offered(language) | Translation::Failed(language)) => language,
            // Downloaded since the message opened: translated now. Still
            // missing: the languages to download, in the settings.
            Some(Translation::NeedsDownload(language)) => {
                let target = crate::translate::target_language();
                if crate::translation_models::chain(&language.code, &target).is_err() {
                    self.translations
                        .insert(message_id.to_owned(), Translation::NeedsDownload(language));
                    return Task::done(ReadingPaneMessage::OpenTranslationLanguages);
                }
                language
            }
            Some(other) => {
                self.translations.insert(message_id.to_owned(), other);
                return Task::none();
            }
            None => return Task::none(),
        };
        self.start_translation(message_id, index, language, false)
    }

    /// Translate the message with this id ahead of a click, if it is still
    /// open and nothing was asked of it meanwhile.
    fn prefetch(&mut self, message_id: &str) -> Task<ReadingPaneMessage> {
        let Some(index) = self
            .thread_messages
            .iter()
            .position(|msg| msg.id == message_id)
        else {
            return Task::none();
        };
        let Some(Translation::Offered(language)) = self.translations.remove(message_id) else {
            return Task::none();
        };
        self.start_translation(message_id, index, language, true)
    }

    /// Translate the message at `index` into the reader's language, on
    /// screen sentence after sentence or, `ahead` of a click, kept aside.
    fn start_translation(
        &mut self,
        message_id: &str,
        index: usize,
        language: crate::translate::Language,
        ahead: bool,
    ) -> Task<ReadingPaneMessage> {
        let Some(html) = self.thread_messages[index].body_html.clone() else {
            self.translations
                .insert(message_id.to_owned(), Translation::Offered(language));
            return Task::none();
        };
        let source = language.code.clone();
        self.translation_requests += 1;
        let request = self.translation_requests;
        let state = if ahead {
            Translation::Prefetching(language, request)
        } else {
            Translation::Running(language, request)
        };
        self.translations.insert(message_id.to_owned(), state);
        let id = message_id.to_owned();
        let (task, handle) = Task::perform(
            crate::translate::translate_html(html, source),
            move |translated| ReadingPaneMessage::Translated(id.clone(), request, translated),
        )
        .abortable();
        self.translation_tasks
            .insert(message_id.to_owned(), handle.abort_on_drop());
        task
    }

    /// Start translating the message with this id into the language with
    /// this code, the reader's choice from the menu.
    fn translate_into(&mut self, message_id: &str, target: String) -> Task<ReadingPaneMessage> {
        self.translate_menu = None;
        let Some(html) = self
            .thread_messages
            .iter()
            .find(|msg| msg.id == message_id)
            .and_then(|msg| msg.body_html.clone())
        else {
            return Task::none();
        };
        self.translation_requests += 1;
        let request = self.translation_requests;
        self.translations.insert(
            message_id.to_owned(),
            Translation::RunningInto(target.clone(), request),
        );
        let id = message_id.to_owned();
        let (task, handle) = Task::perform(
            crate::translate::translate_into(html, target),
            move |translated| ReadingPaneMessage::TranslatedInto(id.clone(), request, translated),
        )
        .abortable();
        // Replaces, and so stops, a translation into the reader's language
        // made ahead.
        self.translation_tasks
            .insert(message_id.to_owned(), handle.abort_on_drop());
        task
    }

    /// Draw the body at `index` again after what it shows changed.
    fn redraw_body(&mut self, index: usize) -> Task<ReadingPaneMessage> {
        let start = self
            .html_bodies
            .get_mut(index)
            .is_some_and(super::mail_body::HtmlBodyState::swap_content);
        self.start_html_render(index, start)
    }

    /// Look for a one-time code in what the HTML body shows, for emails
    /// whose plain-text part is missing or leaves the code out.
    fn find_code_in_rendered_text(&mut self, index: usize) {
        let Some(msg) = self.thread_messages.get(index) else {
            return;
        };
        if msg.is_own_message || self.verification_codes.contains_key(&msg.id) {
            return;
        }
        let code = self
            .html_bodies
            .get(index)
            .and_then(super::mail_body::HtmlBodyState::rendered_text)
            .and_then(|text| fresh_verification_code(msg.date, msg.subject.as_deref(), &text));
        if let Some(code) = code {
            self.verification_codes.insert(msg.id.clone(), code);
        }
    }

    /// Why not to take the sender of this message at its word, when
    /// detection is on and something says so.
    pub fn sender_warning_of(&self, message_id: &str) -> Option<&rtsk::phishing::SenderWarning> {
        self.sender_warnings
            .get(message_id)
            .filter(|_| self.phishing_detection)
    }

    /// Any link action closes the open link menu, whichever message it is in.
    fn handle_body_link(
        &mut self,
        index: usize,
        action: super::mail_body::LinkAction,
    ) -> (Task<ReadingPaneMessage>, Option<ReadingPaneEvent>) {
        use super::mail_body::LinkAction;

        self.html_bodies
            .iter_mut()
            .for_each(super::mail_body::HtmlBodyState::close_link_menu);
        match action {
            LinkAction::Open(url) => {
                open_url_in_browser(&url);
                (Task::none(), None)
            }
            LinkAction::ShowMenu { href, at } => {
                if let Some(state) = self.html_bodies.get_mut(index) {
                    state.show_link_menu(href, at);
                }
                (Task::none(), None)
            }
            LinkAction::CloseMenu => (Task::none(), None),
            LinkAction::Copy(value) => (iced::clipboard::write(value).discard(), None),
            LinkAction::Compose(address) => {
                (Task::none(), Some(ReadingPaneEvent::ComposeTo { address }))
            }
        }
    }

    fn outgoing_bodies(&mut self) -> impl Iterator<Item = &mut OutgoingBody> {
        self.held_send
            .iter_mut()
            .map(|held| &mut held.body)
            .chain(self.outgoing.iter_mut().map(|reply| &mut reply.body))
    }

    /// Re-render every open HTML body at a new reading zoom.
    pub fn set_reading_zoom(&mut self, zoom: f32) -> Task<ReadingPaneMessage> {
        let starts: Vec<usize> = self
            .html_bodies
            .iter_mut()
            .enumerate()
            .filter_map(|(index, state)| state.set_zoom(zoom).then_some(index))
            .collect();
        let messages = Task::batch(
            starts
                .into_iter()
                .map(|index| self.start_html_render(index, true)),
        );
        let outgoing = self
            .outgoing_bodies()
            .filter_map(|body| body.state.set_zoom(zoom).then(|| body.render()));
        Task::batch([messages, Task::batch(outgoing)])
    }

    /// Re-render every open HTML body on a new page appearance.
    pub fn set_reading_appearance(
        &mut self,
        appearance: mail_html::Appearance,
    ) -> Task<ReadingPaneMessage> {
        let starts: Vec<usize> = self
            .html_bodies
            .iter_mut()
            .enumerate()
            .filter_map(|(index, state)| state.set_appearance(appearance).then_some(index))
            .collect();
        let messages = Task::batch(
            starts
                .into_iter()
                .map(|index| self.start_html_render(index, true)),
        );
        let outgoing = self
            .outgoing_bodies()
            .filter_map(|body| body.state.set_appearance(appearance).then(|| body.render()));
        Task::batch([messages, Task::batch(outgoing)])
    }

    pub fn new() -> Self {
        Self {
            thread_messages: Vec::new(),
            fold_motion: Default::default(),
            folded_messages: Default::default(),
            expanded_recipients: Default::default(),
            open_quotes: Default::default(),
            thread_attachments: Vec::new(),
            quote_attachments: Vec::new(),
            quote_originals: HashMap::new(),
            quotes_looked_up: std::collections::HashSet::new(),
            thread_labels: Vec::new(),
            focused_message: None,
            date_display: DateDisplay::RelativeOffset,
            current_thread: None,
            search_highlight_terms: Vec::new(),
            match_target: None,
            attachment_menu: None,
            html_bodies: Vec::new(),
            inline_image_bytes: HashMap::new(),
            inline_images_evicted: false,
            invites: HashMap::new(),
            unsubscribe_methods: HashMap::new(),
            unsubscribe_status: HashMap::new(),
            verification_codes: HashMap::new(),
            copied_code: Default::default(),
            just_unsubscribed: Default::default(),
            phishing_detection: true,
            own_domains: Vec::new(),
            sender_warnings: HashMap::new(),
            auto_translate: false,
            ai_enabled: false,
            ai_summary: None,
            ai_replies: Vec::new(),
            ai_loading: false,
            ai_error: None,
            translations: HashMap::new(),
            language_asked: std::collections::HashSet::new(),
            translation_requests: 0,
            translation_tasks: HashMap::new(),
            translate_menu: None,
            held_send: None,
            outgoing: Vec::new(),
        }
    }

    pub(crate) fn preview_reply(
        &mut self,
        draft: String,
        send_id: String,
        account: String,
        thread: String,
        sender: String,
        compose: &crate::pop_out::compose::ComposeState,
    ) {
        self.outgoing
            .retain(|reply| reply.visible() && reply.draft != draft);
        if self.outgoing.len() >= 32 {
            self.outgoing.remove(0);
        }
        let existing = self
            .thread_messages
            .iter()
            .filter(|message| {
                message.account_id == account
                    && message.thread_id == thread
                    && message.is_own_message
            })
            .map(|message| message.id.clone())
            .collect();
        self.outgoing.push(OutgoingReply {
            draft,
            send_id,
            account,
            thread,
            sender,
            existing,
            body: compose.reply_preview().into(),
            authored_prefix: compose
                .authored_plain_text()
                .split_whitespace()
                .take(12)
                .collect::<Vec<_>>()
                .join(" "),
            created: jiff::Timestamp::now().as_millisecond(),
            stage: ReplyStage::Waiting,
        });
    }

    pub(crate) fn has_cancel_button(&self, id: &str) -> bool {
        if let Some(held) = &self.held_send {
            return held.cancellable && held.send_id == id;
        }
        self.outgoing.iter().any(|reply| {
            reply.stage == ReplyStage::Waiting
                && reply.send_id == id
                && self.has_loaded_thread(&reply.account, &reply.thread)
        })
    }

    pub(crate) fn sending_reply(&mut self, draft: &str) {
        if let Some(reply) = self.outgoing.iter_mut().find(|reply| reply.draft == draft) {
            reply.stage = ReplyStage::Sending;
            reply.created = jiff::Timestamp::now().as_millisecond();
        }
    }

    pub(crate) fn settle_reply(&mut self, draft: &str, sent: bool) {
        if let Some(index) = self.outgoing.iter().position(|reply| reply.draft == draft) {
            if sent {
                self.outgoing[index].stage = ReplyStage::Sent(std::time::Instant::now());
            } else {
                self.outgoing.remove(index);
            }
        }
    }

    fn reconcile_replies(&mut self, messages: &[ThreadMessage]) {
        self.outgoing.retain(OutgoingReply::visible);
        if self.outgoing.is_empty() {
            return;
        }
        // A synchronized copy replaces at most one preview, even across repeated refreshes.
        for message in messages.iter().filter(|message| message.is_own_message) {
            if let Some(index) = self
                .outgoing
                .iter()
                .position(|reply| reply.matches(message))
            {
                self.outgoing.remove(index);
                for reply in &mut self.outgoing {
                    if reply.account == message.account_id
                        && reply.thread == message.thread_id
                        && !reply.existing.contains(&message.id)
                    {
                        reply.existing.push(message.id.clone());
                    }
                }
            }
        }
    }

    /// Whether the messages of this thread are loaded and on display.
    pub fn has_loaded_thread(&self, account_id: &str, thread_id: &str) -> bool {
        self.current_thread
            .as_ref()
            .is_some_and(|t| t.account_id == account_id && t.id == thread_id)
            && !self.thread_messages.is_empty()
    }

    pub fn set_thread(&mut self, thread: Option<&Thread>) {
        self.held_send = None;
        self.current_thread = thread.map(|t| ThreadRef {
            account_id: t.account_id.clone(),
            id: t.id.clone(),
            subject: t.subject.clone(),
            is_starred: t.is_starred,
        });
        self.thread_messages.clear();
        self.fold_motion = Default::default();
        self.folded_messages.clear();
        self.expanded_recipients.clear();
        self.open_quotes.clear();
        self.thread_attachments.clear();
        self.forget_quote_originals();
        self.thread_labels.clear();
        self.focused_message = None;
        self.match_target = None;
        self.attachment_menu = None;
        self.html_bodies.clear();
        self.inline_image_bytes.clear();
        self.inline_images_evicted = false;
        self.invites.clear();
        self.unsubscribe_methods.clear();
        self.verification_codes.clear();
        self.copied_code = Default::default();
        self.sender_warnings.clear();
        self.translations.clear();
        self.translation_tasks.clear();
        self.language_asked.clear();
        self.translate_menu = None;
        self.ai_summary = None;
        self.ai_replies.clear();
        self.ai_loading = false;
        self.ai_error = None;
    }

    /// Return the currently loaded thread id, if any.
    pub(crate) fn note_target(&self) -> Option<(String, String, String)> {
        self.current_thread.as_ref().map(|thread| {
            (
                thread.account_id.clone(),
                thread.id.clone(),
                thread
                    .subject
                    .clone()
                    .unwrap_or_else(|| t!("main.no_subject").into_owned()),
            )
        })
    }

    pub fn current_thread_id(&self) -> Option<&str> {
        self.current_thread.as_ref().map(|t| t.id.as_str())
    }

    /// Apply a completed thread summary if this thread is still displayed.
    pub fn apply_ai_summary(&mut self, thread_id: &str, result: Result<String, String>) {
        if self.current_thread_id() != Some(thread_id) {
            return;
        }
        self.ai_loading = false;
        match result {
            Ok(summary) => {
                self.ai_summary = Some(summary);
                self.ai_error = None;
            }
            Err(err) => {
                self.ai_error = Some(err);
            }
        }
    }

    /// Apply suggested replies if this thread is still displayed.
    pub fn apply_ai_replies(&mut self, thread_id: &str, result: Result<Vec<String>, String>) {
        if self.current_thread_id() != Some(thread_id) {
            return;
        }
        if let Ok(replies) = result {
            self.ai_replies = replies;
        }
    }

    // A cached thread can be followed by a more complete sync. Preserve
    // manual choices on refresh, but fold newly fetched history too.
    fn sync_folds(&mut self, incoming: &[ThreadMessage]) {
        let identity =
            |message: &ThreadMessage| (message.account_id.clone(), message.thread_id.clone());
        let changed = self.thread_messages.first().map(identity) != incoming.first().map(identity);
        if changed {
            self.forget_quote_originals();
            self.folded_messages.clear();
            self.expanded_recipients.clear();
            self.open_quotes.clear();
        }
        self.focused_message = self
            .focused_message
            .filter(|_| !changed)
            .and_then(|index| self.thread_messages.get(index))
            .and_then(|previous| {
                incoming
                    .iter()
                    .position(|message| message.id == previous.id)
            });
        let Some(latest) = incoming.iter().rev().max_by_key(|message| message.date) else {
            return;
        };
        let existing: std::collections::HashSet<_> = self
            .thread_messages
            .iter()
            .filter(|_| !changed)
            .map(|message| message.id.as_str())
            .collect();
        let latest_changed = changed
            || self
                .thread_messages
                .iter()
                .rev()
                .max_by_key(|message| message.date)
                .is_none_or(|previous| previous.id != latest.id);
        let remaining: std::collections::HashSet<_> =
            incoming.iter().map(|message| message.id.as_str()).collect();
        self.open_quotes
            .retain(|id, _| remaining.contains(id.as_str()));
        self.expanded_recipients
            .retain(|(id, _)| remaining.contains(id.as_str()));
        self.folded_messages
            .retain(|id| remaining.contains(id.as_str()));
        for message in incoming {
            if message.id != latest.id
                && (latest_changed || !existing.contains(message.id.as_str()))
            {
                self.folded_messages.insert(message.id.clone());
            }
        }
        if latest_changed {
            self.folded_messages.remove(&latest.id);
        }
    }

    /// Load thread detail from core's get_thread_detail response.
    pub fn load_thread_detail(&mut self, detail: AppThreadDetail) {
        // Update thread ref with detail data
        self.current_thread = Some(ThreadRef {
            account_id: detail.account_id.clone(),
            id: detail.thread_id.clone(),
            subject: detail.subject,
            is_starred: detail.is_starred,
        });

        self.html_bodies = detail
            .messages
            .iter()
            .map(|msg| mail_body::HtmlBodyState::for_message(msg.is_own_message))
            .collect();

        self.invites = detail
            .messages
            .iter()
            .filter(|msg| {
                super::invite_card::InviteKind::of(msg)
                    == Some(super::invite_card::InviteKind::Request)
            })
            .map(|msg| (msg.id.clone(), super::invite_card::InviteCard::new(msg)))
            .collect();
        self.unsubscribe_methods = detail
            .messages
            .iter()
            .filter(|msg| !msg.is_own_message)
            // A bill or a payment reminder carries list headers too; leaving
            // that "list" would stop the reminders.
            .filter(|msg| {
                !crate::unsubscribe::is_transactional(
                    msg.subject.as_deref(),
                    detail
                        .attachments
                        .iter()
                        .filter(|attachment| attachment.message_id == msg.id)
                        .filter_map(|attachment| attachment.filename.as_deref()),
                )
            })
            .filter_map(|msg| {
                crate::unsubscribe::method_for(crate::unsubscribe::ListHeaders {
                    list_unsubscribe: msg.list_unsubscribe.as_deref(),
                    list_unsubscribe_post: msg.list_unsubscribe_post.as_deref(),
                    auth_results: msg.auth_results.as_deref(),
                    body_html: msg.body_html.as_deref(),
                })
                .map(|method| (msg.id.clone(), method))
            })
            .collect();
        self.verification_codes = detail
            .messages
            .iter()
            .filter(|msg| !msg.is_own_message)
            .filter_map(|msg| {
                fresh_verification_code(msg.date, msg.subject.as_deref(), msg.body_text.as_deref()?)
                    .map(|code| (msg.id.clone(), code))
            })
            .collect();
        self.copied_code = Default::default();
        self.sender_warnings = detail
            .messages
            .iter()
            .filter(|msg| !msg.is_own_message)
            .filter_map(|msg| {
                rtsk::phishing::sender_warning(
                    rtsk::phishing::Sender {
                        name: msg.from_name.as_deref(),
                        address: msg.from_address.as_deref(),
                        auth_results: msg.auth_results.as_deref(),
                    },
                    &self.own_domains,
                )
                .map(|warning| (msg.id.clone(), warning))
            })
            .collect();
        self.reconcile_replies(&detail.messages);
        self.sync_folds(&detail.messages);
        for message in &detail.messages {
            match detail
                .card_states
                .get(&message.id, message.message_id_header.as_deref())
            {
                Some(true) => {
                    self.folded_messages.remove(&message.id);
                }
                Some(false) => {
                    self.open_quotes.entry(message.id.clone()).or_default();
                    self.folded_messages.insert(message.id.clone());
                }
                None => {}
            }
        }
        self.thread_messages = detail.messages;
        self.thread_attachments = detail.attachments;
        self.attachment_menu = None;
        self.thread_labels = detail.labels;
        self.inline_image_bytes = super::mail_body::inline_image_bytes(&detail.inline_images);
        self.inline_images_evicted = false;
    }

    /// Evict rendered HTML bodies and inline image bytes to reclaim RAM while
    /// the app is hidden or minimized. Returns `(html_bytes, inline_image_bytes)`.
    pub fn trim_caches(&mut self) -> (usize, usize) {
        let html_bytes: usize = self
            .html_bodies
            .iter_mut()
            .map(super::mail_body::HtmlBodyState::evict_render)
            .sum();
        let html_bytes = html_bytes
            + self
                .outgoing_bodies()
                .map(|body| body.state.evict_render())
                .sum::<usize>();
        let inline_bytes: usize = self
            .inline_image_bytes
            .values()
            .map(mail_html::Bytes::len)
            .sum();
        if !self.inline_image_bytes.is_empty() {
            self.inline_image_bytes.clear();
            self.inline_image_bytes.shrink_to_fit();
            self.inline_images_evicted = true;
        }
        (html_bytes, inline_bytes)
    }

    /// Returns `(account_id, thread_id)` when inline CID images were evicted
    /// and must be reloaded before re-rendering HTML bodies.
    pub fn needs_inline_image_reload(&self) -> Option<(String, String)> {
        if !self.inline_images_evicted {
            return None;
        }
        let thread = self.current_thread.as_ref()?;
        Some((thread.account_id.clone(), thread.id.clone()))
    }

    /// Re-populate evicted inline CID images for the open thread (if still the
    /// same thread) and kick off HTML re-renders.
    pub fn restore_inline_images(
        &mut self,
        account_id: &str,
        thread_id: &str,
        images: HashMap<String, mail_html::Bytes>,
    ) -> Task<ReadingPaneMessage> {
        let same_thread = self
            .current_thread
            .as_ref()
            .is_some_and(|t| t.account_id == account_id && t.id == thread_id);
        if !same_thread {
            return Task::none();
        }
        self.inline_image_bytes = images;
        self.inline_images_evicted = false;
        self.restore_html_renders()
    }

    /// Restart HTML renders for every message whose render was evicted.
    pub fn restore_html_renders(&mut self) -> Task<ReadingPaneMessage> {
        let starts: Vec<usize> = self
            .html_bodies
            .iter()
            .enumerate()
            .filter_map(|(index, state)| state.needs_render().then_some(index))
            .collect();
        let messages = Task::batch(
            starts
                .into_iter()
                .map(|index| self.start_html_render(index, true)),
        );
        let outgoing = self
            .outgoing_bodies()
            .filter(|body| body.state.needs_render())
            .map(OutgoingBody::render);
        Task::batch([messages, Task::batch(outgoing)])
    }

    /// Open the loaded conversation on the message a search result was
    /// found through, keeping the order of the messages: the view scrolls
    /// down to it. Nothing moves when it is the message already on top, or
    /// when it is not in the conversation.
    pub fn open_on_match(&mut self, message_id: &str) -> Task<ReadingPaneMessage> {
        let index = self
            .thread_messages
            .iter()
            .position(|message| message.id == message_id);
        if index.is_some() {
            self.focused_message = index;
            self.folded_messages.remove(message_id);
        }
        self.match_target = index.filter(|index| *index > 0).map(|index| MatchTarget {
            aim: Aim::Card(index, 0.0),
            until: std::time::Instant::now() + MATCH_FOLLOW,
        });
        self.scroll_to_match()
    }

    /// Scroll the loaded conversation back to where the reader had left it
    /// before the app was relaunched: `anchor` is the message that was at
    /// the top and how far down into it, `offset` the bare position used
    /// when no message held the place.
    pub fn resume_at(
        &mut self,
        offset: f32,
        anchor: Option<(usize, f32)>,
    ) -> Task<ReadingPaneMessage> {
        let aim = match anchor {
            Some((index, below)) if index < self.thread_messages.len() => {
                self.focused_message = Some(index);
                self.folded_messages.remove(&self.thread_messages[index].id);
                Aim::Card(index, below)
            }
            _ if offset > 0.0 => Aim::Offset(offset),
            _ => {
                self.match_target = None;
                return Task::none();
            }
        };
        self.match_target = Some(MatchTarget {
            aim,
            until: std::time::Instant::now() + RESUME_FOLLOW,
        });
        self.scroll_to_match()
    }

    fn focus_card(&mut self, index: usize) -> Task<ReadingPaneMessage> {
        self.focused_message = Some(index);
        self.folded_messages.remove(&self.thread_messages[index].id);
        self.match_target = Some(MatchTarget {
            aim: Aim::Card(index, 0.0),
            until: std::time::Instant::now() + MATCH_FOLLOW,
        });
        self.scroll_to_match()
    }

    /// Bring the matched message to the top of the view, while the view
    /// still follows it.
    fn scroll_to_match(&mut self) -> Task<ReadingPaneMessage> {
        let Some(target) = &self.match_target else {
            return Task::none();
        };
        if std::time::Instant::now() > target.until {
            self.match_target = None;
            return Task::none();
        }
        let list = iced::advanced::widget::Id::from(MESSAGE_LIST_ID);
        match target.aim {
            Aim::Card(index, below) => iced::advanced::widget::operate(
                super::scroll_to_child::scroll_to_child::<()>(list, message_card_id(index), below),
            )
            .discard(),
            Aim::Offset(offset) => iced::widget::operation::scroll_to(
                list,
                iced::widget::operation::AbsoluteOffset {
                    x: None,
                    y: Some(offset),
                },
                iced::widget::operation::Animation::Instant,
            ),
        }
    }

    /// Invites still waiting for their calendar lookup, as
    /// `(message_id, account_id, uid)`. `rich_reply` says which accounts
    /// take comments and proposed times with a response.
    pub fn pending_invite_lookups(
        &mut self,
        rich_reply: impl Fn(&str) -> bool,
    ) -> Vec<(String, String, String)> {
        let mut lookups = Vec::new();
        for msg in &self.thread_messages {
            let Some(card) = self.invites.get_mut(&msg.id) else {
                continue;
            };
            card.rich_reply = rich_reply(&msg.account_id);
            if let (super::invite_card::InviteLookup::Loading, Some(uid)) =
                (&card.lookup, msg.meeting_invite_uid.as_ref())
            {
                lookups.push((msg.id.clone(), msg.account_id.clone(), uid.clone()));
            }
        }
        lookups
    }

    /// Start leaving the list of the message with this id: mark it in
    /// progress and say how. `None` when it offers no way out, or when it
    /// is already in progress or done.
    fn begin_unsubscribe(&mut self, message_id: &str) -> Option<ReadingPaneEvent> {
        use crate::unsubscribe::UnsubscribeStatus;

        let method = self.unsubscribe_methods.get(message_id)?.clone();
        let account_id = self
            .thread_messages
            .iter()
            .find(|msg| msg.id == message_id)?
            .account_id
            .clone();
        if matches!(
            self.unsubscribe_status
                .get(&(account_id.clone(), message_id.to_owned())),
            Some(UnsubscribeStatus::Working | UnsubscribeStatus::Done)
        ) {
            return None;
        }
        self.store_unsubscribe(&account_id, message_id, UnsubscribeStatus::Working);
        Some(ReadingPaneEvent::Unsubscribe {
            message_id: message_id.to_string(),
            account_id,
            method,
        })
    }

    /// Leave the list of the open thread, for the toolbar and menu command:
    /// the focused message when it offers a way out, else the most recent
    /// one that does. `None` when no message of the thread offers one.
    pub fn unsubscribe_from_open_thread(&mut self) -> Option<ReadingPaneEvent> {
        let focused = self
            .focused_message
            .and_then(|index| self.thread_messages.get(index))
            .map(|msg| msg.id.clone())
            .filter(|id| self.unsubscribe_methods.contains_key(id));
        // Messages are newest-first.
        let message_id = focused.or_else(|| {
            self.thread_messages
                .iter()
                .find(|msg| self.unsubscribe_methods.contains_key(&msg.id))
                .map(|msg| msg.id.clone())
        })?;
        self.begin_unsubscribe(&message_id)
    }

    /// Whether a message of the open thread offers a way out of its list.
    pub fn offers_unsubscribe(&self) -> bool {
        !self.unsubscribe_methods.is_empty()
    }

    /// Settle leaving the list of the message with this id.
    pub fn finish_unsubscribe(
        &mut self,
        account_id: &str,
        message_id: &str,
        status: crate::unsubscribe::UnsubscribeStatus,
    ) -> Task<ReadingPaneMessage> {
        let done = status == crate::unsubscribe::UnsubscribeStatus::Done;
        self.store_unsubscribe(account_id, message_id, status);
        if done {
            self.just_unsubscribed
                .confirm((account_id.to_owned(), message_id.to_owned()))
                .map(ReadingPaneMessage::UnsubscribeFeedback)
        } else {
            Task::none()
        }
    }

    fn store_unsubscribe(
        &mut self,
        account_id: &str,
        message_id: &str,
        status: crate::unsubscribe::UnsubscribeStatus,
    ) {
        let key = (account_id.to_owned(), message_id.to_owned());
        const MAX_UNSUBSCRIBE_STATUS: usize = 512;
        if self.unsubscribe_status.len() >= MAX_UNSUBSCRIBE_STATUS
            && !self.unsubscribe_status.contains_key(&key)
            && let Some(evict) = self.unsubscribe_status.keys().next().cloned()
        {
            self.unsubscribe_status.remove(&evict);
        }
        self.unsubscribe_status.insert(key, status);
    }

    /// Settle the in-flight response of an invite card.
    pub fn finish_invite_response(&mut self, message_id: &str, result: Result<(), String>) {
        if let Some(card) = self.invites.get_mut(message_id) {
            card.finish(result);
        }
    }

    /// Update the star state for a thread if it's currently displayed.
    pub fn update_star(&mut self, account_id: &str, thread_id: &str, is_starred: bool) {
        if let Some(ref mut t) = self.current_thread
            && t.account_id == account_id
            && t.id == thread_id
        {
            t.is_starred = is_starred;
        }
    }

    /// Get the message ID of the currently focused message (for CommandContext).
    #[allow(dead_code)] // CommandContext consumer not yet calling this
    pub fn focused_message_id(&self) -> Option<String> {
        let idx = self.focused_message?;
        self.thread_messages.get(idx).map(|m| m.id.clone())
    }
}

// ── Component impl ─────────────────────────────────────

impl Component for ReadingPane {
    type Message = ReadingPaneMessage;
    type Event = ReadingPaneEvent;

    fn update(
        &mut self,
        message: ReadingPaneMessage,
    ) -> (Task<ReadingPaneMessage>, Option<ReadingPaneEvent>) {
        match message {
            ReadingPaneMessage::SummarizeThread => {
                if self.ai_loading || self.thread_messages.is_empty() {
                    return (Task::none(), None);
                }
                self.ai_loading = true;
                self.ai_error = None;
                (Task::none(), Some(ReadingPaneEvent::SummarizeThread))
            }
            ReadingPaneMessage::DismissAiSummary => {
                self.ai_summary = None;
                self.ai_replies.clear();
                self.ai_loading = false;
                self.ai_error = None;
                (Task::none(), None)
            }
            ReadingPaneMessage::UseSuggestedReply(reply) => (
                Task::none(),
                Some(ReadingPaneEvent::ReplyWithSuggestedText(reply)),
            ),
            ReadingPaneMessage::ToggleAttachmentMenu(att_id) => {
                self.attachment_menu = if self.attachment_menu.as_deref() == Some(att_id.as_str()) {
                    None
                } else {
                    Some(att_id)
                };
                (Task::none(), None)
            }
            ReadingPaneMessage::CloseAttachmentMenu => {
                self.attachment_menu = None;
                (Task::none(), None)
            }
            ReadingPaneMessage::PreviewAttachment(att_id) => {
                self.attachment_menu = None;
                let event = self.build_attachment_event(&att_id, AttachmentAction::Preview);
                (Task::none(), event)
            }
            ReadingPaneMessage::OpenAttachment(att_id) => {
                self.attachment_menu = None;
                let event = self.build_attachment_event(&att_id, AttachmentAction::Open);
                (Task::none(), event)
            }
            ReadingPaneMessage::SaveAttachment(att_id) => {
                self.attachment_menu = None;
                let event = self.build_attachment_event(&att_id, AttachmentAction::Save);
                (Task::none(), event)
            }
            ReadingPaneMessage::SaveAllAttachments(message_id) => {
                self.attachment_menu = None;
                (Task::none(), self.build_save_all_event(&message_id))
            }
            ReadingPaneMessage::DragAttachment(att_id) => {
                self.attachment_menu = None;
                let event = self.build_attachment_event(&att_id, AttachmentAction::Drag);
                (Task::none(), event)
            }
            ReadingPaneMessage::ReleaseAttachmentDrag => {
                (Task::none(), Some(ReadingPaneEvent::ReleaseAttachmentDrag))
            }
            ReadingPaneMessage::PopOut(index) => {
                let event = ReadingPaneEvent::OpenMessagePopOut {
                    message_index: index,
                };
                (Task::none(), Some(event))
            }
            ReadingPaneMessage::Reply(index) => (
                Task::none(),
                Some(ReadingPaneEvent::ReplyToMessage {
                    message_index: index,
                }),
            ),
            ReadingPaneMessage::ReplyAll(index) => (
                Task::none(),
                Some(ReadingPaneEvent::ReplyAllToMessage {
                    message_index: index,
                }),
            ),
            ReadingPaneMessage::Forward(index) => (
                Task::none(),
                Some(ReadingPaneEvent::ForwardMessage {
                    message_index: index,
                }),
            ),
            ReadingPaneMessage::ActOnQuote(index, position, action) => (
                Task::none(),
                Some(ReadingPaneEvent::ActOnQuote {
                    message_index: index,
                    position,
                    action,
                }),
            ),
            ReadingPaneMessage::ShowRecipients(index, quoted) => {
                if let Some((to, cc)) = self.recipients_of(index, quoted)
                    && let Some(message) = self.thread_messages.get(index)
                {
                    if super::recipients::needs_dialog(to.as_deref(), cc.as_deref()) {
                        return (
                            Task::none(),
                            Some(ReadingPaneEvent::ShowRecipients { to, cc }),
                        );
                    }
                    let key = (message.id.clone(), quoted);
                    if !self.expanded_recipients.remove(&key) {
                        self.expanded_recipients.insert(key);
                    }
                }
                (Task::none(), None)
            }
            ReadingPaneMessage::EditContact(email) => {
                (Task::none(), Some(ReadingPaneEvent::EditContact { email }))
            }
            ReadingPaneMessage::NoteCommitment(index) => {
                let selected = self
                    .html_bodies
                    .get(index)
                    .and_then(super::mail_body::HtmlBodyState::selected_text);
                let text = selected.or_else(|| {
                    self.thread_messages
                        .get(index)
                        .and_then(|message| message.subject.clone())
                });
                let event = text.map(|text| ReadingPaneEvent::NoteCommitment {
                    message_index: index,
                    text,
                    direction: super::commitment_dialog::Direction::Owed,
                });
                (Task::none(), event)
            }
            ReadingPaneMessage::CreateEventFromEmail(index) => (
                Task::none(),
                Some(ReadingPaneEvent::CreateEventFromEmail {
                    message_index: index,
                }),
            ),
            ReadingPaneMessage::Invite(message_id, invite_message) => {
                let Some(card) = self.invites.get_mut(&message_id) else {
                    return (Task::none(), None);
                };
                let tz = jiff::tz::TimeZone::system();
                match card.update(invite_message, &tz) {
                    Some(super::invite_card::InviteAction::Open(url)) => {
                        open_url_in_browser(&url);
                        (Task::none(), None)
                    }
                    Some(super::invite_card::InviteAction::Respond {
                        event_id,
                        response,
                        reply,
                    }) => {
                        let account_id = self
                            .thread_messages
                            .iter()
                            .find(|msg| msg.id == message_id)
                            .map(|msg| msg.account_id.clone());
                        let Some(account_id) = account_id else {
                            card.finish(Err(t!("main.reading_pane.message_not_open").into_owned()));
                            return (Task::none(), None);
                        };
                        (
                            Task::none(),
                            Some(ReadingPaneEvent::RespondToMeetingInvite {
                                message_id,
                                account_id,
                                event_id,
                                response,
                                reply,
                            }),
                        )
                    }
                    None => (Task::none(), None),
                }
            }
            ReadingPaneMessage::RestoreJunk {
                account,
                thread,
                message,
            } => {
                let event = self
                    .thread_messages
                    .iter()
                    .find(|msg| {
                        msg.in_junk
                            && msg.account_id == account
                            && msg.thread_id == thread
                            && msg.id == message
                    })
                    .map(|msg| ReadingPaneEvent::RestoreJunk {
                        account,
                        thread,
                        message,
                        sender: self.wanted_sender(msg).map(str::to_owned),
                    });
                (Task::none(), event)
            }
            ReadingPaneMessage::Unsubscribe(message_id) => {
                (Task::none(), self.begin_unsubscribe(&message_id))
            }
            ReadingPaneMessage::InviteLoaded(message_id, result) => {
                if let Some(card) = self.invites.get_mut(&message_id) {
                    card.set_lookup(match result {
                        Ok(Some(details)) => super::invite_card::InviteLookup::Found(details),
                        Ok(None) => super::invite_card::InviteLookup::Unsynced,
                        Err(error) => super::invite_card::InviteLookup::Failed(error),
                    });
                }
                (Task::none(), None)
            }
            ReadingPaneMessage::NextMessage => {
                let len = self.thread_messages.len();
                if len == 0 {
                    return (Task::none(), None);
                }
                let next = match self.focused_message {
                    Some(idx) if idx + 1 < len => idx + 1,
                    Some(_) => return (Task::none(), None),
                    None => 0,
                };
                (self.focus_card(next), None)
            }
            ReadingPaneMessage::PrevMessage => {
                if self.thread_messages.is_empty() {
                    return (Task::none(), None);
                }
                let prev = match self.focused_message {
                    Some(idx) if idx > 0 => idx - 1,
                    Some(_) => return (Task::none(), None),
                    None => self.thread_messages.len() - 1,
                };
                (self.focus_card(prev), None)
            }
            ReadingPaneMessage::ToggleQuote(id, position) => {
                let open = self.open_quotes.entry(id.clone()).or_default();
                if !open.remove(&position) {
                    open.insert(position);
                }
                let index = self.thread_messages.iter().position(|msg| msg.id == id);
                let opening = open.contains(&position)
                    ^ index
                        .and_then(|i| self.html_bodies.get(i))
                        .is_some_and(|body| body.quote_opens_by_default(position));
                self.fold_motion
                    .start((id.clone(), Some(position)), opening);
                if opening && let Some(index) = index {
                    return (self.start_html_render(index, false), None);
                }
                (Task::none(), None)
            }
            ReadingPaneMessage::ToggleMessage(id) => {
                if let Some(index) = self
                    .thread_messages
                    .iter()
                    .position(|message| message.id == id)
                {
                    self.match_target = None;
                    let opening = self.folded_messages.remove(&id);
                    self.fold_motion.start((id.clone(), None), opening);
                    if opening {
                        self.focused_message = Some(index);
                    } else {
                        self.open_quotes.entry(id.clone()).or_default();
                        self.folded_messages.insert(id);
                        if self.focused_message == Some(index) {
                            self.focused_message = self
                                .thread_messages
                                .iter()
                                .position(|message| !self.folded_messages.contains(&message.id));
                        }
                    }
                    let message = &self.thread_messages[index];
                    return (
                        Task::none(),
                        Some(ReadingPaneEvent::SaveCard(
                            service_api::ThreadUiStateSetParams {
                                account_id: message.account_id.clone(),
                                thread_id: message.thread_id.clone(),
                                attachments_collapsed: None,
                                card: Some((message.id.clone(), opening)),
                            },
                        )),
                    );
                }
                (Task::none(), None)
            }
            ReadingPaneMessage::ToggleStar => (Task::none(), Some(ReadingPaneEvent::ToggleStar)),
            ReadingPaneMessage::LinkClicked(url) => {
                open_url_in_browser(&url);
                (Task::none(), None)
            }
            ReadingPaneMessage::BodyLink(index, action) => self.handle_body_link(index, action),
            ReadingPaneMessage::CopyCode(message_id) => {
                let Some(code) = self.verification_codes.get(&message_id) else {
                    return (Task::none(), None);
                };
                let task = self.copied_code.copy_code(message_id, code.clone());
                (task.map(ReadingPaneMessage::CopyFeedback), None)
            }
            ReadingPaneMessage::CopyFeedback(change) => {
                self.copied_code.update(change);
                (Task::none(), None)
            }
            ReadingPaneMessage::UnsubscribeFeedback(change) => {
                self.just_unsubscribed.update(change);
                (Task::none(), None)
            }
            ReadingPaneMessage::BodySelect(index, action) => {
                use super::commitment_dialog::Direction;
                use super::mail_selection::SelectAction;
                let direction = match action {
                    SelectAction::Owe => Some(Direction::Owed),
                    SelectAction::Await => Some(Direction::Awaited),
                    _ => None,
                };
                if let Some(direction) = direction {
                    let state = self.html_bodies.get_mut(index);
                    let text = state.as_ref().and_then(|state| state.selected_text());
                    // Close the menu; the selection stays as it is.
                    if let Some(state) = state {
                        let _ = state.select(SelectAction::CloseMenu);
                    }
                    let event = text.map(|text| ReadingPaneEvent::NoteCommitment {
                        message_index: index,
                        text,
                        direction,
                    });
                    return (Task::none(), event);
                }
                let copied = self
                    .html_bodies
                    .get_mut(index)
                    .and_then(|state| state.select(action));
                let task =
                    copied.map_or_else(Task::none, |text| iced::clipboard::write(text).discard());
                (task, None)
            }
            ReadingPaneMessage::Outgoing(id, event) => {
                let task = self
                    .outgoing_bodies()
                    .find(|body| body.id == id)
                    .map_or_else(Task::none, |body| body.update(event));
                (task, None)
            }
            ReadingPaneMessage::HtmlBodyResized(index, width) => {
                let start = self
                    .html_bodies
                    .get_mut(index)
                    .is_some_and(|state| state.set_width(width));
                (self.start_html_render(index, start), None)
            }
            ReadingPaneMessage::HtmlBodyRendered {
                index,
                inputs,
                body,
            } => {
                let again = self
                    .html_bodies
                    .get_mut(index)
                    .is_some_and(|state| state.finish(inputs, body.map(|prepared| prepared.body)));
                self.find_code_in_rendered_text(index);
                let render = Task::batch([
                    self.start_html_render(index, again),
                    self.detect_language(index),
                ]);
                // A mail drawn above the matched message, or the message
                // itself, changes where it sits: follow it.
                let follows = self
                    .match_target
                    .as_ref()
                    .is_some_and(|target| target.moved_by(index));
                // The quotes' headers are read now: those the conversation
                // does not hold are looked for in the mailbox.
                let quotes = self.quotes_to_look_up(index);
                let event = (!quotes.is_empty()).then_some(ReadingPaneEvent::LookUpQuotes(quotes));
                if follows {
                    (Task::batch([render, self.scroll_to_match()]), event)
                } else {
                    (render, event)
                }
            }
            ReadingPaneMessage::QuoteOriginalFound {
                quoting_id,
                position,
                message_id,
                attachments,
            } => {
                // Found for a conversation that is no longer open: dropped.
                let still_open = self
                    .thread_messages
                    .iter()
                    .any(|message| message.id == quoting_id);
                if still_open {
                    for attachment in attachments {
                        if !self.attachments().any(|known| known.id == attachment.id) {
                            self.quote_attachments.push(attachment);
                        }
                    }
                    self.quote_originals
                        .insert((quoting_id, position), message_id);
                }
                (Task::none(), None)
            }
            ReadingPaneMessage::HtmlBodyPreviewed {
                index,
                ticket,
                body,
            } => {
                let shown = self
                    .html_bodies
                    .get_mut(index)
                    .is_some_and(|state| state.preview(ticket, body));
                if !shown {
                    return (Task::none(), None);
                }
                self.find_code_in_rendered_text(index);
                // The text of a mail above the matched message has taken
                // its place: the view follows, as after a full render.
                let follows = self
                    .match_target
                    .as_ref()
                    .is_some_and(|target| target.moved_by(index));
                let task = if follows {
                    self.scroll_to_match()
                } else {
                    Task::none()
                };
                (task, None)
            }
            ReadingPaneMessage::ToggleOriginalTone(index) => {
                let start = self
                    .html_bodies
                    .get_mut(index)
                    .is_some_and(super::mail_body::HtmlBodyState::toggle_original);
                (self.start_html_render(index, start), None)
            }
            ReadingPaneMessage::ShowRemoteImages(index) => {
                let start = self
                    .html_bodies
                    .get_mut(index)
                    .is_some_and(super::mail_body::HtmlBodyState::allow_remote);
                (self.start_html_render(index, start), None)
            }
            ReadingPaneMessage::LanguageDetected(message_id, detection) => {
                use crate::translate::Detection;
                // The conversation changed while the language was looked up.
                let Some(account_id) = self
                    .thread_messages
                    .iter()
                    .find(|msg| msg.id == message_id)
                    .map(|msg| msg.account_id.clone())
                else {
                    return (Task::none(), None);
                };
                if self.translations.contains_key(&message_id) {
                    return (Task::none(), None);
                }
                let task = match detection {
                    Detection::Ready(language) => {
                        self.translations
                            .insert(message_id.clone(), Translation::Offered(language));
                        // Translated as it arrived, or opened before: the
                        // translation is on disk.
                        let lookup = crate::translation_cache::load(
                            account_id,
                            message_id.clone(),
                            crate::translate::target_language(),
                        );
                        Task::perform(lookup, move |kept| {
                            ReadingPaneMessage::KeptTranslation(message_id.clone(), kept)
                        })
                    }
                    Detection::NeedsDownload(language) => {
                        self.translations
                            .insert(message_id, Translation::NeedsDownload(language));
                        Task::none()
                    }
                    // In the reader's language, or not recognized: the
                    // button is there all the same, to pick a language.
                    Detection::Nothing => {
                        self.translations.insert(message_id, Translation::Choosable);
                        Task::none()
                    }
                };
                (task, None)
            }
            ReadingPaneMessage::KeptTranslation(message_id, kept) => {
                // Only a message still offered, nothing asked of it yet.
                let Some(Translation::Offered(language)) = self.translations.get(&message_id)
                else {
                    return (Task::none(), None);
                };
                if let Some(html) = kept {
                    let language = language.clone();
                    self.translations
                        .insert(message_id.clone(), Translation::SetAside(language, html));
                    let task = if self.auto_translate {
                        self.translate(&message_id)
                    } else {
                        Task::none()
                    };
                    return (task, None);
                }
                if self.auto_translate {
                    return (self.translate(&message_id), None);
                }
                // Translated in the background once the reader stays on
                // it, so that a click is instant; a message only scrolled
                // past is not.
                let delay = async { tokio::time::sleep(PREFETCH_DELAY).await };
                let task = Task::perform(delay, move |()| {
                    ReadingPaneMessage::PrefetchDue(message_id.clone())
                });
                (task, None)
            }
            ReadingPaneMessage::PrefetchDue(message_id) => (self.prefetch(&message_id), None),
            ReadingPaneMessage::ToggleTranslateMenu(message_id) => {
                self.translate_menu = match self.translate_menu.take() {
                    Some(open) if open == message_id => None,
                    _ => Some(message_id),
                };
                (Task::none(), None)
            }
            ReadingPaneMessage::TranslateInto(message_id, target) => {
                // Into the reader's language, a message whose language is
                // known goes the usual way: no new recognition, and a
                // translation made earlier comes back at once.
                let known_source = matches!(
                    self.translations.get(&message_id),
                    Some(
                        Translation::Offered(_)
                            | Translation::NeedsDownload(_)
                            | Translation::Prefetching(..)
                            | Translation::SetAside(..)
                            | Translation::Failed(_)
                    )
                );
                if known_source && target == crate::translate::target_language() {
                    self.translate_menu = None;
                    return (self.translate(&message_id), None);
                }
                (self.translate_into(&message_id, target), None)
            }
            ReadingPaneMessage::TranslatedInto(message_id, request, translated) => {
                // Only the answer to the request in flight counts.
                let target = match self.translations.get(&message_id) {
                    Some(Translation::RunningInto(target, running)) if *running == request => {
                        target.clone()
                    }
                    _ => return (Task::none(), None),
                };
                self.translation_tasks.remove(&message_id);
                let index = self
                    .thread_messages
                    .iter()
                    .position(|msg| msg.id == message_id);
                match (translated, index) {
                    (Ok(html), Some(index)) => {
                        self.translations
                            .insert(message_id, Translation::ShownInto(target, html));
                        (self.redraw_body(index), None)
                    }
                    (Ok(_), None) => (Task::none(), None),
                    (Err(error), _) => {
                        log::warn!("mail translation into {target} failed: {error:?}");
                        self.translations.insert(message_id, Translation::Choosable);
                        (Task::none(), None)
                    }
                }
            }
            ReadingPaneMessage::Translate(message_id) => (self.translate(&message_id), None),
            ReadingPaneMessage::Translated(message_id, request, translated) => {
                // An answer to anything but the request in flight (the
                // conversation changed meanwhile, or the message was asked
                // for again) leaves the state alone.
                if !matches!(
                    self.translations.get(&message_id),
                    Some(Translation::Running(_, running) | Translation::Prefetching(_, running))
                        if *running == request
                ) {
                    return (Task::none(), None);
                }
                self.translation_tasks.remove(&message_id);
                let Some(index) = self
                    .thread_messages
                    .iter()
                    .position(|msg| msg.id == message_id)
                else {
                    return (Task::none(), None);
                };
                let (language, ahead) = match self.translations.remove(&message_id) {
                    Some(Translation::Running(language, _)) => (language, false),
                    Some(Translation::Prefetching(language, _)) => (language, true),
                    _ => return (Task::none(), None),
                };
                let html = match translated {
                    Ok(html) => html,
                    Err(error) => {
                        log::warn!("mail translation failed: {error}");
                        // A failure nobody asked to see stays silent: a
                        // click tries again.
                        let state = if ahead {
                            Translation::Offered(language)
                        } else {
                            Translation::Failed(language)
                        };
                        self.translations.insert(message_id, state);
                        return (Task::none(), None);
                    }
                };
                let keep = crate::translation_cache::store(
                    self.thread_messages[index].account_id.clone(),
                    message_id.clone(),
                    crate::translate::target_language(),
                    html.clone(),
                );
                let keep = Task::future(keep).discard();
                if ahead {
                    // Made ahead: kept until the reader asks for it.
                    self.translations
                        .insert(message_id, Translation::SetAside(language, html));
                    return (keep, None);
                }
                self.translations
                    .insert(message_id, Translation::Shown(language, html));
                (Task::batch([self.redraw_body(index), keep]), None)
            }
            ReadingPaneMessage::ShowUntranslated(message_id) => {
                // Still on its way: the original stays, and the translation
                // goes on aside for the next click.
                if let Some(Translation::Running(language, request)) =
                    self.translations.get(&message_id).cloned()
                {
                    self.translations
                        .insert(message_id, Translation::Prefetching(language, request));
                    return (Task::none(), None);
                }
                if let Some(Translation::RunningInto(..)) = self.translations.get(&message_id) {
                    self.translation_tasks.remove(&message_id);
                    self.translations.insert(message_id, Translation::Choosable);
                    return (Task::none(), None);
                }
                // A translation into a chosen language is dropped: the
                // button offers the menu again.
                if matches!(
                    self.translations.get(&message_id),
                    Some(Translation::ShownInto(..))
                ) {
                    self.translations
                        .insert(message_id.clone(), Translation::Choosable);
                    let index = self
                        .thread_messages
                        .iter()
                        .position(|msg| msg.id == message_id);
                    let task = index.map_or_else(Task::none, |index| self.redraw_body(index));
                    return (task, None);
                }
                if !matches!(
                    self.translations.get(&message_id),
                    Some(Translation::Shown(..))
                ) {
                    return (Task::none(), None);
                }
                let Some(Translation::Shown(language, translated)) =
                    self.translations.remove(&message_id)
                else {
                    return (Task::none(), None);
                };
                let index = self
                    .thread_messages
                    .iter()
                    .position(|msg| msg.id == message_id);
                self.translations
                    .insert(message_id, Translation::SetAside(language, translated));
                let task = index.map_or_else(Task::none, |index| self.redraw_body(index));
                (task, None)
            }
            ReadingPaneMessage::OpenTranslationLanguages => {
                self.translate_menu = None;
                (Task::none(), Some(ReadingPaneEvent::OpenTranslator))
            }
            ReadingPaneMessage::HoverSend(id, over) => {
                (Task::none(), Some(ReadingPaneEvent::HoverSend(id, over)))
            }
            ReadingPaneMessage::CancelSend(send_id) => {
                (Task::none(), Some(ReadingPaneEvent::CancelSend(send_id)))
            }
            ReadingPaneMessage::Noop => (Task::none(), None),
        }
    }

    #[cfg_attr(feature = "hotpath", hotpath::measure)]
    fn view(&self) -> Element<'_, ReadingPaneMessage> {
        self.view_for_accounts(&[])
    }
}

// ── Command-backed view ─────────────────────────────────

impl ReadingPane {
    pub(crate) fn view_for_accounts(
        &self,
        accounts: &[crate::db::Account],
    ) -> Element<'_, ReadingPaneMessage> {
        match self.current_thread.as_ref() {
            None => empty_reading_pane(),
            Some(thread_ref) => thread_view(self, accounts, thread_ref),
        }
    }

    /// Render the reading pane with a command-backed toolbar.
    ///
    /// Unlike the `Component::view()` trait method (which returns
    /// `Element<ReadingPaneMessage>`), this returns `Element<Message>`
    /// so that toolbar buttons can emit `Message::ExecuteCommand`
    /// directly. Internal reading pane messages are mapped via
    /// `Message::ReadingPane`.
    #[cfg_attr(feature = "hotpath", hotpath::measure)]
    pub(crate) fn view_with_commands(
        &self,
        accounts: &[crate::db::Account],
        registry: &CommandRegistry,
        binding_table: &BindingTable,
        ctx: &CommandContext,
        layout: super::mail_layout::ReaderLayout,
    ) -> Element<'_, Message> {
        if let Some(held) = &self.held_send {
            return held_send_view(held, layout.stable).map(Message::ReadingPane);
        }
        match self.current_thread.as_ref() {
            None => empty_reading_pane().map(Message::ReadingPane),
            Some(thread_ref) => thread_view_with_commands(
                self,
                thread_ref,
                accounts,
                registry,
                binding_table,
                ctx,
                layout,
            ),
        }
    }
}

#[cfg_attr(feature = "hotpath", hotpath::measure)]
fn thread_view_with_commands<'a>(
    pane: &'a ReadingPane,
    thread_ref: &'a ThreadRef,
    accounts: &[crate::db::Account],
    registry: &CommandRegistry,
    binding_table: &BindingTable,
    ctx: &CommandContext,
    layout: super::mail_layout::ReaderLayout,
) -> Element<'a, Message> {
    let mut col = column![].spacing(0).width(Length::Fill);

    // Reply, Reply All and Forward live in each message's header; the
    // conversation-wide actions sit on the thread header's info line.
    let mut header_actions: Vec<Element<'a, Message>> = Vec::new();
    let note = t!("daily.note");
    let note_btn = button(widgets::action_label(icon::pencil(), &note, layout.compact))
        .padding(PAD_CHIP)
        .style(theme::ButtonClass::Chip { active: false }.style())
        .on_press(crate::ui::side_panel::daily::message(
            crate::ui::side_panel::daily::Event::Note,
        ));
    header_actions.push(widgets::action_hint(note_btn.into(), note, layout.compact));
    if pane.ai_enabled && !pane.thread_messages.is_empty() {
        let summarize = t!("reading.ai_summarize");
        let summarize_btn = button(widgets::action_label(
            icon::sparkles(),
            &summarize,
            layout.compact,
        ))
        .padding(PAD_CHIP)
        .style(
            theme::ButtonClass::Chip {
                active: pane.ai_summary.is_some() || pane.ai_loading,
            }
            .style(),
        )
        .on_press_maybe(if pane.ai_loading {
            None
        } else {
            Some(Message::ReadingPane(ReadingPaneMessage::SummarizeThread))
        });
        header_actions.push(widgets::action_hint(
            summarize_btn.into(),
            summarize,
            layout.compact,
        ));
    }
    header_actions.push(widgets::command_icon_button(
        CommandId::EmailArchive,
        icon::archive(),
        registry,
        binding_table,
        ctx,
        layout.compact,
    ));
    header_actions.push(widgets::command_icon_button(
        CommandId::EmailTrash,
        icon::trash(),
        registry,
        binding_table,
        ctx,
        layout.compact,
    ));

    col = col.push(thread_header(
        thread_ref,
        pane,
        ctx.allows_set_keywords(),
        Message::ReadingPane,
        header_actions,
    ));

    if let Some(card) = ai_summary_card(pane) {
        col = col.push(card.map(Message::ReadingPane));
    }

    col = col.push(message_list(pane, accounts, layout).map(Message::ReadingPane));
    conversation_frame(col.into())
}

fn conversation_frame<'a, M: 'a>(content: Element<'a, M>) -> Element<'a, M> {
    container(content)
        .width(Length::Fill)
        .height(Length::Fill)
        .style(theme::azur::conversation)
        .into()
}

fn ai_summary_card(pane: &ReadingPane) -> Option<Element<'_, ReadingPaneMessage>> {
    if !pane.ai_loading
        && pane.ai_summary.is_none()
        && pane.ai_replies.is_empty()
        && pane.ai_error.is_none()
    {
        return None;
    }

    let header = row![
        icon::sparkles().size(ICON_MD),
        text(t!("reading.ai_summary_title"))
            .size(TEXT_SM)
            .font(iced::Font {
                weight: iced::font::Weight::Semibold,
                ..iced::Font::DEFAULT
            }),
        Space::new().width(Length::Fill),
        button(icon::x().size(ICON_SM))
            .padding(PAD_ICON_BTN)
            .style(theme::ButtonClass::BareIcon.style())
            .on_press(ReadingPaneMessage::DismissAiSummary),
    ]
    .spacing(SPACE_XS)
    .align_y(Alignment::Center);

    let mut body = column![header].spacing(SPACE_XS).width(Length::Fill);

    if pane.ai_loading {
        body = body.push(
            text(t!("reading.ai_summarizing"))
                .size(TEXT_SM)
                .style(theme::TextClass::Tertiary.style()),
        );
    } else if let Some(err) = &pane.ai_error {
        body = body.push(text(err.as_str()).size(TEXT_SM).style(text::danger));
    } else if let Some(summary) = &pane.ai_summary {
        body = body.push(text(summary.as_str()).size(TEXT_MD));
    }

    if !pane.ai_replies.is_empty() {
        let mut chips = row![].spacing(SPACE_XS).align_y(Alignment::Center);
        for reply in pane.ai_replies.iter().take(3) {
            chips = chips.push(
                button(text(reply.as_str()).size(TEXT_SM))
                    .padding(PAD_CHIP)
                    .style(theme::ButtonClass::Chip { active: false }.style())
                    .on_press(ReadingPaneMessage::UseSuggestedReply(reply.clone())),
            );
        }
        body = body.push(
            column![
                text(t!("reading.ai_suggested_replies"))
                    .size(TEXT_XS)
                    .style(theme::TextClass::Tertiary.style()),
                chips,
            ]
            .spacing(SPACE_XXS),
        );
    }

    Some(
        container(
            container(body)
                .padding(PAD_CARD)
                .width(Length::Fill)
                .style(theme::ContainerClass::Elevated.style()),
        )
        .padding([SPACE_XS, SPACE_MD])
        .width(Length::Fill)
        .into(),
    )
}

// ── View helpers ────────────────────────────────────────

/// A sent message that has not left yet: read only, with the one way to
/// take it back while its undo delay runs.
fn cancel_send_button(id: &str) -> Element<'static, ReadingPaneMessage> {
    iced::widget::mouse_area(
        button(text(t!("main.reading_pane.held_send.cancel")).size(TEXT_MD))
            .on_press(ReadingPaneMessage::CancelSend(id.to_owned()))
            .padding(PAD_BUTTON)
            .style(theme::ButtonClass::Primary.style()),
    )
    .on_enter(ReadingPaneMessage::HoverSend(id.to_owned(), true))
    .on_exit(ReadingPaneMessage::HoverSend(id.to_owned(), false))
    .into()
}

fn held_send_view(held: &HeldSendPreview, stable: bool) -> Element<'_, ReadingPaneMessage> {
    let subject = held
        .subject
        .clone()
        .unwrap_or_else(|| t!("main.no_subject").into_owned());
    let to = held.to.clone().unwrap_or_default();
    let status = if held.cancellable {
        t!("main.reading_pane.held_send.waiting")
    } else {
        t!("main.reading_pane.held_send.leaving")
    };
    let mut status_row = row![
        container(
            text(status)
                .size(TEXT_MD)
                .style(theme::TextClass::Muted.style())
        )
        .width(Length::Fill)
        .align_y(Alignment::Center)
    ]
    .spacing(SPACE_SM)
    .align_y(Alignment::Center);
    if held.cancellable {
        status_row = status_row.push(cancel_send_button(&held.send_id));
    }
    let header = column![
        text(subject)
            .size(TEXT_TITLE)
            .font(crate::font::text_semibold()),
        text(t!("main.reading_pane.held_send.to", to = to))
            .size(TEXT_MD)
            .style(theme::TextClass::Muted.style()),
        status_row,
    ]
    .spacing(SPACE_XS);
    let body = scrollable(
        container(held.body.view(stable))
            .padding(PAD_BODY)
            .width(Length::Fill),
    )
    .direction(iced::widget::scrollable::Direction::Vertical(
        iced::widget::scrollable::Scrollbar::hidden(),
    ))
    .height(Length::Fill);
    container(column![header, body].spacing(SPACE_MD))
        .padding(PAD_CONTENT)
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

fn empty_reading_pane<'a>() -> Element<'a, ReadingPaneMessage> {
    container(widgets::empty_placeholder(
        t!("main.reading_pane.empty_title"),
        t!("main.reading_pane.empty_subtitle"),
    ))
    .width(Length::Fill)
    .height(Length::Fill)
    .into()
}

#[cfg_attr(feature = "hotpath", hotpath::measure)]
fn thread_view<'a>(
    pane: &'a ReadingPane,
    accounts: &[crate::db::Account],
    thread_ref: &'a ThreadRef,
) -> Element<'a, ReadingPaneMessage> {
    let mut col = column![].spacing(0).width(Length::Fill);

    // No command context → allow star by default (non-command path)
    col = col.push(thread_header(
        thread_ref,
        pane,
        true,
        std::convert::identity,
        Vec::new(),
    ));

    col = col.push(message_list(
        pane,
        accounts,
        super::mail_layout::ReaderLayout {
            stable: true,
            compact: false,
        },
    ));
    conversation_frame(col.into())
}

fn thread_header<'a, M: Clone + 'a>(
    thread_ref: &'a ThreadRef,
    pane: &'a ReadingPane,
    may_set_keywords: bool,
    wrap: fn(ReadingPaneMessage) -> M,
    actions: Vec<Element<'a, M>>,
) -> Element<'a, M> {
    // A conversation is titled by its subject alone, without the reply and
    // forward marks its messages piled up in front of it.
    let (_, bare_subject) = crate::subject::split(thread_ref.subject.as_deref().unwrap_or(""));
    let subject = if bare_subject.is_empty() {
        t!("main.no_subject")
    } else {
        std::borrow::Cow::Borrowed(bare_subject)
    };

    let star_icon_style: fn(&iced::Theme) -> text::Style = if !may_set_keywords {
        theme::TextClass::Tertiary.style()
    } else if thread_ref.is_starred {
        text::warning
    } else {
        text::secondary
    };

    let mut star_btn = button(icon::star().size(ICON_XL).style(star_icon_style))
        .padding(PAD_ICON_BTN)
        .style(theme::ButtonClass::Ghost.style());

    if may_set_keywords {
        star_btn = star_btn.on_press(wrap(ReadingPaneMessage::ToggleStar));
    }

    let mut detail = message_count_label(pane.thread_messages.len());
    for label in &pane.thread_labels {
        detail.push_str(" · ");
        detail.push_str(&label.name);
    }
    let detail = format!("{subject}\n{detail}");
    let heading = container(iced::widget::tooltip(
        text(subject)
            .wrapping(text::Wrapping::None)
            .ellipsis(text::Ellipsis::End)
            .width(Length::Fill)
            .size(AZUR_SUBJECT)
            .font(crate::font::text_semibold())
            .style(text::base),
        container(text(detail).size(TEXT_MD))
            .width(Length::Fit.max(480))
            .padding(PAD_BADGE)
            .style(theme::ContainerClass::MessageCard.style()),
        iced::widget::tooltip::Position::Bottom,
    ))
    .width(Length::Fill);
    container(
        row![heading, star_btn]
            .extend(actions)
            .spacing(SPACE_XXS)
            .align_y(Alignment::Center),
    )
    .padding([SPACE_MD, SPACE_LG])
    .width(Length::Fill)
    .into()
}

fn message_count_label(count: usize) -> String {
    if count == 1 {
        t!("main.reading_pane.messages_one", count = count)
    } else {
        t!("main.reading_pane.messages_other", count = count)
    }
    .into_owned()
}

#[cfg_attr(feature = "hotpath", hotpath::measure)]
fn message_list<'a>(
    pane: &'a ReadingPane,
    accounts: &[crate::db::Account],
    layout: super::mail_layout::ReaderLayout,
) -> Element<'a, ReadingPaneMessage> {
    let messages_pad = Padding::from([SPACE_XS, SPACE_LG]);
    let first_message_date = pane.thread_messages.last().and_then(|m| m.date);
    let mut msg_col = column![].spacing(CONVERSATION_GAP).padding(messages_pad);

    for reply in
        pane.outgoing.iter().rev().filter(|reply| {
            reply.visible() && pane.has_loaded_thread(&reply.account, &reply.thread)
        })
    {
        let status = match reply.stage {
            ReplyStage::Waiting => t!("compose.waiting_to_send"),
            ReplyStage::Sending => t!("compose.sending"),
            ReplyStage::Sent(_) => t!("compose.message_sent"),
        };
        let mut header = row![
            text(reply.sender.as_str())
                .font(crate::font::text_semibold())
                .width(Length::Fill),
            text(status)
                .size(TEXT_MD)
                .style(theme::TextClass::Muted.style()),
        ]
        .align_y(Alignment::Center)
        .spacing(SPACE_SM);
        if reply.stage == ReplyStage::Waiting {
            header = header.push(cancel_send_button(&reply.send_id));
        }
        msg_col = msg_col.push(
            container(column![header, reply.body.view(layout.stable)].spacing(SPACE_SM))
                .padding(PAD_BODY)
                .width(Length::Fill)
                .style(theme::ContainerClass::MessageCard.style()),
        );
    }
    let motion = pane.fold_motion.current();
    for (i, msg) in pane.thread_messages.iter().enumerate() {
        let toggle = ReadingPaneMessage::ToggleMessage(msg.id.clone());
        let moving = |quote| {
            motion
                .and_then(|((id, part), slide)| (id == &msg.id && *part == quote).then_some(slide))
        };
        let slide = moving(None);
        let folded = if slide.is_none() && pane.folded_messages.contains(&msg.id) {
            let mut card = widgets::folded_message_card(msg, toggle.clone());
            let has_quotes = pane
                .html_bodies
                .get(i)
                .is_some_and(|body| body.quote_count() > 0);
            // The body normally measures the HTML. Keep the same width for
            // independently open quotes and restore history on a saved fold.
            if layout.stable
                && msg.body_html.is_some()
                && (i == 0 || has_quotes || pane.open_quotes.contains_key(&msg.id))
            {
                let measure = move |size: iced::Size| {
                    ReadingPaneMessage::HtmlBodyResized(
                        i,
                        size.width - PAD_CONVERSATION.left - PAD_CONVERSATION.right,
                    )
                };
                let sensor = iced::widget::sensor(card)
                    .key_ref(&msg.id)
                    .on_resize(measure);
                card = if has_quotes {
                    sensor
                } else {
                    sensor.on_show(measure)
                }
                .into();
            }
            if !has_quotes {
                msg_col = msg_col.push(container(card).id(message_card_id(i)));
                continue;
            }
            Some(card)
        } else {
            None
        };
        let html_body = msg.body_html.as_ref().map(|_| {
            super::mail_body::view_with_commitments(
                pane.html_bodies.get(i),
                msg.body_text.as_deref(),
                &pane.search_highlight_terms,
                layout
                    .stable
                    .then_some(move |width| ReadingPaneMessage::HtmlBodyResized(i, width)),
                move |action| ReadingPaneMessage::BodyLink(i, action),
                move |action| ReadingPaneMessage::BodySelect(i, action),
                ReadingPaneMessage::ShowRemoteImages(i),
            )
        });
        let quoted_senders: Vec<Option<widgets::QuotedSender>> = html_body
            .as_ref()
            .map(|cards| {
                cards
                    .quoted
                    .iter()
                    .enumerate()
                    .map(|(position, quoted)| {
                        quoted.header.map(|header| {
                            widgets::quoted_sender(
                                &pane.thread_messages,
                                i,
                                position,
                                header,
                                pane.date_display,
                            )
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        let message_id = msg.id.clone();
        let invite = super::invite_card::view(msg, pane.invites.get(&msg.id), move |m| {
            ReadingPaneMessage::Invite(message_id.clone(), m)
        });
        let unsubscribe = pane.unsubscribe_methods.get(&msg.id).map(|method| {
            let key = (msg.account_id.clone(), msg.id.clone());
            let status = pane
                .unsubscribe_status
                .get(&key)
                .cloned()
                .unwrap_or(crate::unsubscribe::UnsubscribeStatus::Ready);
            let mail_to = match method {
                crate::unsubscribe::UnsubscribeMethod::Mail { to, .. } => Some(to.clone()),
                _ => None,
            };
            widgets::UnsubscribeButton {
                status,
                mail_to,
                highlighted: pane.just_unsubscribed.state(&key) == widgets::ActionState::Confirmed,
                on_press: ReadingPaneMessage::Unsubscribe(msg.id.clone()),
            }
        });
        let verification_code = pane.verification_codes.get(&msg.id).map(|code| {
            widgets::verification_code_button(
                code,
                pane.copied_code.state(&msg.id),
                ReadingPaneMessage::CopyCode(msg.id.clone()),
            )
        });
        let mut security = Vec::new();
        if pane.phishing_detection
            && let Some(warning) = pane.sender_warnings.get(&msg.id)
        {
            security.push(widgets::sender_warning_banner(warning));
        }
        if msg.in_junk {
            security.push(widgets::junk_banner(
                pane.wanted_sender(msg),
                ReadingPaneMessage::RestoreJunk {
                    account: msg.account_id.clone(),
                    thread: msg.thread_id.clone(),
                    message: msg.id.clone(),
                },
            ));
        }
        let translate = pane.translations.get(&msg.id).map(|translation| {
            translate_button(
                translation,
                &msg.id,
                pane.translate_menu.as_deref() == Some(msg.id.as_str()),
            )
        });
        // A quote of a message stored outside the conversation shows the
        // attachments that message carries, as its own card would.
        let quoted_attachments = (0..quoted_senders.len())
            .map(|position| {
                pane.quote_originals
                    .get(&(msg.id.clone(), position))
                    .and_then(|original| message_attachments(pane, original))
            })
            .collect();
        let card = widgets::conversation_cards(
            folded,
            msg,
            super::recipients::receiving_address(accounts, &msg.account_id, msg.is_own_message),
            i,
            pane.date_display,
            layout.compact,
            first_message_date,
            &pane.search_highlight_terms,
            unsubscribe,
            verification_code,
            security,
            invite,
            message_attachments(pane, &msg.id),
            html_body,
            quoted_senders,
            quoted_attachments,
            msg.body_html
                .as_ref()
                .and(pane.html_bodies.get(i))
                .and_then(super::mail_body::HtmlBodyState::dark_tone)
                .map(|original| (original, ReadingPaneMessage::ToggleOriginalTone(i))),
            translate,
            ReadingPaneMessage::LinkClicked,
            move |address| {
                ReadingPaneMessage::BodyLink(i, super::mail_body::LinkAction::Compose(address))
            },
            ReadingPaneMessage::PopOut,
            ReadingPaneMessage::Reply,
            ReadingPaneMessage::ReplyAll,
            ReadingPaneMessage::Forward,
            ReadingPaneMessage::EditContact,
            ReadingPaneMessage::CreateEventFromEmail,
            ReadingPaneMessage::NoteCommitment,
            |index, position| {
                (
                    pane.expanded_recipients
                        .contains(&(msg.id.clone(), position)),
                    ReadingPaneMessage::ShowRecipients(index, position),
                )
            },
            ReadingPaneMessage::ActOnQuote,
            |position| {
                (
                    pane.open_quotes
                        .get(&msg.id)
                        .is_some_and(|open| open.contains(&position))
                        ^ pane
                            .html_bodies
                            .get(i)
                            .is_some_and(|body| body.quote_opens_by_default(position)),
                    ReadingPaneMessage::ToggleQuote(msg.id.clone(), position),
                    moving(Some(position)),
                )
            },
            slide,
            toggle,
        );
        // The card carries an id so the view can scroll to this message.
        msg_col = msg_col.push(container(card).id(message_card_id(i)));
    }

    msg_col = msg_col.push(Space::new().height(SPACE_MD));

    scrollable(msg_col)
        .direction(iced::widget::scrollable::Direction::Vertical(
            iced::widget::scrollable::Scrollbar::hidden(),
        ))
        // A hidden scrollbar must not narrow the page when the first render
        // replaces its placeholder or when a panel makes the message taller.
        .id(MESSAGE_LIST_ID)
        .height(Length::Fill)
        .into()
}

// ── Attachments ─────────────────────────────────────────

/// The message's attachments as one row of chips under its header,
/// scrolling sideways when they overflow the card.
fn message_attachments<'a>(
    pane: &'a ReadingPane,
    message_id: &str,
) -> Option<Element<'a, ReadingPaneMessage>> {
    attachment_strip(
        pane.attachments()
            .filter(|attachment| attachment.message_id == message_id),
        pane.attachment_menu.as_deref(),
        |id| widgets::AttachmentChipActions {
            on_preview: ReadingPaneMessage::PreviewAttachment(id.clone()),
            on_open: ReadingPaneMessage::OpenAttachment(id.clone()),
            on_save: ReadingPaneMessage::SaveAttachment(id.clone()),
            on_toggle_menu: ReadingPaneMessage::ToggleAttachmentMenu(id.clone()),
            on_close_menu: ReadingPaneMessage::CloseAttachmentMenu,
            drag: widgets::AttachmentDragActions {
                on_drag: ReadingPaneMessage::DragAttachment(id.clone()),
                on_release: ReadingPaneMessage::ReleaseAttachmentDrag,
            },
        },
        || ReadingPaneMessage::SaveAllAttachments(message_id.to_owned()),
    )
}

/// Keep chip gestures, menus and the save-all affordance identical in every reader.
pub(crate) fn attachment_strip<'a, M: Clone + 'a>(
    files: impl Iterator<Item = &'a ThreadAttachment>,
    menu: Option<&str>,
    actions: impl Fn(&String) -> widgets::AttachmentChipActions<M>,
    save_all: impl FnOnce() -> M,
) -> Option<Element<'a, M>> {
    let mut chips = row![].spacing(SPACE_XS).align_y(Alignment::Center);
    let mut count = 0_usize;
    for attachment in files {
        count += 1;
        chips = chips.push(widgets::attachment_chip(
            attachment,
            menu == Some(attachment.id.as_str()),
            actions(&attachment.id),
        ));
    }
    if count == 0 {
        return None;
    }
    let strip = scrollable(chips)
        .direction(scrollable::Direction::Horizontal(
            scrollable::Scrollbar::new()
                .width(TOOLBAR_SCROLLBAR_WIDTH)
                .scroller_width(TOOLBAR_SCROLLBAR_WIDTH)
                .spacing(SCROLLBAR_SPACING),
        ))
        .width(Length::Fill);
    if count < 2 {
        return Some(strip.into());
    }
    // Several attachments: one quiet button saves them all. It sits outside
    // the scrolling strip, so it stays in reach however many chips there are.
    let save_all = button(
        row![
            icon::download()
                .size(ICON_SM)
                .style(theme::TextClass::Tertiary.style()),
            text(t!("main.attachments.save_all"))
                .size(TEXT_SM)
                .style(theme::TextClass::Tertiary.style())
                .wrapping(text::Wrapping::None),
        ]
        .spacing(SPACE_XXS)
        .align_y(Alignment::Center),
    )
    .on_press(save_all())
    .padding(PAD_ICON_BTN)
    .style(theme::ButtonClass::Ghost.style());
    Some(
        row![strip, save_all]
            .spacing(SPACE_XS)
            .align_y(Alignment::Center)
            .into(),
    )
}

/// The translate button of a message: what its label says, what a click
/// does and what a right click does.
///
/// A click translates into the reader's language, and a second click
/// brings the original back; a right click opens the menu of the other
/// languages, `menu_open` saying whether it is open. A message already in
/// the reader's language has nothing to translate into it, so a click
/// opens that menu as well.
fn translate_button(
    translation: &Translation,
    message_id: &str,
    menu_open: bool,
) -> widgets::TranslateButton<ReadingPaneMessage> {
    let id = || message_id.to_owned();
    let toggle_menu = ReadingPaneMessage::ToggleTranslateMenu(id());
    let reader_language = crate::translate::target_language();
    let into_reader_language = ReadingPaneMessage::TranslateInto(id(), reader_language.clone());
    let checked = match translation {
        Translation::ShownInto(target, _) | Translation::RunningInto(target, _) => target.clone(),
        _ => reader_language.clone(),
    };
    let menu = menu_open.then(|| {
        let owner = id();
        widgets::TranslateMenu {
            suggested: Some(reader_language.clone()),
            checked: Some(checked),
            on_choose: Box::new(move |code| ReadingPaneMessage::TranslateInto(owner.clone(), code))
                as Box<dyn Fn(String) -> ReadingPaneMessage>,
            on_download: ReadingPaneMessage::OpenTranslationLanguages,
            on_dismiss: ReadingPaneMessage::ToggleTranslateMenu(id()),
        }
    });
    let untranslate = Some(ReadingPaneMessage::ShowUntranslated(id()));
    let (on_press, showing) = match translation {
        Translation::Offered(_)
        | Translation::Prefetching(..)
        | Translation::SetAside(..)
        | Translation::Failed(_) => (Some(into_reader_language), false),
        // Downloaded meanwhile or not, the click decides.
        Translation::NeedsDownload(_) => (Some(ReadingPaneMessage::Translate(id())), false),
        // Already in the reader's language, or not recognized: a click
        // picks a language.
        Translation::Choosable => (Some(toggle_menu.clone()), false),
        // On screen, or on its way: a click brings the original back.
        Translation::Shown(..)
        | Translation::ShownInto(..)
        | Translation::Running(..)
        | Translation::RunningInto(..) => (untranslate, true),
    };
    widgets::TranslateButton {
        showing_translation: showing,
        on_press,
        on_right_press: Some(toggle_menu),
        menu,
    }
}

/// Open a URL in the system default browser.
pub(crate) fn open_url_in_browser(url: &str) {
    // Only allow safe URL schemes from untrusted email content
    let allowed =
        url.starts_with("http://") || url.starts_with("https://") || url.starts_with("mailto:");
    if !allowed {
        log::warn!("Blocked URL with disallowed scheme: {url}");
        return;
    }
    // The site opens the same page without the parameters that tell the
    // sender who clicked.
    let cleaned = if url.starts_with("mailto:") {
        url.to_owned()
    } else {
        rtsk::url_cleaning::strip_tracking_params(url)
    };
    let url = cleaned.as_str();

    #[cfg(target_os = "linux")]
    {
        let _ = std::process::Command::new("xdg-open").arg(url).spawn();
    }
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("open").arg(url).spawn();
    }
    #[cfg(target_os = "windows")]
    {
        let _ = crate::windows_open::message_link(url);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::translate::{Detection, Language};

    #[test]
    fn only_a_confirmed_unsubscribe_highlights_the_message_button() {
        use crate::unsubscribe::UnsubscribeStatus;
        use widgets::ActionState;
        let mut pane = pane_with_one_message();
        let key = ("account".to_owned(), "m1".to_owned());
        for status in [
            UnsubscribeStatus::Working,
            UnsubscribeStatus::Requested,
            UnsubscribeStatus::Failed("offline".into()),
        ] {
            let _task = pane.finish_unsubscribe(&key.0, &key.1, status);
            assert_eq!(pane.just_unsubscribed.state(&key), ActionState::Idle);
        }
        let _task = pane.finish_unsubscribe(&key.0, &key.1, UnsubscribeStatus::Done);
        assert_eq!(pane.just_unsubscribed.state(&key), ActionState::Confirmed);
        assert_eq!(
            pane.just_unsubscribed
                .state(&("other".into(), key.1.clone())),
            ActionState::Idle
        );
    }

    fn english() -> Language {
        Language {
            code: "en".to_owned(),
            name: "anglais".to_owned(),
        }
    }

    #[test]
    fn history_arriving_after_the_first_message_is_compact_and_quotes_toggle_independently() {
        let mut pane = pane_with_one_message();
        let latest = pane.thread_messages[0].clone();
        let old = ThreadMessage {
            id: "older".into(),
            ..latest.clone()
        };
        let messages = vec![latest.clone(), old.clone()];
        pane.sync_folds(&messages);
        assert!(pane.folded_messages.contains("older"));
        assert!(!pane.folded_messages.contains("m1"));
        pane.thread_messages = messages.clone();
        let _ = pane.update(ReadingPaneMessage::ToggleMessage(old.id.clone()));
        pane.sync_folds(&messages);
        assert!(pane.folded_messages.is_empty());
        let _ = pane.update(ReadingPaneMessage::ToggleQuote(latest.id.clone(), 1));
        assert!(pane.open_quotes["m1"].contains(&1));
        assert!(!pane.open_quotes["m1"].contains(&0));
        let _ = pane.update(ReadingPaneMessage::ToggleQuote(latest.id.clone(), 1));
        assert!(pane.open_quotes["m1"].is_empty());
        let fresh = ThreadMessage {
            id: "fresh".into(),
            ..latest.clone()
        };
        let refreshed = vec![fresh, latest.clone(), old];
        pane.sync_folds(&refreshed);
        assert_eq!(pane.folded_messages.len(), 2);
        assert!(!pane.folded_messages.contains("fresh"));
        pane.thread_messages = refreshed;
        pane.focused_message = Some(2);
        pane.sync_folds(std::slice::from_ref(&latest));
        pane.thread_messages = vec![latest];
        assert!(pane.focused_message.is_none());
        assert!(pane.folded_messages.is_empty());
        let _ = pane.update(ReadingPaneMessage::PrevMessage);
        assert_eq!(pane.focused_message, Some(0));
    }

    #[cfg(target_os = "macos")]
    async fn forward_pane(note: &str, width: f32) -> ReadingPane {
        let mut pane = pane_with_one_message();
        let html = format!(
            r#"<body>{note}<div class="gmail_quote"><div class="gmail_attr">---------- Forwarded message ---------<br>From: Alex Robin &lt;alex.robin@example.net&gt;<br>Date: Mon, 4 May 2026 16:38<br>Subject: Frame estimate<br>To: Camille &lt;camille.martin@example.org&gt;<br></div></div>
        <div><div class="gmail_quote"><br><div style="background:#fff1f0;color:#912f24;padding:10px">External sender</div><p>Hello Camille,<br>Here is the estimate for three oak frames.</p></div></div></body>"#
        );
        let message = &mut pane.thread_messages[0];
        message.from_name = Some("Camille Martin".into());
        message.from_address = Some("camille.martin@example.org".into());
        message.to_addresses = Some("Atelier <atelier@example.org>".into());
        message.cc_addresses = Some("Lee <lee@example.org>, Noa <noa@example.org>".into());
        message.body_html = Some(html.clone());
        let mut state = mail_body::HtmlBodyState::default();
        assert!(state.set_width(width));
        let inputs = state.start().expect("render");
        let body = mail_body::render(html, inputs, HashMap::new()).await;
        state.finish(inputs, body);
        pane.html_bodies.push(state);
        pane
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn folded_reply_keeps_quoted_cards_interactive() {
        use iced::advanced::{Layout, layout, mouse, renderer, shell, widget};
        use iced::{Event, Point, Rectangle, Renderer, Size};
        let mut pane = pane_with_one_message();
        let html = r#"<body><p>Thank you.</p>
            <div id="m_-42mail-editor-reference-message-container">
            <div><b>From:</b> Pat from the customer relations department &lt;pat@example.org&gt;<br>
            <b>Sent:</b> Monday, May 4, 2026 10:00<br>
            <b>To:</b> Alex &lt;alex@example.org&gt;<br><b>Subject:</b> Hello<br></div>
            <div id="m_-42mail-editor-reference-message-body"><div>Here is the update.</div>
            <div class="gmail_attr">On Monday, Sam wrote:</div>
            <blockquote><div class="gmail_quote">The first message</div></blockquote>
            </div></div></body>"#;
        pane.thread_messages[0].from_name = Some("Alex".into());
        pane.thread_messages[0].body_html = Some(html.into());
        pane.thread_messages[0].to_addresses = Some("Pat <pat@example.org>".into());
        let mut state = mail_body::HtmlBodyState::default();
        assert!(state.set_width(792.));
        let inputs = state.start().expect("render");
        let body = mail_body::render(html.into(), inputs, HashMap::new()).await;
        state.finish(inputs, body);
        assert_eq!(state.quote_count(), 2);
        pane.html_bodies.push(state);
        for font in crate::font::load() {
            iced::advanced::graphics::text::font_system()
                .write()
                .expect("fonts")
                .load_font(font);
        }
        let renderer = <Renderer as renderer::Headless>::new(
            renderer::Settings {
                font: crate::font::text(),
                ..Default::default()
            },
            Some("wgpu"),
        )
        .await
        .expect("headless renderer");
        let dispatch = |pane: &ReadingPane, width: f32, cursor: mouse::Cursor, events: &[Event]| {
            let bounds = Rectangle::with_size(Size::new(width, 520.));
            let mut view = message_list(
                pane,
                &[],
                super::super::mail_layout::ReaderLayout {
                    stable: true,
                    compact: width < 620.,
                },
            );
            let mut tree = widget::Tree::empty();
            tree.diff(view.as_widget_mut());
            view.as_widget_mut().layout(
                &mut tree,
                &renderer,
                &layout::Limits::new(Size::ZERO, bounds.size()),
            );
            let mut bus = shell::Bus::new();
            for event in events {
                let layout = Layout::new(tree.size);
                view.as_widget_mut().update(
                    &mut tree,
                    event,
                    layout,
                    cursor,
                    &renderer,
                    &mut shell::Shell::new(&iced::window::Headless, shell::Waker::noop(), &mut bus),
                    &bounds,
                );
            }
            let mut messages = bus.drain().map(|(message, _)| message);
            let first = messages.next();
            assert!(messages.next().is_none(), "multiple actions for one click");
            first
        };
        let click_at_width = |pane: &ReadingPane, width, x, y| {
            dispatch(
                pane,
                width,
                mouse::Cursor::Available(Point::new(x, y)),
                &[
                    Event::Mouse(mouse::Event::ButtonPressed {
                        button: mouse::Button::Left,
                        modifiers: Default::default(),
                    }),
                    Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
                ],
            )
        };
        let click = |pane: &ReadingPane, x, y| click_at_width(pane, 880., x, y);
        for (note, automatic) in [
            ("", true),
            ("<br>&nbsp;<br>", true),
            ("Please read this", false),
        ] {
            let mut forward = forward_pane(note, 792.).await;
            assert_eq!(forward.html_bodies[0].quote_count(), 1);
            assert_eq!(forward.html_bodies[0].quote_opens_by_default(0), automatic);
            let toggle = click(&forward, 206., 54.).expect("recipient count");
            assert!(matches!(
                toggle,
                ReadingPaneMessage::ShowRecipients(0, None)
            ));
            let _ = forward.update(toggle);
            assert!(forward.expanded_recipients.contains(&("m1".into(), None)));
            let hide = click(&forward, 110., 54.).expect("hide details");
            let _ = forward.update(hide);
            assert!(forward.expanded_recipients.is_empty());
            let find_bar = |view: &ReadingPane| {
                (75..180)
                    .step_by(5)
                    .find_map(|y| {
                        click(view, 300., y as f32).filter(|action| {
                            matches!(action, ReadingPaneMessage::ToggleQuote(_, 0))
                        })
                    })
                    .expect("transfer disclosure")
            };
            for expected in [automatic, !automatic, automatic] {
                let shows_address = (110..270).step_by(4).any(|y|matches!(click(&forward, 170.,y as f32),Some(ReadingPaneMessage::BodyLink(0,mail_body::LinkAction::Compose(address))) if address=="alex.robin@example.net"));
                assert_eq!(shows_address, expected, "note: {note}");
                let _ = forward.update(find_bar(&forward));
                forward.fold_motion = Default::default();
            }
        }
        let outlook = r#"<div id="mail-editor-reference-message-container">
            <div><b>From:</b> Pat &lt;pat@example.org&gt;<br>
            <b>Sent:</b> Monday, May 4, 2026 10:00<br>
            <b>To:</b> Alex &lt;alex@example.org&gt;<br><b>Subject:</b> Update</div>
            <div id="mail-editor-reference-message-body">The estimate</div></div>"#;
        for (prefix, automatic) in [
            ("TR: Update", true),
            ("FW: Update", true),
            ("RE: FW: Update", false),
        ] {
            let mut state = mail_body::HtmlBodyState::default();
            assert!(state.set_width(792.));
            let mut inputs = state.start().expect("render");
            inputs.set_subject(Some(prefix));
            let body = mail_body::render(outlook.into(), inputs, HashMap::new()).await;
            state.finish(inputs, body);
            assert_eq!(
                state.quote_opens_by_default(0),
                automatic,
                "subject: {prefix}"
            );
        }
        let toggle = click(&pane, 340., 36.).expect("header");
        assert!(matches!(&toggle, ReadingPaneMessage::ToggleMessage(id) if id == "m1"));
        assert!(matches!(
            click(&pane, 161., 36.),
            Some(ReadingPaneMessage::BodyLink(
                0,
                mail_body::LinkAction::Compose(_)
            ))
        ));
        assert!(matches!(
            click(&pane, 636., 36.),
            Some(ReadingPaneMessage::Reply(0))
        ));
        assert!(matches!(
            click(&pane, 666., 36.),
            Some(ReadingPaneMessage::ReplyAll(0))
        ));
        assert!(matches!(
            click(&pane, 110., 54.),
            Some(ReadingPaneMessage::BodyLink(
                0,
                mail_body::LinkAction::Compose(_)
            ))
        ));
        assert!(matches!(
            click(&pane, 822., 36.),
            Some(ReadingPaneMessage::ToggleMessage(_))
        ));
        assert!(click(&pane, 340., 103.).is_none());
        let _ = pane.update(toggle);
        pane.fold_motion = Default::default();
        let second = click(&pane, 340., 120.).expect("first quote");
        assert!(matches!(&second, ReadingPaneMessage::ToggleQuote(id, 0) if id == "m1"));
        assert!(matches!(
            click(&pane, 340., 203.),
            Some(ReadingPaneMessage::ToggleQuote(_, 1))
        ));
        let _ = pane.update(second);
        pane.fold_motion = Default::default();
        assert!(matches!(
            click(&pane, 340., 120.),
            Some(ReadingPaneMessage::BodyLink(0,mail_body::LinkAction::Compose(address))) if address == "pat@example.org"
        ));
        assert!(matches!(
            click(&pane, 460., 120.),
            Some(ReadingPaneMessage::ToggleQuote(_, 0))
        ));
        assert!(matches!(
            click(&pane, 820., 120.),
            Some(ReadingPaneMessage::ToggleQuote(_, 0))
        ));
        assert!(matches!(
            click(&pane, 110., 138.),
            Some(ReadingPaneMessage::BodyLink(
                0,
                mail_body::LinkAction::Compose(_)
            ))
        ));
        assert!(matches!(
            click(&pane, 636., 120.),
            Some(ReadingPaneMessage::ActOnQuote(
                0,
                0,
                widgets::QuoteAction::Reply
            ))
        ));
        assert!(matches!(
            click(&pane, 666., 120.),
            Some(ReadingPaneMessage::ActOnQuote(
                0,
                0,
                widgets::QuoteAction::ReplyAll
            ))
        ));
        assert!(matches!(
            click_at_width(&pane, 454., 396., 120.),
            Some(ReadingPaneMessage::ToggleQuote(_, 0))
        ));
        assert!(pane.folded_messages.contains("m1"));
        let _ = pane.update(ReadingPaneMessage::ToggleMessage("m1".into()));
        assert!(pane.open_quotes["m1"].contains(&0));

        let prior = pane.thread_messages[0].clone();
        let latest = ThreadMessage {
            id: "new".into(),
            body_html: None,
            ..prior.clone()
        };
        let mut refreshed = AppThreadDetail {
            card_states: Default::default(),
            thread_id: prior.thread_id.clone(),
            account_id: prior.account_id.clone(),
            subject: None,
            is_starred: false,
            messages: vec![latest, prior.clone()],
            labels: vec![],
            attachments: vec![],
            inline_images: HashMap::new(),
        };
        refreshed
            .card_states
            .set(&prior.id, prior.message_id_header.as_deref(), false, 1);
        let mut restored = pane_with_one_message();
        restored.load_thread_detail(refreshed);
        assert!(restored.folded_messages.contains("m1"));
        assert!(matches!(
            dispatch(&restored, 880., mouse::Cursor::Unavailable, &[
                Event::Window(iced::window::Event::RedrawRequested(iced::time::Instant::now())),
            ]),
            Some(ReadingPaneMessage::HtmlBodyResized(1, width)) if (width - 792.).abs() < 1.
        ));
    }

    #[test]
    fn folding_and_keyboard_navigation_keep_the_right_message_focused() {
        let mut pane = pane_with_one_message();
        pane.thread_messages.push(ThreadMessage {
            id: "m2".into(),
            ..pane.thread_messages[0].clone()
        });
        let _ = pane.update(ReadingPaneMessage::ToggleMessage("m2".into()));
        let _ = pane.update(ReadingPaneMessage::ToggleMessage("m2".into()));
        assert_eq!(pane.focused_message, Some(1));
        let _ = pane.update(ReadingPaneMessage::ToggleMessage("m2".into()));
        assert_eq!(pane.focused_message, Some(0));
        let _ = pane.update(ReadingPaneMessage::NextMessage);
        assert!(pane.folded_messages.is_empty());
        assert_eq!(pane.focused_message, Some(1));
        let _ = pane.update(ReadingPaneMessage::PrevMessage);
        assert_eq!(pane.focused_message, Some(0));
    }

    #[test]
    fn search_and_restore_open_a_folded_message() {
        let mut pane = pane_with_one_message();
        let id = pane.thread_messages[0].id.clone();
        let _ = pane.update(ReadingPaneMessage::ToggleMessage(id.clone()));
        assert!(pane.folded_messages.contains(&id));
        let _ = pane.open_on_match(&id);
        assert!(pane.folded_messages.is_empty());
        let _ = pane.update(ReadingPaneMessage::ToggleMessage(id.clone()));
        let _ = pane.resume_at(0., Some((0, 0.)));
        assert!(pane.folded_messages.is_empty());
        let _ = pane.update(ReadingPaneMessage::ToggleMessage(id));
        pane.set_thread(None);
        assert!(pane.folded_messages.is_empty());
    }

    #[test]
    fn only_a_current_junk_card_can_remember_its_own_sender() {
        let mut pane = pane_with_one_message();
        let click = ReadingPaneMessage::RestoreJunk {
            account: "account".into(),
            thread: "thread".into(),
            message: "m1".into(),
        };
        assert!(pane.update(click.clone()).1.is_none());
        pane.thread_messages[0].in_junk = true;
        assert!(
            matches!(pane.update(click.clone()).1, Some(ReadingPaneEvent::RestoreJunk{sender:Some(address),..}) if address=="ann@example.com")
        );
        pane.thread_messages[0].auth_results = Some("mx; CompAuth = fail".into());
        assert!(matches!(
            pane.update(click.clone()).1,
            Some(ReadingPaneEvent::RestoreJunk { sender: None, .. })
        ));
        pane.thread_messages[0].auth_results = None;
        pane.sender_warnings.insert(
            "m1".into(),
            rtsk::phishing::SenderWarning::Unverified {
                domain: "example.com".into(),
            },
        );
        assert!(matches!(
            pane.update(click.clone()).1,
            Some(ReadingPaneEvent::RestoreJunk { sender: None, .. })
        ));
        pane.thread_messages[0].account_id = "other".into();
        assert!(pane.update(click).1.is_none());
    }

    #[test]
    fn compact_reading_keeps_the_sent_copy_at_the_composers_size() {
        use crate::pop_out::compose::HtmlBlock;
        let mut pane = pane_with_one_message();
        let incoming = pane.thread_messages[0].clone();
        let mut own = incoming.clone();
        own.id = "sent".into();
        own.is_own_message = true;
        let font = rte::MailFont::from_settings(Some("Avenir Next"), Some("14"));
        let mut signature = HtmlBlock::signature("<p>Regards</p>").expect("signature");
        let html = rte::mail_html::outgoing_html(
            "<p>Project update</p>",
            Some(&signature.html),
            font,
            None,
        );
        assert!(html.contains("font-size:14pt"));
        own.body_html = Some(html.clone());
        let mut pending = OutgoingBody::from((html, String::new()));
        pane.load_thread_detail(AppThreadDetail {
            card_states: Default::default(),
            thread_id: own.thread_id.clone(),
            account_id: own.account_id.clone(),
            subject: None,
            is_starred: false,
            messages: vec![incoming, own],
            labels: vec![],
            attachments: vec![],
            inline_images: HashMap::new(),
        });
        let inputs = |state: &mut mail_body::HtmlBodyState| {
            state.set_width(640.0);
            state.start().expect("render inputs")
        };
        assert_eq!(inputs(&mut signature.preview).zoom, 1.0);
        let pending_inputs = inputs(&mut pending.state);
        assert_eq!(pending_inputs.zoom, 1.0);
        assert_eq!(inputs(&mut pane.html_bodies[0].clone()).zoom, 0.8);
        assert_eq!(
            inputs(&mut pane.html_bodies[1].clone()).zoom,
            pending_inputs.zoom
        );
        let _ = pane.set_reading_zoom(1.25);
        assert_eq!(inputs(&mut pane.html_bodies[1].clone()).zoom, 1.25);
        let _ = pane.set_reading_zoom(0.75);
        assert_eq!(inputs(&mut pane.html_bodies[0]).zoom, 0.75);
        let sent_inputs = inputs(&mut pane.html_bodies[1]);
        assert_eq!(sent_inputs.zoom, pending_inputs.zoom);
    }

    #[tokio::test]
    async fn outgoing_reply_keeps_the_complete_body_and_signature_without_repeating_the_quote() {
        use crate::pop_out::compose::{ComposeState, HtmlBlock, ReplySource};
        let mut pane = pane_with_one_message();
        let mut compose = ComposeState::new(&[]);
        compose.body =
            rte::EditorState::from_html(&format!("<p>{}last line</p>", "word ".repeat(950)));
        compose.signature =
            HtmlBlock::signature("<table><tr><td><strong>Alex Martin</strong></td></tr></table>");
        compose.quote = HtmlBlock::quote(&ReplySource {
            body_text: Some("Previous message"),
            ..Default::default()
        });
        let (sent, _) = compose.outgoing_body();
        pane.preview_reply(
            "draft".into(),
            "send".into(),
            "account".into(),
            "thread".into(),
            "alex@example.com".into(),
            &compose,
        );
        let body = &mut pane.outgoing[0].body;
        assert!(sent.starts_with(&body.html));
        assert!(sent.contains("Previous message"));
        assert!(!body.html.contains("Previous message"));
        assert!(body.plain.contains("last line"));
        assert!(body.plain.contains("Alex Martin"));
        assert!(body.html.contains("<table"));
        assert!(body.state.set_width(640.0));
        let inputs = body.state.start().expect("render inputs");
        assert!(inputs.zoom >= 1.0);
        let page = mail_body::render(body.html.clone(), inputs, HashMap::new()).await;
        let id = body.id;
        let _ = pane.update(ReadingPaneMessage::Outgoing(
            id,
            OutgoingEvent::Rendered(inputs, page),
        ));
        for stage in 0..3 {
            match stage {
                1 => pane.sending_reply("draft"),
                2 => pane.settle_reply("draft", true),
                _ => {}
            }
            let shown = pane.outgoing[0]
                .body
                .state
                .rendered_text()
                .expect("rendered reply");
            assert!(shown.contains("last line"));
            assert!(shown.contains("Alex Martin"));
            assert!(!shown.contains("Previous message"));
        }
        pane.settle_reply("draft", false);
        let _ = pane.update(ReadingPaneMessage::Outgoing(
            id,
            OutgoingEvent::Width(500.0),
        ));
        assert!(pane.outgoing.is_empty());
    }

    #[test]
    fn previews_follow_send_and_only_reconcile_once_per_own_copy() {
        let mut pane = pane_with_one_message();
        let mut incoming = pane.thread_messages[0].clone();
        incoming.id = "new".into();
        incoming.is_own_message = true;
        incoming.date = Some(jiff::Timestamp::now().as_millisecond());
        incoming.body_text = Some("Hi   there!".into());
        let mut compose = crate::pop_out::compose::ComposeState::new(&[]);
        compose.body = rte::EditorState::from_html("<p>Hi there!</p>");
        compose.signature = crate::pop_out::compose::HtmlBlock::signature("<p>Signature</p>");
        for id in ["one", "two"] {
            pane.preview_reply(
                id.into(),
                id.into(),
                "account".into(),
                "thread".into(),
                "ann@example.com".into(),
                &compose,
            );
        }
        pane.reconcile_replies(std::slice::from_ref(&incoming));
        assert_eq!(pane.outgoing.len(), 2);
        pane.sending_reply("one");
        pane.settle_reply("one", true);
        pane.sending_reply("two");
        incoming.account_id = "other".into();
        pane.reconcile_replies(std::slice::from_ref(&incoming));
        assert_eq!(pane.outgoing.len(), 2);
        incoming.account_id = "account".into();
        for _ in 0..2 {
            pane.reconcile_replies(std::slice::from_ref(&incoming));
        }
        assert_eq!(pane.outgoing.len(), 1);
        pane.settle_reply("two", false);
        assert!(pane.outgoing.is_empty());
    }

    fn pane_with_one_message() -> ReadingPane {
        let mut pane = ReadingPane::new();
        pane.thread_messages.push(ThreadMessage {
            id: "m1".to_owned(),
            thread_id: "thread".to_owned(),
            account_id: "account".to_owned(),
            from_name: None,
            from_address: Some("ann@example.com".to_owned()),
            to_addresses: None,
            cc_addresses: None,
            date: None,
            subject: None,
            message_id_header: None,
            snippet: None,
            body_html: Some("<p>Hello</p>".to_owned()),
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
        });
        let _ = pane.update(ReadingPaneMessage::LanguageDetected(
            "m1".to_owned(),
            Detection::Ready(english()),
        ));
        pane
    }

    fn request_of(pane: &ReadingPane) -> u64 {
        match pane.translations.get("m1") {
            Some(Translation::Prefetching(_, request) | Translation::Running(_, request)) => {
                *request
            }
            other => panic!("no translation under way: {other:?}"),
        }
    }

    fn translated(pane: &mut ReadingPane, request: u64, html: &str) {
        let _ = pane.update(ReadingPaneMessage::Translated(
            "m1".to_owned(),
            request,
            Ok(html.to_owned()),
        ));
    }

    /// Nothing kept on disk: the pane waits, then translates ahead.
    fn nothing_kept(pane: &mut ReadingPane) {
        let _ = pane.update(ReadingPaneMessage::KeptTranslation("m1".to_owned(), None));
    }

    #[test]
    fn a_translation_made_ahead_shows_at_once_on_click() {
        let mut pane = pane_with_one_message();
        assert!(matches!(
            pane.translations.get("m1"),
            Some(Translation::Offered(_))
        ));
        nothing_kept(&mut pane);
        let _ = pane.update(ReadingPaneMessage::PrefetchDue("m1".to_owned()));
        let request = request_of(&pane);
        assert!(matches!(
            pane.translations.get("m1"),
            Some(Translation::Prefetching(..))
        ));
        translated(&mut pane, request, "<p>Bonjour</p>");
        // Kept aside, the original still on screen.
        assert!(matches!(
            pane.translations.get("m1"),
            Some(Translation::SetAside(..))
        ));
        let _ = pane.update(ReadingPaneMessage::Translate("m1".to_owned()));
        assert!(matches!(
            pane.translations.get("m1"),
            Some(Translation::Shown(_, html)) if html == "<p>Bonjour</p>"
        ));
        // No second translation was asked for.
        assert_eq!(pane.translation_requests, request);
    }

    #[test]
    fn a_click_on_a_language_still_missing_leads_to_the_settings() {
        let mut pane = pane_with_one_message();
        pane.translations
            .insert("m1".to_owned(), Translation::NeedsDownload(english()));
        // Nothing is downloaded in tests: the models are still missing.
        let _ = pane.update(ReadingPaneMessage::Translate("m1".to_owned()));
        assert!(matches!(
            pane.translations.get("m1"),
            Some(Translation::NeedsDownload(_))
        ));
        assert_eq!(pane.translation_requests, 0);
    }

    #[test]
    fn a_translation_kept_on_disk_shows_at_once_on_click() {
        let mut pane = pane_with_one_message();
        let _ = pane.update(ReadingPaneMessage::KeptTranslation(
            "m1".to_owned(),
            Some("<p>Bonjour</p>".to_owned()),
        ));
        let _ = pane.update(ReadingPaneMessage::Translate("m1".to_owned()));
        assert!(matches!(
            pane.translations.get("m1"),
            Some(Translation::Shown(_, html)) if html == "<p>Bonjour</p>"
        ));
        assert_eq!(pane.translation_requests, 0);
    }

    #[test]
    fn a_click_during_the_translation_ahead_waits_for_it() {
        let mut pane = pane_with_one_message();
        nothing_kept(&mut pane);
        let _ = pane.update(ReadingPaneMessage::PrefetchDue("m1".to_owned()));
        let request = request_of(&pane);
        let _ = pane.update(ReadingPaneMessage::Translate("m1".to_owned()));
        assert!(matches!(
            pane.translations.get("m1"),
            Some(Translation::Running(_, running)) if *running == request
        ));
        // An answer to an older request changes nothing.
        translated(&mut pane, request + 1, "<p>Autre</p>");
        assert!(matches!(
            pane.translations.get("m1"),
            Some(Translation::Running(..))
        ));
        translated(&mut pane, request, "<p>Bonjour</p>");
        assert!(matches!(
            pane.translations.get("m1"),
            Some(Translation::Shown(..))
        ));
        assert_eq!(pane.translation_requests, request);
    }

    #[test]
    fn a_second_click_while_translating_keeps_the_original() {
        let mut pane = pane_with_one_message();
        let _ = pane.update(ReadingPaneMessage::Translate("m1".to_owned()));
        let request = request_of(&pane);
        let _ = pane.update(ReadingPaneMessage::ShowUntranslated("m1".to_owned()));
        // The original stays; the translation goes on aside.
        assert!(matches!(
            pane.translations.get("m1"),
            Some(Translation::Prefetching(_, running)) if *running == request
        ));
        assert!(pane.translation_tasks.contains_key("m1"));
        translated(&mut pane, request, "<p>Bonjour</p>");
        let _ = pane.update(ReadingPaneMessage::Translate("m1".to_owned()));
        assert!(matches!(
            pane.translations.get("m1"),
            Some(Translation::Shown(..))
        ));
        assert_eq!(pane.translation_requests, request);
    }

    #[test]
    fn a_failed_translation_ahead_stays_silent() {
        let mut pane = pane_with_one_message();
        nothing_kept(&mut pane);
        let _ = pane.update(ReadingPaneMessage::PrefetchDue("m1".to_owned()));
        let request = request_of(&pane);
        let _ = pane.update(ReadingPaneMessage::Translated(
            "m1".to_owned(),
            request,
            Err("cancelled".to_owned()),
        ));
        assert!(matches!(
            pane.translations.get("m1"),
            Some(Translation::Offered(_))
        ));
    }

    #[test]
    fn leaving_the_conversation_stops_its_translations() {
        let mut pane = pane_with_one_message();
        nothing_kept(&mut pane);
        let _ = pane.update(ReadingPaneMessage::PrefetchDue("m1".to_owned()));
        assert!(pane.translation_tasks.contains_key("m1"));
        // Its handle, dropped here, aborts the translation.
        pane.set_thread(None);
        assert!(pane.translation_tasks.is_empty());
    }
}
