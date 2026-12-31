use rte::EditorState;
use rust_i18n::t;

use crate::db;
use crate::ui::emoji_picker::EmojiCategory;
use crate::ui::layout::{COMPOSE_DEFAULT_HEIGHT, COMPOSE_DEFAULT_WIDTH};
use crate::ui::token_input::{self, TokenId, TokenInputValue};

use super::helpers::{accounts_to_info, csv_to_token_input};
use super::messages::ComposeMode;
use super::quote::{HtmlBlock, ReplySource, draft_html, outgoing_body, split_draft_html};
use super::types::{
    AccountInfo, AutocompleteState, BccNudgeBanner, BulkPasteBanner, ComposeAttachment,
    ComposeTokenDrag, RecipientField, TokenContextMenuState,
};

use service_api::actions::DraftPreferences;

/// A translation of the text being written, asked for and not yet back.
pub struct PendingTranslation {
    /// Its request number.
    pub request: u64,
    /// The language asked for.
    pub target: String,
    /// The whole text when it was asked for: an answer that finds the text
    /// changed since is not put in, so nothing typed meanwhile is lost.
    pub text_html: String,
    /// Only the selection was sent to the translator.
    pub selection_only: bool,
    /// The selection when it was asked for: the translation of a selection
    /// replaces that selection, so it must still be the one made.
    pub selection: rte::DocSelection,
}

/// What a translation of the text being written left. A click on
/// Translate translates what was written since; with nothing new, the first
/// click says the text is already translated and the next one puts the
/// original back.
#[derive(Debug, Clone, Default)]
pub struct TranslatedText {
    /// The language it was translated into.
    pub target: String,
    /// Each piece of text the translator wrote, to the one it came from.
    pub originals: std::collections::HashMap<String, String>,
    /// The whole text right after the translation.
    pub html: String,
    /// The reader was told the text is already translated: the next click
    /// with nothing new puts the original back.
    pub noted: bool,
}

/// Per-window state for a compose pop-out.
pub struct ComposeState {
    // Recipients
    pub to: TokenInputValue,
    pub cc: TokenInputValue,
    pub bcc: TokenInputValue,
    pub show_cc: bool,
    /// Ask the recipients of this message for a read receipt. Starts from
    /// the general setting, changed per message from the footer.
    pub request_read_receipt: bool,
    pub importance: Option<types::ImportanceLevel>,
    pub show_bcc: bool,
    pub selected_to_token: Option<TokenId>,
    pub selected_cc_token: Option<TokenId>,
    pub selected_bcc_token: Option<TokenId>,

    // From account
    pub from_account: Option<AccountInfo>,
    pub from_accounts: Vec<AccountInfo>,
    pub from_dropdown_open: bool,

    // Subject
    /// The subject without its reply or forward mark, as the field shows
    /// and edits it.
    pub subject: String,
    /// The mark the subject is sent with: see `full_subject`.
    pub subject_kind: crate::subject::SubjectKind,

    // Body (rich text editor)
    pub body: EditorState,
    pub(crate) writing_font: rte::MailFont,
    pub(crate) extras: super::extras::Extras,

    /// Signature and original message of a reply or forward, kept outside
    /// the editor so their HTML reaches the recipient untouched.
    pub signature: Option<HtmlBlock>,
    pub quote: Option<HtmlBlock>,
    /// A snippet or placeholder is for reading only.
    pub(crate) context_only: bool,
    pub(crate) loading_original: bool,

    // Compose mode
    pub mode: ComposeMode,

    /// Shown in the main window rather than in its own window.
    pub inline: bool,

    // Reply context
    pub reply_thread_id: Option<String>,
    pub reply_account_id: Option<String>,
    pub archive_after_send: Option<service_api::ArchiveAfterSend>,
    pub reply_message_id: Option<String>,
    pub reply_source_message_id: Option<String>,

    // Status message (e.g. "Send not yet wired")
    pub status: Option<String>,

    /// Inline validation error shown directly under the To row when the
    /// user tries to send with no recipients. Cleared as soon as any
    /// recipient is added so the message disappears the moment the
    /// problem is fixed - no separate "dismiss" UI needed.
    pub recipients_error: Option<String>,

    // Discard confirmation
    pub discard_confirm_open: bool,

    // Schedule send ("Send later")
    pub schedule_menu_open: bool,
    pub schedule_custom_input: String,
    pub schedule_error: Option<String>,

    // Built-in AI rewrite bar (opt-in via Settings > AI)
    pub ai_enabled: bool,
    pub cloud_storage_accounts: Vec<service_api::CloudStorageAccountSummary>,
    pub cloud_default_host: service_api::CloudAttachmentHost,
    pub open_attachment_host_menu: Option<usize>,
    pub ai_menu_open: bool,
    pub ai_busy: bool,
    pub ai_error: Option<String>,

    // Autocomplete
    pub autocomplete: AutocompleteState,

    // Attachments
    pub attachments: Vec<ComposeAttachment>,
    /// When true, oversized attached photos (> 1600 px) are resized and
    /// stripped of EXIF metadata before sending.
    pub shrink_photos: bool,
    /// Cached shrunk bytes keyed by `blake3(original_bytes)`.
    pub shrunk_photos: std::collections::HashMap<[u8; 32], std::sync::Arc<Vec<u8>>>,
    /// Files are dragged over the message: it is covered by the drop
    /// target that attaches them.
    pub file_hover: Option<std::time::Instant>,
    /// Drops still being inspected, read or archived in the background.
    pub pending_drops: usize,
    /// Why a dropped file was not attached, shown until dismissed.
    pub rejected_file: Option<String>,

