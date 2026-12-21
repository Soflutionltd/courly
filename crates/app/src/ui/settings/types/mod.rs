pub mod accounts;
pub mod agents;
pub mod backup;
pub mod contacts;
pub mod import_wizard;
pub mod messages;
pub mod migration;
pub mod preferences;
pub mod rules;
pub mod signatures;

pub use accounts::*;
pub use agents::*;
pub use backup::*;
pub use contacts::*;
pub use import_wizard::*;
pub use messages::*;
pub use migration::*;
pub use preferences::*;
pub use rules::*;
pub use signatures::*;

use iced::animation::{self, Easing};
use iced::time::Duration;
use rust_i18n::t;

use crate::db::DateDisplay;
use crate::pop_out::RenderingMode;
use crate::ui::layout::Density;
use crate::ui::undoable::UndoableText;

/// What is under way for a translation language.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LanguageWork {
    Downloading,
    Removing,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Profiles,
    Vacation,
    Junk,
    Calendar,
    Events,
    Work,
    Day,
    Storage,
    System,
    Search,
    Spelling,
    Privacy,

    Extensions,
    Accounts,
    Appearance,
    Notifications,
    Ai,
    Assistants,
    AssistantLog,
    Translator,
    Shortcuts,
    Layout,
    Reading,
    Composing,
    Signatures,
    Labels,
    Rules,
    Sync,
    People,
    Migration,
    About,
}

impl Tab {
    /// Sidebar sections in display order, each with its header label key.
    pub(super) const GROUPS: &[(&'static str, &'static [Tab])] = &[
        (
            "settings.prefs.quick",
            &[
                Tab::Accounts,
                Tab::Profiles,
                Tab::Appearance,
                Tab::Notifications,
                Tab::Ai,
            ],
        ),
        (
            "settings.tabs.mail",
            &[
                Tab::Reading,
                Tab::Layout,
                Tab::Vacation,
                Tab::Composing,
                Tab::Signatures,
                Tab::Junk,
                Tab::Rules,
            ],
        ),
        (
            "settings.prefs.calendar",
            &[Tab::Calendar, Tab::Events, Tab::Work, Tab::Day],
        ),
        (
            "settings.prefs.tools",
            &[
                Tab::Extensions,
                Tab::Assistants,
                Tab::Translator,
                Tab::People,
            ],
        ),
        (
            "settings.tabs.general",
            &[
                Tab::Labels,
                Tab::Storage,
                Tab::System,
                Tab::Shortcuts,
                Tab::Search,
                Tab::Sync,
                Tab::Spelling,
                Tab::Migration,
                Tab::About,
                Tab::Privacy,
            ],
        ),
    ];

    pub(super) fn label(self) -> &'static str {
        super::row_widgets::tr(match self {
            Tab::Profiles => t!("settings.prefs.Profiles"),
            Tab::Vacation => t!("settings.prefs.Vacation"),
            Tab::Junk => t!("settings.prefs.Junk"),
            Tab::Calendar => t!("settings.prefs.Calendar"),
            Tab::Events => t!("settings.prefs.Events"),
            Tab::Work => t!("settings.prefs.Work"),
            Tab::Day => t!("settings.prefs.Day"),
            Tab::Storage => t!("settings.prefs.Storage"),
            Tab::System => t!("settings.prefs.System"),
            Tab::Search => t!("settings.prefs.Search"),
            Tab::Spelling => t!("settings.prefs.Spelling"),
            Tab::Privacy => t!("settings.prefs.Privacy"),
            Tab::Accounts => t!("settings.tabs.accounts"),
            Tab::Appearance => t!("settings.tabs.appearance"),
            Tab::Notifications => t!("settings.prefs.sounds"),
            Tab::Ai => t!("settings.tabs.ai"),
            Tab::Extensions => t!("ext.title"),
            Tab::Assistants => t!("settings.tabs.assistants"),
            Tab::AssistantLog => t!("settings.assistants.log"),
            Tab::Translator => t!("settings.tabs.translator"),
            Tab::Shortcuts => t!("settings.tabs.shortcuts"),
            Tab::Layout => t!("settings.prefs.list"),
            Tab::Reading => t!("settings.tabs.reading"),
            Tab::Composing => t!("settings.tabs.composing"),
            Tab::Signatures => t!("settings.tabs.signatures"),
            Tab::Labels => t!("settings.prefs.categories"),
            Tab::Rules => t!("settings.tabs.rules"),
            Tab::Sync => t!("settings.tabs.sync"),
            Tab::People => t!("settings.tabs.people"),
            Tab::Migration => t!("settings.tabs.migration"),
            Tab::About => t!("settings.tabs.about"),
        })
    }

    pub(super) fn icon(self) -> iced::widget::Text<'static> {
        use crate::icon;
        match self {
            Tab::Profiles => icon::users(),
            Tab::Vacation => icon::mail_check(),
            Tab::Junk => icon::shield(),
            Tab::Calendar => icon::calendar(),
            Tab::Events => icon::calendar_plus(),
            Tab::Work => icon::clock(),
            Tab::Day => icon::sun(),
            Tab::Storage => icon::archive(),
            Tab::System => icon::settings(),
            Tab::Search => icon::search(),
            Tab::Spelling => icon::pencil(),
            Tab::Privacy => icon::shield(),
            Tab::Accounts => icon::users(),
            Tab::Appearance => icon::palette(),
            Tab::Notifications => icon::bell(),
            Tab::Ai => icon::sparkles(),
            Tab::Extensions => icon::layout_template(),
            Tab::Assistants => icon::shield(),
            Tab::AssistantLog => icon::list(),
            Tab::Translator => icon::globe(),
            Tab::Shortcuts => icon::zap(),
            Tab::Layout => icon::layout_template(),
            Tab::Reading => icon::eye(),
            Tab::Composing => icon::pencil(),
            Tab::Signatures => icon::edit(),
            Tab::Labels => icon::tag(),
            Tab::Rules => icon::filter(),
            Tab::Sync => icon::refresh(),
            Tab::People => icon::user(),
            Tab::Migration => icon::refresh(),
            Tab::About => icon::info(),
        }
    }
}

/// Identifies a filter input so Escape / X-button handlers know which
/// filter to clear and which one currently owns focus.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilterId {
    Contacts,
    Groups,
    GroupAddMembers,
    GroupMembers,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputField {
    VipEmail,
    SignatureName,
    // Account editor
    AccountName,
    AccountDisplayName,
    CaldavUrl,
    CaldavUsername,
    CaldavPassword,
    // Group editor
    GroupName,
    // Label editor
    LabelName,
    LabelColorBg,
    LabelColorFg,
    // Contact editor
    ContactDisplayName,
    ContactEmail,
    ContactEmail2,
    ContactPhone,
    ContactCompany,
    ContactNotes,
    // Built-in AI assistant
    AiModel,
    AiServerUrl,
    AiApiKey,
}

/// State for an active drag operation.
#[derive(Debug, Clone)]
pub struct DragState {
    pub list_id: String,
    pub dragging_index: usize,
    /// Y coordinate when the grip was pressed (list-relative, set on first move).
    pub start_y: f32,
    /// Whether the mouse has moved far enough to count as a real drag.
    pub is_dragging: bool,
}

/// Minimum Y movement before a grip press becomes a drag.
pub(super) const DRAG_START_THRESHOLD: f32 = 4.0;

/// State for the per-account label editor sheet.
///
/// Edits target one specific `(account_id, label_id)` pair. Create mode
/// leaves both blank and writes the new label to every account on save
/// (cross-account fan-out happens at the action layer, not here).
#[derive(Debug, Clone)]
pub struct LabelEditorState {
    /// Account whose label is being edited. Empty in create mode.
    pub account_id: String,
    /// Label being edited. Empty in create mode.
    pub label_id: String,
    /// User-editable display name.
    pub name: String,
    /// User-selected background color hex (or the resolved current).
    pub color_bg: String,
    /// User-selected foreground color hex (or the resolved current).
    pub color_fg: String,
    /// True if `color_bg`/`color_fg` came from an existing user color.
    pub has_override: bool,
    /// Index into `label_colors::preset_colors::all_presets()` for the
    /// currently selected swatch. None if no preset matches.
    pub color_index: Option<usize>,
    /// `labels.is_undeletable = 1`. When true, hide the Delete button
    /// in the editor sheet - name and colour stay editable. Today this
    /// covers Graph importance synth tags.
    pub is_undeletable: bool,
    /// Show the destructive delete confirmation modal.
    pub show_delete_confirmation: bool,
    /// True once the user has edited any field.
    pub dirty: bool,
    /// A save or delete is in flight; the buttons are disabled.
    pub pending: bool,
    /// Error from the last save or delete, shown under the buttons.
    pub error: Option<String>,
}

