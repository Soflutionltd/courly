use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::time::Duration;

use common::types::{FolderKind, NamespaceAttribution, SystemFolderId};
use conduit_sync::SyncEngine;
use conduit_types::{
    AccountControl, AccountId, CursorScope, FolderId, FolderRole, HintPayload, InvalidationHint,
    ObjectType, PauseReason, PushSource, WatchEvent,
};
use db::db::ReadDbState;
use futures::StreamExt;
use service_api::{
    AccountPausedNotification, MailboxChanged, Notification, OperationResult, PushEvent,
    SyncPauseReason,
};
use service_state::WriteDbState;
use tokio::sync::{Mutex, broadcast, watch};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use super::containers::{self, ContainerIndex};
use super::error_map;
use super::{
    ChangeStreamConsumer, ConduitConsumerStores, ConduitProviderKind, ConduitSyncEngine,
    PushIngress, RoutingKey, build_account_factory,
};
use crate::boot_progress::NotificationSender;

const RESIDENT_REDRIVE_BACKOFF: Duration = Duration::from_millis(250);
/// Ceiling for the consumer re-drive backoff. Chosen on the worst-case
/// re-establish latency a transiently-lagged HEALTHY account should tolerate
/// (B3c review finding F11): the re-drive backoff bounds RETRY RATE under a
/// stalled/failing stream, a different regime from the accumulator
/// `RESIDENT_FLUSH_INTERVAL` memory bound, so it is NOT aligned to 30s. Five
/// seconds keeps a healthy account's re-establish well under the original
/// fixed-250ms regression budget while still defanging the hot-loop.
const RESIDENT_REDRIVE_BACKOFF_CAP: Duration = Duration::from_secs(5);
/// First automatic resume after a terminal failure the user cannot fix
/// (anything but lost credentials). Doubles per consecutive failure up to
/// `TERMINAL_RETRY_BACKOFF_CAP`, so a server-side fault stalls sync for a
/// while instead of until the next restart.
const TERMINAL_RETRY_BACKOFF: Duration = Duration::from_secs(30);
const TERMINAL_RETRY_BACKOFF_CAP: Duration = Duration::from_secs(15 * 60);
/// First auxiliary pass runs shortly after attach so the engine's own
/// attach + initial drive gets a head start; thereafter the passes run on a
/// wall-clock cadence chosen to match the legacy per-kick cadence, which was
/// driven by the app's 5-minute `SyncTick` (`app::subscription`).
const RESIDENT_AUX_INITIAL_DELAY: Duration = Duration::from_secs(5);
const RESIDENT_AUX_CADENCE: Duration = Duration::from_secs(300);
/// Graph mailbox reconcile: first after this delay, so the attach drive
/// lands first, then at this cadence. A run lists every personal mail folder,
/// about one request per thousand messages, and is the backstop for any
/// change the delta never delivered.
const RESIDENT_RECONCILE_INITIAL_DELAY: Duration = Duration::from_secs(120);
const RESIDENT_RECONCILE_CADENCE: Duration = Duration::from_secs(10 * 60);

#[derive(Clone)]
pub struct ResidentEngine {
    inner: Arc<ResidentEngineInner>,
}

struct ResidentEngineInner {
    app_data_dir: std::path::PathBuf,
    engine: ConduitSyncEngine,
    stores: ConduitConsumerStores,
    read_db: ReadDbState,
    write_db: WriteDbState,
    encryption_key: [u8; 32],
    ingress: Arc<PushIngress>,
    notification_tx: NotificationSender,
    service_generation: u32,
    health: super::sync_health::Monitor,
    health_started: AtomicBool,
    slots: Mutex<HashMap<String, Arc<ResidentSlot>>>,
    attach_guards: Mutex<HashMap<String, Arc<Mutex<()>>>>,
    shutting_down: AtomicBool,
    /// Base cadence of `hot_poll_loop`, from the user's mail check setting.
    hot_poll_interval: watch::Sender<Duration>,
    /// Called each time an account's local mailbox changes, beside the
    /// `MailboxChanged` notification, so the Service can act on new mail.
    mailbox_changed_hook: std::sync::OnceLock<Box<dyn Fn() + Send + Sync>>,
}

struct ResidentSlot {
    cancel: CancellationToken,
    consumer_task: Mutex<Option<JoinHandle<()>>>,
    control_task: Mutex<Option<JoinHandle<()>>>,
    aux_task: Mutex<Option<JoinHandle<()>>>,
    run_seq: AtomicU64,
    caught_up: watch::Sender<u64>,
    terminal: watch::Sender<Option<TerminalOutcome>>,
    /// Cumulative count of bounded-backoff re-drives this slot has performed
    /// (lag / closed-stream / drive-error re-subscribes). Monotonic for the
    /// life of the slot; never reset. A genuine recovery climbs this by a
    /// small bounded amount, so a gate can assert the re-drive does NOT
    /// hot-loop (§ 4.3 / § 6 "bounded re-drive") by reading it off the probe.
    redrive_total: AtomicU64,
    /// The current consecutive re-drive attempt index that drives the
    /// exponential backoff (`redrive_backoff_for_attempt`). Bumped on every
    /// backoff re-drive and reset to 0 on a clean caught-up edge (the
    /// `on_caught_up` callback) or a cleared terminal latch, so a healthy
    /// account always re-establishes at the base delay. Readable off the
    /// probe to prove the clean edge reset the backoff.
    redrive_attempt: AtomicU32,
    /// Consecutive automatic resumes after a non-auth terminal failure;
    /// reset on a clean caught-up edge.
    terminal_retry_attempt: AtomicU32,
    /// Latches true once the resident consumer has observed (or set) the
    /// account's `initial_sync_completed` marker, so the per-caught-up
    /// callback stops re-reading the marker from the DB on every idle
    /// quiescence edge (the resident loop reaches a caught-up boundary every
    /// `COMPLETION_IDLE_INTERVAL` while idle).
    initial_marked: AtomicBool,
    provider: ConduitProviderKind,
    containers: Arc<ContainerIndex>,
    /// Raised by the consumer after each write of server-side changes;
    /// `mailbox_changed_loop` turns it into a `MailboxChanged` frame.
    mutation_signal: Arc<tokio::sync::Notify>,
    /// Native id of the folder the user is looking at, re-read on the hot
    /// cadence with the system folders.
    focused_folder: std::sync::Mutex<Option<String>>,
}

#[derive(Clone)]
pub(crate) struct ResidentActionAccount {
    pub(crate) account_id: String,
    pub(crate) engine: Arc<SyncEngine>,
    pub(crate) provider: ConduitProviderKind,
    /// Full native-container index. Folder-map storage ids alone are not
    /// sufficient for a system action: archive/trash/spam must resolve the
    /// role inside the source thread's namespace.
    pub(crate) containers: Arc<ContainerIndex>,
    /// Handle back to the resident engine so an action dispatch can re-fetch
    /// the container/folder map on a cache miss (spec 4.1: a `MoveToFolder`
    /// to a folder absent from the cached map re-resolves before erroring,
    /// rather than stranding the completed local write on a terminal
    /// not-found).
    resident: ResidentEngine,
}

impl ResidentActionAccount {
    /// Re-fetch the account's native folder/container map. Called on a
    /// dispatch-time cache miss (a folder created since attach is not yet in
    /// the slot's snapshot), so a move to a freshly-created folder resolves
    /// instead of failing terminally.
    pub(crate) fn folder_map(&self) -> &HashMap<String, FolderKind> {
        self.containers.folder_map()
    }

    pub(crate) async fn refresh_containers(&self) -> Result<ContainerIndex, String> {
        self.resident
            .refresh_containers(&self.account_id, self.provider)
            .await
    }
}

#[derive(Debug, Clone)]
struct TerminalOutcome {
    result: Option<OperationResult>,
    message: String,
    pause: Option<SyncPauseReason>,
}

impl ResidentEngine {
    #[allow(clippy::too_many_arguments)]
    #[must_use]
    pub fn new(
        engine: ConduitSyncEngine,
        stores: ConduitConsumerStores,
        read_db: ReadDbState,
        write_db: WriteDbState,
        encryption_key: [u8; 32],
        ingress: Arc<PushIngress>,
        notification_tx: NotificationSender,
        service_generation: u32,
        app_data_dir: std::path::PathBuf,
    ) -> Self {
        super::subscription_watch::set_notifier(notification_tx.clone(), service_generation);
        Self {
            inner: Arc::new(ResidentEngineInner {
                app_data_dir,
                engine,
                stores,
                read_db,
                write_db,
                encryption_key,
                ingress,
                notification_tx,
                service_generation,
                health: super::sync_health::Monitor::default(),
                health_started: AtomicBool::new(false),
                slots: Mutex::new(HashMap::new()),
                attach_guards: Mutex::new(HashMap::new()),
                shutting_down: AtomicBool::new(false),
                hot_poll_interval: watch::Sender::new(DEFAULT_HOT_POLL_INTERVAL),
                mailbox_changed_hook: std::sync::OnceLock::new(),
            }),
        }
    }

    /// Run `hook` whenever an account's local mailbox changes, at most once
    /// a second per account. Only the first hook set is kept.
    pub(crate) fn on_mailbox_changed(&self, hook: Box<dyn Fn() + Send + Sync>) {
        if self.inner.mailbox_changed_hook.set(hook).is_err() {
            log::warn!("resident engine: mailbox changed hook already set, new one ignored");
        }
    }

    /// Re-pace every running hot poll loop. A loop asleep on the previous
    /// cadence wakes and re-arms on the new one.
    pub fn set_hot_poll_interval(&self, interval: Duration) {
        self.inner.hot_poll_interval.send_if_modified(|current| {
            let changed = *current != interval;
            *current = interval;
            changed
        });
    }

    pub async fn start_ingress(&self) {
        self.inner.ingress.spawn().await;
        if !self.inner.health_started.swap(true, Ordering::Relaxed) {
            tokio::spawn(monitor_delivery(Arc::downgrade(&self.inner)));
        }
    }

    /// Harness-only synchronous counterpart to the resident auxiliary timer.
    /// The production five-second-then-five-minute loop is deliberately
    /// unchanged; callers supply the attach-time initial-sync snapshot so the
    /// exact production branch is exercised and acknowledged before return.
    pub(crate) async fn run_aux_pass_for_test(
        &self,
        account_id: &str,
        initial_sync_completed: bool,
    ) -> Result<(), String> {
        let provider = {
            let slots = self.inner.slots.lock().await;
            slots
                .get(account_id)
                .map(|slot| slot.provider)
                .ok_or_else(|| format!("resident slot is not attached for {account_id}"))?
        };
        run_aux_pass(self.clone(), account_id, provider, initial_sync_completed).await;
        Ok(())
    }

