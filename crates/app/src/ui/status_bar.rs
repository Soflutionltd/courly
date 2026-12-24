use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};

use iced::advanced::graphics::futures::subscription;
use iced::advanced::subscription::Hasher;
use iced::futures::StreamExt;
use iced::futures::stream::BoxStream;
use iced::widget::{Space, button, container, mouse_area, row, text};
use iced::{Alignment, Element, Length, Subscription};
use rust_i18n::t;

use crate::app::RebuildProgressState;
use crate::component::Component;
use crate::icon;
use crate::service_client::ServiceHealth;
use crate::ui::layout::*;
use crate::ui::theme::{ContainerClass, TextClass};

/// How long transient confirmations are visible.
const CONFIRMATION_DURATION: std::time::Duration = std::time::Duration::from_secs(3);

/// Minimum interval between back-to-back "New mail in <account>"
/// confirmations for the same account. Without this rate limit, a
/// heavy import bursting StateChanges every debounce window would
/// surface a fresh confirmation every ~500 ms, replacing the prior
/// one and producing flicker. 60 s strikes a balance: the user gets
/// notified per fresh push burst, but a sustained import shows one
/// confirmation per minute rather than per second.
const PUSH_CONFIRMATION_INTERVAL: std::time::Duration = std::time::Duration::from_secs(60);

/// Cycle interval for rotating through multiple warnings or syncing accounts.
const CYCLE_INTERVAL: std::time::Duration = std::time::Duration::from_secs(3);

// ── Types ───────────────────────────────────────────────

#[derive(Debug, Clone)]
pub struct AccountWarning {
    pub account_id: String,
    pub email: String,
    pub kind: WarningKind,
}

#[derive(Debug, Clone)]
pub enum WarningKind {
    /// OAuth token expired or refresh failed. Clickable - opens re-auth.
    TokenExpiry,
    /// Persistent connection failure. Not clickable (no recovery action).
    ConnectionFailure { message: String },
    /// The sync engine parked the account until someone steps in. Unlike a
    /// failed sync, which a network cut causes too, this is a standing
    /// state of the account.
    Paused,
}

impl WarningKind {
    pub fn from_sync_failure(error: &str) -> Option<Self> {
        // The mailbox watch owns this alert. A licence refusal does not
        // invalidate credentials and signing in again cannot fix it.
        if error == "authz.mailbox-not-licensed" {
            return None;
        }
        // A timeout refreshing a token or an authorization error does not
        // establish that interactive sign-in is necessary.
        if matches!(
            error,
            "auth.revoked" | "auth.reauthorization-required" | "invalid_grant"
        ) {
            Some(Self::TokenExpiry)
        } else {
            Some(Self::ConnectionFailure {
                message: t!("main.sidebar.sync_interrupted").into_owned(),
            })
        }
    }
}

/// A domain and when it expires, as one item of a list: "monapp.com in 12
/// days", "monapp.com today", "monapp.com has expired".
pub fn domain_expiry_label(domain: &str, days_left: i64) -> String {
    match days_left {
        i64::MIN..=-1 => t!("main.status.domain_expired", domain = domain),
        0 => t!("main.status.domain_expires_today", domain = domain),
        1 => t!("main.status.domain_expires_tomorrow", domain = domain),
        _ => t!(
            "main.status.domain_expires_in_days",
            domain = domain,
            days = days_left
        ),
    }
    .into_owned()
}

/// Why an account carries a warning mark in the folder column. Only
/// standing states of the account do: a sync that failed once, as on a
/// network cut, does not.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccountIssue {
    /// The subscription behind the mailbox lapsed.
    SubscriptionLapsed,
    MailboxRefused,
    SyncInterrupted,
    FolderInterrupted,
    /// The server refuses the saved sign-in.
    NeedsReauth,
    /// The sync engine parked the account.
    Paused,
    /// The domain name of the address expires within the warning period,
    /// or has: its addresses stop working once it has.
    DomainExpiring {
        days_left: i64,
    },
}

#[derive(Debug, Clone)]
#[allow(dead_code)] // phase + generation populated for the upcoming staleness pruning
pub struct SyncAccountProgress {
    pub email: String,
    pub current: u64,
    pub total: u64,
    pub phase: String,
    /// Generation counter. Incremented each time a sync cycle starts for
    /// this account. Used to detect stale progress entries from dead tasks.
    pub generation: u64,
}

#[derive(Debug, Clone)]
struct Confirmation {
    text: String,
    created_at: iced::time::Instant,
}

/// Resolved display content, computed fresh on every `view()` call.
#[allow(dead_code)] // account_id needed once the warning click handler dispatches per-account
enum ResolvedContent {
    Idle,
    Warning {
        text: String,
        clickable: bool,
        account_id: String,
    },
    SyncProgress {
        text: String,
    },
    Confirmation {
        text: String,
    },
    ServiceHealth {
        text: String,
        class: TextClass,
    },
    RebuildProgress {
        text: String,
    },
    /// At least one account has an active auto-reply / out-of-office.
    AutoReplyActive,
    /// A sent message is waiting out its undo delay.
    PendingSend {
        text: String,
    },
}

// ── Sync event pipeline ─────────────────────────────────

/// Events produced by the `IcedProgressReporter` and delivered to the
/// app via an iced subscription channel.
#[derive(Debug, Clone)]
pub enum SyncEvent {
    Progress {
        account_id: String,
        phase: String,
        current: u64,
        total: u64,
    },
    Complete {
        account_id: String,
    },
    Error {
        account_id: String,
        error: String,
    },
}