impl LabelEditorState {
    pub fn new_create() -> Self {
        let presets = label_colors::preset_colors::all_presets();
        let (color_bg, color_fg) = presets
            .first()
            .map(|(_, bg, fg)| ((*bg).to_owned(), (*fg).to_owned()))
            .unwrap_or_else(|| ("#999999".to_owned(), "#ffffff".to_owned()));
        Self {
            account_id: String::new(),
            label_id: String::new(),
            name: String::new(),
            color_bg,
            color_fg,
            has_override: false,
            color_index: Some(0),
            is_undeletable: false,
            show_delete_confirmation: false,
            dirty: false,
            pending: false,
            error: None,
        }
    }

    /// Outlook categories cannot be renamed through Microsoft Graph.
    pub fn name_is_locked(&self) -> bool {
        self.label_id.starts_with("cat:")
    }

    pub fn from_row(row: &rtsk::db::queries_extra::navigation::AccountLabelRow) -> Self {
        let presets = label_colors::preset_colors::all_presets();
        let color_index = label_colors::preset_colors::nearest_exchange_preset(&row.color_bg)
            .and_then(|name| presets.iter().position(|(n, _, _)| *n == name));
        Self {
            account_id: row.account_id.clone(),
            label_id: row.label_id.clone(),
            name: row.name.clone(),
            color_bg: row.color_bg.clone(),
            color_fg: row.color_fg.clone(),
            has_override: row.has_color_override,
            color_index,
            is_undeletable: row.is_undeletable,
            show_delete_confirmation: false,
            dirty: false,
            pending: false,
            error: None,
        }
    }
}

/// State for the label-group editor sheet.
///
/// Edits target one `label_groups` row. Create mode leaves `group_id` as
/// None and the row is inserted on save. Member edits stage adds/removes
/// locally and commit atomically with the save.
#[derive(Debug, Clone)]
pub struct LabelGroupEditorState {
    /// Group being edited. None in create mode.
    pub group_id: Option<i64>,
    /// User-editable display name.
    pub name: String,
    /// User-selected background colour hex.
    pub color_bg: String,
    /// User-selected foreground colour hex.
    pub color_fg: String,
    /// Index into `label_colors::preset_colors::all_presets()` for the
    /// currently selected swatch. None if no preset matches (e.g. legacy
    /// hex). Drives the colour grid's selected ring.
    pub color_index: Option<usize>,
    /// Staged member set: `(account_id, label_id)` pairs the group will
    /// contain on save. Loaded from `label_group_members` on open;
    /// mutated by the picker.
    pub members: Vec<(String, String)>,
    /// Whether `members` holds what is stored: true from the start for a
    /// new group, and once the stored list has arrived for an existing one.
    /// A save before that leaves the membership alone.
    pub members_loaded: bool,
    /// Show the destructive delete confirmation modal.
    pub show_delete_confirmation: bool,
    /// True once the user has edited any field.
    pub dirty: bool,
    /// A save or delete is on its way to the Service.
    pub pending: bool,
    /// What the Service answered when the last write failed.
    pub error: Option<String>,
}

impl LabelGroupEditorState {
    pub fn new_create() -> Self {
        // Default to the first preset so the colour grid has a sensible
        // selection from the start. Matches the account-editor pattern.
        let presets = label_colors::preset_colors::all_presets();
        let (color_bg, color_fg) = presets
            .first()
            .map(|(_, bg, fg)| ((*bg).to_owned(), (*fg).to_owned()))
            .unwrap_or_else(|| ("#999999".to_owned(), "#ffffff".to_owned()));
        Self {
            group_id: None,
            name: String::new(),
            color_bg,
            color_fg,
            color_index: Some(0),
            members: Vec::new(),
            members_loaded: true,
            show_delete_confirmation: false,
            dirty: false,
            pending: false,
            error: None,
        }
    }

    pub fn from_row(row: &rtsk::db::queries_extra::navigation::SettingsLabelGroupRow) -> Self {
        // Snap the stored hex to the nearest preset so the grid has a
        // selected swatch even for legacy / arbitrary hex values.
        let presets = label_colors::preset_colors::all_presets();
        let color_index = label_colors::preset_colors::nearest_exchange_preset(&row.color_bg)
            .and_then(|name| presets.iter().position(|(n, _, _)| *n == name));
        Self {
            group_id: Some(row.id),
            name: row.name.clone(),
            color_bg: row.color_bg.clone(),
            color_fg: row.color_fg.clone(),
            color_index,
            members: Vec::new(),
            members_loaded: false,
            show_delete_confirmation: false,
            dirty: false,
            pending: false,
            error: None,
        }
    }
}

/// One blocked address as Settings lists it. The block holds on every
/// account; `account_id` is one of them, for the unblock request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockedSender {
    pub account_id: String,
    pub address: String,
}

/// One mailing list as Settings lists it: who sends it, how much it sent
/// lately, and where leaving it stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Subscription {
    pub account_id: String,
    pub account_email: String,
    pub address: String,
    pub name: Option<String>,
    /// Messages received from it over the period the list covers.
    pub count: i64,
    pub read_count: i64,
    /// The sender's latest message: leaving the list acts on it.
    pub message_id: String,
    pub(crate) method: crate::unsubscribe::UnsubscribeMethod,
    pub status: crate::unsubscribe::UnsubscribeStatus,
}