    pub async fn kick_account(
        &self,
        account_id: &str,
        cancellation_token: &CancellationToken,
    ) -> Result<(), String> {
        // IMAP discovers other-user folders only while opening the account.
        // A resident slot otherwise keeps its attach-time scope inventory
        // forever, so an ACL grant made after attach can never produce the
        // unknown Folder event that obstacle Q refreshes and retries. Rebuild
        // an existing IMAP slot at an explicit sync boundary: the old slot is
        // drained before the engine is reattached, which re-runs NAMESPACE /
        // MYRIGHTS discovery and the container persistence pass. Other
        // providers have their own account-scope lifecycle surfaces and stay
        // resident across kicks.
        //
        // The rebuild is gated on the server actually advertising a foreign
        // (other-user / shared) NAMESPACE at open
        // (`AccountCapabilities::discovers_foreign_namespaces_on_rediscovery`): on a
        // personal-only server no ACL grant can ever surface a folder, so
        // paying a full detach / reconnect / rediscovery on every kick there
        // is pure waste - it tripled the imap_steady_state_delta request
        // budget on personal fixtures. Decision pinned by
        // `should_rebuild_slot_on_kick`.
        let refresh_imap_containers = {
            let provider = {
                let slots = self.inner.slots.lock().await;
                slots.get(account_id).map(|slot| slot.provider)
            };
            match provider {
                Some(provider) => {
                    let advertised = self
                        .inner
                        .engine
                        .engine()
                        .account_capabilities(&AccountId(account_id.to_string()))
                        .ok()
                        .map(|capabilities| {
                            capabilities.discovers_foreign_namespaces_on_rediscovery
                        });
                    should_rebuild_slot_on_kick(provider, advertised)
                }
                None => false,
            }
        };
        if refresh_imap_containers {
            self.detach_slot(account_id).await?;
        }
        self.attach_account(account_id).await?;
        let slot = {
            let slots = self.inner.slots.lock().await;
            slots
                .get(account_id)
                .cloned()
                .ok_or_else(|| format!("resident slot missing after attach for {account_id}"))?
        };
        self.inner.health.start(account_id);
        let target = slot
            .run_seq
            .fetch_add(1, Ordering::SeqCst)
            .saturating_add(1);
        self.invalidate_account(account_id, PushSource::Coalesced);
        let mut caught_up = slot.caught_up.subscribe();
        let mut terminal = slot.terminal.subscribe();
        loop {
            if let Some(outcome) = terminal.borrow().clone() {
                return Err(outcome.message);
            }
            if *caught_up.borrow() >= target {
                return Ok(());
            }
            tokio::select! {
                changed = caught_up.changed() => {
                    if changed.is_err() {
                        return Err("resident caught-up channel closed".to_string());
                    }
                }
                changed = terminal.changed() => {
                    if changed.is_err() {
                        return Err("resident terminal channel closed".to_string());
                    }
                }
                () = cancellation_token.cancelled() => {
                    self.inner.health.cancel(account_id);
                    return Err("sync cancelled".to_string());
                },
            }
        }
    }

    pub async fn attach_account(&self, account_id: &str) -> Result<(), String> {
        if self.inner.shutting_down.load(Ordering::SeqCst) {
            return Err("resident engine is shutting down".to_string());
        }
        let attach_guard = {
            let mut guards = self.inner.attach_guards.lock().await;
            Arc::clone(
                guards
                    .entry(account_id.to_string())
                    .or_insert_with(|| Arc::new(Mutex::new(()))),
            )
        };
        let _attach_guard = attach_guard.lock().await;
        if self.inner.slots.lock().await.contains_key(account_id) {
            return Ok(());
        }

        self.inner.health.start(account_id);
        let provider = self
            .provider_for_account(account_id)
            .await
            .inspect_err(|_| {
                if !self.is_shutting_down() {
                    self.inner.health.failed(account_id, None);
                }
            })?;
        let outcome = self.attach_new_slot(account_id, provider).await;
        if let Err(key) = &outcome
            && !self.is_shutting_down()
        {
            self.inner
                .health
                .provider_failure(account_id, provider, None, key);
        }
        outcome
    }

    async fn attach_new_slot(
        &self,
        account_id: &str,
        provider: ConduitProviderKind,
    ) -> Result<(), String> {
        let factory = build_account_factory(
            &self.inner.read_db,
            self.inner.write_db.writer_pool(),
            account_id,
            self.inner.encryption_key,
        )
        .await
        .map_err(|error| error.to_string())?;
        let account = AccountId(account_id.to_string());
        // Attach BEFORE the container list sync (Obstacle A'):
        // `sync_containers` resolves through `live_account`, so the engine
        // slot must exist first or `containers_list` bails
        // `AccountNotAttached` on every first attach. Nothing between the
        // old folder-map site and the attach read the folder map, so the
        // reorder is safe.
        self.inner
            .engine
            .engine()
            .attach(account.clone(), factory)
            .await
            .map_err(|error| {
                super::subscription_watch::attach_error(account_id, &error)
                    .unwrap_or_else(|| format!("{error:?}"))
            })?;
        let containers = match self.prepare_containers(account_id, provider).await {
            Ok(index) => Arc::new(index),
            Err(error) => {
                // The engine is attached but the slot was never built; tear
                // the engine slot back down so a retry re-attaches cleanly
                // and no half-attached account lingers.
                if let Err(detach_error) = self.inner.engine.engine().detach(&account).await {
                    log::debug!(
                        "detach after failed container sync for {account_id}: {detach_error:?}"
                    );
                }
                return Err(error);
            }
        };
        let push_live = self
            .subscribe_push(account_id, &account, provider, containers.as_ref())
            .await;
        self.register_routing_keys(account_id, provider, containers.as_ref())
            .await;

        let (caught_tx, _) = watch::channel(0);
        let (terminal_tx, _) = watch::channel(None);
        let slot = Arc::new(ResidentSlot {
            cancel: CancellationToken::new(),
            consumer_task: Mutex::new(None),
            control_task: Mutex::new(None),
            aux_task: Mutex::new(None),
            run_seq: AtomicU64::new(0),
            caught_up: caught_tx,
            terminal: terminal_tx,
            redrive_total: AtomicU64::new(0),
            redrive_attempt: AtomicU32::new(0),
            terminal_retry_attempt: AtomicU32::new(0),
            initial_marked: AtomicBool::new(false),
            provider,
            containers: Arc::clone(&containers),
            mutation_signal: Arc::new(tokio::sync::Notify::new()),
            focused_folder: std::sync::Mutex::new(None),
        });
        let task_slot = Arc::clone(&slot);
        let inner = Arc::clone(&self.inner);
        let account_for_task = account_id.to_string();
        let task = tokio::spawn(async move {
            resident_consumer_loop(inner, task_slot, account_for_task, (*containers).clone()).await;
        });
        *slot.consumer_task.lock().await = Some(task);
        let control_inner = Arc::clone(&self.inner);
        let control_slot = Arc::clone(&slot);
        let control_account = account_id.to_string();
        let control = tokio::spawn(async move {
            resident_control_loop(control_inner, control_slot, control_account).await;
        });
        *slot.control_task.lock().await = Some(control);
        // Auxiliary passes (contacts, signatures, master categories, Exchange
        // groups, reactions, IMAP PERMANENTFLAGS probe, JMAP shared-account /
        // identity / ShareNotification) ran per one-shot kick under B3a. The
        // keep-attached lifecycle has no per-kick boundary, so they move to a
        // per-slot cadence task. Sound deviation from spec 3.5's "build the
        // aux client ONCE and hold it": the cadence task rebuilds its client
        // per tick instead. The amortization spec 3.5 names (collapse the two
        // per-kick connections to one) is already delivered by keeping the
        // ENGINE connection resident; the aux pass fires every 5 minutes, so a
        // fresh client there costs one reconnect per cadence, not per kick, and
        // - load-bearing for IMAP - avoids holding an IDLE session open across
        // the whole slot life where the server would time it out. It does not
        // move the steady-state-delta gate, which measures a delta kick, not
        // the aux cadence.
        let aux_inner = Arc::clone(&self.inner);
        let aux_cancel = slot.cancel.clone();
        let aux_account = account_id.to_string();
        let aux = tokio::spawn(async move {
            resident_aux_loop(aux_inner, aux_cancel, aux_account, provider).await;
        });
        *slot.aux_task.lock().await = Some(aux);
        if provider != ConduitProviderKind::Graph {
            tokio::spawn(private_preferences::run(Arc::clone(&self.inner),slot.cancel.clone(),account_id.to_owned(),Arc::clone(&slot.mutation_signal)));
        }
        tokio::spawn(mailbox_changed_loop(
            Arc::clone(&self.inner),
            slot.cancel.clone(),
            account_id.to_string(),
            Arc::clone(&slot.mutation_signal),
        ));
        if needs_hot_poll(provider, push_live) {
            tokio::spawn(hot_poll_loop(
                Arc::clone(&self.inner),
                Arc::clone(&slot),
                account_id.to_string(),
            ));
        }
        if provider == ConduitProviderKind::Graph {
            tokio::spawn(category_refresh_loop(
                Arc::clone(&self.inner),
                Arc::clone(&slot),
                account_id.to_string(),
            ));
            tokio::spawn(reconcile_loop(
                Arc::clone(&self.inner),
                Arc::clone(&slot),
                account_id.to_string(),
            ));
            tokio::spawn(app_data_sync_loop(
                Arc::clone(&self.inner),
                Arc::clone(&slot),
                account_id.to_string(),
            ));
        }
        self.inner
            .slots
            .lock()
            .await
            .insert(account_id.to_string(), slot);
        Ok(())
    }