impl SyncEvent {
    /// Parse a `SyncEvent` from a raw progress reporter event name and
    /// JSON payload.
    pub fn from_json(event_name: &str, json: &serde_json::Value) -> Self {
        // Sync-complete events are signalled by the event name suffix.
        if event_name.ends_with("-sync-complete") {
            let account_id = json
                .get("accountId")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default()
                .to_string();
            return Self::Complete { account_id };
        }

        // Error events.
        if event_name.ends_with("-sync-error") {
            let account_id = json
                .get("accountId")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default()
                .to_string();
            let error = json
                .get("error")
                .and_then(serde_json::Value::as_str)
                .map_or_else(
                    || t!("main.errors.unknown_error").into_owned(),
                    str::to_string,
                );
            return Self::Error { account_id, error };
        }

        // Default: progress event.
        let account_id = json
            .get("accountId")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_string();
        let phase = json
            .get("phase")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_string();
        let current = json
            .get("current")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0);
        let total = json
            .get("total")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0);

        Self::Progress {
            account_id,
            phase,
            current,
            total,
        }
    }
}

/// `ProgressReporter` implementation that sends events through an iced
/// subscription channel. Created via `sync_progress_subscription()`.
pub struct IcedProgressReporter {
    sender: tokio::sync::mpsc::UnboundedSender<SyncEvent>,
}

impl rtsk::progress::ProgressReporter for IcedProgressReporter {
    fn emit_json(&self, event_name: &str, json: serde_json::Value) {
        let event = SyncEvent::from_json(event_name, &json);
        // Best-effort send - drop on failure (receiver closed).
        let _ = self.sender.send(event);
    }
}

/// Create a sync progress subscription and its corresponding reporter.
///
/// Returns `(subscription, reporter)`. The subscription produces
/// `SyncEvent` messages. The reporter should be passed to the sync
/// layer as its `ProgressReporter`.
pub fn create_sync_progress_channel() -> (
    tokio::sync::mpsc::UnboundedReceiver<SyncEvent>,
    IcedProgressReporter,
) {
    let (sender, receiver) = tokio::sync::mpsc::unbounded_channel();
    (receiver, IcedProgressReporter { sender })
}

/// Shared handle for the sync progress receiver. The subscription
/// recipe takes the receiver out on first poll; subsequent calls
/// to the recipe (iced may re-create it) find `None` and produce
/// an empty stream.
pub type SyncProgressReceiver = Arc<Mutex<Option<tokio::sync::mpsc::UnboundedReceiver<SyncEvent>>>>;

/// Create a new shared receiver handle from a raw receiver.
pub fn shared_receiver(
    rx: tokio::sync::mpsc::UnboundedReceiver<SyncEvent>,
) -> SyncProgressReceiver {
    Arc::new(Mutex::new(Some(rx)))
}

/// iced subscription that drains the sync progress channel and
/// yields `SyncEvent` messages.
struct SyncProgressRecipe {
    receiver: SyncProgressReceiver,
}

impl subscription::Recipe for SyncProgressRecipe {
    type Output = SyncEvent;

    fn hash(&self, state: &mut Hasher) {
        use std::hash::Hash;
        struct Marker;
        std::any::TypeId::of::<Marker>().hash(state);
    }

    fn stream(self: Box<Self>, _input: subscription::EventStream) -> BoxStream<'static, SyncEvent> {
        let taken = self.receiver.lock().ok().and_then(|mut guard| guard.take());

        match taken {
            Some(rx) => iced::futures::stream::unfold(rx, |mut rx| async {
                let event = rx.recv().await?;
                Some((event, rx))
            })
            .boxed(),
            None => iced::futures::stream::empty().boxed(),
        }
    }
}

/// Build an iced `Subscription` that yields `SyncEvent` from the
/// shared receiver.
pub fn sync_progress_subscription(receiver: &SyncProgressReceiver) -> Subscription<SyncEvent> {
    subscription::from_recipe(SyncProgressRecipe {
        receiver: Arc::clone(receiver),
    })
}

// ── Messages & Events ───────────────────────────────────

#[derive(Debug, Clone)]
pub enum StatusBarMessage {
    /// Timer tick for cycling and expiring confirmations.
    CycleTick(iced::time::Instant),
    /// User clicked a clickable warning.
    WarningClicked,
    DismissMailboxAlert(String),
    /// User cancelled the message waiting out its undo delay.
    UndoSendClicked,
    HoverSend(bool),
}

#[derive(Debug, Clone)]
pub enum StatusBarEvent {
    /// User clicked a token expiry warning.
    RequestReauth {
        account_id: String,
    },
    /// Cancel the message waiting out its undo delay.
    UndoSend,
    HoverSend(bool),
}

// ── State ───────────────────────────────────────────────