pub struct Settings {
    pub extension_save_failed: bool,
    pub marketplace: crate::extension_store::Market,
    pub extensions: crate::ui::side_panel::extensions::Registry,
    pub active_tab: Tab,
    pub settings_filter: String,
    pub preferred_scope: crate::ui::search_scope::SearchScopeChoice,
    pub signature_page: SignaturePage,
    #[cfg(target_os = "macos")]
    pub(crate) default_mail: crate::default_mail::Status,
    pub open_select: Option<SelectField>,
    // General - preferences shadow pattern
    /// The committed (persisted) preferences. Updated only on explicit save.
    pub committed_preferences: PreferencesState,
    /// The editing shadow. `Some` when settings panel is open. All preference
    /// edits go here. Save commits it to `committed_preferences`, cancel
    /// discards it and restores the committed values.
    pub editing_preferences: Option<PreferencesState>,
    /// Preferences as last written to the database. `None` until the boot
    /// snapshot is applied.
    pub persisted_preferences: Option<PreferencesState>,
    pub scale: f32,
    pub scale_preview: Option<f32>,
    pub theme: String,
    pub density: String,
    pub font_size: String,
    pub reading_pane_position: String,
    pub selected_theme: Option<usize>,
    pub sync_status_bar: bool,
    pub auto_update: bool,
    pub keep_running: bool,
    #[cfg(target_os = "macos")]
    pub show_menu_bar_icon: bool,
    /// Outcome of the last "Check for updates" press, shown in its row.
    pub update_check_note: Option<String>,
    pub block_remote_images: bool,
    pub phishing_detection: bool,
    pub phishing_sensitivity: String,
    /// Addresses whose mail goes to Spam, loaded from the database.
    pub blocked_senders: Vec<BlockedSender>,
    /// The local MCP server as the Service last reported it; `None` until
    /// the Service answered.
    pub agent_server: Option<service_api::McpStatusAck>,
    /// Built-in AI assistant (thread summary, suggested replies, compose rewrite).
    /// Off by default (strict opt-in).
    pub ai_enabled: bool,
    pub ai_provider: String,
    pub ai_model: String,
    pub ai_server_url: String,
    pub ai_api_key_input: String,
    pub ai_has_api_key: bool,
    pub ai_saving: bool,
    pub ai_status_note: Option<String>,
    /// Standalone storage-only cloud connections and default host for large files.
    pub cloud_default_host: service_api::CloudAttachmentHost,
    pub cloud_storage_accounts: Vec<service_api::CloudStorageAccountSummary>,
    pub cloud_storage_has_google_client: bool,
    pub cloud_storage_show_google_client_fields: bool,
    pub cloud_storage_google_client_id: String,
    pub cloud_storage_google_client_secret: String,
    pub cloud_storage_busy: bool,
    pub cloud_storage_status_note: Option<String>,
    /// Each AI assistant and whether Courly is in its configuration, read
    /// from disk when the AI tab's state is loaded.
    pub agent_links: Vec<(
        crate::agent_connect::AgentApp,
        crate::agent_connect::AgentLink,
        // Courly's skills are in the assistant's skill folder, up to date.
        bool,
    )>,
    /// The assistant whose configuration is being written, or which is
    /// being restarted, right now.
    pub connecting_agent: Option<crate::agent_connect::AgentApp>,
    /// The assistant whose Restart was clicked once: the next click on it
    /// restarts it, since that stops its conversations in progress.
    pub restart_armed: Option<crate::agent_connect::AgentApp>,
    /// The access whose Remove was clicked once: the next click removes it.
    pub delete_access_armed: Option<String>,
    /// Bridge clients are being given their own accesses.
    pub migrating_accesses: bool,
    /// Mailing lists of the last months, busiest first.
    pub subscriptions: Vec<Subscription>,
    /// Translation languages being downloaded or removed, by code.
    pub language_work: std::collections::HashMap<String, LanguageWork>,
    /// Why the last download or removal of a language failed.
    pub language_error: Option<String>,
    pub date_display: DateDisplay,
    pub default_rendering_mode: RenderingMode,
    pub email_body_background: EmailBodyBackground,
    pub email_zoom: String,
    pub thread_date_groups: bool,
    pub show_message_preview: bool,
    /// Show the brand logo of known senders.
    pub sender_logos: bool,
    /// Warn when the domain name of an account is about to expire.
    pub domain_expiry_alerts: bool,
    pub auto_translate: bool,
    /// Keep the searches one ran and offer them in the empty search field.
    pub search_history: bool,
    pub mail_check_interval: String,
    pub sync_vault_account_id: String,
    // Composing
    pub compose_always_show_cc: bool,
    pub compose_request_read_receipt: bool,
    pub compose_send_check: bool,
    /// Underline spelling and grammar mistakes while writing.
    pub proofread_enabled: bool,
    /// Correct, as one types, the mistakes whose fix cannot be wrong.
    pub proofread_autocorrect: bool,
    /// Sentences typed start with a capital letter.
    pub auto_capitalize: bool,
    /// The language what one writes is checked in, one of
    /// `PROOFREAD_LANGUAGES`.
    pub proofread_language: String,
    /// Words added to the dictionary from the compose menu, in lower case.
    /// Saved by the App as they are added.
    pub proofread_dictionary: std::collections::HashSet<String>,
    /// Mail lists show the oldest mail first. Toggled from the list header
    /// and saved by the App as it changes.
    pub list_oldest_first: bool,
    /// The open menu of the writing font row. The font and size it shows
    /// are the app-wide mail defaults, saved by the App as they change.
    pub mail_font_bar: crate::ui::widgets::FormatBarState,
    /// Parts of the folder column taken out of it. Applied as it changes.
    pub sidebar_hidden: crate::sidebar_sections::HiddenSections,
    /// The smart folders and labels of the folder column, with their names,
    /// copied by the App whenever the column's folders are read: each can
    /// be hidden or shown here.
    pub sidebar_items: Vec<(crate::sidebar_sections::HiddenItem, String)>,
    /// Where the list shows conversations, and where one row per message.
    /// Applied as it changes.
    pub message_grouping: crate::message_grouping::MessageGrouping,
    pub undo_delay: String,
    pub mark_as_read: String,
    // Notifications
    pub notifications_enabled: bool,
    pub smart_notifications: bool,
    pub auto_copy_codes: bool,
    pub notify_categories: Vec<String>,
    pub vip_email_input: UndoableText,
    pub vip_senders: Vec<String>,
    // Filter focus tracking
    pub focused_filter: Option<FilterId>,
    // Sheet
    pub active_sheet: Option<SettingsSheetPage>,
    pub sheet_anim: animation::Animation<bool>,
    // Help tooltips
    pub hovered_help: Option<String>,
    // Editable lists
    pub drag_state: Option<DragState>,
    // Mail Rules > Labels (raw per-account provider labels).
    // Loaded from `query_labels_by_account` on boot and after any label mutation.
    pub labels_by_account: Vec<rtsk::db::queries_extra::navigation::AccountLabelsGroup>,
    /// Label editor sheet state (Mail Rules > Labels).
    pub editing_label: Option<LabelEditorState>,
    /// User-visible label groups, top section of Settings > Labels.
    /// Loaded from `query_label_groups_for_settings`.
    pub label_groups: Vec<rtsk::db::queries_extra::navigation::SettingsLabelGroupRow>,
    /// Label group editor sheet state (Settings > Labels top section).
    pub editing_label_group: Option<LabelGroupEditorState>,
    /// Mail rules, as the Service last listed them.
    pub rules: RulesState,
    /// Rule editor sheet state (Settings > Rules).
    pub rule_editor: Option<RuleEditorState>,
    /// What AI assistants may do, as the Service last answered.
    pub agents: AgentsState,
    /// Mailbox migrations (Settings > Migration).
    pub migration: MigrationState,
    pub backup: BackupState,
    // Accounts tab
    pub managed_accounts: Vec<ManagedAccount>,
    pub account_drag: Option<AccountDragState>,
    pub editing_account: Option<AccountEditor>,
    // Signatures
    pub signatures: Vec<SignatureEntry>,
    pub signature_editor: Option<SignatureEditorState>,
    /// Signature ID pending delete confirmation.
    pub confirm_delete_signature: Option<String>,
    // Contacts management
    pub contact_filter: String,
    pub contact_origin_filter: rtsk::db::queries_extra::ContactOriginFilter,
    pub contacts: Vec<crate::db::ContactEntry>,
    pub contact_editor: Option<ContactEditorState>,
    /// Why the last contact write did not reach every address book.
    pub contact_issue: Option<String>,
    /// Addresses no longer suggested while typing, as the App holds them.
    pub hidden_addresses: Vec<String>,
    /// Pending contact delete ID awaiting confirmation.
    pub confirm_delete_contact: Option<String>,
    // Groups management
    pub group_filter: String,
    pub groups: Vec<crate::db::GroupEntry>,
    pub group_editor: Option<GroupEditorState>,
    /// Pending group delete ID awaiting confirmation.
    pub confirm_delete_group: Option<String>,
    // Contact import wizard
    pub import_wizard: Option<ImportWizardState>,
    /// Deferred dismissal target awaiting "Discard unsaved changes?" confirmation.
    /// `Some` while the confirm dialog is visible; `None` otherwise.
    pub pending_discard: Option<PendingDiscard>,
}

/// What dismissal action the user requested while an editor was dirty.
/// Applied verbatim once the user confirms via the discard-changes dialog.
#[derive(Debug, Clone, Copy)]
pub enum PendingDiscard {
    /// Close the slide-in sheet entirely (Back button, Escape, etc.).
    CloseSheet,
    /// Switch to a different settings tab.
    SwitchTab(Tab),
}

impl Settings {
    pub fn with_scale(scale: f32) -> Self {
        let mut s = Self {
            scale,
            ..Self::default()
        };
        s.committed_preferences.scale = scale;
        s
    }