    // Context menu
    pub context_menu: Option<TokenContextMenuState>,

    // Drag and drop
    pub drag: Option<ComposeTokenDrag>,
    /// The recipient row under the pointer, where a dragged bubble lands.
    pub drop_target: Option<RecipientField>,

    // Banners
    pub bcc_nudges: Vec<BccNudgeBanner>,
    pub bulk_paste_banner: Option<BulkPasteBanner>,

    // Link dialog
    pub link_dialog_open: bool,
    pub link_url: String,
    pub link_text: String,

    // Save-as-group dialog (driven from the bulk-paste banner)
    pub save_group_dialog_open: bool,
    pub save_group_name: String,
    pub save_group_error: Option<String>,
    pub save_group_in_flight: bool,

    // Translation of the text being written
    /// The menu of the languages to translate into is open.
    pub translate_menu_open: bool,
    /// The language of the message being answered, when it was recognized
    /// and is not the interface's; `None` until known.
    pub reply_language: Option<String>,
    /// The language of the message being answered was looked for.
    pub reply_language_checked: bool,
    /// The translation under way, if any.
    pub translation: Option<PendingTranslation>,
    /// How many translations were asked for: each takes the next number,
    /// so a late answer to an earlier one is told apart.
    pub translation_requests: u64,
    /// The text as the last translation left it, to tell on the next click
    /// whether anything was written since.
    pub translated: Option<TranslatedText>,

    /// Spelling and grammar marks in the text, and their menu.
    pub proofread: super::proofread::ProofreadState,

    // Emoji picker (toolbar overlay)
    pub emoji_picker_open: bool,
    /// The color, font or size menu of the formatting toolbar that is open.
    pub format_bar: crate::ui::widgets::FormatBarState,
    pub emoji_picker_query: String,
    pub emoji_picker_category: EmojiCategory,

    // Window geometry
    pub width: f32,
    pub height: f32,
    pub x: Option<f32>,
    pub y: Option<f32>,

    // Signature tracking
    pub manual_signature: bool,
    pub active_signature_id: Option<String>,
    pub pending_signature: Option<uuid::Uuid>,
    pub signature_separator_index: Option<usize>,

    // Draft auto-save
    pub draft_id: String,
    /// Never replace an incomplete manifest without an explicit decision.
    pub(crate) missing_draft_files: bool,
    pub(crate) missing_files_dialog_open: bool,
    /// The account and row from which this synchronized draft was opened.
    pub(crate) source_draft_thread: Option<(String, String)>,
    /// The editor was opened from an existing draft or has saved one.
    pub(crate) saved_draft: bool,
    pub draft_dirty: bool,

    // Send in progress - disables Send button, shows "Sending..." status
    pub sending: bool,
    pub send_uncertain: bool,
    pub scheduling: Option<std::time::SystemTime>,

    // Pre-send confirmation warnings (non-empty when the dialog is open)
    pub send_check_warnings: Vec<crate::send_check::SendWarning>,

    // Draft ID for the send path - set on first send attempt, reused on retry
    // so that failed retries update the existing draft row instead of creating
    // a new one.
    pub send_draft_id: Option<String>,
    pub(crate) send_fingerprint: Option<blake3::Hash>,
}

impl ComposeState {
    pub fn archive_target(&self) -> Option<(String, String)> {
        if !matches!(
            self.mode,
            ComposeMode::Reply { .. } | ComposeMode::ReplyAll { .. }
        ) {
            return None;
        }
        Some((
            self.reply_account_id.clone()?,
            self.reply_thread_id.clone()?,
        ))
    }

    pub(crate) fn begin_drop(&mut self) {
        self.file_hover = None;
        self.pending_drops += 1;
    }

    /// A prefilled reply can be closed before its first keystroke. Avoid
    /// creating empty drafts for untouched new messages and automatic signatures.
    pub(crate) fn prepare_tab_close(&mut self) {
        if !self.saved_draft {
            self.draft_dirty |= !self.subject.trim().is_empty()
                || !self.to.tokens.is_empty()
                || !self.cc.tokens.is_empty()
                || !self.bcc.tokens.is_empty()
                || !self.attachments.is_empty()
                || !self.authored_plain_text().trim().is_empty();
        }
    }

    pub(crate) fn attachments_ready(&self) -> bool {
        !self.missing_draft_files && self.pending_drops == 0
    }

    // A request may open the recovery dialog. Sending still requires attachments_ready.
    pub(crate) fn can_request_send(&self) -> bool {
        !self.sending
            && !self.loading_original
            && self.pending_drops == 0
            && !self.missing_files_dialog_open
            && !self.extras.dialog_open()
    }

    pub(crate) fn has_open_dialog(&self) -> bool {
        self.extras.dialog_open()
            || self.missing_files_dialog_open
            || self.rejected_file.is_some()
            || !self.send_check_warnings.is_empty()
            || self.discard_confirm_open
            || self.link_dialog_open
            || self.save_group_dialog_open
    }

