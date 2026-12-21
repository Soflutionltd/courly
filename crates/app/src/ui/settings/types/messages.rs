use iced::Point;

use super::agents::AgentsMsg;
use super::backup::{BackupCall, BackupMsg};
use super::contacts::{ContactField, ImportContactField};
use super::import_wizard::ImportResult;
use super::migration::{MigrationCall, MigrationMsg};
use super::rules::RulesMsg;
use super::signatures::SignatureSaveRequest;
use super::{FilterId, InputField, Tab};

use crate::db::DateDisplay;

#[derive(Debug, Clone)]
pub enum SettingsMessage {
    Market(crate::extension_store::Action),
    MarketReady(Result<std::sync::Arc<crate::extension_store::Download>, String>),
    Extension(crate::ui::side_panel::extensions::Change),
    Close,
    SelectTab(Tab),
    FilterSettings(String),
    SearchIn(crate::ui::search_scope::SearchScopeChoice),
    CalendarShortcut(Box<crate::ui::calendar::CalendarMessage>),
    VacationPortal(String),
    SignaturePage(super::SignatureCommand),
    SignatureDetails(
        uuid::Uuid,
        Result<std::collections::BTreeMap<String, super::SignatureDetail>, String>,
    ),
    #[cfg(target_os = "macos")]
    SetDefaultMail,
    #[cfg(target_os = "macos")]
    DefaultMailFinished,
    // General
    ScaleDragged(f32),
    ScaleReleased,
    ThemeChanged(String),
    DensityChanged(String),
    FontSizeChanged(String),
    ReadingPaneChanged(String),
    ThemeSelected(usize),
    ToggleSyncStatusBar(bool),
    ToggleAutoUpdate(bool),
    ToggleKeepRunning(bool),
    #[cfg(target_os = "macos")]
    ToggleMenuBarIcon(bool),
    ToggleBlockRemoteImages(bool),
    TogglePhishingDetection(bool),
    PhishingSensitivityChanged(String),
    DateDisplayChanged(String),
    EmailBodyBgChanged(String),
    EmailZoomChanged(String),
    ToggleThreadDateGroups(bool),
    ToggleMessagePreview(bool),
    ToggleSenderLogos(bool),
    ToggleDomainExpiryAlerts(bool),
    ToggleAutoTranslate(bool),
    ToggleSearchHistory(bool),
    ToggleComposeAlwaysShowCc(bool),
    ToggleComposeRequestReadReceipt(bool),
    ToggleComposeSendCheck(bool),
    /// Underline spelling and grammar mistakes while writing, or stop.
    ToggleProofread(bool),
    /// Correct, as one types, the mistakes whose fix cannot be wrong.
    ToggleProofreadAutocorrect(bool),
    ToggleAutoCapitalize(bool),
    /// The language what one writes is checked in.
    ProofreadLanguageChanged(String),
    /// Show or hide a part of the folder column.
    ToggleSidebarSection(crate::sidebar_sections::SidebarSection, bool),
    /// Show a smart folder or a label in the folder column, or hide it.
    ToggleSidebarItem(crate::sidebar_sections::HiddenItem, bool),
    /// Show every folder as conversations, or one row per message.
    ToggleConversations(bool),
    MailCheckIntervalChanged(String),
    SyncVaultAccountChanged(String),
    ToggleSelect(SelectField),
    // About
    CheckForUpdates,
    OpenGithub,
    // Composing
    UndoDelayChanged(String),
    MarkAsReadChanged(String),
    // Notifications
    ToggleNotifications(bool),
    ToggleSmartNotifications(bool),
    ToggleAutoCopyCodes(bool),
    ToggleNotifyCategory(String),
    VipEmailChanged(String),
    AddVipSender,
    RemoveVipSender(String),
    // Blocked senders
    /// The blocked list was read from the database.
    BlockedSendersLoaded(Vec<super::BlockedSender>),
    /// The user asked to unblock one address on one account.
    UnblockSender {
        account_id: String,
        address: String,
    },
    // AI agents (local MCP server)
    /// The user flipped "Allow AI agents".
    ToggleAgentServer(bool),
    // Built-in AI assistant
    ToggleAiEnabled(bool),
    SetAiProvider(String),
    SetAiModel(String),
    SetAiServerUrl(String),
    SetAiApiKey(String),
    SaveAiConfig,
    // Large file cloud links
    SetCloudDefaultHost(service_api::CloudAttachmentHost),
    ConnectCloudStorage(service_api::CloudStorageProvider),
    DisconnectCloudStorage(String),
    SetCloudGoogleClientId(String),
    SetCloudGoogleClientSecret(String),
    /// The user asked for an access made by hand.
    CreateAgentAccess,
    /// The user clicked Remove next to an access. The first click only asks
    /// for a second one.
    DeleteAgentAccess(String),
    /// The user clicked Connect next to an AI assistant.
    ConnectAgent(crate::agent_connect::AgentApp),
    /// The user clicked Restart next to an assistant that has not loaded
    /// Courly yet. The first click only asks for a second one.
    RestartAgent(crate::agent_connect::AgentApp),
    /// Settings > Rules and its editor sheet.
    Rules(RulesMsg),
    Agents(AgentsMsg),
    Migration(MigrationMsg),
    Backup(BackupMsg),
    // Subscriptions
    /// The user asked to leave the list whose latest message has this id.
    LeaveList(String, String),
    // Translator
    /// Download the translation models of the language with this code.
    DownloadLanguage(String),
    /// Remove the translation models of the language with this code.
    RemoveLanguage(String),
    /// A download or removal of the language with this code ended.
    LanguageWorkDone(String, Result<(), String>),
    // AI
    // Editable list
    ListGripPress(String, usize), // grip pressed - start potential drag
    ListDragMove(String, Point),  // cursor moved while grip held
    ListDragEnd(String),          // grip released - end drag
    // Input/info rows
    FocusInput(String),
    CopyToClipboard(String),
    UndoInput(InputField),
    RedoInput(InputField),
    Noop,
    /// Save current preference edits (commit shadow to committed state).
    SavePreferences,
    /// Cancel preference edits (discard shadow, restore committed state).
    CancelPreferences,
    // Help tooltips
    HelpHover(String),
    HelpUnhover(String),
    // Sheet
    OpenSheet(SettingsSheetPage),
    CloseSheet,
    SheetAnimTick(iced::time::Instant),
    /// User confirmed discarding pending editor changes via the
    /// "Discard unsaved changes?" dialog. Applies whatever dismissal
    /// target was deferred (close-sheet, switch-tab, ...).
    ConfirmDiscardEditorChanges,
    /// User declined to discard, dismissing the confirm dialog.
    CancelDiscardEditorChanges,
    // Accounts tab
    LinkCourly,
    PairingReady(Option<String>),
    AddAccountFromSettings,
    AccountCardClicked(String),
    AccountGripPress(usize),
    AccountDragMove(Point),
    AccountDragEnd,
    CloseAccountEditor,
    SaveAccountEditor,
    AccountNameEditorChanged(String),
    DisplayNameEditorChanged(String),
    AccountColorEditorChanged(usize),
    CaldavUrlChanged(String),
    CaldavUsernameChanged(String),
    CaldavPasswordChanged(String),
    ReauthenticateAccount(String),
    AuthorizeMailboxMoves(String),
    AuthorizeGraph(String, crate::ui::add_account::GraphFeature),
    ResyncAccount(String),
    DeleteAccountRequested(String),
    DeleteAccountConfirmed(String),
    DeleteAccountCancelled,
    // Signatures
    SignatureStudio(Option<String>),
    SignatureEdit(String),                 // signature_id - open editor sheet
    SignatureCreate, // open editor for a new signature (no account preselected)
    SignatureDelete(String), // signature_id - request delete (shows confirm)
    SignatureDeleteConfirmed(String), // signature_id - confirmed delete
    SignatureDeleteCancelled, // cancel pending delete
    SignatureEditorAccountChanged(String), // account_id selected in the editor's account picker
    SignatureEditorNameChanged(String),
    SignatureEditorBodyChanged(String),
    SignatureEditorAction(rte::Action),
    /// Open the color, font or size menu, or close it if it is the open one.
    SignatureEditorToggleFormatMenu(crate::ui::widgets::FormatMenu),
    /// Text typed in the open formatting menu's field.
    SignatureEditorFormatQuery(String),
    /// Open the writing font row's font or size menu, or close it.
    MailFontToggleMenu(crate::ui::widgets::FormatMenu),
    /// Text typed in that menu's field.
    MailFontQuery(String),
    /// A font or size picked in that row.
    MailFontChanged(rte::FormatChange),
    /// Pick font files to install, from the bottom of a font list.
    InstallFonts,
    /// Open the system's font manager, from the bottom of a font list.
    OpenFontManager,
    SignatureEditorToggleDefault(bool),
    SignatureEditorToggleReplyDefault(bool),
    SignatureEditorSave,
    /// Pick a `.htm` / `.html` signature file to use as is.
    SignatureEditorImportHtml,
    SignatureEditorHtmlImported(Result<Option<String>, String>),
    /// HTML pasted into the signature body.
    SignatureEditorPasteHtml(String),
    /// A pasted signature, its images embedded, ready to keep as HTML.
    SignatureEditorHtmlPasted(Result<crate::signature_html::PastedSignature, String>),
    /// Pick an image file to put in the signature.
    SignatureEditorInsertImage,
    /// The picked image as an edit, `Ok(None)` when the picker was cancelled.
    SignatureEditorImagePicked(Result<Option<rte::EditAction>, String>),
    SignatureEditorPreviewResized(f32),
    SignatureEditorPreviewRendered {
        inputs: crate::ui::mail_body::RenderInputs,
        body: Option<std::sync::Arc<crate::ui::mail_body::RenderedBody>>,
    },
    SignatureEditorPreviewShowRemote,
    SignatureEditorPreviewLink(String),
    // Filter inputs (People tab + group editor)
    FilterFocused(FilterId),
    FilterCleared(FilterId),
    /// Result of a widget-tree focus query (run after each mouse press)
    /// telling us which filter input - if any - currently owns focus.
    FilterFocusUpdated(Option<FilterId>),
    // Contacts
    ContactFilterChanged(String),
    ContactOriginFilterChanged(rtsk::db::queries_extra::ContactOriginFilter),
    ContactsLoaded(Result<Vec<crate::db::ContactEntry>, String>),
    ContactClick(String),
    ContactEditorFieldChanged(ContactField, String),
    ContactEditorSave,
    ContactEditorAccountChanged(Option<String>),
    ContactEditorDestinationChanged(super::ContactDestination),
    ContactDelete(String),
    ContactConfirmDelete(String),
    ContactCancelDelete,
    ContactCreate,
    ContactSaved(Result<(), String>),
    ContactDeleted(Result<(), String>),
    /// Pick an image file as the photo of the contact being edited.
    ContactPhotoChoose,
    ContactPhotoRemove,
    /// The photo was stored, or the picker was cancelled; else why not.
    ContactPhotoChanged(Result<(), String>),
    /// The contact landed in Courly but an address book refused it; the
    /// reloaded list and the reason.
    ContactWriteIncomplete(Result<Vec<crate::db::ContactEntry>, String>, String),
    DismissContactIssue,
    /// Suggest again an address the reader took out of the suggestions.
    RestoreHiddenAddress(String),
    // Contact Import
    ImportContactsOpen,
    ImportFileSelected(String, Vec<u8>),
    ImportMappingChanged(usize, ImportContactField),
    ImportToggleHeader(bool),
    ImportToggleUpdateExisting(bool),
    ImportAccountChanged(Option<String>),
    ImportExecute,
    ImportExecuted(Result<ImportResult, String>),
    ImportBack,
    // Groups
    GroupFilterChanged(String),
    GroupsLoaded(Result<Vec<crate::db::GroupEntry>, String>),
    GroupClick(String),
    GroupCreate,
    GroupDelete(String),
    GroupConfirmDelete(String),
    GroupCancelDelete,
    GroupSaved(Result<(), String>),
    GroupDeleted(Result<(), String>),
    GroupEditorNameChanged(String),
    GroupEditorRemoveMember(String),
    GroupEditorAddMember(String),
    GroupEditorSave,
    GroupEditorFilterChanged(String),
    GroupEditorMembersFilterChanged(String),
    GroupMembersLoaded(String, Result<Vec<String>, String>),