    /// Point the hot cadence at the folder stored under `storage_id` (or
    /// clear it with `None`) on `account_id`, or on every attached account
    /// when `account_id` is `None`. A newly focused folder is re-read at
    /// once. Returns how many accounts now hold the folder in focus.
    pub async fn focus_folder(&self, account_id: Option<&str>, storage_id: Option<&str>) -> u32 {
        let slots: Vec<(String, Arc<ResidentSlot>)> = {
            let slots = self.inner.slots.lock().await;
            slots
                .iter()
                .filter(|(id, _)| account_id.is_none_or(|wanted| wanted == id.as_str()))
                .map(|(id, slot)| (id.clone(), Arc::clone(slot)))
                .collect()
        };
        let mut focused = 0;
        for (id, slot) in slots {
            let native = storage_id
                .and_then(|storage| slot.containers.native_for_storage_id(storage))
                .map(str::to_string);
            let previous = std::mem::replace(
                &mut *slot
                    .focused_folder
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner),
                native.clone(),
            );
            if let Some(native) = native {
                focused += 1;
                if previous.as_deref() != Some(native.as_str()) {
                    invalidate_folder(&self.inner, &AccountId(id), native);
                }
            }
        }
        focused
    }

    /// Fetch from the server the mail `address` took part in that Courly
    /// does not hold, on every attached Microsoft account or only on
    /// `account_id`. Returns how many messages were stored. Fails only when
    /// every searched account failed.
    pub async fn fetch_participant_mail(
        &self,
        account_id: Option<&str>,
        address: &str,
    ) -> Result<usize, String> {
        let slots: Vec<(String, Arc<ResidentSlot>)> = {
            let slots = self.inner.slots.lock().await;
            slots
                .iter()
                .filter(|(id, slot)| {
                    slot.provider == ConduitProviderKind::Graph
                        && account_id.is_none_or(|wanted| wanted == id.as_str())
                })
                .map(|(id, slot)| (id.clone(), Arc::clone(slot)))
                .collect()
        };
        let mut fetched = 0;
        let mut errors = Vec::new();
        // A slow mailbox should not delay starting the next one. Bound
        // concurrency because each lookup may also download older mail.
        let account_count = slots.len();
        let engine = self.inner.engine.engine();
        let mut lookups = futures::stream::iter(slots)
            .map(|(id, slot)| {
                let engine = Arc::clone(&engine);
                async move {
                    let lookup = super::server_search::fetch_graph_participant_mail(
                        &engine,
                        &self.inner.stores,
                        &id,
                        slot.containers.folder_map(),
                        address,
                    )
                    .await;
                    (id, slot, lookup)
                }
            })
            .buffer_unordered(3);
        while let Some((id, slot, lookup)) = lookups.next().await {
            match lookup {
                Ok(count) => {
                    log::info!("server search on {id}: {count} older message(s) fetched");
                    if count > 0 {
                        slot.mutation_signal.notify_one();
                    }
                    fetched += count;
                }
                Err(error) => {
                    log::warn!("server search on {id} failed: {error}");
                    errors.push(error);
                }
            }
        }
        if account_count > 0 && errors.len() == account_count {
            return Err(errors.join("; "));
        }
        Ok(fetched)
    }

    pub async fn resume_account(&self, account_id: &str) -> Result<bool, String> {
        let slot = {
            let slots = self.inner.slots.lock().await;
            slots.get(account_id).cloned()
        };
        let Some(slot) = slot else {
            return Ok(false);
        };
        let account = AccountId(account_id.to_string());
        self.inner
            .engine
            .engine()
            .resume_account(&account)
            .map_err(|error| format!("{error:?}"))?;
        let _ = slot.terminal.send(None);
        Ok(true)
    }

    /// Read the slot's re-drive telemetry as `(cumulative_total, current_attempt)`,
    /// or `None` when no slot is attached for the account. Used by the test probe
    /// to gate § 4.3's bounded re-drive: `total` proves the backoff path fired
    /// without hot-looping, `attempt` proves a clean caught-up edge reset it.
    pub async fn redrive_telemetry(&self, account_id: &str) -> Option<(u64, u32)> {
        let slots = self.inner.slots.lock().await;
        slots.get(account_id).map(|slot| {
            (
                slot.redrive_total.load(Ordering::SeqCst),
                slot.redrive_attempt.load(Ordering::SeqCst),
            )
        })
    }

    pub(crate) async fn action_account(
        &self,
        account_id: &str,
    ) -> Result<ResidentActionAccount, String> {
        self.attach_account(account_id).await?;
        self.attached_action_account(account_id).await
    }

    /// Return an action account for a slot the resident lifecycle already
    /// attached. Auxiliary passes run inside spawned tasks, where the cold
    /// account factory future is intentionally not `Send`.
    pub(crate) async fn attached_action_account(
        &self,
        account_id: &str,
    ) -> Result<ResidentActionAccount, String> {
        let slots = self.inner.slots.lock().await;
        let slot = slots
            .get(account_id)
            .ok_or_else(|| format!("resident slot is not attached for {account_id}"))?;
        Ok(ResidentActionAccount {
            account_id: account_id.to_string(),
            engine: self.inner.engine.engine(),
            provider: slot.provider,
            containers: Arc::clone(&slot.containers),
            resident: self.clone(),
        })
    }

    /// Re-run the provider folder/container sync and return a fresh native
    /// folder map. Backs `ResidentActionAccount::refresh_containers`; the
    /// resident slot's cached container index is rebuilt only on (re)attach,
    /// so a move dispatch that misses the cache calls here to resolve a
    /// just-created destination against current server state.
    pub(crate) async fn refresh_containers(
        &self,
        account_id: &str,
        provider: ConduitProviderKind,
    ) -> Result<ContainerIndex, String> {
        self.prepare_containers(account_id, provider).await
    }

    /// IMAP access to a Graph-synced Microsoft mailbox, for filing a message
    /// moved in from another account.
    pub(crate) async fn exchange_imap_access(
        &self,
        account_id: &str,
    ) -> Result<super::factory::ExchangeImapAccess, super::factory::ExchangeImapAccessError> {
        super::factory::exchange_imap_access(
            &self.inner.read_db,
            account_id,
            self.inner.encryption_key,
        )
        .await
    }

    /// IMAP access to an account for the mailbox migration's long session.
    pub(crate) async fn mailbox_transfer_access(
        &self,
        account_id: &str,
    ) -> Result<super::factory::MailboxTransferAccess, super::factory::MailboxTransferAccessError>
    {
        super::factory::mailbox_transfer_access(
            &self.inner.read_db,
            self.inner.write_db.writer_pool(),
            account_id,
            self.inner.encryption_key,
        )
        .await
    }

    pub async fn detach_account(&self, account_id: &str) -> Result<(), String> {
        self.detach_slot(account_id).await?;
        self.inner.health.remove(account_id);
        Ok(())
    }

    // Rediscovering IMAP namespaces must not forget a failed folder.
    async fn detach_slot(&self, account_id: &str) -> Result<(), String> {
        let attach_guard = {
            let guards = self.inner.attach_guards.lock().await;
            guards.get(account_id).cloned()
        };
        let _attach_guard = match attach_guard.as_ref() {
            Some(attach_guard) => Some(attach_guard.lock().await),
            None => None,
        };
        let slot = self.inner.slots.lock().await.remove(account_id);
        super::subscription_watch::unwatch(account_id);
        // Intentionally do NOT remove the per-account guard from the map. A
        // concurrent attach_account may already hold a clone of this guard
        // (it cloned under the map lock and is now blocked on the guard lock);
        // removing the map entry here would let a later attach mint a *fresh*
        // guard via `or_insert_with`, so that attach and the still-running one
        // would serialize on two different mutexes and could race. Keeping one
        // canonical guard per account for the engine's lifetime makes
        // attach/detach mutually exclusive for the whole detach body, including
        // the engine teardown below. The map is bounded by the number of
        // distinct accounts ever attached; each entry is a zero-sized mutex.
        let Some(slot) = slot else {
            return Ok(());
        };
        slot.cancel.cancel();
        // Abort (do not await) the aux cadence task: it shares the cancel
        // token but only observes it between ticks, so it may be mid-network
        // inside a provider call. Awaiting it would stall the account-delete /
        // shutdown drain (spec 6.4); its writes are best-effort and
        // transactional, so dropping it mid-flight is safe.
        if let Some(aux) = slot.aux_task.lock().await.take() {
            aux.abort();
        }
        if let Some(control) = slot.control_task.lock().await.take() {
            control.abort();
        }
        self.inner.ingress.unregister_account(account_id).await;
        let account = AccountId(account_id.to_string());
        if let Err(error) = self.inner.engine.engine().unsubscribe_push(&account).await {
            log::debug!("unsubscribe_push for {account_id} during detach: {error:?}");
        }
        match self.inner.engine.engine().detach(&account).await {
            Ok(()) | Err(conduit_sync::Error::AccountNotAttached(_)) => {}
            Err(error) => return Err(format!("{error:?}")),
        }
        if let Some(task) = slot.consumer_task.lock().await.take()
            && let Err(error) = task.await
        {
            log::warn!("resident consumer task join for {account_id}: {error}");
        }
        Ok(())
    }

    /// Walk the whole account again: detach, drop every sync cursor and the
    /// debt ledger, re-attach. With no durable cursor, attach establishes each
    /// scope afresh and backfills it in full. Local mail is not deleted.
    pub async fn resync_account(&self, account_id: &str) -> Result<(), String> {
        self.detach_account(account_id).await?;
        let aid = account_id.to_string();
        self.inner
            .write_db
            .with_write(move |conn| {
                conn.execute(
                    "DELETE FROM sync_cursors WHERE account_id = ?1",
                    rusqlite::params![aid],
                )
                .map_err(|error| format!("clear sync cursors: {error}"))?;
                conn.execute(
                    "DELETE FROM sync_ledgers WHERE account_id = ?1",
                    rusqlite::params![aid],
                )
                .map_err(|error| format!("clear sync ledger: {error}"))?;
                Ok(())
            })
            .await?;
        log::info!("resync of {account_id}: cursors cleared, re-attaching");
        self.attach_account(account_id).await
    }

    /// Whether `shutdown` has begun: no account attaches past this point.
    pub fn is_shutting_down(&self) -> bool {
        self.inner.shutting_down.load(Ordering::SeqCst)
    }

    pub async fn shutdown(&self) {
        self.inner.shutting_down.store(true, Ordering::SeqCst);
        let account_ids = self
            .inner
            .slots
            .lock()
            .await
            .keys()
            .cloned()
            .collect::<Vec<_>>();
        for account_id in account_ids {
            if let Err(error) = self.detach_account(&account_id).await {
                log::warn!("resident detach during shutdown for {account_id}: {error}");
            }
        }
        self.inner.ingress.shutdown().await;
    }

    fn invalidate_account(&self, account_id: &str, source: PushSource) {
        self.inner.engine.engine().invalidation_sink().push(
            AccountId(account_id.to_string()),
            WatchEvent::Invalidated {
                hint: InvalidationHint {
                    source,
                    payload: HintPayload::Unknown,
                },
            },
        );
    }

    async fn subscribe_push(
        &self,
        account_id: &str,
        account: &AccountId,
        provider: ConduitProviderKind,
        containers: &ContainerIndex,
    ) -> bool {
        let scopes = push_subscribe_scopes(provider, containers);
        match self
            .inner
            .engine
            .engine()
            .subscribe_push(account, &scopes)
            .await
        {
            Ok(subscription) => {
                log::debug!("resident push subscribed for {account_id}");
                !subscription.outcomes.succeeded().is_empty()
                    && subscription.outcomes.failed().is_empty()
            }
            Err(error) => {
                log::debug!(
                    "resident push unavailable for {account_id}; falling back to poll: {error:?}"
                );
                false
            }
        }
    }

    async fn provider_for_account(&self, account_id: &str) -> Result<ConduitProviderKind, String> {
        let aid = account_id.to_string();
        let provider = self
            .inner
            .read_db
            .with_read(move |conn| {
                conn.query_row(
                    "SELECT provider FROM accounts WHERE id = ?1",
                    rusqlite::params![aid],
                    |row| row.get::<_, String>(0),
                )
                .map_err(|error| format!("read account provider: {error}"))
            })
            .await?;
        match provider.as_str() {
            "jmap" => Ok(ConduitProviderKind::Jmap),
            "graph" => Ok(ConduitProviderKind::Graph),
            "gmail_api" => Ok(ConduitProviderKind::Gmail),
            "imap" => Ok(ConduitProviderKind::Imap),
            _ => Err(format!("unsupported sync provider: {provider}")),
        }
    }

    /// Provider-agnostic list sync (B6a). One pass over the engine's
    /// `containers_list` replaces the four per-provider folder-map
    /// implementations. `provider` is no longer consulted here - the engine
    /// is provider-agnostic at this seam - but the parameter stays so the
    /// `refresh_containers` caller signature is unchanged.
    async fn prepare_containers(
        &self,
        account_id: &str,
        _provider: ConduitProviderKind,
    ) -> Result<ContainerIndex, String> {
        let containers = containers::sync_containers(
            &self.inner.engine.engine(),
            account_id,
            &self.inner.write_db,
        )
        .await?;
        self.inner.health.retain_folders(account_id, |scope| {
            containers.attribution_for_scope(scope).is_some()
        });
        Ok(containers)
    }

    async fn register_routing_keys(
        &self,
        account_id: &str,
        provider: ConduitProviderKind,
        containers: &ContainerIndex,
    ) {
        match provider {
            ConduitProviderKind::Gmail => {
                if let Some(email) = self.account_email(account_id).await {
                    self.inner
                        .ingress
                        .register(RoutingKey::GmailEmail(email), account_id.to_string())
                        .await;
                }
            }
            ConduitProviderKind::Graph => {
                for folder_id in containers
                    .folder_map()
                    .keys()
                    .filter(|id| containers.is_personal(id))
                {
                    self.inner
                        .ingress
                        .register(
                            RoutingKey::GraphResource(format!(
                                "me/mailFolders/{folder_id}/messages"
                            )),
                            account_id.to_string(),
                        )
                        .await;
                }
            }
            ConduitProviderKind::Jmap => {}
            ConduitProviderKind::Imap => {}
        }
    }

    async fn account_email(&self, account_id: &str) -> Option<String> {
        let aid = account_id.to_string();
        self.inner
            .read_db
            .with_read(move |conn| {
                Ok(conn
                    .query_row(
                        "SELECT email FROM accounts WHERE id = ?1",
                        rusqlite::params![aid],
                        |row| row.get::<_, String>(0),
                    )
                    .ok())
            })
            .await
            .ok()
            .flatten()
    }
}