    pub(crate) fn can_send_from_keyboard(&self) -> bool {
        self.can_request_send()
            && self.rejected_file.is_none()
            && !self.discard_confirm_open
            && !self.link_dialog_open
            && !self.save_group_dialog_open
            && self.context_menu.is_none()
            && !self.from_dropdown_open
            && !self.emoji_picker_open
            && (!self.send_check_warnings.is_empty()
                || (!self.schedule_menu_open && !self.ai_menu_open && !self.translate_menu_open))
    }

    pub fn new(accounts: &[db::Account]) -> Self {
        let from_accounts = accounts_to_info(accounts);
        let from_account = from_accounts.first().cloned();
        Self {
            to: TokenInputValue::new(),
            cc: TokenInputValue::new(),
            bcc: TokenInputValue::new(),
            show_cc: false,
            request_read_receipt: false,
            importance: None,
            show_bcc: false,
            selected_to_token: None,
            selected_cc_token: None,
            selected_bcc_token: None,
            from_account,
            from_accounts,
            from_dropdown_open: false,
            subject: String::new(),
            subject_kind: crate::subject::SubjectKind::Plain,
            body: EditorState::new(),
            writing_font: crate::ui::widgets::mail_font_defaults(),
            signature: None,
            quote: None,
            context_only: false,
            loading_original: false,
            mode: ComposeMode::New,
            inline: false,
            reply_thread_id: None,
            reply_account_id: None,
            archive_after_send: None,
            reply_message_id: None,
            reply_source_message_id: None,
            status: None,
            recipients_error: None,
            discard_confirm_open: false,
            schedule_menu_open: false,
            schedule_custom_input: super::schedule::default_custom_input(),
            schedule_error: None,
            ai_enabled: false,
            cloud_storage_accounts: Vec::new(),
            cloud_default_host: service_api::CloudAttachmentHost::Auto,
            open_attachment_host_menu: None,
            ai_menu_open: false,
            ai_busy: false,
            ai_error: None,
            autocomplete: AutocompleteState::new(),
            file_hover: None,
            pending_drops: 0,
            rejected_file: None,
            context_menu: None,
            drag: None,
            drop_target: None,
            bcc_nudges: Vec::new(),
            bulk_paste_banner: None,
            attachments: Vec::new(),
            shrink_photos: false,
            shrunk_photos: std::collections::HashMap::new(),
            link_dialog_open: false,
            link_url: String::new(),
            link_text: String::new(),
            save_group_dialog_open: false,
            save_group_name: String::new(),
            save_group_error: None,
            save_group_in_flight: false,
            translate_menu_open: false,
            reply_language: None,
            reply_language_checked: false,
            translation: None,
            translation_requests: 0,
            translated: None,
            proofread: super::proofread::ProofreadState::default(),
            emoji_picker_open: false,
            extras: Default::default(),
            format_bar: crate::ui::widgets::FormatBarState::default(),
            emoji_picker_query: String::new(),
            emoji_picker_category: EmojiCategory::Smileys,
            manual_signature: false,
            pending_signature: None,
            active_signature_id: None,
            signature_separator_index: None,
            width: COMPOSE_DEFAULT_WIDTH,
            height: COMPOSE_DEFAULT_HEIGHT,
            x: None,
            y: None,
            draft_id: uuid::Uuid::new_v4().to_string(),
            saved_draft: false,
            draft_dirty: false,
            sending: false,
            send_uncertain: false,
            scheduling: None,
            send_check_warnings: Vec::new(),
            missing_draft_files: false,
            missing_files_dialog_open: false,
            source_draft_thread: None,
            send_draft_id: None,
            send_fingerprint: None,
        }
    }

    /// Start from the sender `(account id, address)` when it is still on
    /// offer, instead of the first account.
    pub fn with_from(mut self, preferred: Option<&(String, String)>) -> Self {
        let remembered = preferred.and_then(|(id, email)| {
            self.from_accounts
                .iter()
                .find(|account| &account.id == id && &account.email == email)
        });
        if let Some(account) = remembered {
            self.from_account = Some(account.clone());
        }
        self
    }