    /// Apply persisted preferences from the DB bootstrap snapshots, called
    /// once at app startup. Mirrors the writes performed by the commit
    /// handler so a launch round-trip preserves what the user saved.
    /// Only fields tracked by `Settings` are pulled in; other snapshot
    /// fields are owned by other components.
    ///
    /// String values are matched case-insensitively against their canonical
    /// option lists - early DBs were seeded with lowercase values that
    /// don't match the dropdowns, and reading those literally would leave
    /// the dropdown displaying an unselectable string. Unknown values are
    /// dropped, leaving the existing `Settings::default()` value in place.
    pub fn apply_bootstrap(
        &mut self,
        ui: &rtsk::db::queries::UiBootstrapSnapshot,
        settings: &rtsk::db::queries::SettingsBootstrapSnapshot,
    ) {
        if let Some(canonical) = ui.theme.as_deref().and_then(canonical_theme) {
            self.theme = canonical.into();
        }
        self.selected_theme = ui.color_theme.as_deref().and_then(|name| {
            crate::ui::theme::THEMES
                .iter()
                .position(|entry| entry.name == name)
        });
        if let Some(canonical) = ui.font_size.as_deref().and_then(canonical_font_size) {
            self.font_size = canonical.into();
        }
        if let Some(density) = ui.email_density.as_deref() {
            self.density = Density::from_setting(density).setting().into();
        }
        if let Some(canonical) = ui
            .reading_pane_position
            .as_deref()
            .and_then(canonical_reading_pane)
        {
            self.reading_pane_position = canonical.into();
        }
        self.sync_status_bar = ui.show_sync_status;
        self.auto_update = ui.auto_update;
        self.keep_running = ui.keep_running;
        self.block_remote_images = settings.block_remote_images;
        crate::ui::mail_body::set_remote_content_allowed(!self.block_remote_images);
        self.phishing_detection = settings.phishing_detection_enabled;
        if let Some(canonical) = settings
            .phishing_sensitivity
            .as_deref()
            .and_then(canonical_phishing_sensitivity)
        {
            self.phishing_sensitivity = canonical.into();
        }
        if let Some(zoom) = ui.email_zoom.as_deref()
            && email_zoom_factor(zoom).is_some()
        {
            self.email_zoom = zoom.into();
        }
        self.thread_date_groups = ui.thread_date_groups;
        self.show_message_preview = ui.show_message_preview;
        self.sender_logos = ui.sender_logos;
        crate::sender_logos::set_enabled(self.sender_logos);
        self.domain_expiry_alerts = ui.domain_expiry_alerts;
        self.auto_translate = ui.auto_translate;
        self.search_history = ui.search_history_enabled;
        self.compose_always_show_cc = ui.compose_always_show_cc;
        self.compose_request_read_receipt = ui.compose_request_read_receipt;
        self.compose_send_check = ui.compose_send_check;
        self.proofread_enabled = ui.proofread_enabled;
        self.proofread_autocorrect = ui.proofread_autocorrect;
        self.auto_capitalize = ui
            .auto_capitalize
            .unwrap_or_else(crate::sentence_capitals::system_default);
        rte::capitalize::set_enabled(self.auto_capitalize);
        if let Some(language) = ui
            .proofread_language
            .as_deref()
            .filter(|language| PROOFREAD_LANGUAGES.contains(language))
        {
            self.proofread_language = language.into();
        }
        self.list_oldest_first = ui.list_oldest_first;
        self.proofread_dictionary = ui
            .proofread_dictionary
            .as_deref()
            .unwrap_or_default()
            .lines()
            .map(str::trim)
            .filter(|word| !word.is_empty())
            .map(str::to_lowercase)
            .collect();
        self.sidebar_hidden =
            crate::sidebar_sections::HiddenSections::parse(ui.sidebar_hidden.as_deref());
        self.message_grouping =
            crate::message_grouping::MessageGrouping::parse(ui.message_grouping.as_deref());
        if let Some(seconds) = settings.undo_send_delay_seconds.as_deref()
            && UNDO_SEND_DELAYS.contains(&seconds)
        {
            self.undo_delay = seconds.into();
        }
        if let Some(canonical) = ui
            .mark_as_read_behavior
            .as_deref()
            .and_then(|value| canonical_match(value, MARK_AS_READ_OPTIONS))
        {
            self.mark_as_read = canonical.into();
        }
        if let Some(seconds) = ui.mail_check_interval.as_deref()
            && MAIL_CHECK_INTERVALS.contains(&seconds)
        {
            self.mail_check_interval = seconds.into();
        }
        if let Some(vault) = ui.sync_vault_account_id.as_deref() {
            self.sync_vault_account_id = vault.into();
        }
        if let Some(label) = ui.email_body_background.as_deref() {
            self.email_body_background = EmailBodyBackground::from_label(label);
        }
        if let Some(display) = ui
            .date_display
            .as_deref()
            .and_then(date_display_from_setting)
        {
            self.date_display = display;
        }
        self.notifications_enabled = settings.notifications_enabled;
        self.smart_notifications = settings.smart_notifications;
        self.auto_copy_codes = settings.auto_copy_codes;
        if let Some(categories) = settings.notify_categories.as_deref() {
            self.notify_categories = notify_categories_from_setting(categories);
        }
        if let Some(senders) = settings.notification_vip_senders.as_deref() {
            self.vip_senders = vip_senders_from_setting(senders);
        }
        crate::ui::theme::set_email_body_background(self.email_body_background);
        if let Some(zoom) = email_zoom_factor(&self.email_zoom) {
            crate::ui::mail_body::set_reading_zoom(zoom);
        }
        self.committed_preferences = self.snapshot_preferences();
    }

    /// Snapshot current preferences into the editing shadow.
    /// Called when the settings panel opens.
    pub fn begin_editing(&mut self) {
        self.editing_preferences = Some(self.snapshot_preferences());
    }

    /// Commit the editing shadow to committed state and apply to live fields.
    /// Called on explicit save or when closing with intent to keep changes.
    pub fn commit_preferences(&mut self) {
        if let Some(prefs) = self.editing_preferences.take() {
            // This per-Mac choice alone must not trigger a service settings write.
            #[cfg(target_os = "macos")]
            if let Some(stored) = &mut self.persisted_preferences {
                stored.show_menu_bar_icon = prefs.show_menu_bar_icon;
            }
            self.committed_preferences = prefs.clone();
            self.apply_preferences(&prefs);
        }
    }

    /// Discard the editing shadow and restore committed preferences.
    /// Called when the user cancels or navigates away without saving.
    pub fn discard_preferences(&mut self) {
        self.editing_preferences = None;
        let committed = self.committed_preferences.clone();
        self.apply_preferences(&committed);
    }

    /// Resolve old preferences once, after recording the stored snapshot.
    /// Keep the wire values stable and let the usual preferences writer save the choice.
    pub(crate) fn migrate_legacy_theme(&mut self, mode: crate::appearance::Mode) {
        let dark = match self.theme.as_str() {
            "System" => mode == crate::appearance::Mode::Dark,
            "Theme" => self
                .selected_theme
                .is_some_and(|index| crate::ui::theme::theme_by_index(index).palette().is_dark),
            _ => return,
        };
        self.set_theme(if dark { "Dark" } else { "Light" }.into());
    }

    /// Theme picked outside the panel (menu bar, command palette). Written
    /// to the committed preferences, so it is persisted, and to an open
    /// editing shadow, so closing the panel does not revert it.
    pub fn set_theme(&mut self, theme: String) {
        self.committed_preferences.theme.clone_from(&theme);
        if let Some(prefs) = self.editing_preferences.as_mut() {
            prefs.theme.clone_from(&theme);
        }
        self.theme = theme;
    }

    /// Density picked outside the panel (menu bar), written like `set_theme`.
    /// Only macOS has that menu bar.
    #[cfg(any(target_os = "macos", test))]
    pub fn set_density(&mut self, density: Density) {
        let value = density.setting();
        value.clone_into(&mut self.committed_preferences.density);
        if let Some(prefs) = self.editing_preferences.as_mut() {
            value.clone_into(&mut prefs.density);
        }
        value.clone_into(&mut self.density);
    }

    pub fn toggle_message_preview(&mut self) {
        self.show_message_preview = !self.show_message_preview;
        self.committed_preferences.show_message_preview = self.show_message_preview;
        if let Some(prefs) = self.editing_preferences.as_mut() {
            prefs.show_message_preview = self.show_message_preview;
        }
    }

    /// Whether the editing shadow differs from committed state.
    /// Returns `false` if no editing session is active.
    #[allow(dead_code)] // not yet consumed by close-without-save confirmation flow
    pub fn has_unsaved_changes(&self) -> bool {
        self.editing_preferences
            .as_ref()
            .is_some_and(|editing| *editing != self.committed_preferences)
    }