/// Should a sync kick tear the resident slot down and reattach so the
/// engine re-runs account-open scope discovery?
///
/// Only IMAP: it discovers foreign folders exclusively at open and emits
/// no scope-lifecycle events, so a post-attach ACL grant becomes visible
/// only through a reattach. And only when a reopen could actually surface
/// one - otherwise a grant can never appear and the reattach is pure
/// per-kick wire waste. An unreadable capability snapshot (`None`) fails
/// toward rebuilding: correctness (a reachable grant) beats the redundant
/// round trips.
///
/// The capability read here is conduit's `reopen_discovers_foreign_namespaces`,
/// which replaced the older `foreign_namespaces_advertised`. The rename is not
/// cosmetic - the new flag is discovery POTENTIAL rather than observed
/// membership, so an IMAP account with zero shares today still reports `true`
/// when a later grant would surface at the next open. That is the question this
/// function actually wants answered. IMAP refines it with its NAMESPACE
/// response (personal-only means `false`), which is exactly the "without one, a
/// grant can never surface" condition the provider gate below used to
/// approximate on its own.
///
/// The `ConduitProviderKind::Imap` gate stays regardless: JMAP is
/// constitutively `true` for this capability (any RFC 8620 session may list a
/// foreign account tomorrow), so keying off the flag alone would reattach a
/// JMAP account on every single kick.
fn should_rebuild_slot_on_kick(
    provider: ConduitProviderKind,
    reopen_discovers_foreign_namespaces: Option<bool>,
) -> bool {
    matches!(provider, ConduitProviderKind::Imap)
        && reopen_discovers_foreign_namespaces.unwrap_or(true)
}

fn push_subscribe_scopes(
    provider: ConduitProviderKind,
    containers: &ContainerIndex,
) -> Vec<CursorScope> {
    match provider {
        ConduitProviderKind::Graph => containers
            .folder_map()
            .keys()
            .filter(|folder_id| containers.is_personal(folder_id))
            .map(|folder_id| CursorScope::FolderType {
                folder: FolderId(folder_id.clone()),
                ty: ObjectType::Email,
            })
            .collect(),
        ConduitProviderKind::Imap => {
            let mut scopes = containers
                .folder_map()
                .iter()
                .filter(|(native, kind)| {
                    (containers.is_personal(native) || containers.is_shared(native))
                        && matches!(
                            kind,
                            FolderKind::System(SystemFolderId::Inbox)
                                | FolderKind::ImapUser(_)
                                | FolderKind::Shared { .. }
                        )
                })
                .map(|(folder_id, _)| CursorScope::Folder(FolderId(folder_id.clone())))
                .collect::<Vec<_>>();
            if scopes.is_empty() {
                scopes.push(CursorScope::Account);
            }
            scopes
        }
        ConduitProviderKind::Gmail => vec![CursorScope::Account],
        // JMAP push is per data type; its cursors are the Email and Mailbox
        // states, and an `Account` scope maps to no data type at all.
        ConduitProviderKind::Jmap => vec![
            CursorScope::Type(ObjectType::Email),
            CursorScope::Type(ObjectType::Mailbox),
        ],
    }
}

// Only re-check an outstanding attempt. No additional polling of healthy mailboxes.
async fn monitor_delivery(engine: std::sync::Weak<ResidentEngineInner>) {
    let (_sender, mut route) = watch::channel(None::<bool>);
    #[cfg(target_os = "macos")]
    let _monitor = super::network_path::start(_sender.clone());
    let mut previous = None;
    loop {
        let path_changed = tokio::select! {
            _ = tokio::time::sleep(Duration::from_secs(10)) => false,
            Ok(()) = route.changed() => true,
        };
        let Some(inner) = engine.upgrade() else {
            return;
        };
        if inner.shutting_down.load(Ordering::SeqCst) {
            return;
        }
        let mut retries = Vec::new();
        // A restored system route takes precedence over stale provider errors.
        let disconnected = route.borrow().unwrap_or(false)
            || (!path_changed
                && inner
                    .health
                    .shared_interruption(std::time::Instant::now(), previous == Some(true)));
        if previous != Some(disconnected) {
            if previous == Some(true) {
                inner
                    .health
                    .reconnect(|id, scope| retries.push((id.to_owned(), scope)));
            }
            let status = service_api::NetworkStatus {
                disconnected,
                service_generation: inner.service_generation,
            };
            if let Err(error) = inner
                .notification_tx
                .send(Notification::NetworkStatus(status))
                .await
            {
                log::debug!("network status notification failed: {error}");
                return;
            }
            previous = Some(disconnected);
        }
        if disconnected {
            continue;
        }
        let updates = inner.health.check(
            inner.service_generation,
            |id| {
                inner
                    .engine
                    .engine()
                    .account_throttle_wait(&AccountId(id.to_owned()))
                    .is_some()
            },
            |id, scope| {
                retries.push((id.to_owned(), scope));
            },
        );
        for (id, scope) in retries {
            let account = AccountId(id);
            inner.engine.engine().invalidation_sink().push(
                account,
                WatchEvent::Invalidated {
                    hint: InvalidationHint {
                        source: PushSource::Coalesced,
                        payload: scope
                            .map_or(HintPayload::Unknown, HintPayload::SpecificCursorScope),
                    },
                },
            );
        }
        for state in updates {
            if let Err(error) = inner
                .notification_tx
                .send(Notification::MailSyncHealth(state))
                .await
            {
                log::debug!("mail health notification failed: {error}");
            }
        }
    }
}

async fn resident_control_loop(
    inner: Arc<ResidentEngineInner>,
    slot: Arc<ResidentSlot>,
    account_id: String,
) {
    let account = AccountId(account_id.clone());
    let mut rx = match inner.engine.engine().account_control_stream(&account) {
        Ok(rx) => rx,
        Err(error) => {
            log::warn!("account control stream unavailable for {account_id}: {error:?}");
            return;
        }
    };
    loop {
        tokio::select! {
            () = slot.cancel.cancelled() => return,
            ev = rx.recv() => match ev {
                Ok(AccountControl::Pause(reason)) => {
                    handle_account_pause(&inner, &slot, &account_id, reason).await;
                }
                Ok(AccountControl::Resume) => {
                    let _ = slot.terminal.send(None);
                }
                Err(broadcast::error::RecvError::Lagged(missed)) => {
                    log::warn!(
                        "account control stream lagged for {account_id} after missing {missed} events"
                    );
                    latch_pause_outcome(&slot, SyncPauseReason::NeedsAttention);
                    emit_account_paused(
                        &inner,
                        &account_id,
                        SyncPauseReason::NeedsAttention,
                        false,
                    ).await;
                }
                Err(broadcast::error::RecvError::Closed) => return,
                Ok(other) => {
                    log::debug!("unhandled AccountControl for {account_id}: {other:?}");
                }
            }
        }
    }
}