    /// Restore a compose window from a persisted local draft.
    ///
    /// Reconstructs the body from saved HTML and restores the signature
    /// separator index and active signature ID so the editor knows where
    /// the signature boundary is.
    pub fn from_local_draft(
        accounts: &[db::Account],
        shared: &[db::SharedMailbox],
        draft: &rtsk::db::types::DbLocalDraft,
    ) -> Self {
        let send_uncertain = crate::APP_DATA_DIR
            .get()
            .is_some_and(|root| crate::draft_files::submission_pending(root, &draft.id));
        let mut from_accounts = accounts_to_info(accounts);
        let saved_email = draft
            .from_email
            .as_deref()
            .map(str::trim)
            .filter(|email| !email.is_empty());
        // Shared mailboxes and their parent use the same authentication id.
        let mut from_account = from_accounts
            .iter()
            .find(|a| {
                a.id == draft.account_id
                    && saved_email.is_none_or(|email| a.email.eq_ignore_ascii_case(email))
            })
            .cloned();
        if from_account.is_none()
            && let Some(email) = saved_email
            && let Some(parent) = from_accounts.iter().find(|a| a.id == draft.account_id)
            && let Some(mailbox) = shared.iter().find(|m| {
                m.account_id == parent.id
                    && m.revoked_at.is_none()
                    && m.mailbox_id.eq_ignore_ascii_case(email)
            })
        {
            let identity =
                Self::shared_identity(&parent.id, &mailbox.mailbox_id, parent.provider.clone());
            from_accounts.insert(0, identity.clone());
            from_account = Some(identity);
        }

        let to = csv_to_token_input(draft.to_addresses.as_deref());
        let cc = csv_to_token_input(draft.cc_addresses.as_deref());
        let bcc = csv_to_token_input(draft.bcc_addresses.as_deref());
        let show_cc = !cc.tokens.is_empty();
        let show_bcc = !bcc.tokens.is_empty();

        let (preferences, content) =
            DraftPreferences::split(draft.body_html.as_deref().unwrap_or_default());
        let manual_signature = preferences.manual_signature;
        let importance = preferences.importance;
        let parts = draft.body_html.as_ref().map(|_| split_draft_html(content));
        let body = parts
            .as_ref()
            .map(|p| p.editor_html)
            .filter(|h| !h.trim().is_empty())
            .map(|html| match html.strip_prefix("<!--courly-layout-v1-->") {
                Some(fragment) if rtsk::supported_template(fragment) => {
                    EditorState::from_template(fragment)
                }
                _ => EditorState::from_html(html),
            })
            .unwrap_or_default();
        let (signature, quote) = parts.map(|p| (p.signature, p.quote)).unwrap_or_default();

        let signature_separator_index = draft
            .signature_separator_index
            .filter(|&i| i >= 0)
            .and_then(|i| usize::try_from(i).ok());

        // A draft is stored with its mark; the field shows the subject alone.
        let (subject_kind, subject) =
            crate::subject::split(draft.subject.as_deref().unwrap_or_default());

        Self {
            to,
            cc,
            bcc,
            show_cc,
            request_read_receipt: false,
            importance,
            show_bcc,
            selected_to_token: None,
            selected_cc_token: None,
            selected_bcc_token: None,
            from_account,
            from_accounts,
            from_dropdown_open: false,
            subject: subject.to_owned(),
            subject_kind,
            body,
            writing_font: crate::ui::widgets::mail_font_defaults(),
            signature,
            quote,
            context_only: false,
            loading_original: false,
            mode: ComposeMode::New,
            inline: false,
            reply_thread_id: draft.thread_id.clone(),
            reply_account_id: None,
            archive_after_send: None,
            reply_message_id: draft.reply_to_message_id.clone(),
            reply_source_message_id: None,
            status: send_uncertain.then(|| t!("compose.uncertain").into_owned()),
            recipients_error: None,
            discard_confirm_open: false,
            schedule_menu_open: false,
            schedule_custom_input: super::schedule::default_custom_input(),
            schedule_error: None,
            ai_enabled: false,
            cloud_storage_accounts: Vec::new(),
            cloud_default_host: service_api::CloudAttachmentHost::Auto,
            open_attachment_host_menu: None,
            ai_menu_open: false,
            ai_busy: false,
            ai_error: None,
            autocomplete: AutocompleteState::new(),
            file_hover: None,
            pending_drops: 0,
            rejected_file: None,
            context_menu: None,
            drag: None,
            drop_target: None,
            bcc_nudges: Vec::new(),
            bulk_paste_banner: None,
            attachments: Vec::new(),
            shrink_photos: false,
            shrunk_photos: std::collections::HashMap::new(),
            link_dialog_open: false,
            link_url: String::new(),
            link_text: String::new(),
            save_group_dialog_open: false,
            save_group_name: String::new(),
            save_group_error: None,
            save_group_in_flight: false,
            translate_menu_open: false,
            reply_language: None,
            reply_language_checked: false,
            translation: None,
            translation_requests: 0,
            translated: None,
            proofread: super::proofread::ProofreadState::default(),
            emoji_picker_open: false,
            extras: Default::default(),
            format_bar: crate::ui::widgets::FormatBarState::default(),
            emoji_picker_query: String::new(),
            emoji_picker_category: EmojiCategory::Smileys,
            manual_signature,
            pending_signature: None,
            active_signature_id: draft.signature_id.clone(),
            signature_separator_index,
            width: COMPOSE_DEFAULT_WIDTH,
            height: COMPOSE_DEFAULT_HEIGHT,
            x: None,
            y: None,
            draft_id: draft.id.clone(),
            saved_draft: true,
            draft_dirty: false,
            sending: false,
            send_uncertain,
            scheduling: None,
            send_check_warnings: Vec::new(),
            missing_draft_files: false,
            missing_files_dialog_open: false,
            source_draft_thread: None,
            send_draft_id: None,
            send_fingerprint: None,
        }
    }

    pub(crate) fn edits_draft_row(&self, account: &str, row: &str) -> bool {
        self.draft_id == row
            || self
                .source_draft_thread
                .as_ref()
                .is_some_and(|(source, thread)| source == account && thread == row)
    }

    pub(crate) fn has_unresolved_group(&self) -> bool {
        self.to
            .tokens
            .iter()
            .chain(&self.cc.tokens)
            .chain(&self.bcc.tokens)
            .any(|token| {
                token.is_group
                    && (token.addresses().is_empty()
                        || token
                            .addresses()
                            .iter()
                            .any(|email| invalid_recipient(email)))
            })
    }

    pub fn with_recipient(mut self, email: String) -> Self {
        push_recipient(&mut self.to, None, email);
        self
    }