pub struct StatusBar {
    pub(crate) disconnected: bool,
    warnings: BTreeMap<String, AccountWarning>,
    /// Mailboxes whose subscription lapsed, account id to address. Kept
    /// apart from `warnings` so signing an account in again does not hide
    /// that its mailbox is still at risk.
    lapsed: BTreeMap<String, String>,
    /// Account ID to dismissal state. Closing the alert keeps its sidebar mark.
    refused: BTreeMap<String, bool>,
    delivery: BTreeMap<String, AccountIssue>,
    dismissed: HashMap<String, AccountIssue>,
    first_failure: HashMap<String, std::time::Instant>,
    /// Domains of the accounts that expire soon, with the days left.
    expiring_domains: BTreeMap<String, i64>,
    sync_progress: HashMap<String, SyncAccountProgress>,
    confirmation: Option<Confirmation>,
    warning_cycle_index: usize,
    sync_cycle_index: usize,
    /// Per-account generation counters for stale sync detection.
    /// Incremented when a sync cycle starts; if a progress entry's
    /// generation is behind the current generation, the entry is stale.
    sync_generations: HashMap<String, u64>,
    /// True when any account has an active auto-reply / out-of-office.
    auto_reply_active: bool,
    /// Per-account timestamp of the most recent JMAP push event. Set
    /// from `Notification::PushEvent` arrivals; surfaced as a "new
    /// mail arrived" indicator. Coalesce semantics on the wire mean
    /// the entry always reflects the latest event for the account.
    last_push_at: HashMap<String, std::time::Instant>,
    /// Text of the banner offering to cancel a message still in its
    /// undo delay. Outranks every other status.
    pending_send: Option<String>,
}

impl StatusBar {
    pub fn new() -> Self {
        Self {
            warnings: BTreeMap::new(),
            lapsed: BTreeMap::new(),
            refused: BTreeMap::new(),
            disconnected: false,
            delivery: BTreeMap::new(),
            dismissed: HashMap::new(),
            first_failure: HashMap::new(),
            expiring_domains: BTreeMap::new(),
            sync_progress: HashMap::new(),
            confirmation: None,
            warning_cycle_index: 0,
            sync_cycle_index: 0,
            sync_generations: HashMap::new(),
            auto_reply_active: false,
            last_push_at: HashMap::new(),
            pending_send: None,
        }
    }

    /// Offer to cancel a message waiting out its undo delay.
    pub fn show_pending_send(&mut self, text: String) {
        self.pending_send = Some(text);
    }

    pub fn clear_pending_send(&mut self) {
        self.pending_send = None;
    }

    pub fn has_pending_send(&self) -> bool {
        self.pending_send.is_some()
    }

    /// Record a JMAP push event for `account_id`.
    ///
    /// Stamps the most-recent-push timestamp on the
    /// `last_push_at[account_id]` entry (reserved for a future
    /// per-account icon indicator) and, if the previous push for
    /// the same account was more than `PUSH_CONFIRMATION_INTERVAL`
    /// ago, fires a brief "New mail in <label>" confirmation. The
    /// rate-limit prevents a heavy import (StateChanges arriving
    /// every debounce window) from spamming the status bar with
    /// identical confirmations.
    ///
    /// `account_label` is the display string surfaced to the user
    /// (typically the account email); the caller resolves it from
    /// the sidebar account list.
    pub fn record_push_event(&mut self, account_id: String, account_label: &str) {
        let now = std::time::Instant::now();
        let should_confirm = self
            .last_push_at
            .get(&account_id)
            .is_none_or(|prev| now.duration_since(*prev) >= PUSH_CONFIRMATION_INTERVAL);
        self.last_push_at.insert(account_id, now);
        if should_confirm {
            self.show_confirmation(
                t!("main.status.new_mail", account = account_label).into_owned(),
            );
        }
    }

    // ── Inbound data methods (called by App) ────────────

    /// Record sync progress for an account. Called when the progress
    /// reporter delivers a Progress event.
    pub fn report_sync_progress(
        &mut self,
        account_id: String,
        email: String,
        current: u64,
        total: u64,
        phase: String,
    ) {
        let generation = self.current_generation(&account_id);
        self.sync_progress.insert(
            account_id,
            SyncAccountProgress {
                email,
                current,
                total,
                phase,
                generation,
            },
        );
    }

    /// Remove sync progress for an account (sync finished or cancelled).
    pub fn report_sync_complete(&mut self, account_id: &str) {
        self.sync_progress.remove(account_id);
    }

    /// Begin a new sync generation for an account. Returns the new
    /// generation number. Call this at the start of each sync cycle
    /// so that old progress entries can be detected as stale.
    #[allow(dead_code)] // generation pruning landing in a follow-up
    pub fn begin_sync_generation(&mut self, account_id: &str) -> u64 {
        let generation = self
            .sync_generations
            .entry(account_id.to_string())
            .or_insert(0);
        *generation = generation.wrapping_add(1);
        *generation
    }

    /// Check if an account's sync progress entry is stale (its
    /// generation is behind the current generation for that account).
    #[allow(dead_code)] // generation pruning landing in a follow-up
    pub fn is_sync_stale(&self, account_id: &str) -> bool {
        let Some(progress) = self.sync_progress.get(account_id) else {
            return false;
        };
        let current_gen = self.sync_generations.get(account_id).copied().unwrap_or(0);
        progress.generation != current_gen
    }

    /// Remove stale sync progress entries (where generation is behind).
    #[allow(dead_code)] // generation pruning landing in a follow-up
    pub fn prune_stale_sync(&mut self) {
        let stale_ids: Vec<String> = self
            .sync_progress
            .keys()
            .filter(|id| self.is_sync_stale(id))
            .cloned()
            .collect();
        for id in stale_ids {
            self.sync_progress.remove(&id);
        }
    }

    fn current_generation(&self, account_id: &str) -> u64 {
        self.sync_generations.get(account_id).copied().unwrap_or(0)
    }

    pub(crate) fn set_disconnected(&mut self, disconnected: bool) {
        self.disconnected = disconnected;
        if disconnected {
            self.first_failure.clear();
            self.delivery.clear();
            self.warnings.retain(|_, warning| {
                !matches!(warning.kind, WarningKind::ConnectionFailure { .. })
            });
            self.dismissed.retain(|_, issue| {
                !matches!(
                    issue,
                    AccountIssue::SyncInterrupted | AccountIssue::FolderInterrupted
                )
            });
        }
    }