async fn handle_account_pause(
    inner: &ResidentEngineInner,
    slot: &ResidentSlot,
    account_id: &str,
    reason: PauseReason,
) {
    match reason {
        PauseReason::RetryBudgetExhausted | PauseReason::OperatorOverrideRequired => {
            let pause = pause_reason_for_latched_outcome(slot);
            latch_pause_outcome(slot, pause.clone());
            let retry_exhausted = matches!(reason, PauseReason::RetryBudgetExhausted)
                && matches!(pause, SyncPauseReason::NeedsAttention);
            emit_account_paused(inner, account_id, pause, retry_exhausted).await;
        }
        PauseReason::TenantThrottle => {
            log::debug!("account {account_id} paused for tenant throttle; engine will resume");
        }
        PauseReason::ConsumerRequested => {
            log::debug!("account {account_id} observed consumer-requested pause");
        }
        _ => {
            log::debug!("account {account_id} observed unknown pause reason: {reason:?}");
        }
    }
}

fn pause_reason_for_latched_outcome(slot: &ResidentSlot) -> SyncPauseReason {
    if let Some(outcome) = slot.terminal.borrow().clone()
        && let Some(result) = outcome.result
    {
        return error_map::pause_reason_to_wire(&result);
    }
    SyncPauseReason::NeedsAttention
}

/// Merge a pause latch into the slot's terminal cell. Preserves any
/// result-bearing terminal outcome the consumer already latched (F3 merge
/// discipline: a result-bearing outcome is never downgraded to pause-only);
/// only the `pause` field is (re)set here.
fn latch_pause_outcome(slot: &ResidentSlot, pause: SyncPauseReason) {
    let mut merged = slot.terminal.borrow().clone().unwrap_or(TerminalOutcome {
        result: None,
        message: "sync.account-paused".to_string(),
        pause: None,
    });
    merged.pause = Some(pause);
    let _ = slot.terminal.send(Some(merged));
}

/// Merge a terminal failure into the slot's terminal cell. Preserves any
/// `pause` already latched by the control loop (F3 merge discipline); only
/// the `result`/`message` fields are set here.
fn latch_terminal_failure(slot: &ResidentSlot, result: OperationResult, message: String) {
    let mut merged = slot.terminal.borrow().clone().unwrap_or(TerminalOutcome {
        result: None,
        message: String::new(),
        pause: None,
    });
    merged.result = Some(result);
    merged.message = message;
    let _ = slot.terminal.send(Some(merged));
}

async fn emit_account_paused(
    inner: &ResidentEngineInner,
    account_id: &str,
    reason: SyncPauseReason,
    retry_exhausted: bool,
) {
    if retry_exhausted {
        // The control and terminal streams can arrive in either order. Keep
        // the typed transport evidence and let the delivery check confirm it.
        inner.health.start(account_id);
    } else {
        inner.health.pause(account_id);
    }
    let notif = Notification::AccountPaused(AccountPausedNotification {
        retry_exhausted,
        account_id: account_id.to_string(),
        reason,
        service_generation: inner.service_generation,
    });
    if let Err(error) = inner.notification_tx.send(notif).await {
        log::debug!("emit account paused for {account_id}: {error}");
    }
}

async fn resident_consumer_loop(
    inner: Arc<ResidentEngineInner>,
    slot: Arc<ResidentSlot>,
    account_id: String,
    containers: ContainerIndex,
) {
    let account = AccountId(account_id.clone());
    let mut lagged = false;
    loop {
        if slot.cancel.is_cancelled() {
            return;
        }
        let mut consumer = ChangeStreamConsumer::new(
            inner.engine.engine(),
            account.clone(),
            slot.provider,
            inner.stores.clone(),
        )
        .with_health(inner.health.clone())
        .with_containers(containers.clone())
        .with_checkpoint_store(inner.engine.checkpoints())
        .with_hooks(crate::handlers::test_helpers::conduit_hooks())
        .with_mutation_signal(Arc::clone(&slot.mutation_signal))
        .with_rewind_after_subscribe(lagged);
        lagged = false;
        let result = tokio::select! {
            result = consumer.drive_resident({
                let inner = Arc::clone(&inner);
                let slot = Arc::clone(&slot);
                let account_id = account_id.clone();
                move |report| {
                    let inner = Arc::clone(&inner);
                    let slot = Arc::clone(&slot);
                    let account_id = account_id.clone();
                    async move {
                        let initial_was_completed = if slot.initial_marked.load(Ordering::SeqCst) {
                            true
                        } else {
                            match mark_initial_sync_completed_once(&inner.write_db, &account_id)
                                .await
                            {
                                Ok(was_completed) => {
                                    slot.initial_marked.store(true, Ordering::SeqCst);
                                    was_completed
                                }
                                Err(error) => {
                                    log::warn!(
                                        "mark initial sync completed for {account_id}: {error}"
                                    );
                                    false
                                }
                            }
                        };
                        // A genuine caught-up edge is the clean signal that the
                        // re-drive recovered: reset the exponential backoff so the
                        // next lag/closed re-drive starts at the base delay again
                        // (§ 4.3 "reset on a clean caught-up edge").
                        slot.redrive_attempt.store(0, Ordering::SeqCst);
                        slot.terminal_retry_attempt.store(0, Ordering::SeqCst);
                        record_last_sync(&inner.write_db, &account_id).await;
                        let previous_seq = *slot.caught_up.borrow();
                        let seq = slot.run_seq.load(Ordering::SeqCst);
                        let _ = slot.caught_up.send(seq);
                        if report.wrote_changes && seq == previous_seq && initial_was_completed {
                            emit_push_event(&inner, &account_id).await;
                        }
                    }
                }
            }) => result,
            () = slot.cancel.cancelled() => return,
        };
        match result {
            Ok(report) => {
                if let Some(terminal) = report.terminal {
                    let pause = error_map::pause_reason_to_wire(&terminal.result);
                    latch_terminal_failure(&slot, terminal.result, terminal.message);
                    // The standing banner is normally emitted by the control
                    // loop when it observes the accompanying `Pause`. Emit here
                    // only to UPGRADE a banner that the control loop already
                    // raised as the generic `NeedsAttention` (the Pause-arrives-
                    // before-Terminated race, F3) to the auth-specific
                    // `NeedsReauth` now that the originating error is latched.
                    // When no pause is latched yet (the common Terminated-first
                    // ordering), the control loop will derive `NeedsReauth` from
                    // the latched result itself, so we stay silent to avoid a
                    // duplicate.
                    if matches!(pause, SyncPauseReason::NeedsReauth)
                        && slot
                            .terminal
                            .borrow()
                            .as_ref()
                            .and_then(|outcome| outcome.pause.as_ref())
                            .is_some()
                    {
                        emit_account_paused(&inner, &account_id, pause.clone(), false).await;
                    }
                    if matches!(pause, SyncPauseReason::NeedsReauth) {
                        wait_for_terminal_clear(&slot).await;
                    } else {
                        let attempt = slot.terminal_retry_attempt.fetch_add(1, Ordering::SeqCst);
                        let delay = terminal_retry_backoff_for_attempt(attempt);
                        if tokio::time::timeout(delay, wait_for_terminal_clear(&slot))
                            .await
                            .is_err()
                        {
                            log::info!(
                                "resuming {account_id} after a terminal sync failure (attempt {attempt})"
                            );
                            if let Err(error) = inner.engine.engine().resume_account(&account) {
                                log::debug!("engine resume for {account_id}: {error:?}");
                            }
                            let _ = slot.terminal.send(None);
                        }
                    }
                    slot.redrive_attempt.store(0, Ordering::SeqCst);
                    continue;
                }
                // `drive_resident` only returns on a terminal stream condition
                // (lag, stream-closed, or the ForceLag test hook); a genuine
                // caught-up edge stays in the loop. So a return here always
                // means the subscription must be re-established. Re-push a full
                // reconcile only on lag, where the bounded broadcast dropped
                // events; stream closure re-subscribes from the durable cursor.
                if slot.cancel.is_cancelled() {
                    return;
                }
                if report.completed {
                    slot.redrive_attempt.store(0, Ordering::SeqCst);
                }
                if report.lagged {
                    lagged = true;
                    repush_full_reconcile(&inner, &account_id);
                }
                perform_redrive_backoff(&slot, &account_id).await;
            }
            Err(error) => {
                if slot.cancel.is_cancelled() {
                    return;
                }
                inner.health.failed(&account_id, None);
                log::warn!("resident consumer for {account_id} failed: {error:?}");
                perform_redrive_backoff(&slot, &account_id).await;
            }
        }
    }
}

async fn wait_for_terminal_clear(slot: &ResidentSlot) {
    let mut terminal = slot.terminal.subscribe();
    loop {
        if slot.cancel.is_cancelled() || terminal.borrow().is_none() {
            return;
        }
        tokio::select! {
            () = slot.cancel.cancelled() => return,
            changed = terminal.changed() => {
                if changed.is_err() {
                    return;
                }
            }
        }
    }
}

/// Exponential backoff for the Nth consecutive re-drive: `BASE * 2^attempt`,
/// capped at `RESIDENT_REDRIVE_BACKOFF_CAP`. `attempt == 0` (the first
/// re-drive, or the first after a clean caught-up edge reset it) is the base
/// delay, so a transiently-lagged healthy account re-establishes promptly.
fn redrive_backoff_for_attempt(attempt: u32) -> Duration {
    let factor = 1u32.checked_shl(attempt).unwrap_or(u32::MAX);
    RESIDENT_REDRIVE_BACKOFF
        .saturating_mul(factor)
        .min(RESIDENT_REDRIVE_BACKOFF_CAP)
}

fn terminal_retry_backoff_for_attempt(attempt: u32) -> Duration {
    let factor = 1u32.checked_shl(attempt).unwrap_or(u32::MAX);
    TERMINAL_RETRY_BACKOFF
        .saturating_mul(factor)
        .min(TERMINAL_RETRY_BACKOFF_CAP)
}

/// Sleep the bounded, jittered backoff for the slot's current re-drive attempt,
/// then bump the per-slot telemetry: `redrive_attempt` (drives the next
/// backoff) and the monotonic `redrive_total` (the "did not hot-loop" gate
/// signal). A clean caught-up edge resets `redrive_attempt` to 0 (§ 4.3).
async fn perform_redrive_backoff(slot: &ResidentSlot, account_id: &str) {
    let attempt = slot.redrive_attempt.load(Ordering::SeqCst);
    let backoff = redrive_backoff_for_attempt(attempt);
    sleep_redrive_backoff(account_id, backoff, attempt).await;
    slot.redrive_attempt
        .store(attempt.saturating_add(1), Ordering::SeqCst);
    slot.redrive_total.fetch_add(1, Ordering::SeqCst);
}

async fn sleep_redrive_backoff(account_id: &str, base: Duration, attempt: u32) {
    tokio::time::sleep(jittered_backoff(account_id, base, attempt)).await;
}