    pub fn new_reply(
        accounts: &[db::Account],
        mode: &ComposeMode,
        source: &ReplySource<'_>,
    ) -> Self {
        let mut state = Self::new(accounts);
        state.mode = mode.clone();
        // A reply or a forward leaves from the account that holds the
        // message, not from the first account of the list.
        if let Some(account) = source
            .account_id
            .and_then(|id| state.from_accounts.iter().find(|account| account.id == id))
        {
            state.from_account = Some(account.clone());
        }

        state.set_marked_subject(&mode.prefixed_subject());

        let (to, cc) = reply_recipients(accounts, &state.mode, source);
        for (name, email) in to {
            push_recipient(&mut state.to, name, email);
        }
        for (name, email) in cc {
            push_recipient(&mut state.cc, name, email);
        }
        if !state.cc.tokens.is_empty() {
            state.show_cc = true;
        }

        state.quote = HtmlBlock::quote(source);
        state.context_only = !source.has_body();

        // A reply has its recipients already: the caret waits in the body,
        // as in Outlook. A forward has none yet, so it is left alone.
        if matches!(
            mode,
            ComposeMode::Reply { .. } | ComposeMode::ReplyAll { .. }
        ) {
            state.body.perform(rte::Action::Focus);
        }

        state.reply_thread_id = source.thread_id.map(String::from);
        state.reply_account_id = source.account_id.map(String::from);
        state.reply_source_message_id = source.message_id.map(String::from);
        state.reply_message_id = source
            .message_id_header
            .or(source.message_id)
            .map(String::from);

        state
    }

    /// Window title based on compose mode.
    pub fn window_title(&self) -> String {
        match &self.mode {
            ComposeMode::New => t!("compose.new_message").into_owned(),
            _ => self.mode.prefixed_subject(),
        }
    }

    /// Override the From identity for a shared mailbox context.
    ///
    /// Inserts a synthetic `AccountInfo` for the shared mailbox email at the
    /// front of the From dropdown and selects it. The `parent_account_id` is
    /// the authenticated account that will actually perform the send.
    pub fn set_shared_mailbox_from(&mut self, parent_account_id: &str, shared_email: &str) {
        let parent_provider = self
            .from_accounts
            .iter()
            .find(|a| a.id == parent_account_id)
            .map(|a| a.provider.clone())
            .unwrap_or_else(|| "graph".to_string());
        let shared_info = Self::shared_identity(parent_account_id, shared_email, parent_provider);
        self.from_accounts.insert(0, shared_info.clone());
        self.from_account = Some(shared_info);
    }

    fn shared_identity(
        parent_account_id: &str,
        shared_email: &str,
        parent_provider: String,
    ) -> AccountInfo {
        AccountInfo {
            id: parent_account_id.to_string(),
            email: shared_email.to_string(),
            display_name: None,
            account_name: Some(t!("compose.shared_mailbox", email = shared_email).into_owned()),
            provider: parent_provider,
        }
    }

    /// Plain text authored by the user, excluding any signature (both the
    /// structured signature block and a legacy in-editor signature region)
    /// and excluding any quoted reply or forward.
    pub fn authored_plain_text(&self) -> String {
        let mut document = self.body.document.clone();
        if let Some(separator) = self.signature_separator_index
            && matches!(document.block(separator), Some(&rte::Block::HorizontalRule))
        {
            let end = rte::compose::find_signature_end(&document, separator);
            rte::compose::remove_signature(&mut document, separator, Some(end));
        }
        document.flattened_text()
    }

    /// HTML and plain text sent to the recipient. A signature region left
    /// in the editor by an older draft loses its marker rule: the only rule
    /// the recipient sees is the one above the quoted original.
    pub fn outgoing_body(&self) -> (String, String) {
        self.body_with_quote(self.outgoing_quote())
    }

    fn outgoing_quote(&self) -> Option<&HtmlBlock> {
        self.quote.as_ref().filter(|_| !self.context_only)
    }

    /// The original already has its own card below the reply in the conversation.
    pub(crate) fn reply_preview(&self) -> (String, String) {
        self.body_with_quote(None)
    }

    fn body_with_quote(&self, quote: Option<&HtmlBlock>) -> (String, String) {
        let mut document = self.body.document.clone();
        if let Some(index) = self.signature_separator_index
            && matches!(document.block(index), Some(&rte::Block::HorizontalRule))
        {
            document.remove_block(index);
        }
        outgoing_body(
            &if self.signature_separator_index.is_none() {
                self.body.to_html()
            } else {
                rte::html_serialize::to_html(&document)
            },
            &document.flattened_text(),
            self.writing_font,
            self.signature.as_ref(),
            quote,
        )
    }

    /// Take a subject as it is sent or stored, "Re: Invoice": the field
    /// gets the subject alone and the mark is kept aside.
    pub fn set_marked_subject(&mut self, marked: &str) {
        let (kind, bare) = crate::subject::split(marked);
        self.subject_kind = kind;
        self.subject = bare.to_owned();
    }

    /// The subject as it is sent and stored: with the one mark a reply or a
    /// forward carries. The field never shows that mark, an arrow stands
    /// for it, but the recipient's mail client files the message by it.
    pub fn full_subject(&self) -> String {
        match self.subject_kind {
            crate::subject::SubjectKind::Plain => self.subject.clone(),
            kind => crate::subject::marked(kind, &self.subject),
        }
    }