    pub fn set_warning(&mut self, warning: AccountWarning) {
        let id = &warning.account_id;
        if matches!(warning.kind, WarningKind::ConnectionFailure { .. }) {
            if self.disconnected {
                return;
            }
            // Covers failures before a provider run could start, including IPC.
            let since = self
                .first_failure
                .entry(id.clone())
                .or_insert_with(std::time::Instant::now);
            if since.elapsed() < std::time::Duration::from_secs(90)
                || self.warnings.contains_key(id)
            {
                return;
            }
        }
        if self.refused.contains_key(id) {
            return;
        }
        self.warnings.insert(id.clone(), warning);
    }

    /// A completed run can be an idle pass or have failed folders.
    /// Only confirmed delivery may clear a standing pause or sign-in alert.
    pub fn finish_run(&mut self, account_id: &str) {
        self.first_failure.remove(account_id);
        if self
            .warnings
            .get(account_id)
            .is_some_and(|warning| matches!(warning.kind, WarningKind::ConnectionFailure { .. }))
        {
            self.clear_warning(account_id);
        }
    }

    pub fn clear_warning(&mut self, account_id: &str) {
        self.warnings.remove(account_id);
        self.first_failure.remove(account_id);
        if !self.delivery.contains_key(account_id) {
            self.dismissed.remove(account_id);
        }
    }

    pub fn set_mail_health(&mut self, id: &str, state: service_api::MailSyncState) {
        use service_api::MailSyncState;
        if self.disconnected && state != MailSyncState::Healthy {
            return;
        }
        let issue = match state {
            MailSyncState::Healthy => {
                self.delivery.remove(id);
                self.clear_warning(id);
                return;
            }
            MailSyncState::Interrupted => AccountIssue::SyncInterrupted,
            MailSyncState::FolderInterrupted => AccountIssue::FolderInterrupted,
        };
        self.delivery.insert(id.to_owned(), issue);
    }

    fn delivery_issue(&self, id: &str) -> Option<AccountIssue> {
        if self.refused.contains_key(id) {
            return Some(AccountIssue::MailboxRefused);
        }
        match self.warnings.get(id).map(|warning| &warning.kind) {
            Some(WarningKind::TokenExpiry) => Some(AccountIssue::NeedsReauth),
            Some(WarningKind::Paused) => Some(AccountIssue::Paused),
            Some(WarningKind::ConnectionFailure { .. }) => Some(AccountIssue::SyncInterrupted),
            None => self.delivery.get(id).copied(),
        }
    }

    pub fn account_issues(&self) -> HashMap<String, AccountIssue> {
        self.lapsed
            .keys()
            .map(|id| (id.clone(), AccountIssue::SubscriptionLapsed))
            .chain(
                self.warnings
                    .keys()
                    .chain(self.delivery.keys())
                    .chain(self.refused.keys())
                    .filter_map(|id| self.delivery_issue(id).map(|issue| (id.clone(), issue))),
            )
            .collect()
    }

    /// Replace the domains that expire soon, with the days left for each.
    pub fn set_expiring_domains(&mut self, domains: BTreeMap<String, i64>) {
        self.expiring_domains = domains;
    }

    pub fn set_subscription_state(
        &mut self,
        state: &service_api::SubscriptionStateNotification,
        email: String,
    ) {
        let id = &state.account_id;
        if state.at_risk
            && state.state == service_api::SubscriptionStateNotification::MAILBOX_REFUSED
        {
            self.lapsed.remove(id);
            if self
                .warnings
                .get(id)
                .is_some_and(|warning| matches!(warning.kind, WarningKind::Paused))
            {
                self.clear_warning(id);
            }
            self.refused.entry(id.clone()).or_insert(false);
        } else {
            self.refused.remove(id);
            if state.at_risk {
                self.lapsed.insert(id.clone(), email);
            } else {
                self.lapsed.remove(id);
            }
        }
    }

    pub fn retain_mailboxes(&mut self, accounts: &[crate::db::Account]) {
        let active = |id: &str| {
            accounts
                .iter()
                .any(|a| a.id == id && a.is_active && !a.is_deleting)
        };
        self.refused.retain(|id, _| active(id));
        self.delivery.retain(|id, _| active(id));
        self.dismissed.retain(|id, _| active(id));
        self.warnings.retain(|id, _| active(id));
        self.first_failure.retain(|id, _| active(id));
        self.lapsed.retain(|id, _| active(id));
    }