fn jittered_backoff(account_id: &str, base: Duration, attempt: u32) -> Duration {
    let millis = u64::try_from(base.as_millis()).unwrap_or(u64::MAX);
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    account_id.hash(&mut hasher);
    attempt.hash(&mut hasher);
    let bucket = hasher.finish() % 41;
    let percent = 80 + bucket;
    Duration::from_millis(millis.saturating_mul(percent) / 100)
}

async fn mark_initial_sync_completed_once(
    write_db: &WriteDbState,
    account_id: &str,
) -> Result<bool, String> {
    let aid = account_id.to_string();
    write_db
        .with_write(move |conn| {
            let completed = conn
                .query_row(
                    "SELECT initial_sync_completed FROM accounts WHERE id = ?1",
                    rusqlite::params![aid],
                    |row| row.get::<_, i64>(0),
                )
                .map(|value| value != 0)
                .map_err(|error| format!("read initial_sync_completed: {error}"))?;
            if !completed {
                sync::pipeline::mark_initial_sync_completed(conn, &aid)?;
            }
            Ok(completed)
        })
        .await
}

/// Seconds between two `last_sync_at` writes: the resident consumer catches
/// up after every hot poll, every few seconds.
const LAST_SYNC_RESOLUTION_SECS: i64 = 30;

async fn record_last_sync(write_db: &WriteDbState, account_id: &str) {
    let aid = account_id.to_string();
    let now = jiff::Timestamp::now().as_second();
    if let Err(error) = write_db
        .with_write(move |conn| {
            conn.execute(
                "UPDATE accounts SET last_sync_at = ?1 \
                 WHERE id = ?2 AND (last_sync_at IS NULL OR last_sync_at <= ?1 - ?3)",
                rusqlite::params![now, aid, LAST_SYNC_RESOLUTION_SECS],
            )
            .map(|_| ())
            .map_err(|error| error.to_string())
        })
        .await
    {
        log::warn!("record last_sync_at for {account_id}: {error}");
    }
}

fn repush_full_reconcile(inner: &ResidentEngineInner, account_id: &str) {
    inner.engine.engine().invalidation_sink().push(
        AccountId(account_id.to_string()),
        WatchEvent::Invalidated {
            hint: InvalidationHint {
                source: PushSource::Coalesced,
                payload: HintPayload::Unknown,
            },
        },
    );
}

/// Cadence for the inbox and the focused folder of a Graph account. Graph
/// has no push a desktop client can receive (webhooks need a public
/// endpoint; EWS streaming is being retired), and its delta query on an
/// unchanged folder is a few hundred bytes, so a short re-read is how a
/// change made on another machine shows here within seconds.
///
/// Outlook's limit (10,000 requests per 10 minutes) is per app and mailbox,
/// so every machine sharing the mailbox draws from it: four machines at
/// 2 s for two hot folders plus 6 s for the five others make about 4,400.
///
/// Gmail and JMAP accounts whose push could not be set up are re-read the
/// same way, one account-wide delta per tick (Gmail `history.list` costs 2
/// of the 6,000 quota units a user may spend per minute).
pub const DEFAULT_HOT_POLL_INTERVAL: Duration = Duration::from_secs(2);

/// Accepted range for the user's mail check setting, in seconds.
const HOT_POLL_SETTING_RANGE: std::ops::RangeInclusive<u64> = 2..=300;

/// The other system folders are re-read every this many hot ticks.
const COLD_FOLDER_TICKS: u32 = 3;

/// Longest gap the cadence stretches to while the provider keeps throttling.
const HOT_POLL_BACKOFF_CAP: Duration = Duration::from_secs(120);

/// Unthrottled ticks at a stretched cadence before it halves back.
const HOT_POLL_CALM_TICKS: u32 = 10;

/// Cadence for the stored `mail_check_interval` value (seconds), or the
/// default when it is missing or out of range.
#[must_use]
pub fn hot_poll_interval_from_setting(value: Option<&str>) -> Duration {
    value
        .and_then(|seconds| seconds.trim().parse::<u64>().ok())
        .filter(|seconds| HOT_POLL_SETTING_RANGE.contains(seconds))
        .map_or(DEFAULT_HOT_POLL_INTERVAL, Duration::from_secs)
}

/// Whether an account needs `hot_poll_loop`: Graph has no push a desktop
/// client can receive, Gmail and JMAP only when their push did not come up,
/// IMAP never (IDLE covers it).
fn needs_hot_poll(provider: ConduitProviderKind, push_live: bool) -> bool {
    match provider {
        ConduitProviderKind::Graph => true,
        ConduitProviderKind::Gmail | ConduitProviderKind::Jmap => !push_live,
        ConduitProviderKind::Imap => false,
    }
}

/// Stretch of the hot cadence. Each tick that finds the account throttled
/// doubles it, up to `HOT_POLL_BACKOFF_CAP`; every `HOT_POLL_CALM_TICKS`
/// calm ticks halve it again.
#[derive(Debug)]
struct HotPollBackoff {
    factor: u32,
    calm_ticks: u32,
}

impl HotPollBackoff {
    fn new() -> Self {
        Self {
            factor: 1,
            calm_ticks: 0,
        }
    }

    fn interval(&self, base: Duration) -> Duration {
        base.saturating_mul(self.factor)
            .min(HOT_POLL_BACKOFF_CAP.max(base))
    }

    fn throttled(&mut self, base: Duration) {
        self.calm_ticks = 0;
        if self.interval(base) < HOT_POLL_BACKOFF_CAP {
            self.factor = self.factor.saturating_mul(2);
        }
    }

    fn calm(&mut self) {
        if self.factor == 1 {
            return;
        }
        self.calm_ticks += 1;
        if self.calm_ticks >= HOT_POLL_CALM_TICKS {
            self.factor /= 2;
            self.calm_ticks = 0;
        }
    }
}

async fn hot_poll_loop(
    inner: Arc<ResidentEngineInner>,
    slot: Arc<ResidentSlot>,
    account_id: String,
) {
    let account = AccountId(account_id);
    let mut interval_rx = inner.hot_poll_interval.subscribe();
    let mut backoff = HotPollBackoff::new();
    let per_folder = slot.provider == ConduitProviderKind::Graph;
    let inbox = slot
        .containers
        .role_target(&NamespaceAttribution::Personal, FolderRole::Inbox)
        .map(str::to_string);
    let cold: Vec<String> = slot
        .containers
        .personal_system_folders()
        .into_iter()
        .filter(|native| Some(native) != inbox.as_ref())
        .collect();
    let mut tick: u32 = 0;
    loop {
        let base = *interval_rx.borrow_and_update();
        tokio::select! {
            () = slot.cancel.cancelled() => return,
            changed = interval_rx.changed() => {
                if changed.is_err() {
                    return;
                }
                continue;
            }
            () = tokio::time::sleep(backoff.interval(base)) => {}
        }
        if let Some(wait) = inner.engine.engine().account_throttle_wait(&account) {
            backoff.throttled(base);
            log::info!(
                "hot poll for account {} throttled; next check in {:?}",
                account.0,
                wait.max(backoff.interval(base))
            );
            tokio::select! {
                () = slot.cancel.cancelled() => return,
                () = tokio::time::sleep(wait) => {}
            }
            continue;
        }
        backoff.calm();
        if !per_folder {
            inner.health.start(&account.0);
            invalidate_account(&inner, &account, account_mail_scope(slot.provider));
            continue;
        }
        // Graph can stall before its first inbox page while other folders
        // continue to report success. The inbox has a dedicated mail cursor.
        if let Some(native) = &inbox {
            inner.health.start_folder(
                &account.0,
                CursorScope::FolderType {
                    folder: FolderId(native.clone()),
                    ty: ObjectType::Email,
                },
            );
        }
        tick = tick.wrapping_add(1);
        let focused = slot
            .focused_folder
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
            .filter(|native| Some(native) != inbox.as_ref());
        let cold_due = tick.is_multiple_of(COLD_FOLDER_TICKS);
        let cold_folders = cold
            .iter()
            .filter(|native| cold_due && Some(*native) != focused.as_ref())
            .cloned();
        for native in inbox
            .iter()
            .chain(focused.iter())
            .cloned()
            .chain(cold_folders)
        {
            invalidate_folder(&inner, &account, native);
        }
    }
}

/// How often Outlook's category list (names and colours) is re-read. A
/// category's colour is not a message change, so no delta ever reports it.
/// One request per tick, so 15 s costs 40 per machine per 10 minutes.
const CATEGORY_REFRESH_INTERVAL: Duration = Duration::from_secs(15);

async fn category_refresh_loop(
    inner: Arc<ResidentEngineInner>,
    slot: Arc<ResidentSlot>,
    account_id: String,
) {
    let account = AccountId(account_id.clone());
    loop {
        tokio::select! {
            () = slot.cancel.cancelled() => return,
            () = tokio::time::sleep(CATEGORY_REFRESH_INTERVAL) => {}
        }
        match super::auxiliary::graph::import_master_categories(
            &inner.engine.engine(),
            &account,
            &inner.write_db,
            &account_id,
        )
        .await
        {
            Ok(true) => slot.mutation_signal.notify_one(),
            Ok(false) => {}
            Err(error) => {
                log::warn!("Graph master category sync failed for account {account_id}: {error}");
            }
        }
    }
}

/// How often the signature table is checked for a change to send to the
/// mailbox. The check reads the table only, so a signature edited here
/// reaches the mailbox within this delay at no cost when nothing changed.
/// Interval between pending-change checks for mailbox app-data sync
/// (signatures, templates, rules, smart folders and extensions).
const APP_DATA_PUSH_INTERVAL: Duration = Duration::from_secs(20);

/// Every this many checks the hidden mailbox folder is listed in one batched
/// call whatever the local tables hold, to pick up edits written by another
/// Courly: once every five minutes. Template and signature metadata is checked once a minute.
const APP_DATA_PULL_EVERY: u32 = 15;

