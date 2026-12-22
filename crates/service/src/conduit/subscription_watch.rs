//! Keep early Exchange plan warnings separate from a real mailbox refusal.
//! A plan can be deleted while the directory account remains enabled. Old
//! plans also survive licence changes, so verify mailbox access before
//! raising an outage from directory data alone.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::Duration;

use conduit_net::TokenSource;
use service_api::{Notification, SubscriptionStateNotification};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::boot_progress::NotificationSender;

const PLANS_URL: &str =
    "https://graph.microsoft.com/v1.0/me?$select=accountEnabled,assignedLicenses,assignedPlans";
const INBOX_URL: &str = "https://graph.microsoft.com/v1.0/me/mailFolders/inbox?$select=id";
const REFUSED: &str = SubscriptionStateNotification::MAILBOX_REFUSED;
/// The engine refreshes an expired token as it starts syncing; the watch
/// waits for that instead of refreshing on its own.
const START_DELAY: Duration = Duration::from_secs(45);
const TOKEN_RETRY_DELAY: Duration = Duration::from_secs(60);
/// A plan passes through a transient state while a licence is being
/// changed: an account is only reported at risk when a second check, this
/// long after the first, still says so.
const CONFIRM_DELAY: Duration = Duration::from_secs(300);
const CHECK_EVERY: Duration = Duration::from_secs(3600);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);

/// The state of a plan that works.
const ENABLED: &str = "Enabled";
/// States of a plan whose subscription lapsed, soonest first: in its grace
/// period, then disabled, then locked.
const LAPSED: &[&str] = &["Warning", "Suspended", "LockedOut"];

struct Watch {
    source: Arc<dyn TokenSource>,
    refused: mpsc::Sender<()>,
}

type Sources = Mutex<HashMap<String, Watch>>;

fn sources() -> &'static Sources {
    static SOURCES: OnceLock<Sources> = OnceLock::new();
    SOURCES.get_or_init(Mutex::default)
}

fn notifier() -> &'static Mutex<Option<(NotificationSender, u32)>> {
    static NOTIFIER: OnceLock<Mutex<Option<(NotificationSender, u32)>>> = OnceLock::new();
    NOTIFIER.get_or_init(Mutex::default)
}

/// Fired when the Service shuts down: every watch stops.
fn stopped() -> &'static CancellationToken {
    static STOPPED: OnceLock<CancellationToken> = OnceLock::new();
    STOPPED.get_or_init(CancellationToken::new)
}

/// Where the watch reports what it finds. Set once by the resident engine.
pub(crate) fn set_notifier(sender: NotificationSender, service_generation: u32) {
    *notifier().lock().unwrap_or_else(PoisonError::into_inner) = Some((sender, service_generation));
}

/// Stop every watch and let go of what they hold. The notifier is a sender
/// of the outbound queue and each token source holds the database writer:
/// kept here, in statics that outlive everything, they left the queue open
/// and the Service waiting on it forever after the app had quit.
pub(crate) fn shutdown() {
    stopped().cancel();
    notifier()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take();
    sources()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clear();
}

/// A terminal mail sync error is evidence in its own right. Coalesce
/// concurrent folder failures without blocking the change-stream consumer.
pub(crate) fn observe_error(account_id: &str, error: &conduit_types::AccountError) {
    use conduit_types::{AccessErrorKind, AccountErrorKind};
    if !matches!(
        error.kind(),
        AccountErrorKind::Authorization(AccessErrorKind::MailboxNotLicensed)
    ) {
        return;
    }
    if let Some(watch) = sources()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(account_id)
    {
        let _ = watch.refused.try_send(());
    }
}

/// Startup can fail before the stream consumer is attached. Keep the
/// stable message key instead of handing a debug dump to the UI.
pub(crate) fn attach_error(account_id: &str, error: &conduit_sync::Error) -> Option<String> {
    if let conduit_sync::Error::Account(cause) = error {
        observe_error(account_id, cause);
        return Some(cause.message_key().to_string());
    }
    None
}

pub(crate) fn unwatch(account_id: &str) {
    sources()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(account_id);
}