    // ── Mail Rules > Labels editor ─────────────────────────
    /// Open the label editor sheet. Empty IDs = create new.
    OpenLabelEditor {
        account_id: String,
        label_id: String,
    },
    /// Name field in the editor changed.
    LabelEditorNameChanged(String),
    /// User picked a new color in the editor.
    /// Index into `label_colors::preset_colors::all_presets()` for the
    /// swatch the user picked.
    LabelEditorColorChanged(usize),
    /// User clicked the "+" tile in the colour grid - open a custom
    /// colour picker. Stub until the picker lands.
    LabelEditorOpenCustomColor,
    /// User reset the override (use synced/hash color again).
    LabelEditorColorReset,
    /// Save the editor (create or rename + recolor).
    LabelEditorSave,
    /// Delete the label being edited.
    LabelEditorDelete,
    /// Cancel and close the editor without saving.
    LabelEditorCancel,
    /// Confirm-delete dialog shown.
    LabelEditorConfirmDelete,
    /// Cancel the confirm-delete dialog.
    LabelEditorCancelDelete,

    // ── Settings > Labels group editor ─────────────────────
    /// Open the label-group editor sheet. None = create new.
    OpenLabelGroupEditor {
        group_id: Option<i64>,
    },
    /// Name field in the group editor changed.
    LabelGroupEditorNameChanged(String),
    /// User picked a new colour in the group editor. Index into
    /// `label_colors::preset_colors::all_presets()`.
    LabelGroupEditorColorChanged(usize),
    /// User clicked the "+" tile in the colour grid - open a custom
    /// colour picker. Stub until the picker lands.
    LabelGroupEditorOpenCustomColor,
    /// Add a raw `(account_id, label_id)` tag as a member of the group
    /// being edited.
    LabelGroupEditorAddMember(String, String),
    /// Remove a raw `(account_id, label_id)` tag from the group being
    /// edited.
    LabelGroupEditorRemoveMember(String, String),
    /// Async load result: existing members of the label group currently
    /// being edited.
    LabelGroupMembersLoaded(i64, Result<Vec<(String, String)>, String>),
    /// Save the group editor (create or update + members).
    LabelGroupEditorSave,
    /// Delete the group being edited.
    LabelGroupEditorDelete,
    /// Cancel and close the editor without saving.
    LabelGroupEditorCancel,
    /// Confirm-delete dialog shown.
    LabelGroupEditorConfirmDelete,
    /// Cancel the confirm-delete dialog.
    LabelGroupEditorCancelDelete,
}