    /// Show one account at a time, independently of the optional sync progress bar.
    pub fn mailbox_alert(
        &self,
        accounts: &[crate::db::Account],
    ) -> Option<Element<'static, StatusBarMessage>> {
        if self.has_pending_send() {
            return None;
        }
        accounts
            .iter()
            .filter(|account| account.is_active && !account.is_deleting)
            .find_map(|account| {
                let id = &account.id;
                let issue = self.delivery_issue(id)?;
                if self.refused.get(id) == Some(&true) || self.dismissed.get(id) == Some(&issue) {
                    return None;
                }
                let label = account
                    .account_name
                    .as_deref()
                    .filter(|name| !name.trim().is_empty())
                    .unwrap_or(&account.email);
                Some(build_mailbox_alert(id.clone(), label, issue))
            })
    }

    /// Show a transient confirmation message (~3s).
    pub fn show_confirmation(&mut self, text: String) {
        self.confirmation = Some(Confirmation {
            text,
            created_at: iced::time::Instant::now(),
        });
    }

    /// Update whether any account has an active auto-reply.
    pub fn set_auto_reply_active(&mut self, active: bool) {
        self.auto_reply_active = active;
    }

    // ── Priority resolution ─────────────────────────────

    fn resolve(
        &self,
        now: iced::time::Instant,
        service_health: &ServiceHealth,
        rebuild: Option<&RebuildProgressState>,
    ) -> ResolvedContent {
        if let Some(content) = resolve_service_health(service_health) {
            return content;
        }

        if let Some(ref text) = self.pending_send {
            return ResolvedContent::PendingSend { text: text.clone() };
        }

        // 1. Warnings win over normal activity.
        // A lapsed subscription can cost a whole mailbox: it comes before
        // any other warning.
        if !self.lapsed.is_empty() {
            return self.resolve_lapsed();
        }
        if !self.warnings.is_empty() {
            return self.resolve_warning();
        }
        // Weeks of notice at most: it yields to an account that is in
        // trouble now, and comes before the passing activity below.
        if !self.expiring_domains.is_empty() {
            return self.resolve_expiring_domains();
        }

        // 2. Rebuild progress is long-running system work.
        if let Some(rebuild) = rebuild {
            return resolve_rebuild_progress(rebuild);
        }

        // 3. Active confirmation briefly preempts sync progress.
        if let Some(ref conf) = self.confirmation
            && now.duration_since(conf.created_at) < CONFIRMATION_DURATION
        {
            return ResolvedContent::Confirmation {
                text: conf.text.clone(),
            };
        }

        // 4. Sync progress is the steady-state default.
        if !self.sync_progress.is_empty() {
            return self.resolve_sync_progress();
        }

        // 5. Confirmation that arrived with no sync active.
        if let Some(ref conf) = self.confirmation
            && now.duration_since(conf.created_at) < CONFIRMATION_DURATION
        {
            return ResolvedContent::Confirmation {
                text: conf.text.clone(),
            };
        }

        // 6. Persistent auto-reply indicator (lowest priority above idle).
        if self.auto_reply_active {
            return ResolvedContent::AutoReplyActive;
        }

        ResolvedContent::Idle
    }

    /// The standing warning for mailboxes whose subscription lapsed. It
    /// names every mailbox concerned at once instead of cycling through
    /// them.
    fn resolve_lapsed(&self) -> ResolvedContent {
        let emails: Vec<&str> = self.lapsed.values().map(String::as_str).collect();
        let text = match emails.as_slice() {
            [email] => t!("main.status.subscription_lapsed_one", email = *email),
            _ => t!(
                "main.status.subscription_lapsed_many",
                emails = emails.join(", ")
            ),
        };
        ResolvedContent::Warning {
            text: text.into_owned(),
            clickable: false,
            account_id: self.lapsed.keys().next().cloned().unwrap_or_default(),
        }
    }

    /// The standing warning for domain names about to expire: every one
    /// of them, the soonest first.
    fn resolve_expiring_domains(&self) -> ResolvedContent {
        let mut domains: Vec<(&String, i64)> = self
            .expiring_domains
            .iter()
            .map(|(domain, days_left)| (domain, *days_left))
            .collect();
        domains.sort_by_key(|(_, days_left)| *days_left);
        let listed: Vec<String> = domains
            .iter()
            .map(|(domain, days_left)| domain_expiry_label(domain, *days_left))
            .collect();
        ResolvedContent::Warning {
            text: t!("main.status.domains_expiring", domains = listed.join(", ")).into_owned(),
            clickable: false,
            account_id: String::new(),
        }
    }

    fn resolve_warning(&self) -> ResolvedContent {
        let warnings: Vec<&AccountWarning> = self.warnings.values().collect();
        let idx = self.warning_cycle_index % warnings.len();
        let warning = warnings[idx];
        let clickable = matches!(warning.kind, WarningKind::TokenExpiry);

        let text = if warnings.len() == 1 {
            match &warning.kind {
                WarningKind::TokenExpiry => {
                    t!("main.status.needs_reauth_click", email = warning.email)
                }
                WarningKind::ConnectionFailure { message } => t!(
                    "main.status.connection_failed",
                    email = warning.email,
                    error = message
                ),
                WarningKind::Paused => t!(
                    "main.status.connection_failed",
                    email = warning.email,
                    error = t!("main.status.account_paused")
                ),
            }
        } else {
            let detail = match &warning.kind {
                WarningKind::TokenExpiry => t!("main.status.needs_reauth", email = warning.email),
                WarningKind::ConnectionFailure { message } => t!(
                    "main.status.account_error",
                    email = warning.email,
                    error = message
                ),
                WarningKind::Paused => t!(
                    "main.status.account_error",
                    email = warning.email,
                    error = t!("main.status.account_paused")
                ),
            };
            t!(
                "main.status.accounts_need_attention",
                count = warnings.len(),
                detail = detail
            )
        }
        .into_owned();

        ResolvedContent::Warning {
            text,
            clickable,
            account_id: warning.account_id.clone(),
        }
    }

    fn resolve_sync_progress(&self) -> ResolvedContent {
        let accounts: Vec<&SyncAccountProgress> = self.sync_progress.values().collect();

        let text = if accounts.len() == 1 {
            let p = accounts[0];
            t!(
                "main.status.syncing_one",
                email = p.email,
                current = format_number(p.current),
                total = format_number(p.total)
            )
        } else {
            let idx = self.sync_cycle_index % accounts.len();
            let p = accounts[idx];
            t!(
                "main.status.syncing_many",
                count = accounts.len(),
                email = p.email,
                current = format_number(p.current),
                total = format_number(p.total)
            )
        }
        .into_owned();

        ResolvedContent::SyncProgress { text }
    }

    pub fn view_with_system_status(
        &self,
        service_health: &ServiceHealth,
        rebuild: Option<&RebuildProgressState>,
    ) -> Element<'_, StatusBarMessage> {
        self.view_resolved(service_health, rebuild)
    }

    fn view_resolved(
        &self,
        service_health: &ServiceHealth,
        rebuild: Option<&RebuildProgressState>,
    ) -> Element<'_, StatusBarMessage> {
        let now = iced::time::Instant::now();
        let content = self.resolve(now, service_health, rebuild);

        match content {
            ResolvedContent::Idle => {
                // Empty bar at fixed height for consistent layout.
                container(Space::new().height(0))
                    .width(Length::Fill)
                    .height(STATUS_BAR_HEIGHT)
                    .style(ContainerClass::StatusBar.style())
                    .into()
            }
            ResolvedContent::Warning {
                text: warning_text,
                clickable,
                ..
            } => {
                let bar =
                    build_status_row(icon::alert_triangle(), &warning_text, TextClass::Warning);

                if clickable {
                    mouse_area(bar)
                        .on_press(StatusBarMessage::WarningClicked)
                        .interaction(iced::mouse::Interaction::Pointer)
                        .into()
                } else {
                    bar
                }
            }
            ResolvedContent::SyncProgress { text: sync_text } => {
                build_status_row(icon::refresh(), &sync_text, TextClass::Muted)
            }
            ResolvedContent::Confirmation { text: conf_text } => {
                build_status_row(icon::check(), &conf_text, TextClass::Muted)
            }
            ResolvedContent::ServiceHealth { text, class } => {
                build_status_row(icon::alert_triangle(), &text, class)
            }
            ResolvedContent::RebuildProgress { text } => {
                build_status_row(icon::refresh(), &text, TextClass::Accent)
            }
            ResolvedContent::AutoReplyActive => build_status_row(
                icon::mail(),
                &t!("main.status.auto_reply_active"),
                TextClass::Accent,
            ),
            ResolvedContent::PendingSend { text: send_text } => {
                let cancel = button(
                    text(t!("main.status.undo_send"))
                        .size(TEXT_SM)
                        .style(TextClass::Accent.style()),
                )
                .on_press(StatusBarMessage::UndoSendClicked)
                .padding(0)
                .style(crate::ui::theme::ButtonClass::BareIcon.style());
                container(
                    row![
                        icon::send().size(ICON_MD).style(TextClass::Accent.style()),
                        text(send_text)
                            .size(TEXT_SM)
                            .style(TextClass::Accent.style()),
                        mouse_area(cancel)
                            .on_enter(StatusBarMessage::HoverSend(true))
                            .on_exit(StatusBarMessage::HoverSend(false)),
                    ]
                    .spacing(SPACE_SM)
                    .align_y(Alignment::Center),
                )
                .padding(PAD_STATUS_BAR)
                .width(Length::Fill)
                .height(STATUS_BAR_HEIGHT)
                .align_y(Alignment::Center)
                .style(ContainerClass::StatusBar.style())
                .into()
            }
        }
    }
}