    /// HTML persisted for a draft, signature and quoted original included.
    pub fn draft_html(&self) -> String {
        let mut html = draft_html(
            &self.body.to_html(),
            self.signature.as_ref(),
            self.outgoing_quote(),
        );
        DraftPreferences {
            manual_signature: self.manual_signature,
            importance: self.importance,
        }
        .prepend_to(&mut html);
        html
    }

    /// Returns true if the compose body has user content beyond the
    /// initial quoted text / signature.
    pub fn has_user_content(&self) -> bool {
        let body_text = self.body.document.flattened_text();
        let trimmed = body_text.trim();
        !trimmed.is_empty()
    }

    /// Bytes to send for an in-memory `attachment`: the shrunk copy when
    /// `shrink_photos` is enabled and available, otherwise the original bytes.
    /// Returns `None` for disk-backed oversized attachments (streamed directly
    /// from disk at send time).
    pub fn attachment_bytes(
        &self,
        attachment: &ComposeAttachment,
    ) -> Option<std::sync::Arc<Vec<u8>>> {
        let bytes = attachment.data.as_arc()?;
        if self.shrink_photos && attachment.delivery == service_api::AttachmentDelivery::Attached {
            let key = super::photo_shrink::photo_cache_key(&bytes);
            if let Some(shrunk) = self.shrunk_photos.get(&key) {
                return Some(std::sync::Arc::clone(shrunk));
            }
        }
        Some(bytes)
    }

    /// Effective byte count displayed in the compose attachment strip.
    pub fn attachment_effective_size(&self, attachment: &ComposeAttachment) -> u64 {
        match self.attachment_bytes(attachment) {
            Some(bytes) => bytes.len() as u64,
            None => attachment.size_bytes(),
        }
    }

    /// Shrink any oversized attached photos (> 1600 px) not yet cached.
    pub fn populate_shrunk_photos(&mut self) {
        for att in &self.attachments {
            let Some(raw) = att.data.as_bytes() else {
                continue;
            };
            let key = super::photo_shrink::photo_cache_key(raw);
            if self.shrunk_photos.contains_key(&key) {
                continue;
            }
            if let Some(shrunk) =
                super::photo_shrink::shrink_photo_bytes(&att.mime_type, &att.name, raw)
            {
                self.shrunk_photos.insert(key, std::sync::Arc::new(shrunk));
            }
        }
    }

    /// Count of oversized attached photos and their `(original_bytes, shrunk_bytes)` totals.
    pub fn shrinkable_photo_summary(&self) -> (usize, usize, usize) {
        let mut count = 0usize;
        let mut original_total = 0usize;
        let mut shrunk_total = 0usize;
        for att in &self.attachments {
            let Some(raw) = att.data.as_bytes() else {
                continue;
            };
            if super::photo_shrink::is_shrinkable_photo(&att.mime_type, &att.name, raw) {
                count += 1;
                original_total += raw.len();
                let key = super::photo_shrink::photo_cache_key(raw);
                shrunk_total += self.shrunk_photos.get(&key).map_or(raw.len(), |s| s.len());
            }
        }
        (count, original_total, shrunk_total)
    }
}

type Recipient = (Option<String>, String);

/// Outlook's rules: replying to a message we sent goes back to its original
/// recipients, Reply All keeps the original To and Cc, and our own addresses
/// are never added.
fn reply_recipients(
    accounts: &[db::Account],
    mode: &ComposeMode,
    source: &ReplySource<'_>,
) -> (Vec<Recipient>, Vec<Recipient>) {
    use rtsk::seen_addresses::parse::parse_address_list;

    let is_own = |email: &str| accounts.iter().any(|a| a.email.eq_ignore_ascii_case(email));
    let sender: Vec<Recipient> = source
        .from_address
        .map(|email| {
            let name = source.from_name.filter(|n| !n.is_empty()).map(String::from);
            vec![(name, email.to_string())]
        })
        .unwrap_or_default();
    let original_to = parse_address_list(source.to_addresses.unwrap_or_default());
    let original_cc = parse_address_list(source.cc_addresses.unwrap_or_default());
    let from_self = source.from_address.is_some_and(is_own);

    let (to, cc) = match mode {
        ComposeMode::New | ComposeMode::Forward { .. } => return (Vec::new(), Vec::new()),
        ComposeMode::Reply { .. } if from_self => (original_to, Vec::new()),
        ComposeMode::Reply { .. } => (sender.clone(), Vec::new()),
        ComposeMode::ReplyAll { .. } if from_self => (original_to, original_cc),
        ComposeMode::ReplyAll { .. } => (
            sender.iter().cloned().chain(original_to).collect(),
            original_cc,
        ),
    };

    let mut seen: Vec<String> = Vec::new();
    let mut keep = |list: Vec<Recipient>| -> Vec<Recipient> {
        list.into_iter()
            .filter(|(_, email)| {
                let key = email.to_lowercase();
                if is_own(email) || seen.contains(&key) {
                    return false;
                }
                seen.push(key);
                true
            })
            .collect()
    };
    let to = keep(to);
    let cc = keep(cc);
    if to.is_empty() && cc.is_empty() {
        // A note to ourselves: answer it to ourselves rather than to nobody.
        return (sender, Vec::new());
    }
    (to, cc)
}