pub(crate) fn watch(account_id: String, source: Arc<dyn TokenSource>) {
    if stopped().is_cancelled() {
        return;
    }
    let Ok(runtime) = tokio::runtime::Handle::try_current() else {
        log::warn!("[subscription] {account_id}: no runtime, not watched");
        return;
    };
    let (refused, mut signals) = mpsc::channel(1);
    {
        let mut watches = sources().lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(watch) = watches.get_mut(&account_id) {
            watch.source = source;
            return;
        }
        watches.insert(account_id.clone(), Watch { source, refused });
    }
    runtime.spawn(async move {
        let mut state = WatchState::default();
        let mut due = tokio::time::Instant::now() + START_DELAY;
        loop {
            let checked = tokio::select! {
                () = stopped().cancelled() => return,
                signal = signals.recv() => {
                    if signal.is_none() { return; }
                    if state.blocked { continue; }
                    Check::Refused
                }
                () = tokio::time::sleep_until(due) => tokio::select! {
                    () = stopped().cancelled() => return,
                    checked = check(&account_id, state.blocked) => checked,
                },
            };
            if signals.is_closed() {
                return;
            }
            let (wait, update) = state.observe(checked);
            if let Some(status) = update {
                report(&account_id, status != ENABLED, &status).await;
            }
            due = tokio::time::Instant::now() + wait;
        }
    });
}

#[derive(Default)]
struct WatchState {
    blocked: bool,
    reported_at_risk: bool,
    suspected: bool,
    token_refused: bool,
}