// ── Component implementation ────────────────────────────

impl Component for StatusBar {
    type Message = StatusBarMessage;
    type Event = StatusBarEvent;

    fn update(
        &mut self,
        message: StatusBarMessage,
    ) -> (iced::Task<StatusBarMessage>, Option<StatusBarEvent>) {
        match message {
            StatusBarMessage::CycleTick(now) => {
                self.warning_cycle_index = self.warning_cycle_index.wrapping_add(1);
                self.sync_cycle_index = self.sync_cycle_index.wrapping_add(1);

                if let Some(ref conf) = self.confirmation
                    && now.duration_since(conf.created_at) >= CONFIRMATION_DURATION
                {
                    self.confirmation = None;
                }

                (iced::Task::none(), None)
            }
            StatusBarMessage::DismissMailboxAlert(id) => {
                if let Some(dismissed) = self.refused.get_mut(&id) {
                    *dismissed = true;
                } else if let Some(issue) = self.delivery_issue(&id) {
                    self.dismissed.insert(id, issue);
                }
                (iced::Task::none(), None)
            }
            StatusBarMessage::WarningClicked => {
                // The lapse warning is the one on screen, and it has no
                // action: a click must not reach the warning it hides.
                // Neither has the one about domains, shown without any
                // account warning.
                if !self.lapsed.is_empty() || self.warnings.is_empty() {
                    return (iced::Task::none(), None);
                }
                let warnings: Vec<&AccountWarning> = self.warnings.values().collect();
                let idx = self.warning_cycle_index % warnings.len();
                let warning = warnings[idx];
                match warning.kind {
                    WarningKind::TokenExpiry => {
                        let event = StatusBarEvent::RequestReauth {
                            account_id: warning.account_id.clone(),
                        };
                        (iced::Task::none(), Some(event))
                    }
                    WarningKind::ConnectionFailure { .. } | WarningKind::Paused => {
                        (iced::Task::none(), None)
                    }
                }
            }
            StatusBarMessage::HoverSend(over) => {
                (iced::Task::none(), Some(StatusBarEvent::HoverSend(over)))
            }
            StatusBarMessage::UndoSendClicked => {
                (iced::Task::none(), Some(StatusBarEvent::UndoSend))
            }
        }
    }