pub(super) fn invalid_recipient(email: &str) -> bool {
    email
        .split_once('@')
        .is_none_or(|(user, domain)| user.is_empty() || domain.is_empty() || domain.contains('@'))
        || email.contains([',', ';', '<', '>', '"'])
        || email.chars().any(|c| c.is_control() || c.is_whitespace())
}

pub(crate) fn push_recipient(input: &mut TokenInputValue, name: Option<String>, email: String) {
    let id = input.next_token_id();
    input.tokens.push(token_input::Token {
        id,
        label: name
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| email.clone()),
        email,
        is_group: false,
        group_id: None,
        group_members: Vec::new(),
        member_count: None,
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn account(email: &str) -> db::Account {
        db::Account {
            id: email.to_string(),
            email: email.to_string(),
            display_name: None,
            provider: "imap".to_string(),
            account_name: None,
            account_color: None,
            last_sync_at: None,
            token_expires_at: None,
            is_active: true,
            sort_order: 0,
            is_deleting: false,
        }
    }

    fn emails(list: &[Recipient]) -> Vec<&str> {
        list.iter().map(|(_, email)| email.as_str()).collect()
    }

    fn reply() -> ComposeMode {
        ComposeMode::Reply {
            original_subject: String::new(),
        }
    }

    fn reply_all() -> ComposeMode {
        ComposeMode::ReplyAll {
            original_subject: String::new(),
        }
    }

    const ME: &str = "me@example.com";

    fn sender(state: &ComposeState) -> Option<&str> {
        state.from_account.as_ref().map(|a| a.email.as_str())
    }

    #[test]
    fn a_linked_draft_can_have_a_different_row_from_its_original_conversation() {
        let mut editor = ComposeState::new(&[]);
        editor.draft_id = "local-id".into();
        editor.reply_thread_id = Some("original-thread".into());
        editor.source_draft_thread = Some(("account".into(), "draft-row".into()));
        assert!(editor.edits_draft_row("account", "draft-row"));
        assert!(editor.edits_draft_row("account", "local-id"));
        assert!(!editor.edits_draft_row("other", "draft-row"));
        assert!(!editor.edits_draft_row("account", "original-thread"));
    }

    #[test]
    fn incomplete_original_is_only_for_reading() {
        let mut state = ComposeState::new(&[]);
        let saved = state.draft_html();
        let outgoing = state.outgoing_body();
        state.quote = HtmlBlock::quote(&ReplySource {
            body_text: Some("Original text"),
            ..ReplySource::default()
        });
        state.context_only = true;
        assert!(
            state
                .quote
                .as_ref()
                .is_some_and(|q| q.text.contains("Original text"))
        );
        assert_eq!(state.draft_html(), saved);
        assert_eq!(state.outgoing_body(), outgoing);
    }

    #[test]
    fn a_reply_leaves_from_the_account_that_received_the_message() {
        let accounts = [account(ME), account("work@example.com")];
        let source = ReplySource {
            from_address: Some("ann@example.com"),
            account_id: Some("work@example.com"),
            thread_id: Some("mail"),
            ..Default::default()
        };
        let mut state = ComposeState::new_reply(&accounts, &reply(), &source);
        assert_eq!(sender(&state), Some("work@example.com"));
        state.from_account = state.from_accounts.first().cloned();
        assert_eq!(
            state.archive_target(),
            Some(("work@example.com".into(), "mail".into()))
        );
        state.mode = ComposeMode::Forward {
            original_subject: String::new(),
        };
        assert!(state.archive_target().is_none());
    }

    #[test]
    fn a_reply_opens_with_the_caret_in_the_body_a_forward_does_not() {
        let accounts = [account(ME)];
        let source = ReplySource::default();
        assert!(
            ComposeState::new_reply(&accounts, &reply(), &source)
                .body
                .is_focused()
        );
        assert!(
            ComposeState::new_reply(&accounts, &reply_all(), &source)
                .body
                .is_focused()
        );
        let forward = ComposeMode::Forward {
            original_subject: String::new(),
        };
        assert!(
            !ComposeState::new_reply(&accounts, &forward, &source)
                .body
                .is_focused()
        );
    }

    #[test]
    fn a_reply_shows_its_subject_without_the_mark_it_is_sent_with() {
        let accounts = [account(ME)];
        let mode = ComposeMode::Reply {
            original_subject: "RE: Re: Test".to_owned(),
        };
        let mut state = ComposeState::new_reply(&accounts, &mode, &ReplySource::default());
        assert_eq!(state.subject, "Test");
        assert_eq!(state.full_subject(), "Re: Test");

        // The reader retitles it: the mark stays, once.
        state.subject = "Test, suite".to_owned();
        assert_eq!(state.full_subject(), "Re: Test, suite");

        // A new message is sent as typed, even if it looks marked.
        let mut new_message = ComposeState::new(&accounts);
        new_message.subject = "Re: the plan".to_owned();
        assert_eq!(new_message.full_subject(), "Re: the plan");
    }

    #[test]
    fn a_reply_without_a_known_account_keeps_the_first_one() {
        let accounts = [account(ME), account("work@example.com")];
        let source = ReplySource {
            from_address: Some("ann@example.com"),
            account_id: Some("gone@example.com"),
            ..Default::default()
        };
        let state = ComposeState::new_reply(&accounts, &reply(), &source);
        assert_eq!(sender(&state), Some(ME));
    }

    #[test]
    fn a_new_message_keeps_the_sender_picked_last_time() {
        let accounts = [account(ME), account("work@example.com")];
        let picked = (
            "work@example.com".to_string(),
            "work@example.com".to_string(),
        );
        let state = ComposeState::new(&accounts).with_from(Some(&picked));
        assert_eq!(sender(&state), Some("work@example.com"));
    }

    #[test]
    fn a_new_message_starts_from_the_first_account_without_a_usable_pick() {
        let accounts = [account(ME), account("work@example.com")];
        assert_eq!(
            sender(&ComposeState::new(&accounts).with_from(None)),
            Some(ME)
        );
        let removed = ("old@example.com".to_string(), "old@example.com".to_string());
        let state = ComposeState::new(&accounts).with_from(Some(&removed));
        assert_eq!(sender(&state), Some(ME));
    }

    #[test]
    fn reply_goes_to_the_sender() {
        let source = ReplySource {
            from_name: Some("Ann"),
            from_address: Some("ann@example.com"),
            to_addresses: Some("Me <ME@example.com>, bob@example.com"),
            ..Default::default()
        };
        let (to, cc) = reply_recipients(&[account(ME)], &reply(), &source);
        assert_eq!(emails(&to), ["ann@example.com"]);
        assert!(cc.is_empty());
    }

    #[test]
    fn reply_all_keeps_everyone_but_us() {
        let source = ReplySource {
            from_address: Some("ann@example.com"),
            to_addresses: Some("Me <me@example.com>, Bob <bob@example.com>"),
            cc_addresses: Some("carl@example.com, ann@example.com"),
            ..Default::default()
        };
        let (to, cc) = reply_recipients(&[account(ME)], &reply_all(), &source);
        assert_eq!(emails(&to), ["ann@example.com", "bob@example.com"]);
        assert_eq!(emails(&cc), ["carl@example.com"]);
    }

    #[test]
    fn replying_to_our_own_message_goes_to_its_recipients() {
        let source = ReplySource {
            from_address: Some(ME),
            to_addresses: Some("Bob <bob@example.com>"),
            cc_addresses: Some("carl@example.com"),
            ..Default::default()
        };
        let (to, cc) = reply_recipients(&[account(ME)], &reply(), &source);
        assert_eq!(emails(&to), ["bob@example.com"]);
        assert!(cc.is_empty());
        let (to, cc) = reply_recipients(&[account(ME)], &reply_all(), &source);
        assert_eq!(emails(&to), ["bob@example.com"]);
        assert_eq!(emails(&cc), ["carl@example.com"]);
    }

    #[test]
    fn a_note_to_ourselves_is_answered_to_ourselves() {
        let source = ReplySource {
            from_address: Some(ME),
            to_addresses: Some(ME),
            ..Default::default()
        };
        let (to, _) = reply_recipients(&[account(ME)], &reply(), &source);
        assert_eq!(emails(&to), [ME]);
    }
}

#[cfg(test)]
mod send_shortcut_tests {
    use super::ComposeState;

    #[test]
    fn closing_a_tab_keeps_prefilled_content_without_creating_blank_drafts() {
        let mut blank = ComposeState::new(&[]);
        blank.prepare_tab_close();
        assert!(!blank.draft_dirty);
        let mut addressed = blank.with_recipient("recipient@example.org".into());
        addressed.prepare_tab_close();
        assert!(addressed.draft_dirty);
        addressed.saved_draft = true;
        addressed.draft_dirty = false;
        addressed.prepare_tab_close();
        assert!(!addressed.draft_dirty);
        addressed.draft_dirty = true;
        addressed.prepare_tab_close();
        assert!(addressed.draft_dirty);
    }

    #[test]
    fn the_draft_ribbon_is_blocked_by_every_editor_dialog() {
        let mut draft = ComposeState::new(&[]);
        assert!(!draft.has_open_dialog());
        draft.discard_confirm_open = true;
        assert!(draft.has_open_dialog());
        draft.discard_confirm_open = false;
        draft.link_dialog_open = true;
        assert!(draft.has_open_dialog());
        draft.link_dialog_open = false;
        draft.save_group_dialog_open = true;
        assert!(draft.has_open_dialog());
        draft.save_group_dialog_open = false;
        draft.missing_files_dialog_open = true;
        assert!(draft.has_open_dialog());
        draft.missing_files_dialog_open = false;
        draft.rejected_file = Some("unreadable".into());
        assert!(draft.has_open_dialog());
        draft.rejected_file = None;
        draft
            .send_check_warnings
            .push(crate::send_check::SendWarning::MissingAttachment);
        assert!(draft.has_open_dialog());
    }

    #[test]
    fn shortcut_waits_for_files_and_never_sends_through_dialogs() {
        let mut draft = ComposeState::new(&[]);
        assert!(draft.can_send_from_keyboard());
        draft.pending_drops = 1;
        assert!(!draft.can_send_from_keyboard());
        draft.pending_drops = 0;
        draft.link_dialog_open = true;
        assert!(!draft.can_send_from_keyboard());
        draft.link_dialog_open = false;
        draft.schedule_menu_open = true;
        assert!(!draft.can_send_from_keyboard());
        draft.schedule_menu_open = false;
        draft.sending = true;
        assert!(!draft.can_send_from_keyboard());
    }
}