impl WatchState {
    fn observe(&mut self, checked: Check) -> (Duration, Option<String>) {
        match checked {
            Check::Refused => {
                // Repeat after startup in case the first event reached the splash screen.
                let wait = if self.blocked {
                    CONFIRM_DELAY
                } else {
                    START_DELAY
                };
                self.blocked = true;
                self.reported_at_risk = true;
                self.suspected = false;
                (wait, Some(REFUSED.to_owned()))
            }
            Check::TokenRefused if !self.token_refused => {
                self.token_refused = true;
                (TOKEN_RETRY_DELAY, None)
            }
            Check::Removed | Check::TokenRefused | Check::Unknown if self.blocked => {
                (CONFIRM_DELAY, Some(REFUSED.to_owned()))
            }
            Check::Removed | Check::TokenRefused | Check::Unknown => (CHECK_EVERY, None),
            Check::Exchange(state) => {
                self.token_refused = false;
                self.blocked = false;
                let at_risk = LAPSED.contains(&state.as_str());
                if at_risk && !self.suspected && !self.reported_at_risk {
                    self.suspected = true;
                    return (CONFIRM_DELAY, None);
                }
                self.suspected = false;
                self.reported_at_risk = at_risk;
                // Replay healthy state too: a service restart loses local watch state.
                (CHECK_EVERY, Some(state))
            }
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Check {
    Refused,
    Removed,
    /// The state of the account's Exchange plan.
    Exchange(String),
    /// The token was refused: the engine has not refreshed it yet, or the
    /// account needs signing in again, which the sync reports on its own.
    TokenRefused,
    /// No answer, or one that says nothing about Exchange.
    Unknown,
}

async fn check(account_id: &str, blocked: bool) -> Check {
    let source = sources()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(account_id)
        .map(|watch| Arc::clone(&watch.source));
    let Some(source) = source else {
        return Check::Unknown;
    };
    let token = match source.current().await {
        Ok(token) => token,
        Err(error) => {
            log::warn!("[subscription] {account_id}: no token: {error}");
            return Check::Unknown;
        }
    };
    let http = match reqwest::Client::builder().timeout(REQUEST_TIMEOUT).build() {
        Ok(http) => http,
        Err(error) => {
            log::warn!("[subscription] {account_id}: no HTTP client: {error}");
            return Check::Unknown;
        }
    };
    let plan = query(account_id, &http, PLANS_URL, token.as_str()).await;
    if matches!(plan, Check::TokenRefused) {
        return plan;
    }
    if blocked || matches!(plan, Check::Removed) {
        // Only a successful mailbox read can clear an actual sync refusal.
        return match query(account_id, &http, INBOX_URL, token.as_str()).await {
            Check::Exchange(_) => match plan {
                Check::Exchange(_) => plan,
                _ => Check::Exchange(ENABLED.to_owned()),
            },
            other => other,
        };
    }
    plan
}

async fn query(account_id: &str, http: &reqwest::Client, url: &str, token: &str) -> Check {
    let response = match http.get(url).bearer_auth(token).send().await {
        Ok(response) => response,
        Err(error) => {
            log::warn!("[subscription] {account_id}: request failed: {error}");
            return Check::Unknown;
        }
    };
    let status = response.status();
    if status == reqwest::StatusCode::UNAUTHORIZED {
        return Check::TokenRefused;
    }
    let Ok(body) = response.json::<serde_json::Value>().await else {
        return Check::Unknown;
    };
    if url == INBOX_URL {
        return inbox_state(status, &body);
    }
    log::info!(
        "[subscription] {account_id}: HTTP {} {}",
        status.as_u16(),
        summary(&body)
    );
    if !status.is_success() {
        return Check::Unknown;
    }
    plan_state(&body)
}

fn inbox_state(status: reqwest::StatusCode, body: &serde_json::Value) -> Check {
    if status.is_success() && body["id"].as_str().is_some_and(|id| !id.is_empty()) {
        Check::Exchange(ENABLED.to_owned())
    } else if status.is_client_error()
        && body["error"]["code"].as_str().is_some_and(|code| {
            code.eq_ignore_ascii_case(REFUSED) || code.eq_ignore_ascii_case("MailboxNotLicensed")
        })
    {
        Check::Refused
    } else {
        Check::Unknown
    }
}

fn plan_state(body: &serde_json::Value) -> Check {
    if let Some(state) = exchange_state(body) {
        return Check::Exchange(state);
    }
    if body["assignedPlans"].as_array().is_some_and(|plans| {
        plans.iter().any(|plan| {
            plan["service"]
                .as_str()
                .is_some_and(|service| service.eq_ignore_ascii_case("exchange"))
                && plan["capabilityStatus"] == "Deleted"
        })
    }) {
        return Check::Removed;
    }
    Check::Unknown
}

/// The state of the account's Exchange service: `Enabled` when one of its
/// Exchange plans works, else the lapsed state the plans are in. `None`
/// when the account lists no Exchange plan, or only ones that were removed.
///
/// An account keeps the plans of licences it once had, marked `Deleted`,
/// next to the ones it has now, and a shared mailbox has none at all: so a
/// removed plan alone is not a lapse, and several plans answer by the best
/// of them.
fn exchange_state(body: &serde_json::Value) -> Option<String> {
    let states: Vec<&str> = body["assignedPlans"]
        .as_array()?
        .iter()
        .filter(|plan| {
            plan["service"]
                .as_str()
                .is_some_and(|service| service.eq_ignore_ascii_case("exchange"))
        })
        .filter_map(|plan| plan["capabilityStatus"].as_str())
        .collect();
    if states.contains(&ENABLED) {
        return Some(ENABLED.to_owned());
    }
    LAPSED
        .iter()
        .find(|lapsed| states.contains(lapsed))
        .map(|lapsed| (*lapsed).to_owned())
}

/// What an answer says about the licence, and the error code when Graph
/// refused.
fn summary(body: &serde_json::Value) -> String {
    if let Some(error) = body.get("error") {
        return format!("error code={}", error["code"].as_str().unwrap_or("?"));
    }
    let plans: Vec<String> = body["assignedPlans"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|plan| {
            format!(
                "{}={}",
                plan["service"].as_str().unwrap_or("?"),
                plan["capabilityStatus"].as_str().unwrap_or("?")
            )
        })
        .collect();
    format!(
        "accountEnabled={} assignedLicenses={} assignedPlans=[{}]",
        body["accountEnabled"],
        body["assignedLicenses"].as_array().map_or(0, Vec::len),
        plans.join(", ")
    )
}

async fn report(account_id: &str, at_risk: bool, state: &str) {
    log::info!("[subscription] {account_id}: at_risk={at_risk} exchange={state}");
    let target = notifier()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    let Some((sender, service_generation)) = target else {
        log::warn!("[subscription] {account_id}: no notifier, the app was not told");
        return;
    };
    let notification = Notification::SubscriptionState(SubscriptionStateNotification {
        account_id: account_id.to_owned(),
        at_risk,
        state: state.to_owned(),
        service_generation,
    });
    if let Err(error) = sender.send(notification).await {
        log::debug!("[subscription] {account_id}: notification not sent: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::{
        CONFIRM_DELAY, Check, ENABLED, REFUSED, START_DELAY, WatchState, exchange_state,
        inbox_state, plan_state, summary,
    };
    use reqwest::StatusCode;
    use serde_json::json;

    #[test]
    fn startup_refusal_keeps_the_mailbox_error_key() {
        use conduit_types::{
            AccessCause, AccessErrorKind, AccountErrorBuilder, AccountErrorKind, Cause,
        };
        let error = AccountErrorBuilder::new(
            AccountErrorKind::Authorization(AccessErrorKind::MailboxNotLicensed),
            Cause::Access(AccessCause::MailboxNotLicensed),
        )
        .try_build()
        .expect("valid mailbox refusal");
        assert_eq!(
            super::attach_error("test", &conduit_sync::Error::Account(error)).as_deref(),
            Some("authz.mailbox-not-licensed")
        );
    }

    #[test]
    fn deleted_exchange_plan_requires_confirmation_from_the_mailbox() {
        let body = json!({"accountEnabled":true, "assignedLicenses":[], "assignedPlans":[
            {"service":"To-Do","capabilityStatus":"Deleted"},
            {"service":"exchange","capabilityStatus":"Deleted"}]});
        assert_eq!(plan_state(&body), Check::Removed);
        assert_eq!(
            plan_state(&plans(&[("Exchange", "Deleted"), ("exchange", "Enabled")])),
            Check::Exchange(ENABLED.into())
        );
        assert_eq!(plan_state(&plans(&[])), Check::Unknown);
        assert_eq!(
            inbox_state(StatusCode::OK, &json!({"id":"folder"})),
            Check::Exchange(ENABLED.into())
        );
        for code in [REFUSED, "MailboxNotLicensed"] {
            assert_eq!(
                inbox_state(StatusCode::FORBIDDEN, &json!({"error":{"code":code}})),
                Check::Refused
            );
        }
        assert_eq!(
            inbox_state(
                StatusCode::FORBIDDEN,
                &json!({"error":{"code":"AccessDenied"}})
            ),
            Check::Unknown
        );
        assert_eq!(inbox_state(StatusCode::OK, &json!({})), Check::Unknown);
    }

    #[test]
    fn a_mailbox_refusal_is_immediate_sticky_and_reversible() {
        let mut state = WatchState::default();
        assert_eq!(
            state.observe(Check::Refused),
            (START_DELAY, Some(REFUSED.into()))
        );
        assert_eq!(
            state.observe(Check::Unknown),
            (CONFIRM_DELAY, Some(REFUSED.into()))
        );
        assert!(state.blocked);
        assert_eq!(
            state.observe(Check::Exchange(ENABLED.into())).1.as_deref(),
            Some(ENABLED)
        );
        assert!(!state.blocked);
        assert_eq!(state.observe(Check::Unknown).1, None);
    }

    #[test]
    fn a_plan_warning_still_requires_two_checks() {
        let mut state = WatchState::default();
        assert_eq!(
            state.observe(Check::Exchange("Warning".into())),
            (CONFIRM_DELAY, None)
        );
        assert_eq!(
            state
                .observe(Check::Exchange("Warning".into()))
                .1
                .as_deref(),
            Some("Warning")
        );
    }

    fn plans(plans: &[(&str, &str)]) -> serde_json::Value {
        let plans: Vec<serde_json::Value> = plans
            .iter()
            .map(|(service, status)| {
                serde_json::json!({"service": service, "capabilityStatus": status})
            })
            .collect();
        serde_json::json!({
            "accountEnabled": true,
            "assignedLicenses": [{}],
            "assignedPlans": plans
        })
    }

    #[test]
    fn a_working_exchange_plan_is_enabled_whatever_the_others_say() {
        let body = plans(&[
            ("exchange", "Deleted"),
            ("SharePoint", "Suspended"),
            ("Exchange", "Enabled"),
            ("exchange", "Warning"),
        ]);
        assert_eq!(exchange_state(&body).as_deref(), Some("Enabled"));
    }

    #[test]
    fn a_lapsed_subscription_reports_its_soonest_state() {
        let body = plans(&[("exchange", "Suspended"), ("exchange", "Warning")]);
        assert_eq!(exchange_state(&body).as_deref(), Some("Warning"));
        let body = plans(&[("exchange", "LockedOut"), ("To-Do", "Enabled")]);
        assert_eq!(exchange_state(&body).as_deref(), Some("LockedOut"));
    }

    #[test]
    fn removed_plans_alone_and_no_plan_at_all_say_nothing() {
        assert_eq!(exchange_state(&plans(&[("exchange", "Deleted")])), None);
        assert_eq!(exchange_state(&plans(&[("To-Do", "Warning")])), None);
        assert_eq!(exchange_state(&serde_json::json!({})), None);
    }

    #[test]
    fn the_log_line_names_each_plan_and_its_state() {
        let body = plans(&[("exchange", "Warning"), ("SharePoint", "Enabled")]);
        assert_eq!(
            summary(&body),
            "accountEnabled=true assignedLicenses=1 \
             assignedPlans=[exchange=Warning, SharePoint=Enabled]"
        );
        let refused = serde_json::json!({"error": {"code": "Forbidden"}});
        assert_eq!(summary(&refused), "error code=Forbidden");
    }
}