    fn view(&self) -> Element<'_, StatusBarMessage> {
        self.view_resolved(&ServiceHealth::Healthy, None)
    }

    fn subscription(&self) -> iced::Subscription<StatusBarMessage> {
        let needs_tick =
            self.warnings.len() > 1 || self.sync_progress.len() > 1 || self.confirmation.is_some();

        if needs_tick {
            iced::time::every(CYCLE_INTERVAL).map(StatusBarMessage::CycleTick)
        } else {
            iced::Subscription::none()
        }
    }
}

// ── View helpers ────────────────────────────────────────

fn build_mailbox_alert(
    id: String,
    label: &str,
    issue: AccountIssue,
) -> Element<'static, StatusBarMessage> {
    let message = match issue {
        AccountIssue::MailboxRefused => t!("main.status.mailbox_refused", account = label),
        AccountIssue::NeedsReauth => t!("main.status.sync_sign_in", account = label),
        AccountIssue::Paused => t!("main.status.sync_paused", account = label),
        AccountIssue::FolderInterrupted => t!("main.status.folder_interrupted", account = label),
        _ => t!("main.status.sync_interrupted", account = label),
    }
    .into_owned();
    let content = row![
        icon::alert_triangle().size(ICON_XL).style(text::danger),
        text(message).size(TEXT_MD).width(Length::Fill),
        icon::x().size(ICON_MD),
    ]
    .spacing(SPACE_SM)
    .align_y(Alignment::Center);
    let dismiss = button(content)
        .on_press(StatusBarMessage::DismissMailboxAlert(id))
        .padding(SPACE_SM)
        .width(MAILBOX_ALERT_WIDTH)
        .style(crate::ui::theme::ButtonClass::MailboxAlert.style());
    container(dismiss)
        .padding(SPACE_SM)
        .width(Length::Fill)
        .height(Length::Fill)
        .align_x(Alignment::End)
        .align_y(Alignment::End)
        .into()
}

fn build_status_row<'a>(
    icon_el: iced::widget::Text<'a>,
    label: &str,
    class: TextClass,
) -> Element<'a, StatusBarMessage> {
    let icon_styled = icon_el.size(ICON_MD).style(class.style());
    let text_styled = text(label.to_string()).size(TEXT_SM).style(class.style());

    let content_row = row![
        container(icon_styled).align_y(Alignment::Center),
        container(text_styled).align_y(Alignment::Center),
    ]
    .spacing(SPACE_XS)
    .align_y(Alignment::Center);

    container(content_row)
        .padding(PAD_STATUS_BAR)
        .width(Length::Fill)
        .height(STATUS_BAR_HEIGHT)
        .style(ContainerClass::StatusBar.style())
        .into()
}

/// Format a number with thousands separators (e.g., 1247 -> "1,247").
fn format_number(n: u64) -> String {
    let s = n.to_string();
    let mut result = String::with_capacity(s.len() + s.len() / 3);
    for (i, c) in s.chars().rev().enumerate() {
        if i > 0 && i % 3 == 0 {
            result.push(',');
        }
        result.push(c);
    }
    result.chars().rev().collect()
}

fn resolve_service_health(health: &ServiceHealth) -> Option<ResolvedContent> {
    match health {
        ServiceHealth::Healthy => None,
        ServiceHealth::Booting { phase } => Some(ResolvedContent::ServiceHealth {
            text: t!("main.status.service_starting", phase = phase).into_owned(),
            class: TextClass::Muted,
        }),
        ServiceHealth::Respawning {
            attempt,
            next_delay,
        } => Some(ResolvedContent::ServiceHealth {
            text: t!(
                "main.status.service_respawning",
                attempt = attempt,
                seconds = next_delay.as_secs().max(1)
            )
            .into_owned(),
            class: TextClass::Warning,
        }),
        ServiceHealth::PersistentlyFailing { reason } => Some(ResolvedContent::ServiceHealth {
            text: t!("main.status.service_cannot_restart", reason = reason).into_owned(),
            class: TextClass::Warning,
        }),
    }
}

fn resolve_rebuild_progress(rebuild: &RebuildProgressState) -> ResolvedContent {
    let text = if rebuild.total == 0 {
        t!("main.status.rebuilding_index")
    } else {
        t!(
            "main.status.rebuilding_index_progress",
            processed = format_number(rebuild.processed),
            total = format_number(rebuild.total)
        )
    }
    .into_owned();
    ResolvedContent::RebuildProgress { text }
}

#[cfg(test)]
mod mailbox_alert_tests {
    use super::*;
    use service_api::SubscriptionStateNotification;

    fn account(id: &str, provider: &str) -> crate::db::Account {
        crate::db::Account {
            id: id.into(),
            email: format!("{id}@example.org"),
            display_name: None,
            provider: provider.into(),
            account_name: None,
            account_color: None,
            last_sync_at: None,
            token_expires_at: None,
            is_active: true,
            sort_order: 0,
            is_deleting: false,
        }
    }