    /// Build a `PreferencesState` from the current live fields.
    fn snapshot_preferences(&self) -> PreferencesState {
        PreferencesState {
            theme: self.theme.clone(),
            selected_theme: self.selected_theme,
            scale: self.scale,
            density: self.density.clone(),
            font_size: self.font_size.clone(),
            date_display: self.date_display,
            reading_pane_position: self.reading_pane_position.clone(),
            sync_status_bar: self.sync_status_bar,
            auto_update: self.auto_update,
            keep_running: self.keep_running,
            #[cfg(target_os = "macos")]
            show_menu_bar_icon: self.show_menu_bar_icon,
            block_remote_images: self.block_remote_images,
            phishing_detection: self.phishing_detection,
            phishing_sensitivity: self.phishing_sensitivity.clone(),
            default_rendering_mode: self.default_rendering_mode,
            email_body_background: self.email_body_background,
            email_zoom: self.email_zoom.clone(),
            thread_date_groups: self.thread_date_groups,
            show_message_preview: self.show_message_preview,
            sender_logos: self.sender_logos,
            domain_expiry_alerts: self.domain_expiry_alerts,
            auto_translate: self.auto_translate,
            search_history: self.search_history,
            compose_always_show_cc: self.compose_always_show_cc,
            compose_request_read_receipt: self.compose_request_read_receipt,
            compose_send_check: self.compose_send_check,
            proofread_enabled: self.proofread_enabled,
            proofread_autocorrect: self.proofread_autocorrect,
            auto_capitalize: self.auto_capitalize,
            proofread_language: self.proofread_language.clone(),
            mark_as_read: self.mark_as_read.clone(),
            undo_delay: self.undo_delay.clone(),
            mail_check_interval: self.mail_check_interval.clone(),
            sync_vault_account_id: self.sync_vault_account_id.clone(),
            notifications_enabled: self.notifications_enabled,
            smart_notifications: self.smart_notifications,
            auto_copy_codes: self.auto_copy_codes,
            notify_categories: self.notify_categories.clone(),
            vip_senders: self.vip_senders.clone(),
        }
    }

    /// Apply a `PreferencesState` to the live fields (for preview or restore).
    fn apply_preferences(&mut self, prefs: &PreferencesState) {
        self.theme = prefs.theme.clone();
        self.selected_theme = prefs.selected_theme;
        self.scale = prefs.scale;
        self.density = prefs.density.clone();
        self.font_size = prefs.font_size.clone();
        self.date_display = prefs.date_display;
        self.reading_pane_position = prefs.reading_pane_position.clone();
        self.sync_status_bar = prefs.sync_status_bar;
        self.auto_update = prefs.auto_update;
        self.keep_running = prefs.keep_running;
        #[cfg(target_os = "macos")]
        {
            self.show_menu_bar_icon = prefs.show_menu_bar_icon;
        }
        self.block_remote_images = prefs.block_remote_images;
        crate::ui::mail_body::set_remote_content_allowed(!prefs.block_remote_images);
        self.phishing_detection = prefs.phishing_detection;
        self.phishing_sensitivity = prefs.phishing_sensitivity.clone();
        self.default_rendering_mode = prefs.default_rendering_mode;
        self.email_body_background = prefs.email_body_background;
        crate::ui::theme::set_email_body_background(prefs.email_body_background);
        self.email_zoom = prefs.email_zoom.clone();
        self.thread_date_groups = prefs.thread_date_groups;
        self.show_message_preview = prefs.show_message_preview;
        self.sender_logos = prefs.sender_logos;
        crate::sender_logos::set_enabled(prefs.sender_logos);
        self.domain_expiry_alerts = prefs.domain_expiry_alerts;
        self.auto_translate = prefs.auto_translate;
        self.search_history = prefs.search_history;
        self.compose_always_show_cc = prefs.compose_always_show_cc;
        self.compose_request_read_receipt = prefs.compose_request_read_receipt;
        self.compose_send_check = prefs.compose_send_check;
        self.proofread_enabled = prefs.proofread_enabled;
        self.proofread_autocorrect = prefs.proofread_autocorrect;
        self.auto_capitalize = prefs.auto_capitalize;
        rte::capitalize::set_enabled(self.auto_capitalize);
        self.proofread_language = prefs.proofread_language.clone();
        self.mark_as_read = prefs.mark_as_read.clone();
        self.undo_delay = prefs.undo_delay.clone();
        self.mail_check_interval = prefs.mail_check_interval.clone();
        self.sync_vault_account_id = prefs.sync_vault_account_id.clone();
        self.notifications_enabled = prefs.notifications_enabled;
        self.smart_notifications = prefs.smart_notifications;
        self.auto_copy_codes = prefs.auto_copy_codes;
        self.notify_categories = prefs.notify_categories.clone();
        self.vip_senders = prefs.vip_senders.clone();
        if let Some(zoom) = email_zoom_factor(&prefs.email_zoom) {
            crate::ui::mail_body::set_reading_zoom(zoom);
        }
    }
}

impl Default for Settings {
    fn default() -> Self {
        #[cfg(target_os = "macos")]
        let show_menu_bar_icon = crate::menu_bar::show_icon();
        let initial_preferences = PreferencesState {
            selected_theme: None,
            theme: "Light".into(),
            scale: 1.0,
            density: Density::default().setting().into(),
            font_size: "Default".into(),
            date_display: DateDisplay::RelativeOffset,
            reading_pane_position: "Right".into(),
            sync_status_bar: true,
            auto_update: false,
            keep_running: true,
            #[cfg(target_os = "macos")]
            show_menu_bar_icon,
            block_remote_images: false,
            phishing_detection: true,
            phishing_sensitivity: "Default".into(),
            default_rendering_mode: RenderingMode::default(),
            email_body_background: EmailBodyBackground::default(),
            email_zoom: DEFAULT_EMAIL_ZOOM.into(),
            thread_date_groups: true,
            show_message_preview: true,
            sender_logos: true,
            domain_expiry_alerts: true,
            auto_translate: false,
            search_history: true,
            compose_always_show_cc: false,
            compose_request_read_receipt: false,
            compose_send_check: true,
            proofread_enabled: true,
            proofread_autocorrect: false,
            auto_capitalize: true,
            proofread_language: PROOFREAD_AUTO.into(),
            mark_as_read: "After 2 Seconds".into(),
            undo_delay: "5".into(),
            mail_check_interval: DEFAULT_MAIL_CHECK_INTERVAL.into(),
            sync_vault_account_id: DEFAULT_SYNC_VAULT_ACCOUNT_ID.into(),
            notifications_enabled: true,
            smart_notifications: true,
            auto_copy_codes: false,
            notify_categories: vec!["Primary".into()],
            vip_senders: Vec::new(),
        };
        Self {
            extension_save_failed: false,
            marketplace: Default::default(),
            extensions: Default::default(),
            active_tab: Tab::Accounts,
            settings_filter: String::new(),
            preferred_scope: Default::default(),
            signature_page: Default::default(),
            #[cfg(target_os = "macos")]
            default_mail: crate::default_mail::Status::default(),
            open_select: None,
            committed_preferences: initial_preferences,
            editing_preferences: None,
            persisted_preferences: None,
            scale: 1.0,
            scale_preview: None,
            theme: "Light".into(),
            density: Density::default().setting().into(),
            font_size: "Default".into(),
            reading_pane_position: "Right".into(),
            selected_theme: None,
            sync_status_bar: true,
            auto_update: false,
            keep_running: true,
            #[cfg(target_os = "macos")]
            show_menu_bar_icon,
            update_check_note: None,
            block_remote_images: false,
            phishing_detection: true,
            phishing_sensitivity: "Default".into(),
            blocked_senders: Vec::new(),
            agent_server: None,
            ai_enabled: false,
            ai_provider: "ollama".into(),
            ai_model: "llama3.2".into(),
            ai_server_url: "http://localhost:11434".into(),
            ai_api_key_input: String::new(),
            ai_has_api_key: false,
            ai_saving: false,
            ai_status_note: None,
            cloud_default_host: service_api::CloudAttachmentHost::Auto,
            cloud_storage_accounts: Vec::new(),
            cloud_storage_has_google_client: false,
            cloud_storage_show_google_client_fields: false,
            cloud_storage_google_client_id: String::new(),
            cloud_storage_google_client_secret: String::new(),
            cloud_storage_busy: false,
            cloud_storage_status_note: None,
            agent_links: Vec::new(),
            connecting_agent: None,
            restart_armed: None,
            delete_access_armed: None,
            migrating_accesses: false,
            subscriptions: Vec::new(),
            language_work: std::collections::HashMap::new(),
            language_error: None,
            date_display: DateDisplay::RelativeOffset,
            default_rendering_mode: RenderingMode::default(),
            email_body_background: EmailBodyBackground::default(),
            email_zoom: DEFAULT_EMAIL_ZOOM.into(),
            thread_date_groups: true,
            show_message_preview: true,
            sender_logos: true,
            domain_expiry_alerts: true,
            auto_translate: false,
            search_history: true,
            mail_check_interval: DEFAULT_MAIL_CHECK_INTERVAL.into(),
            sync_vault_account_id: DEFAULT_SYNC_VAULT_ACCOUNT_ID.into(),
            compose_always_show_cc: false,
            compose_request_read_receipt: false,
            compose_send_check: true,
            proofread_enabled: true,
            proofread_autocorrect: false,
            auto_capitalize: true,
            proofread_language: PROOFREAD_AUTO.into(),
            proofread_dictionary: std::collections::HashSet::new(),
            list_oldest_first: false,
            mail_font_bar: crate::ui::widgets::FormatBarState::default(),
            sidebar_hidden: crate::sidebar_sections::HiddenSections::default(),
            sidebar_items: Vec::new(),
            message_grouping: crate::message_grouping::MessageGrouping::default(),
            undo_delay: "5".into(),
            mark_as_read: "After 2 Seconds".into(),
            notifications_enabled: true,
            smart_notifications: true,
            auto_copy_codes: false,
            notify_categories: vec!["Primary".into()],
            vip_email_input: UndoableText::new(),
            vip_senders: Vec::new(),
            focused_filter: None,
            active_sheet: None,
            sheet_anim: animation::Animation::new(false)
                .easing(Easing::EaseOutCubic)
                .duration(Duration::from_millis(200)),
            hovered_help: None,
            drag_state: None,
            labels_by_account: Vec::new(),
            label_groups: Vec::new(),
            editing_label_group: None,
            rules: RulesState::default(),
            rule_editor: None,
            agents: AgentsState::default(),
            migration: MigrationState::default(),
            backup: BackupState::default(),
            managed_accounts: Vec::new(),
            account_drag: None,
            editing_account: None,
            editing_label: None,
            signatures: Vec::new(),
            signature_editor: None,
            confirm_delete_signature: None,
            contact_filter: String::new(),
            contact_origin_filter: rtsk::db::queries_extra::ContactOriginFilter::All,
            contacts: Vec::new(),
            contact_editor: None,
            contact_issue: None,
            hidden_addresses: Vec::new(),
            confirm_delete_contact: None,
            group_filter: String::new(),
            groups: Vec::new(),
            group_editor: None,
            confirm_delete_group: None,
            import_wizard: None,
            pending_discard: None,
        }
    }
}