/// Events the settings component emits upward to the App.
#[derive(Debug, Clone)]
#[allow(dead_code)] // ReorderSignatures is reserved for the upcoming drag-and-drop save path
pub enum SettingsEvent {
    /// Settings panel closed. If preferences were dirty, they have been
    /// committed (auto-save on close). The App should apply them.
    Closed,
    /// Preferences were explicitly saved via SavePreferences.
    PreferencesCommitted,
    /// Preferences were explicitly cancelled - committed state restored.
    PreferencesDiscarded,
    DateDisplayChanged(DateDisplay),
    /// The reading zoom changed; re-render open HTML bodies.
    EmailZoomChanged(f32),
    LinkCourly,
    OpenAddAccountWizard,
    /// Request the App to suggest this address again while typing.
    RestoreHiddenAddress(String),
    /// The user asked for an update check from Settings > About.
    CheckForUpdates,
    OpenGithub,
    /// Request the App to make this the font or size mail is written in,
    /// and keep it.
    MailFontChanged(rte::FormatChange),
    /// Request the App to let the user pick font files to install.
    InstallFonts,
    /// Request the App to open the system's font manager.
    OpenFontManager,
    /// Request the App to save a signature (insert or update) via core CRUD.
    SaveSignature(SignatureSaveRequest),
    SignatureDefault {
        id: String,
        reply: bool,
        enabled: bool,
    },
    TrySignature {
        account: String,
        body: String,
    },
    /// Request the App to embed the images of a signature pasted as HTML,
    /// which it answers with `SignatureEditorHtmlPasted`.
    ImportPastedSignature(String),
    /// Request the App to delete a signature by ID.
    DeleteSignature(String),
    /// Request the App to unblock an address on an account via the Service.
    UnblockSender {
        account_id: String,
        address: String,
    },
    /// Request the App to switch the local MCP server on or off.
    SetAgentServerEnabled(bool),
    /// Request the App to persist built-in AI assistant settings via Service.
    SaveAiConfig(service_api::AiConfigUpdateParams),
    /// Request the App to save the default cloud host for large attachments.
    SetCloudStorageDefault(service_api::CloudAttachmentHost),
    /// Request the App to start a storage-only OAuth sign-in for OneDrive or Google Drive.
    ConnectCloudStorage {
        provider: service_api::CloudStorageProvider,
        google_client_id: String,
        google_client_secret: String,
    },
    /// Request the App to disconnect a standalone storage-only Drive/OneDrive account.
    DisconnectCloudStorage(String),
    /// Request the App to create an access made by hand.
    CreateAgentAccess,
    /// Request the App to remove an access.
    DeleteAgentAccess(String),
    /// Request the App to write Courly into an AI assistant's configuration.
    ConnectAgent(crate::agent_connect::AgentApp),
    /// Request the App to quit and reopen an AI assistant so it loads Courly.
    RestartAgent(crate::agent_connect::AgentApp),
    /// A `rules.call` for the Service; its answer comes back through
    /// `Settings::apply_rules_ack`.
    RulesCall(service_api::RulesParams),
    AgentCall(service_api::AgentParams),
    /// Request the App to leave a mailing list the way its latest message
    /// offers.
    LeaveList {
        message_id: String,
        account_id: String,
        method: crate::unsubscribe::UnsubscribeMethod,
    },
    /// Request the App to reorder signatures by ID list.
    ReorderSignatures(Vec<String>),
    /// Request the App to save a contact.
    SaveContact(crate::db::ContactEntry),
    /// Request the App to delete a contact by ID.
    DeleteContact(String),
    /// Request the App to save a group.
    SaveGroup(crate::db::GroupEntry, Vec<String>),
    /// Request the App to delete a group by ID.
    DeleteGroup(String),
    /// Request the App to delete an account.
    DeleteAccount(String),
    /// Request the App to save account editor changes.
    SaveAccountChanges {
        account_id: String,
        params: rtsk::db::queries_extra::UpdateAccountParams,
    },
    /// Request the App to load contacts (with filter).
    LoadContacts(String),
    /// Request the App to load groups (with filter).
    LoadGroups(String),
    /// Request the App to load group members by group ID.
    LoadGroupMembers(String),
    /// Load `(account_id, label_id)` members for a `label_groups` row.
    LoadLabelGroupMembers(i64),
    /// Request the App to execute a contact import.
    ExecuteContactImport {
        prepared: import::PreparedImport,
        account_id: Option<String>,
        update_existing: bool,
    },
    /// Request the App to persist reordered account sort orders.
    ReorderAccounts(Vec<(String, i64)>),
    /// Persist a new ordering for label groups. Pairs are
    /// `(label_groups.id, sort_order)`.
    ReorderLabelGroups(Vec<(i64, i64)>),
    /// The parts shown in the folder column changed: apply and persist.
    SidebarSectionsChanged(crate::sidebar_sections::HiddenSections),
    /// Where the list shows conversations changed: store it and list again.
    MessageGroupingChanged(crate::message_grouping::MessageGrouping),
    /// Create (`label_id: None`, one write per account) or update one
    /// provider label. `color` is `(bg, fg)`; `None` keeps the provider's.
    SaveLabel {
        account_ids: Vec<String>,
        label_id: Option<String>,
        name: String,
        color: Option<(String, String)>,
    },
    /// Delete one provider label.
    DeleteLabel {
        account_id: String,
        label_id: String,
    },
    /// Create (`group_id: None`) or change one user-visible label.
    /// `members: None` leaves the membership of an existing one as it is.
    SaveLabelGroup {
        group_id: Option<i64>,
        name: String,
        color: (String, String),
        members: Option<Vec<(String, String)>>,
        /// Accounts a new label is created on.
        account_ids: Vec<String>,
    },
    /// Delete one user-visible label and the provider labels behind it.
    DeleteLabelGroup(i64),
    /// Request the App to open the re-auth wizard for an account.
    ReauthenticateAccount(String),
    AuthorizeMailboxMoves(String),
    AuthorizeGraph(String, crate::ui::add_account::GraphFeature),
    /// Request the App to walk every folder of an account again.
    ResyncAccount(String),
    /// Read every mailbox migration's state from the Service.
    LoadMigrations,
    /// Start, file, pause, resume or discard a mailbox migration.
    MigrationCall(MigrationCall),
    /// Change the recurring backup's settings, run it now or copy its
    /// password.
    BackupCall(BackupCall),
}