    #[test]
    fn connectivity_is_global_but_access_problems_stay_visible() {
        use service_api::MailSyncState;
        let mut bar = StatusBar::new();
        let accounts = [account("one", "imap")];
        let failure = || AccountWarning {
            account_id: "one".into(),
            email: "one@example.org".into(),
            kind: WarningKind::ConnectionFailure {
                message: "timeout".into(),
            },
        };
        bar.set_warning(failure());
        bar.set_mail_health("one", MailSyncState::FolderInterrupted);
        assert!(bar.mailbox_alert(&accounts).is_some());
        bar.set_disconnected(true);
        bar.set_warning(failure());
        bar.set_mail_health("one", MailSyncState::Interrupted);
        assert!(bar.first_failure.is_empty());
        assert!(bar.mailbox_alert(&accounts).is_none());
        assert!(bar.account_issues().is_empty());
        bar.set_warning(AccountWarning {
            kind: WarningKind::TokenExpiry,
            ..failure()
        });
        bar.set_disconnected(true);
        assert_eq!(bar.account_issues()["one"], AccountIssue::NeedsReauth);
        bar.set_disconnected(false);
        assert_eq!(bar.account_issues()["one"], AccountIssue::NeedsReauth);
        bar.set_mail_health("one", MailSyncState::Healthy);
        bar.set_mail_health("one", MailSyncState::Interrupted);
        assert!(bar.mailbox_alert(&accounts).is_some());
    }

    #[test]
    fn all_providers_keep_the_mark_after_dismissal_and_rearm_on_recovery() {
        use service_api::MailSyncState;
        for provider in ["imap", "graph", "gmail_api", "jmap"] {
            let accounts = [account("one", provider), account("two", provider)];
            let mut bar = StatusBar::new();
            bar.set_mail_health("one", MailSyncState::FolderInterrupted);
            assert!(bar.mailbox_alert(&accounts).is_some());
            let _ = bar.update(StatusBarMessage::DismissMailboxAlert("one".into()));
            bar.finish_run("one");
            assert!(bar.mailbox_alert(&accounts).is_none());
            assert_eq!(bar.account_issues()["one"], AccountIssue::FolderInterrupted);
            bar.set_mail_health("two", MailSyncState::Interrupted);
            assert!(bar.mailbox_alert(&accounts).is_some());
            bar.set_mail_health("one", MailSyncState::Healthy);
            assert_eq!(bar.account_issues().len(), 1);
            bar.set_mail_health("two", MailSyncState::Healthy);
            assert!(bar.account_issues().is_empty());
            bar.set_mail_health("one", MailSyncState::FolderInterrupted);
            assert!(bar.mailbox_alert(&accounts).is_some());
        }
    }

    #[test]
    fn temporary_errors_are_not_a_sign_in_prompt_or_an_outage() {
        let mut bar = StatusBar::new();
        for error in [
            "auth.refresh-transient",
            "transport.timeout",
            "auth.expired",
        ] {
            let kind = WarningKind::from_sync_failure(error).expect("temporary failure");
            assert!(matches!(kind, WarningKind::ConnectionFailure { .. }));
            bar.set_warning(AccountWarning {
                account_id: "one".into(),
                email: "one@example.org".into(),
                kind,
            });
        }
        assert!(bar.account_issues().is_empty());
        bar.finish_run("one");
        assert!(bar.first_failure.is_empty());
    }

    #[test]
    fn pauses_and_refusals_do_not_disappear_on_idle_or_unrelated_success() {
        let mut bar = StatusBar::new();
        let mut accounts = [account("one", "imap")];
        bar.set_warning(AccountWarning {
            account_id: "one".into(),
            email: "one@example.org".into(),
            kind: WarningKind::Paused,
        });
        bar.finish_run("one");
        assert_eq!(bar.account_issues()["one"], AccountIssue::Paused);
        assert!(bar.mailbox_alert(&accounts).is_some());
        accounts[0].is_active = false;
        assert!(bar.mailbox_alert(&accounts).is_none());
        bar.retain_mailboxes(&accounts);
        assert!(bar.account_issues().is_empty());
    }

    fn notice(id: &str, state: &str) -> SubscriptionStateNotification {
        SubscriptionStateNotification {
            account_id: id.into(),
            state: state.into(),
            at_risk: state != "Enabled",
            service_generation: 1,
        }
    }

    #[test]
    fn a_mailbox_refusal_is_not_an_expired_sign_in() {
        assert!(WarningKind::from_sync_failure("authz.mailbox-not-licensed").is_none());
        assert!(matches!(
            WarningKind::from_sync_failure("authz.permission-denied"),
            Some(WarningKind::ConnectionFailure { .. })
        ));
        assert!(matches!(
            WarningKind::from_sync_failure("auth.revoked"),
            Some(WarningKind::TokenExpiry)
        ));
    }

    #[test]
    fn closing_a_mailbox_alert_keeps_the_mark_until_access_returns() {
        let mut bar = StatusBar::new();
        let refusal = notice("one", SubscriptionStateNotification::MAILBOX_REFUSED);
        bar.set_subscription_state(&refusal, "one@example.org".into());
        bar.set_subscription_state(
            &notice("two", SubscriptionStateNotification::MAILBOX_REFUSED),
            "two@example.org".into(),
        );
        assert_eq!(bar.refused.get("one"), Some(&false));
        let _ = bar.update(StatusBarMessage::DismissMailboxAlert("one".into()));
        bar.clear_warning("one");
        bar.set_subscription_state(&refusal, "one@example.org".into());
        assert_eq!(
            bar.account_issues().get("one"),
            Some(&AccountIssue::MailboxRefused)
        );
        assert_eq!(bar.refused.get("one"), Some(&true));
        assert_eq!(bar.refused.get("two"), Some(&false));
        bar.set_subscription_state(&notice("one", "Enabled"), "one@example.org".into());
        assert!(!bar.account_issues().contains_key("one"));
        assert!(bar.account_issues().contains_key("two"));
        bar.set_subscription_state(&refusal, "one@example.org".into());
        assert_eq!(bar.refused.get("one"), Some(&false));
        bar.retain_mailboxes(&[]);
        assert!(bar.account_issues().is_empty());
    }
}