impl Settings {
    /// Returns `true` if any of the slide-in editor sheets has unsaved
    /// changes (the `dirty` flag on its state). Used by the dismissal
    /// chokepoint to decide whether to pop the discard-confirmation dialog.
    pub fn any_editor_dirty(&self) -> bool {
        self.contact_editor.as_ref().is_some_and(|e| e.dirty)
            || self.group_editor.as_ref().is_some_and(|e| e.dirty)
            || self.signature_editor.as_ref().is_some_and(|e| e.dirty)
            || self.editing_account.as_ref().is_some_and(|e| e.dirty)
            || self.rule_editor.as_ref().is_some_and(|e| e.dirty)
    }

    /// Apply a dismissal target unconditionally (no dirty check).
    pub(crate) fn apply_dismissal(&mut self, target: PendingDiscard) {
        // Both targets share the same editor teardown; only their final
        // state diverges.
        self.active_sheet = None;
        self.sheet_anim.go_mut(false, iced::time::Instant::now());
        self.signature_editor = None;
        self.editing_account = None;
        self.contact_editor = None;
        self.group_editor = None;
        self.rule_editor = None;
        match target {
            PendingDiscard::CloseSheet => {
                self.import_wizard = None;
            }
            PendingDiscard::SwitchTab(tab) => {
                self.active_tab = tab;
                self.hovered_help = None;
            }
        }
    }

    /// Single chokepoint for any "leave the active editor" request.
    /// If an editor is dirty, defers the action behind a confirm dialog
    /// (`pending_discard`). Otherwise applies immediately.
    pub(crate) fn try_dismiss_editor(&mut self, target: PendingDiscard) {
        if self.any_editor_dirty() {
            self.pending_discard = Some(target);
        } else {
            self.apply_dismissal(target);
        }
    }
}

/// Resolve `value` to one of `options` using ASCII case-insensitive
/// equality. Returns the canonical option string when matched so the
/// dropdown can highlight it. Returns `None` for anything else.
fn canonical_match(value: &str, options: &[&'static str]) -> Option<&'static str> {
    options
        .iter()
        .find(|opt| opt.eq_ignore_ascii_case(value))
        .copied()
}

fn canonical_theme(value: &str) -> Option<&'static str> {
    canonical_match(value, &["System", "Light", "Dark", "Theme"])
}

fn canonical_font_size(value: &str) -> Option<&'static str> {
    canonical_match(value, &["XSmall", "Small", "Default", "Large", "XLarge"])
}

fn canonical_reading_pane(value: &str) -> Option<&'static str> {
    canonical_match(value, &["Right", "Bottom", "Hidden"])
}

fn canonical_phishing_sensitivity(value: &str) -> Option<&'static str> {
    canonical_match(value, &["Low", "Default", "High"])
}

/// Settings value stored for a message date format.
pub fn date_display_setting(display: DateDisplay) -> &'static str {
    match display {
        DateDisplay::RelativeOffset => "Relative Offset",
        DateDisplay::Absolute => "Absolute",
    }
}