async fn app_data_sync_loop(
    inner: Arc<ResidentEngineInner>,
    slot: Arc<ResidentSlot>,
    account_id: String,
) {
    let mut signature_revisions = None;
    let mut card_revision = None;
    let mut checks: u32 = 0;
    // After a failure the mailbox is left alone until the next full pass,
    // so a store that refuses writes is not asked again every few seconds.
    let mut failed = false;
    loop {
        let full_pass = checks.is_multiple_of(APP_DATA_PULL_EVERY);
        checks = checks.wrapping_add(1);
        if slot.provider == ConduitProviderKind::Graph {
            match super::mailbox_cards::sync(
                &inner.engine.engine(),
                &account_id,
                &inner.read_db,
                &inner.write_db,
                &mut card_revision,
                checks % 3 == 1,
            )
            .await
            {
                Ok(true) => slot.mutation_signal.notify_one(),
                Ok(false) => {}
                Err(error) => log::warn!("card sync failed: {error}"),
            }
        }
        if failed && !full_pass {
            tokio::select! {
                () = slot.cancel.cancelled() => return,
                () = tokio::time::sleep(APP_DATA_PUSH_INTERVAL) => {}
            }
            continue;
        }
        let only_if_pending = !full_pass;
        failed = false;
        match super::mailbox_sync::sync_account_app_data(
            &inner.engine.engine(),
            &account_id,
            &inner.read_db,
            &inner.write_db,
            super::mailbox_sync::Poll {
                only_if_pending,
                metadata: checks % 3 == 1,
                templates: super::mailbox_sync::template_access(&inner.app_data_dir, false).await,
            },
            &mut signature_revisions,
        )
        .await
        {
            Ok(outcome) if outcome.local_changed => slot.mutation_signal.notify_one(),
            Ok(_) => {}
            Err(error) => {
                failed = true;
                log::warn!("Mailbox app-data sync failed for account {account_id}: {error}");
            }
        }
        tokio::select! {
            () = slot.cancel.cancelled() => return,
            () = tokio::time::sleep(APP_DATA_PUSH_INTERVAL) => {}
        }
    }
}

/// Ask the engine's reconciler to re-read one mail folder now.
fn invalidate_folder(inner: &ResidentEngineInner, account: &AccountId, native: String) {
    inner.engine.engine().invalidation_sink().push(
        account.clone(),
        WatchEvent::Invalidated {
            hint: InvalidationHint {
                source: PushSource::Coalesced,
                payload: HintPayload::SpecificCursorScope(CursorScope::FolderType {
                    folder: FolderId(native),
                    ty: ObjectType::Email,
                }),
            },
        },
    );
}

/// Cursor that carries an account's whole mail delta: Gmail keeps one
/// history id for the account, JMAP one `Email` state.
fn account_mail_scope(provider: ConduitProviderKind) -> CursorScope {
    match provider {
        ConduitProviderKind::Jmap => CursorScope::Type(ObjectType::Email),
        ConduitProviderKind::Gmail | ConduitProviderKind::Graph | ConduitProviderKind::Imap => {
            CursorScope::Account
        }
    }
}

/// Ask the engine's reconciler for one account-wide mail delta now.
fn invalidate_account(inner: &ResidentEngineInner, account: &AccountId, scope: CursorScope) {
    inner.engine.engine().invalidation_sink().push(
        account.clone(),
        WatchEvent::Invalidated {
            hint: InvalidationHint {
                source: PushSource::Coalesced,
                payload: HintPayload::SpecificCursorScope(scope),
            },
        },
    );
}

/// Minimum gap between two `MailboxChanged` frames for one account. An
/// initial sync writes hundreds of batches; without the gap the UI would
/// re-query the thread list several times a second for the whole import.
const MAILBOX_CHANGED_MIN_GAP: Duration = Duration::from_secs(1);

async fn mailbox_changed_loop(
    inner: Arc<ResidentEngineInner>,
    cancel: CancellationToken,
    account_id: String,
    signal: Arc<tokio::sync::Notify>,
) {
    loop {
        tokio::select! {
            () = cancel.cancelled() => return,
            () = signal.notified() => {}
        }
        let notif = Notification::MailboxChanged(MailboxChanged {
            account_id: account_id.clone(),
            service_generation: inner.service_generation,
        });
        if let Err(error) = inner.notification_tx.send(notif).await {
            log::debug!("emit mailbox changed for {account_id}: {error}");
        }
        if let Some(hook) = inner.mailbox_changed_hook.get() {
            hook();
        }
        tokio::select! {
            () = cancel.cancelled() => return,
            () = tokio::time::sleep(MAILBOX_CHANGED_MIN_GAP) => {}
        }
    }
}

async fn emit_push_event(inner: &ResidentEngineInner, account_id: &str) {
    let notif = Notification::PushEvent(PushEvent {
        account_id: account_id.to_string(),
        service_generation: inner.service_generation,
    });
    if let Err(error) = inner.notification_tx.send(notif).await {
        log::debug!("emit push event for {account_id}: {error}");
    }
}

async fn resident_aux_loop(
    inner: Arc<ResidentEngineInner>,
    cancel: CancellationToken,
    account_id: String,
    provider: ConduitProviderKind,
) {
    // Snapshot BEFORE the initial delay. The consumer's first caught-up
    // edge marks `initial_sync_completed` within a couple of seconds -
    // ahead of the 5s initial-delay tick - so a fresh read at tick time
    // always says "completed" for a newly added account and the initial
    // aux branch (Graph contacts + master-category import, JMAP initial
    // contacts) becomes dead code. The attach-time snapshot decides
    // whether the FIRST pass is the initial one; every later pass is a
    // delta pass by construction (task-local flip below), matching the
    // legacy runner which read the marker before each kick and set it
    // after the initial pass ran.
    let mut initial_sync_completed = read_initial_sync_completed(&inner.read_db, &account_id)
        .await
        .unwrap_or(false);
    let mut delay = RESIDENT_AUX_INITIAL_DELAY;
    loop {
        tokio::select! {
            () = cancel.cancelled() => return,
            () = tokio::time::sleep(delay) => {}
        }
        delay = RESIDENT_AUX_CADENCE;
        if cancel.is_cancelled() {
            return;
        }
        run_aux_pass(
            ResidentEngine {
                inner: Arc::clone(&inner),
            },
            &account_id,
            provider,
            initial_sync_completed,
        )
        .await;
        initial_sync_completed = true;
    }
}

async fn reconcile_loop(
    inner: Arc<ResidentEngineInner>,
    slot: Arc<ResidentSlot>,
    account_id: String,
) {
    let mut delay = RESIDENT_RECONCILE_INITIAL_DELAY;
    loop {
        tokio::select! {
            () = slot.cancel.cancelled() => return,
            () = tokio::time::sleep(delay) => {}
        }
        delay = RESIDENT_RECONCILE_CADENCE;
        run_reconcile_pass(&inner, &slot, &account_id).await;
    }
}

async fn run_reconcile_pass(inner: &ResidentEngineInner, slot: &ResidentSlot, account_id: &str) {
    match super::reconcile::reconcile_graph_mail(
        &inner.engine.engine(),
        &inner.stores,
        account_id,
        &slot.containers,
    )
    .await
    {
        Ok(report) => {
            log::info!(
                "reconcile {account_id}: removed {} message(s) gone from the server, \
                 {} server message(s) not held locally, {} of them fetched",
                report.removed,
                report.missing,
                report.fetched
            );
            if report.removed > 0 || report.fetched > 0 {
                slot.mutation_signal.notify_one();
            }
        }
        Err(error) => log::warn!("reconcile {account_id} skipped: {error}"),
    }
}

async fn run_aux_pass(
    resident: ResidentEngine,
    account_id: &str,
    provider: ConduitProviderKind,
    initial_sync_completed: bool,
) {
    let gmail_resident = resident.clone();
    let inner = &resident.inner;
    let result: Result<(), String> = match provider {
        // B15d: shared-owner email is projected while containers are
        // persisted. ShareNotification polling had no user-visible effect.
        ConduitProviderKind::Jmap => Ok(()),
        ConduitProviderKind::Graph => {
            super::auxiliary::graph::run_graph_auxiliary_sync(
                &inner.engine.engine(),
                account_id,
                &inner.read_db,
                &inner.write_db,
                initial_sync_completed,
            )
            .await
        }
        ConduitProviderKind::Gmail => {
            async {
                super::gmail_signatures::sync_gmail_signatures(
                    gmail_resident,
                    account_id,
                    &inner.read_db,
                    &inner.write_db,
                )
                .await?;
                Ok(())
            }
            .await
        }
        ConduitProviderKind::Imap => Ok(()),
    };
    if let Err(error) = result {
        log::warn!("resident auxiliary pass for {account_id} skipped: {error}");
    }
    let cycle = next_contact_pull_cycle(inner, account_id, provider).await;
    if super::contacts::pull::should_pull_on_cycle(provider, cycle) {
        match super::contacts::pull::run_contact_pull(
            &inner.engine.engine(),
            account_id,
            provider,
            &inner.write_db,
        )
        .await
        {
            Ok(count) => log::info!("resident contact pull for {account_id}: {count} address(es)"),
            Err(error) => log::warn!("resident contact pull for {account_id} skipped: {error}"),
        }
    }
    let group_cycle = next_group_pull_cycle(inner, account_id).await;
    if super::contacts::groups::should_pull_groups_on_cycle(group_cycle)
        && let Err(error) = super::contacts::groups::run_group_pull(
            &inner.engine.engine(),
            account_id,
            &inner.write_db,
        )
        .await
    {
        log::warn!("resident directory-group pull for {account_id} skipped: {error}");
    }
}

/// The auxiliary loop wakes every five minutes. Keep contact refreshes at
/// their established per-source budget: JMAP every pass, Graph/CardDAV every
/// fifth pass, and Google every twentieth pass. The first (zero) cycle always
/// pulls, which is important for a newly attached resident account.
///
/// The counter is DB-backed (keyed `(account_id, source)` in the `settings`
/// table, § 5.3) so the cadence survives a service restart - without it a
/// restart would reset every source to cycle 0 and force an immediate Gmail
/// contact pull instead of honoring its ~100 min budget - and there is no
/// in-memory per-account map to prune on detach. A read/write failure returns
/// cycle 0, which conservatively forces a pull rather than silently starving
/// contacts.
async fn next_contact_pull_cycle(
    inner: &ResidentEngineInner,
    account_id: &str,
    provider: ConduitProviderKind,
) -> u32 {
    let account_id = account_id.to_string();
    let source = provider.as_str();
    inner
        .write_db
        .with_write(move |conn| {
            db::db::queries_extra::next_contact_pull_cycle_sync(conn, &account_id, source)
        })
        .await
        .unwrap_or_else(|error| {
            log::debug!("contact pull cycle counter unavailable, forcing pull: {error}");
            0
        })
}

async fn next_group_pull_cycle(inner: &ResidentEngineInner, account_id: &str) -> u32 {
    let account_id = account_id.to_string();
    inner
        .write_db
        .with_write(move |conn| {
            db::db::queries_extra::next_contact_pull_cycle_sync(
                conn,
                &account_id,
                super::contacts::groups::DIRECTORY_GROUP_CYCLE_SOURCE,
            )
        })
        .await
        .unwrap_or_else(|error| {
            log::debug!("directory-group pull cycle counter unavailable, forcing pull: {error}");
            0
        })
}