/// Settings pages that slide in from the right, covering the settings content.
/// One level deep - no stacking.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SettingsSheetPage {
    AccountEditor,
    /// Rule editor; its draft is `Settings::rule_editor`.
    EditRule,
    EditSignature {
        /// None for new signature, Some for editing existing.
        signature_id: Option<String>,
        /// None until the user picks an account in the editor (for new sigs).
        account_id: Option<String>,
    },
    EditContact {
        /// None for new contact, Some for editing existing.
        contact_id: Option<String>,
    },
    EditGroup {
        /// None for new group, Some for editing existing.
        group_id: Option<String>,
    },
    ImportContacts,
    /// Per-account label editor.
    /// Empty `account_id`+`label_id` = creating a new label.
    EditLabel {
        account_id: String,
        label_id: String,
    },
    /// User-visible label group editor.
    /// None = creating a new group.
    EditLabelGroup {
        group_id: Option<i64>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectField {
    Theme,
    ReadingPane,
    Density,
    FontSize,
    UndoDelay,
    MarkAsRead,
    SignatureAccount,
    SignatureMailbox,
    NewDefault,
    ReplyDefault,
    ContactAccount,
    DateDisplay,
    EmailBodyBg,
    EmailZoom,
    MailCheckInterval,
    SyncVaultAccount,
    ProofreadLanguage,
}