fn date_display_from_setting(value: &str) -> Option<DateDisplay> {
    match canonical_match(value, &["Relative Offset", "Absolute"])? {
        "Absolute" => Some(DateDisplay::Absolute),
        _ => Some(DateDisplay::RelativeOffset),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rtsk::db::queries::{SettingsBootstrapSnapshot, UiBootstrapSnapshot};

    fn empty_ui_snapshot() -> UiBootstrapSnapshot {
        UiBootstrapSnapshot {
            active_account_id: None,
            language: None,
            global_compose_shortcut: None,
            custom_shortcuts: None,
            search_index_version: None,
            theme: None,
            sidebar_collapsed: false,
            contact_sidebar_visible: true,
            reading_pane_position: None,
            read_filter: None,
            email_list_width: None,
            email_density: None,
            mark_as_read_behavior: None,
            font_size: None,
            color_theme: None,
            inbox_view_mode: None,
            show_sync_status: true,
            auto_update: false,
            keep_running: true,
            task_sidebar_visible: false,
            sidebar_nav_config: None,
            email_zoom: None,
            thread_date_groups: true,
            show_message_preview: true,
            sender_logos: true,
            domain_expiry_alerts: true,
            auto_translate: false,
            search_history_enabled: true,
            compose_always_show_cc: false,
            compose_request_read_receipt: false,
            compose_send_check: true,
            sidebar_layout: None,
            toolbar_layout: None,
            search_scope: None,
            mail_check_interval: None,
            sync_vault_account_id: None,
            email_body_background: None,
            date_display: None,
            favorite_contacts: None,
            hidden_addresses: None,
            sidebar_hidden: None,
            message_grouping: None,
            compose_translate_language: None,
            compose_font_family: None,
            compose_font_size: None,
            search_history: None,
            proofread_enabled: true,
            proofread_autocorrect: false,
            auto_capitalize: Some(true),
            proofread_language: None,
            proofread_dictionary: None,
            list_oldest_first: false,
        }
    }

    fn default_settings_snapshot() -> SettingsBootstrapSnapshot {
        SettingsBootstrapSnapshot {
            notifications_enabled: true,
            undo_send_delay_seconds: None,
            block_remote_images: true,
            phishing_detection_enabled: true,
            phishing_sensitivity: None,
            sync_period_days: None,
            ai_provider: None,
            ollama_server_url: None,
            ollama_model: None,
            claude_model: None,
            openai_model: None,
            gemini_model: None,
            copilot_model: None,
            ai_enabled: true,
            ai_auto_categorize: true,
            ai_auto_summarize: true,
            ai_auto_draft_enabled: true,
            ai_writing_style_enabled: true,
            auto_archive_categories: None,
            smart_notifications: true,
            auto_copy_codes: false,
            notify_categories: None,
            notification_vip_senders: None,
            attachment_cache_max_mb: None,
            compress_attachments: true,
            allow_lossy_compression: false,
            opened_files_cleanup_days: None,
        }
    }

    #[test]
    fn reading_zoom_uses_the_default_only_without_a_valid_preference() {
        for (saved, expected) in [
            (None, "80%"),
            (Some("invalid"), "80%"),
            (Some("100%"), "100%"),
            (Some("125%"), "125%"),
        ] {
            let mut ui = empty_ui_snapshot();
            ui.email_zoom = saved.map(str::to_owned);
            let mut settings = Settings::default();
            settings.apply_bootstrap(&ui, &default_settings_snapshot());
            assert_eq!(settings.email_zoom, expected);
            assert_eq!(settings.committed_preferences.email_zoom, expected);
            assert_eq!(
                Some(crate::ui::mail_body::reading_zoom()),
                email_zoom_factor(expected)
            );
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn previewing_menu_bar_icon_is_reversible_and_independent_of_mail_delivery() {
        use crate::component::Component;
        let mut settings = Settings::default();
        let initial = settings.show_menu_bar_icon;
        let running = settings.keep_running;
        let notifications = settings.notifications_enabled;
        settings.begin_editing();
        let _ = settings.update(SettingsMessage::ToggleMenuBarIcon(!initial));
        assert_eq!(settings.show_menu_bar_icon, !initial);
        assert_eq!(
            settings
                .editing_preferences
                .as_ref()
                .expect("editing")
                .show_menu_bar_icon,
            !initial
        );
        assert_eq!(settings.committed_preferences.show_menu_bar_icon, initial);
        assert_eq!(settings.keep_running, running);
        assert_eq!(settings.notifications_enabled, notifications);
        settings.discard_preferences();
        assert_eq!(settings.show_menu_bar_icon, initial);
    }

    #[test]
    fn legacy_appearance_resolves_once_to_white_or_black() {
        use crate::appearance::Mode;
        for (old, name, mode, choice) in [
            ("System", None, Mode::Dark, "Dark"),
            ("System", None, Mode::Light, "Light"),
            ("System", None, Mode::Unspecified, "Light"),
            ("Theme", Some("Nord"), Mode::Light, "Dark"),
            ("Theme", Some("Solarized Light"), Mode::Dark, "Light"),
            ("Theme", Some("unknown"), Mode::Dark, "Light"),
            ("Dark", None, Mode::Light, "Dark"),
            ("Light", None, Mode::Dark, "Light"),
        ] {
            let mut ui = empty_ui_snapshot();
            ui.theme = Some(old.into());
            ui.color_theme = name.map(str::to_owned);
            let mut settings = Settings::default();
            settings.apply_bootstrap(&ui, &default_settings_snapshot());
            settings.migrate_legacy_theme(mode);
            settings.migrate_legacy_theme(Mode::Light);
            assert_eq!(settings.theme, choice);
            assert_eq!(settings.committed_preferences.theme, choice);
        }
    }

    #[test]
    fn named_palette_survives_reload_and_cancel() {
        use crate::component::Component;
        use crate::ui::theme::THEMES;
        let mut ui = empty_ui_snapshot();
        ui.theme = Some("Theme".into());
        ui.color_theme = Some("Nord".into());
        let index = THEMES
            .iter()
            .position(|entry| entry.name == "Nord")
            .expect("Nord is a built-in palette");
        let mut settings = Settings::default();
        settings.apply_bootstrap(&ui, &default_settings_snapshot());
        assert_eq!(settings.selected_theme, Some(index));
        settings.begin_editing();
        let _ = settings.update(SettingsMessage::ThemeSelected(0));
        settings.discard_preferences();
        assert_eq!(settings.selected_theme, Some(index));
        settings.begin_editing();
        let _ = settings.update(SettingsMessage::ThemeSelected(0));
        settings.commit_preferences();
        assert_eq!(settings.committed_preferences.selected_theme, Some(0));
        ui.color_theme = Some("unknown".into());
        settings.apply_bootstrap(&ui, &default_settings_snapshot());
        assert_eq!(settings.selected_theme, None);
    }

    /// Every Settings field that the commit handler in `handlers/core.rs`
    /// writes to the DB must round-trip through `apply_bootstrap` from the
    /// matching snapshot field. String values are validated against the
    /// canonical option lists; only the booleans flow through unchanged.
    #[test]
    fn apply_bootstrap_round_trips_seven_persisted_fields() {
        let mut settings = Settings::default();

        let mut ui = empty_ui_snapshot();
        ui.theme = Some("Dark".into());
        ui.font_size = Some("Large".into());
        ui.reading_pane_position = Some("Bottom".into());
        ui.show_sync_status = false;

        let mut s = default_settings_snapshot();
        s.block_remote_images = false;
        s.phishing_detection_enabled = false;
        s.phishing_sensitivity = Some("High".into());

        settings.apply_bootstrap(&ui, &s);

        assert_eq!(settings.theme, "Dark");
        assert_eq!(settings.font_size, "Large");
        assert_eq!(settings.reading_pane_position, "Bottom");
        assert!(!settings.sync_status_bar);
        assert!(!settings.block_remote_images);
        assert!(!settings.phishing_detection);
        assert_eq!(settings.phishing_sensitivity, "High");
    }

    /// Pre-existing dev DBs were seeded with lowercase values like 'system'
    /// or 'right' that don't match the dropdown option lists, leaving the
    /// dropdown displaying an unselectable string. `apply_bootstrap` must
    /// canonicalize these against their option lists - case-insensitively -
    /// rather than copying them through verbatim.
    #[test]
    fn apply_bootstrap_canonicalizes_case_for_string_prefs() {
        let mut settings = Settings::default();

        let mut ui = empty_ui_snapshot();
        ui.theme = Some("system".into());
        ui.font_size = Some("default".into());
        ui.reading_pane_position = Some("right".into());
        let mut s = default_settings_snapshot();
        s.phishing_sensitivity = Some("default".into());

        settings.apply_bootstrap(&ui, &s);

        assert_eq!(settings.theme, "System");
        assert_eq!(settings.font_size, "Default");
        assert_eq!(settings.reading_pane_position, "Right");
        assert_eq!(settings.phishing_sensitivity, "Default");
    }

    /// A garbage value in the DB (typo, abandoned theme, value left over
    /// from a renamed option) must not overwrite the in-memory default and
    /// leave the dropdown in an unselectable state.
    #[test]
    fn apply_bootstrap_keeps_default_when_db_value_is_unknown() {
        let mut settings = Settings::default();
        let original_theme = settings.theme.clone();
        let original_font_size = settings.font_size.clone();

        let mut ui = empty_ui_snapshot();
        ui.theme = Some("Solarized-Lapland".into());
        ui.font_size = Some("XXXLarge".into());
        let s = default_settings_snapshot();

        settings.apply_bootstrap(&ui, &s);

        assert_eq!(settings.theme, original_theme);
        assert_eq!(settings.font_size, original_font_size);
    }

    /// `committed_preferences` is the baseline the editor opens with. After
    /// `apply_bootstrap` it must reflect the persisted values, otherwise
    /// the first edit shows a spurious "unsaved changes" state.
    #[test]
    fn apply_bootstrap_resets_committed_shadow() {
        let mut settings = Settings::default();
        settings.committed_preferences.theme = "Light".into();
        settings.committed_preferences.sync_status_bar = true;

        let mut ui = empty_ui_snapshot();
        ui.theme = Some("Dark".into());
        ui.show_sync_status = false;

        let s = default_settings_snapshot();
        settings.apply_bootstrap(&ui, &s);

        assert_eq!(settings.committed_preferences.theme, "Dark");
        assert!(!settings.committed_preferences.sync_status_bar);
        // Live and committed must be in lockstep so the next begin_editing()
        // sees an empty diff.
        assert_eq!(settings.theme, settings.committed_preferences.theme);
        assert_eq!(
            settings.sync_status_bar,
            settings.committed_preferences.sync_status_bar
        );
    }

    /// Snapshot fields that arrive as `None` (no row in the settings table)
    /// must leave existing Settings fields untouched, so a fresh DB without
    /// rows for these keys boots with sensible defaults rather than empty
    /// strings.
    #[test]
    fn apply_bootstrap_leaves_string_defaults_when_snapshot_is_none() {
        let mut settings = Settings::default();
        let original_theme = settings.theme.clone();
        let original_font_size = settings.font_size.clone();
        let original_pane = settings.reading_pane_position.clone();
        let original_sensitivity = settings.phishing_sensitivity.clone();

        let ui = empty_ui_snapshot();
        let s = default_settings_snapshot();
        settings.apply_bootstrap(&ui, &s);

        assert_eq!(settings.theme, original_theme);
        assert_eq!(settings.font_size, original_font_size);
        assert_eq!(settings.reading_pane_position, original_pane);
        assert_eq!(settings.phishing_sensitivity, original_sensitivity);
    }

    /// A theme picked from the menu bar must reach the committed shadow
    /// (what gets persisted) and survive an open panel being closed or
    /// cancelled.
    #[test]
    fn set_theme_outside_panel_is_committed_and_survives_the_panel() {
        let mut settings = Settings::default();
        settings.begin_editing();

        settings.set_theme("Dark".into());
        settings.discard_preferences();

        assert_eq!(settings.theme, "Dark");
        assert_eq!(settings.committed_preferences.theme, "Dark");
    }

    /// The middle density was stored as "Default" before it was named;
    /// stored values read case-insensitively.
    #[test]
    fn apply_bootstrap_reads_density_including_the_legacy_value() {
        for (stored, expected) in [
            ("Default", "Comfortable"),
            ("spacious", "Spacious"),
            ("Compact", "Compact"),
            ("unknown", "Comfortable"),
        ] {
            let mut settings = Settings::default();
            let mut ui = empty_ui_snapshot();
            ui.email_density = Some(stored.into());

            settings.apply_bootstrap(&ui, &default_settings_snapshot());

            assert_eq!(settings.density, expected, "stored {stored}");
            assert_eq!(settings.committed_preferences.density, expected);
        }
    }

    #[test]
    fn older_snapshots_keep_the_preview_visible() {
        let mut saved = serde_json::to_value(empty_ui_snapshot()).expect("serialize UI settings");
        assert!(
            saved
                .as_object_mut()
                .expect("UI settings object")
                .remove("showMessagePreview")
                .is_some()
        );
        let ui: UiBootstrapSnapshot =
            serde_json::from_value(saved).expect("read legacy UI settings");
        assert!(ui.show_message_preview);
    }

    #[test]
    fn message_preview_defaults_on_and_respects_both_controls() {
        let mut settings = Settings::default();
        assert!(settings.show_message_preview);
        let mut ui = empty_ui_snapshot();
        ui.show_message_preview = false;
        settings.apply_bootstrap(&ui, &default_settings_snapshot());
        assert!(!settings.show_message_preview);
        settings.begin_editing();
        settings.toggle_message_preview();
        settings.discard_preferences();
        assert!(settings.show_message_preview);
        assert!(settings.committed_preferences.show_message_preview);
        settings.begin_editing();
        let _ = crate::component::Component::update(
            &mut settings,
            SettingsMessage::ToggleMessagePreview(false),
        );
        settings.commit_preferences();
        assert!(!settings.committed_preferences.show_message_preview);
    }

    #[test]
    fn set_density_outside_panel_is_committed_and_survives_the_panel() {
        let mut settings = Settings::default();
        settings.begin_editing();

        settings.set_density(Density::Compact);
        settings.discard_preferences();

        assert_eq!(settings.density, "Compact");
        assert_eq!(settings.committed_preferences.density, "Compact");
    }

    #[test]
    fn date_display_is_read_at_boot_and_written_back_under_the_same_value() {
        let mut settings = Settings::default();
        let mut ui = empty_ui_snapshot();
        ui.date_display = Some("absolute".into());
        settings.apply_bootstrap(&ui, &default_settings_snapshot());
        assert_eq!(settings.date_display, DateDisplay::Absolute);
        assert_eq!(
            date_display_setting(settings.committed_preferences.date_display),
            "Absolute"
        );
    }

    #[test]
    fn mark_as_read_is_read_at_boot_and_committed_from_the_panel() {
        let mut settings = Settings::default();
        let mut ui = empty_ui_snapshot();
        ui.mark_as_read_behavior = Some("instantly".into());
        settings.apply_bootstrap(&ui, &default_settings_snapshot());
        assert_eq!(settings.mark_as_read, "Instantly");
        assert_eq!(
            MarkAsRead::from_setting(&settings.mark_as_read),
            MarkAsRead::Instantly
        );

        settings.begin_editing();
        let _ = crate::component::Component::update(
            &mut settings,
            SettingsMessage::MarkAsReadChanged("Manually".into()),
        );
        settings.commit_preferences();
        assert_eq!(settings.committed_preferences.mark_as_read, "Manually");
        assert_eq!(MarkAsRead::from_setting("junk"), MarkAsRead::AfterDelay);
    }

    #[test]
    fn notification_preferences_are_read_at_boot_and_committed_from_the_panel() {
        let mut settings = Settings::default();
        let mut snapshot = default_settings_snapshot();
        snapshot.smart_notifications = false;
        snapshot.notify_categories = Some("Primary,Social".into());
        snapshot.notification_vip_senders = Some("Boss@Example.com".into());
        settings.apply_bootstrap(&empty_ui_snapshot(), &snapshot);
        assert!(!settings.committed_preferences.smart_notifications);
        assert_eq!(settings.notify_categories, ["Primary", "Social"]);
        assert_eq!(settings.vip_senders, ["boss@example.com"]);

        settings.begin_editing();
        for message in [
            SettingsMessage::ToggleNotifications(false),
            SettingsMessage::ToggleNotifyCategory("Social".into()),
            SettingsMessage::VipEmailChanged("ceo@example.com".into()),
            SettingsMessage::AddVipSender,
            SettingsMessage::RemoveVipSender("boss@example.com".into()),
        ] {
            let _ = crate::component::Component::update(&mut settings, message);
        }
        settings.commit_preferences();
        let committed = &settings.committed_preferences;
        assert!(!committed.notifications_enabled);
        assert_eq!(committed.notify_categories, ["Primary"]);
        assert_eq!(committed.vip_senders, ["ceo@example.com"]);
    }

    #[test]
    fn always_show_cc_is_read_at_boot_and_committed_from_the_panel() {
        let mut settings = Settings::default();
        let mut ui = empty_ui_snapshot();
        ui.compose_always_show_cc = true;
        settings.apply_bootstrap(&ui, &default_settings_snapshot());
        assert!(settings.compose_always_show_cc);
        assert!(settings.committed_preferences.compose_always_show_cc);

        settings.begin_editing();
        let _ = crate::component::Component::update(
            &mut settings,
            SettingsMessage::ToggleComposeAlwaysShowCc(false),
        );
        settings.commit_preferences();
        assert!(!settings.compose_always_show_cc);
        assert!(!settings.committed_preferences.compose_always_show_cc);
    }

    #[test]
    fn read_receipts_are_not_asked_for_unless_the_panel_says_so() {
        let mut settings = Settings::default();
        settings.apply_bootstrap(&empty_ui_snapshot(), &default_settings_snapshot());
        assert!(!settings.compose_request_read_receipt);

        settings.begin_editing();
        let _ = crate::component::Component::update(
            &mut settings,
            SettingsMessage::ToggleComposeRequestReadReceipt(true),
        );
        settings.commit_preferences();
        assert!(settings.compose_request_read_receipt);
        assert!(settings.committed_preferences.compose_request_read_receipt);
    }

    #[test]
    fn send_check_is_enabled_by_default_and_can_be_toggled() {
        let mut settings = Settings::default();
        settings.apply_bootstrap(&empty_ui_snapshot(), &default_settings_snapshot());
        assert!(settings.compose_send_check);

        settings.begin_editing();
        let _ = crate::component::Component::update(
            &mut settings,
            SettingsMessage::ToggleComposeSendCheck(false),
        );
        settings.commit_preferences();
        assert!(!settings.compose_send_check);
        assert!(!settings.committed_preferences.compose_send_check);
    }
}