async fn read_initial_sync_completed(
    read_db: &ReadDbState,
    account_id: &str,
) -> Result<bool, String> {
    let aid = account_id.to_string();
    read_db
        .with_read(move |conn| {
            conn.query_row(
                "SELECT initial_sync_completed FROM accounts WHERE id = ?1",
                rusqlite::params![aid],
                |row| row.get::<_, i64>(0),
            )
            .map(|value| value != 0)
            .map_err(|error| format!("read initial_sync_completed: {error}"))
        })
        .await
}

#[cfg(test)]
mod tests {
    use super::{
        ConduitProviderKind, CursorScope, DEFAULT_HOT_POLL_INTERVAL, Duration, FolderId,
        HOT_POLL_BACKOFF_CAP, HOT_POLL_CALM_TICKS, HotPollBackoff, ObjectType, account_mail_scope,
        hot_poll_interval_from_setting, needs_hot_poll, terminal_retry_backoff_for_attempt,
    };

    #[test]
    fn terminal_failures_retry_with_a_capped_doubling_delay() {
        assert_eq!(
            terminal_retry_backoff_for_attempt(0),
            Duration::from_secs(30)
        );
        assert_eq!(
            terminal_retry_backoff_for_attempt(1),
            Duration::from_secs(60)
        );
        assert_eq!(
            terminal_retry_backoff_for_attempt(5),
            Duration::from_secs(15 * 60)
        );
        assert_eq!(
            terminal_retry_backoff_for_attempt(40),
            Duration::from_secs(15 * 60)
        );
    }

    fn index_after(source: &str, needle: &str, after: usize) -> usize {
        source[after..]
            .find(needle)
            .map(|offset| offset + after)
            .unwrap_or_else(|| panic!("missing resident teardown step {needle:?}"))
    }

    #[test]
    fn resident_slot_teardown_unsubscribes_and_detaches() {
        let source = include_str!("resident.rs");
        let detach = source
            .find("pub async fn detach_account")
            .expect("detach_account exists");
        let cancel = index_after(source, "slot.cancel.cancel()", detach);
        let abort_aux = index_after(source, "slot.aux_task.lock().await.take()", cancel);
        let abort_control = index_after(source, "slot.control_task.lock().await.take()", abort_aux);
        let unregister = index_after(source, "ingress.unregister_account", abort_control);
        let unsubscribe = index_after(source, "unsubscribe_push", unregister);
        let engine_detach = index_after(source, ".detach(&account)", unsubscribe);
        let await_consumer = index_after(source, "task.await", engine_detach);

        assert!(
            cancel < abort_aux
                && abort_aux < abort_control
                && abort_control < unregister
                && unregister < unsubscribe
                && unsubscribe < engine_detach
                && engine_detach < await_consumer,
            "resident detach must cancel, abort aux/control, unregister ingress, unsubscribe push, detach engine, then await the consumer task",
        );
        assert_eq!(
            source[detach..await_consumer]
                .matches(".unsubscribe_push(")
                .count(),
            1,
            "resident detach should call unsubscribe_push exactly once",
        );
    }

    /// Obstacles H, I, and R: a Graph shared-mailbox scope cannot carry a
    /// delegated change subscription and a `Folder` scope (every public
    /// folder) is `Unsupported(PushSubscribe)`. `push_subscribe` rejects the
    /// WHOLE request if any scope is unsubscribable, so one namespaced scope
    /// in the set would turn push off for the entire account.
    #[test]
    fn push_subscribe_scopes_excludes_public_and_graph_shared() {
        use conduit_types::{
            Container, ContainerId, ContainerKind, ContainerNamespace, MailboxId, ProtocolKind,
            Provenance,
        };

        fn container(
            provider: ProtocolKind,
            native: &str,
            namespace: ContainerNamespace,
            owner: Option<&str>,
        ) -> Container {
            Container::new(
                ContainerId(native.to_string()),
                ContainerKind::Folder,
                None,
                Provenance {
                    provider,
                    kind: ContainerKind::Folder,
                    native: native.to_string(),
                },
                native.to_string(),
                None,
            )
            .with_namespace(namespace)
            .with_owner(owner.map(|owner| MailboxId(owner.to_string())))
            .with_owner_local_id(owner.map(|_| native.to_string()))
        }

        let graph = [
            container(
                ProtocolKind::Graph,
                "AAMkPersonal",
                ContainerNamespace::Personal,
                None,
            ),
            container(
                ProtocolKind::Graph,
                "AAMkShared",
                ContainerNamespace::Shared,
                Some("alice@example.test"),
            ),
            container(
                ProtocolKind::Graph,
                "pf-notices",
                ContainerNamespace::Public,
                None,
            ),
        ];
        let (_, _, index) = super::super::containers::build_container_rows("acct", &graph)
            .expect("graph containers classify");
        let scopes = super::push_subscribe_scopes(ConduitProviderKind::Graph, &index);
        assert_eq!(
            scopes,
            vec![CursorScope::FolderType {
                folder: FolderId("AAMkPersonal".to_string()),
                ty: ObjectType::Email,
            }],
            "only the personal Graph folder may carry a subscription"
        );

        // IMAP IDLE is per-folder, so a shared folder IS subscribable there.
        let imap = [
            container(
                ProtocolKind::Imap,
                "Work",
                ContainerNamespace::Personal,
                None,
            ),
            container(
                ProtocolKind::Imap,
                "#user/alice/INBOX",
                ContainerNamespace::Shared,
                Some("alice"),
            ),
        ];
        let (_, _, index) = super::super::containers::build_container_rows("acct", &imap)
            .expect("imap containers classify");
        let scopes = super::push_subscribe_scopes(ConduitProviderKind::Imap, &index);
        assert!(scopes.contains(&CursorScope::Folder(FolderId("Work".to_string()))));
        assert!(scopes.contains(&CursorScope::Folder(FolderId(
            "#user/alice/INBOX".to_string()
        ))));
    }

    /// JMAP push subscribes per data type, so the request must name the
    /// Email and Mailbox cursors; an `Account` scope maps to none and the
    /// whole subscription is refused. Gmail keeps its account-wide watch.
    #[test]
    fn push_subscribe_scopes_name_each_providers_push_cursors() {
        let (_, _, index) = super::super::containers::build_container_rows("acct", &[])
            .expect("empty containers classify");
        assert_eq!(
            super::push_subscribe_scopes(ConduitProviderKind::Jmap, &index),
            vec![
                CursorScope::Type(ObjectType::Email),
                CursorScope::Type(ObjectType::Mailbox),
            ]
        );
        assert_eq!(
            super::push_subscribe_scopes(ConduitProviderKind::Gmail, &index),
            vec![CursorScope::Account]
        );
    }

    /// The per-kick slot rebuild (detach + reattach, the only channel a
    /// post-attach IMAP ACL grant surfaces through) runs ONLY for IMAP and
    /// ONLY when the server advertised a foreign namespace at open. A
    /// personal-only IMAP server never rebuilds (this tripled the
    /// imap_steady_state_delta budget); an unreadable capability snapshot
    /// fails toward rebuilding.
    #[test]
    fn kick_rebuild_gates_on_provider_and_foreign_namespace() {
        use super::should_rebuild_slot_on_kick;

        assert!(should_rebuild_slot_on_kick(
            ConduitProviderKind::Imap,
            Some(true)
        ));
        assert!(!should_rebuild_slot_on_kick(
            ConduitProviderKind::Imap,
            Some(false)
        ));
        assert!(should_rebuild_slot_on_kick(ConduitProviderKind::Imap, None));
        for provider in [
            ConduitProviderKind::Jmap,
            ConduitProviderKind::Graph,
            ConduitProviderKind::Gmail,
        ] {
            assert!(!should_rebuild_slot_on_kick(provider, Some(true)));
            assert!(!should_rebuild_slot_on_kick(provider, None));
        }
    }

    #[test]
    fn mail_check_setting_falls_back_to_the_default_outside_its_range() {
        assert_eq!(
            hot_poll_interval_from_setting(Some("15")),
            Duration::from_secs(15)
        );
        assert_eq!(
            hot_poll_interval_from_setting(Some(" 60 ")),
            Duration::from_secs(60)
        );
        for stored in [
            None,
            Some(""),
            Some("0"),
            Some("1"),
            Some("301"),
            Some("fast"),
        ] {
            assert_eq!(
                hot_poll_interval_from_setting(stored),
                DEFAULT_HOT_POLL_INTERVAL,
                "{stored:?}"
            );
        }
    }

    #[test]
    fn hot_poll_runs_where_no_push_reaches_the_app() {
        assert!(needs_hot_poll(ConduitProviderKind::Graph, true));
        assert!(needs_hot_poll(ConduitProviderKind::Graph, false));
        for provider in [ConduitProviderKind::Gmail, ConduitProviderKind::Jmap] {
            assert!(needs_hot_poll(provider, false));
            assert!(!needs_hot_poll(provider, true));
        }
        assert!(!needs_hot_poll(ConduitProviderKind::Imap, false));
    }

    #[test]
    fn account_wide_polls_target_the_cursor_holding_the_mail_delta() {
        assert_eq!(
            account_mail_scope(ConduitProviderKind::Gmail),
            CursorScope::Account
        );
        assert_eq!(
            account_mail_scope(ConduitProviderKind::Jmap),
            CursorScope::Type(ObjectType::Email)
        );
    }

    #[test]
    fn throttling_stretches_the_cadence_to_the_cap_then_calm_restores_it() {
        let base = Duration::from_secs(2);
        let mut backoff = HotPollBackoff::new();
        assert_eq!(backoff.interval(base), base);

        let mut stretched = Vec::new();
        for _ in 0..8 {
            backoff.throttled(base);
            stretched.push(backoff.interval(base).as_secs());
        }
        assert_eq!(stretched, [4, 8, 16, 32, 64, 120, 120, 120]);

        for _ in 0..HOT_POLL_CALM_TICKS - 1 {
            backoff.calm();
        }
        assert_eq!(backoff.interval(base), HOT_POLL_BACKOFF_CAP);
        backoff.calm();
        assert_eq!(backoff.interval(base), Duration::from_secs(64));

        for _ in 0..HOT_POLL_CALM_TICKS * 10 {
            backoff.calm();
        }
        assert_eq!(backoff.interval(base), base);
    }

    #[test]
    fn a_slow_base_cadence_is_never_shortened_by_the_cap() {
        let base = Duration::from_secs(300);
        let mut backoff = HotPollBackoff::new();
        backoff.throttled(base);
        assert_eq!(backoff.interval(base), base);
    }
}

#[path = "private_preferences.rs"]
mod private_preferences;
