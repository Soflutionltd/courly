use iced::Point;
use rte::Action as RteAction;

use crate::db::ContactMatch;
use crate::ui::emoji_picker::EmojiCategory;
use crate::ui::token_input::{TokenId, TokenInputMessage};

use super::quote::ComposePreview;
use super::types::{AccountInfo, ComposeAttachment, DroppedFile, GroupSaveSuccess, RecipientField};

/// How the compose window was opened.
#[derive(Debug, Clone)]
pub enum ComposeMode {
    New,
    Reply { original_subject: String },
    ReplyAll { original_subject: String },
    Forward { original_subject: String },
}

impl ComposeMode {
    /// Returns the subject line with one reply or forward mark, whatever
    /// marks the original carried: "RE: TR: Re: Invoice" answers as
    /// "Re: Invoice".
    pub fn prefixed_subject(&self) -> String {
        use crate::subject::{SubjectKind, marked};
        match self {
            Self::New => String::new(),
            Self::Reply { original_subject } | Self::ReplyAll { original_subject } => {
                marked(SubjectKind::Reply, original_subject)
            }
            Self::Forward { original_subject } => marked(SubjectKind::Forward, original_subject),
        }
    }
}

#[derive(Debug, Clone)]
pub enum ComposeMessage {
    /// Event sink used by the modal backdrop to block background clicks
    /// without dismissing the active modal.
    Noop,
    Extras(super::extras::Event),
    SubjectChanged(String),
    BodyChanged(RteAction),
    BodyPasteHtml(String),
    OriginalUnavailable(String),
    OriginalLoaded {
        complete: bool,
        draft_id: String,
        message_id: String,
        quote: Box<super::quote::HtmlBlock>,
    },
    FromAccountChanged(AccountInfo),
    ToggleFromDropdown,
    ShowCc,
    /// Ask, or stop asking, for a read receipt on this message.
    ToggleReadReceipt,
    AcceptMissingDraftFiles,
    DismissMissingDraftFiles,
    ShowBcc,
    ToTokenInput(TokenInputMessage),
    CcTokenInput(TokenInputMessage),
    BccTokenInput(TokenInputMessage),
    Send,
    SendAndArchive,
    /// Dismiss the pre-send confirmation dialog and return to editing.
    DismissSendCheck,
    /// Proceed with sending after the pre-send confirmation dialog.
    ConfirmSendAnyway,
    /// Manual save request from the Save button - flushes the current draft
    /// state immediately rather than waiting for the next auto-save tick.
    SaveDraftNow,
    Discard,
    /// Move a compose shown in the main window into its own window.
    PopOut,
    /// Toggle discard confirmation dialog.
    ToggleDiscardConfirm,
    /// Autocomplete results arrived from the database.
    AutocompleteResults(
        rtsk::generation::GenerationToken<rtsk::generation::Autocomplete>,
        Result<Vec<ContactMatch>, String>,
    ),
    /// User selected an autocomplete suggestion.
    AutocompleteSelect(usize),
    /// Right-click on a suggestion: offer, under it, to forget its address.
    AutocompleteOfferForget(usize),
    /// Stop suggesting the address of this suggestion, here and in search.
    AutocompleteForget(usize),
    /// User navigated the autocomplete list (up/down).
    AutocompleteNavigate(i32),
    /// Dismiss the autocomplete dropdown.
    AutocompleteDismiss,
    /// Formatting toolbar actions - emit ToggleInlineStyle to the rich text editor.
    FormatBold,
    FormatItalic,
    /// Open a formatting menu, or close it if it is the open one.
    ToggleFormatMenu(crate::ui::widgets::FormatMenu),
    /// Text typed in the open formatting menu's field.
    FormatQuery(String),
    /// A formatting menu or button edits the selection, or the next typing.
    FormatEdit(rte::EditAction),
    FormatUnderline,
    FormatStrikethrough,
    /// List toggle via SetBlockType.
    FormatList,
    FormatOrderedList,
    /// Open the link insertion dialog.
    FormatLink,
    /// Pick an image file to put in the body.
    InsertImage,
    /// The picked image as an edit, `Ok(None)` when the picker was cancelled.
    ImagePicked(Result<Option<rte::EditAction>, String>),
    /// Open or close the menu of the languages the text can be
    /// translated into.
    ToggleTranslateMenu,
    /// The language the message being answered is written in, when it is
    /// not the interface's: offered first in the translate menu.
    ReplyLanguageDetected(Option<String>),
    /// Translate the text being written, or its selection, into the
    /// language with this code.
    TranslateTo(String),
    /// A click on Translate: into the language last picked in its menu,
    /// else the one of the mail being answered, else English.
    Translate,
    /// The translation asked for with this request number came back.
    TranslationDone {
        request: u64,
        result:
            Result<crate::translate::WritingTranslation, crate::translate::WritingTranslationError>,
    },
    /// Open the system settings where translation languages are
    /// downloaded.
    OpenTranslationLanguages,
    /// Pick font files to install, from the bottom of the font list.
    InstallFonts,
    /// Open the system's font manager, from the bottom of the font list.
    OpenFontManager,
    /// Toggle the emoji-picker overlay anchored at the toolbar button.
    ToggleEmojiPicker,
    /// Search-input change inside the emoji picker.
    EmojiPickerSearchChanged(String),
    /// Category-tab change inside the emoji picker.
    EmojiPickerCategoryChanged(EmojiCategory),
    /// User clicked an emoji - insert at the editor cursor and close the
    /// picker. The string is owned because messages are `Clone` and need
    /// `'static`-friendly types.
    EmojiPickerSelected(String),
    // ── Attachments ──
    /// User clicked the attach button - opens file picker.
    AttachFiles,
    /// File picker returned selected files (read asynchronously) plus an
    /// optional rejection notice if a chosen file exceeded the 2 GiB cap.
    FilesSelected {
        files: Vec<ComposeAttachment>,
        rejected: Option<String>,
    },
    /// Remove an attachment by index.
    RemoveAttachment(usize),
    PreviewAttachment(usize),
    AttachmentPreviewFailed,
    /// Switch an attachment between travelling in the message and being
    /// sent as a cloud download link.
    ToggleAttachmentDelivery(usize),
    /// Open or close the inline cloud-host chooser for attachment `idx`.
    ToggleAttachmentHostMenu(usize),
    /// Pick an explicit cloud host for attachment `idx`.
    SetAttachmentCloudHost(usize, service_api::CloudAttachmentHost),
    /// Toggle shrinking oversized attached photos to 1600 px before sending.
    ToggleShrinkPhotos,
    // ── Schedule send (Send later) ──
    /// Toggle the "Send later" picker bar above the footer.
    ToggleScheduleMenu,
    /// User picked one of the quick schedule presets.
    SchedulePresetSelected(super::schedule::SchedulePreset),
    /// Custom date-time field (`YYYY-MM-DD HH:MM`) changed.
    ScheduleCustomInputChanged(String),
    /// User submitted the custom scheduled send date-time.
    ScheduleCustomSubmit,
    // ── Built-in AI rewrite ──
    ToggleAiMenu,
    RunAiTransform(service_api::AiTransformKind),
    /// Files are dragged over the message (`true`), or left it.
    FileHover(Option<std::time::Instant>),
    /// Fallback for a cancelled drag without a platform leave event.
    HoverExpired(std::time::Instant),
    /// A file (or archived folder) dropped on the message was prepared.
    /// `limit` is what the sending account's provider takes in one message,
    /// in bytes once encoded.
    FileDropped {
        file: DroppedFile,
        limit: usize,
    },
    /// The OK of the message saying a dropped file was not attached.
    DismissRejectedFile,
    // ── Context menu ──
    /// Show the token context menu at a given position.
    ShowTokenContextMenu {
        field: RecipientField,
        token_id: TokenId,
        position: Point,
    },
    /// Show the field-area context menu at a given position. Renders only
    /// the Paste action since Cut/Copy/Delete need a token target.
    ShowFieldContextMenu {
        field: RecipientField,
        position: Point,
    },
    /// Dismiss the token context menu.
    DismissContextMenu,
    /// Delete a token from a specific field via context menu.
    ContextMenuDelete {
        field: RecipientField,
        token_id: TokenId,
    },
    /// Move a token to a different recipient field.
    ContextMenuMoveTo {
        token_id: TokenId,
        from: RecipientField,
        to_field: RecipientField,
    },
    /// Copy a token's `Name <email>` to the clipboard.
    ContextMenuCopy {
        field: RecipientField,
        token_id: TokenId,
    },
    /// Copy a token's `Name <email>` to the clipboard, then delete it.
    ContextMenuCut {
        field: RecipientField,
        token_id: TokenId,
    },
    /// Read the clipboard and paste into `field` via the standard token-input
    /// paste path (so the bulk-paste banner still triggers at 10+).
    ContextMenuPaste {
        field: RecipientField,
    },
    /// Expand a group token into individual member tokens.
    /// The expansion result arrives via `GroupExpanded`.
    ContextMenuExpandGroup {
        field: RecipientField,
        token_id: TokenId,
    },
    /// Group expansion results arrived from the database.
    GroupExpanded {
        field: RecipientField,
        token_id: TokenId,
        members: Result<Vec<(String, Option<String>)>, String>,
    },
    // ── Drag and drop ──
    /// A token drag was initiated (passed threshold).
    DragStarted {
        field: RecipientField,
        token_id: TokenId,
    },
    /// Mouse moved while dragging.
    DragMove(Point),
    /// Mouse released - drop the token.
    DragEnd(Point),
    /// Cancel the drag.
    DragCancel,
    /// The pointer entered a recipient row: a dragged bubble would land there.
    RecipientRowEntered(RecipientField),
    /// The pointer left a recipient row.
    RecipientRowExited(RecipientField),
    // ── Banners ──
    /// Bcc nudge: move group to Bcc.
    BccNudgeAccept(TokenId),
    /// Bcc nudge: dismiss.
    BccNudgeDismiss(TokenId),
    /// Bulk paste: dismiss.
    BulkPasteDismiss,
    /// Bulk paste: open the save-as-group dialog.
    BulkPasteSaveAsGroup,
    /// Save-as-group dialog: name input changed.
    GroupSaveNameChanged(String),
    /// Save-as-group dialog: confirm. Triggers the async DB write at the
    /// app layer; the result comes back as `GroupSaveResult`.
    GroupSaveConfirm,
    /// Save-as-group dialog: cancel.
    GroupSaveCancel,
    /// Save-as-group async result. On success carries the new `group_id`
    /// and `name` so the pasted tokens can be replaced with one group token.
    GroupSaveResult(Result<GroupSaveSuccess, String>),
    /// Result of looking up whether a freshly-pasted set of addresses
    /// matches an existing contact group exactly. If `group` is `Some`,
    /// the tokens listed in `added_ids` are replaced with one group token.
    PasteGroupMatchResult {
        field: RecipientField,
        added_ids: Vec<TokenId>,
        group: Option<rtsk::db::queries_extra::MatchedGroup>,
    },
    // ── Link dialog ──
    /// Toggle the link insertion overlay.
    ToggleLinkDialog,
    /// URL field changed in the link dialog.
    LinkUrlChanged(String),
    /// Display text field changed in the link dialog.
    LinkTextChanged(String),
    /// Confirm link insertion.
    LinkInsert,
    // ── Signature ──
    PickSignature(Option<String>),
    AutoSignature,
    EditSignature,
    /// Signature resolved for the current From account.
    SignatureResolved {
        request: uuid::Uuid,
        signature_id: Option<String>,
        signature_html: Option<String>,
    },
    // ── Signature and quoted original previews ──
    PreviewResized(ComposePreview, f32),
    PreviewRendered {
        which: ComposePreview,
        inputs: crate::ui::mail_body::RenderInputs,
        body: Option<std::sync::Arc<crate::ui::mail_body::RenderedBody>>,
    },
    PreviewLinkClicked(String),
    PreviewShowRemote(ComposePreview),
    /// A link in the quoted messages: open it, or its right-click menu.
    PreviewLink(crate::ui::mail_body::LinkAction),
    /// The text selected in the quoted messages, to copy it.
    PreviewSelect(crate::ui::mail_selection::SelectAction),
    // ── Spelling and grammar ──
    /// Typing paused: check the text if nothing was typed since the edit
    /// with this number.
    ProofreadTick(u64),
    /// A check started at the edit with this number came back.
    ProofreadDone {
        generation: u64,
        result: super::proofread::CheckResult,
    },
    /// A right click in the text, this far from the editor's corner: the
    /// caret is already there. Opens the menu of the text.
    BodyRightPress(iced::Vector),
    /// Close the menu of the text.
    DismissBodyMenu,
    /// Put this suggestion in place of the marked word of the menu.
    ProofreadReplace(String),
    /// Leave the marked word of the menu as it is in this message.
    ProofreadIgnore,
    /// Add the marked word of the menu to the dictionary.
    ProofreadLearn,
    /// Cut, copy or paste from the menu of the text.
    BodyCut,
    BodyCopy,
    BodyPaste,
}
