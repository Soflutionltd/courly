//! Monitor real sync attempts, never the age of the last message. A successful
//! sibling folder must not erase a failed folder's evidence.
use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use conduit_types::CursorScope;
use service_api::{MailSyncHealth, MailSyncState};

const RETRY_AFTER: Duration = Duration::from_secs(90);
const NO_PROGRESS: Duration = Duration::from_secs(300);

#[derive(Default)]
struct Attempt {
    pending: Option<Instant>,
    failed: Option<Instant>,
    probe: Option<Instant>,
    blocked: bool,
}

impl Attempt {
    fn postpone(&mut self, now: Instant) {
        self.pending = self.pending.map(|_| now);
        self.failed = self.failed.map(|_| now);
        self.probe = None;
    }

    fn start(&mut self, now: Instant) {
        self.pending.get_or_insert(now);
    }

    fn fail(&mut self, now: Instant) {
        let first = *self.failed.get_or_insert(now);
        self.blocked |= now.duration_since(first) >= RETRY_AFTER;
    }

    fn progress(&mut self, now: Instant) {
        self.pending = Some(now);
        self.failed = None;
        self.probe = None;
    }

    fn extend_wait(&mut self, now: Instant) {
        if self.pending.is_some() && self.failed.is_none() {
            self.pending = Some(now);
            self.probe = None;
        }
    }

    fn check(&mut self, now: Instant) -> bool {
        if let Some(sent) = self.probe {
            // Give the confirmation request a full interval even after sleep.
            self.blocked |= now.duration_since(sent) >= RETRY_AFTER;
            return false;
        }
        let due = self
            .failed
            .is_some_and(|at| now.duration_since(at) >= RETRY_AFTER)
            || self
                .pending
                .is_some_and(|at| now.duration_since(at) >= NO_PROGRESS);
        if due {
            self.probe = Some(now);
        }
        due
    }
}

#[derive(Default)]
struct Mailbox {
    delivery: Attempt,
    folders: HashMap<CursorScope, Attempt>,
    reported: Option<MailSyncState>,
    recovered: bool,
}

impl Mailbox {
    fn check(
        &mut self,
        now: Instant,
        mut retry: impl FnMut(Option<CursorScope>),
    ) -> Option<MailSyncState> {
        if self.delivery.check(now) {
            retry(None);
        }
        for (scope, attempt) in &mut self.folders {
            if attempt.check(now) {
                retry(Some(scope.clone()));
            }
        }
        let state = if self.delivery.blocked {
            MailSyncState::Interrupted
        } else if self.folders.values().any(|attempt| attempt.blocked) {
            MailSyncState::FolderInterrupted
        } else if self.recovered {
            MailSyncState::Healthy
        } else {
            return None;
        };
        if self.reported == Some(state) {
            return None;
        }
        self.reported = Some(state);
        Some(state)
    }

    fn complete(&mut self, scope: &CursorScope) {
        self.delivery = Attempt::default();
        self.folders.remove(scope);
        self.recovered = true;
    }
}

#[derive(Clone, Default)]
pub(super) struct Monitor(Arc<Mutex<HashMap<String, Mailbox>>>);

impl Monitor {
    fn with(&self, id: &str, change: impl FnOnce(&mut Mailbox)) {
        let mut accounts = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(mailbox) = accounts.get_mut(id) {
            change(mailbox);
        } else {
            change(accounts.entry(id.to_owned()).or_default());
        }
    }

    pub(super) fn start(&self, id: &str) {
        self.with(id, |mailbox| mailbox.delivery.start(Instant::now()));
    }

    pub(super) fn start_folder(&self, id: &str, scope: CursorScope) {
        self.with(id, |mailbox| {
            mailbox
                .folders
                .entry(scope)
                .or_default()
                .start(Instant::now());
        });
    }

    pub(super) fn pause(&self, id: &str) {
        self.with(id, |mailbox| {
            mailbox.recovered = false;
            mailbox.reported = None;
        });
    }

    pub(super) fn cancel(&self, id: &str) {
        if let Some(mailbox) = self
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get_mut(id)
        {
            mailbox.delivery.pending = None;
            if mailbox.delivery.failed.is_none() {
                mailbox.delivery.probe = None;
            }
        }
    }

    pub(super) fn failed(&self, id: &str, scope: Option<&CursorScope>) {
        self.with(id, |mailbox| {
            let attempt = match scope {
                Some(scope @ (CursorScope::Folder(_) | CursorScope::FolderType { .. })) => {
                    mailbox.folders.entry(scope.clone()).or_default()
                }
                _ => {
                    mailbox.recovered = false;
                    mailbox.reported = mailbox
                        .reported
                        .filter(|state| *state != MailSyncState::Healthy);
                    &mut mailbox.delivery
                }
            };
            attempt.fail(Instant::now());
        });
    }

    // Historical pages, including the completion marker, are batches without
    // a matching Done. They can extend an existing wait, never start one.
    pub(super) fn progress(&self, id: &str, scope: &CursorScope, backfill: bool) {
        self.with(id, |mailbox| {
            let now = Instant::now();
            if backfill {
                mailbox.delivery.extend_wait(now);
                if let Some(attempt) = mailbox.folders.get_mut(scope) {
                    attempt.extend_wait(now);
                }
                return;
            }
            if mailbox.delivery.pending.is_some() {
                mailbox.delivery.progress(now);
            }
            if matches!(
                scope,
                CursorScope::Folder(_) | CursorScope::FolderType { .. }
            ) {
                mailbox
                    .folders
                    .entry(scope.clone())
                    .or_default()
                    .progress(now);
            }
        });
    }

    pub(super) fn complete(&self, id: &str, scope: &CursorScope) {
        self.with(id, |mailbox| mailbox.complete(scope));
    }

    pub(super) fn retain_folders(&self, id: &str, keep: impl Fn(&CursorScope) -> bool) {
        self.with(id, |mailbox| {
            let before = mailbox.folders.len();
            mailbox.folders.retain(|scope, _| keep(scope));
            if before != mailbox.folders.len()
                && mailbox.delivery.failed.is_none()
                && mailbox.delivery.pending.is_none()
            {
                mailbox.recovered = true;
            }
        });
    }

    pub(super) fn remove(&self, id: &str) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(id);
    }

    pub(super) fn check(
        &self,
        generation: u32,
        throttled: impl Fn(&str) -> bool,
        mut retry: impl FnMut(&str, Option<CursorScope>),
    ) -> Vec<MailSyncHealth> {
        let mut accounts = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let now = Instant::now();
        accounts
            .iter_mut()
            .filter_map(|(id, mailbox)| {
                if throttled(id) {
                    mailbox.delivery.postpone(now);
                    for attempt in mailbox.folders.values_mut() {
                        attempt.postpone(now);
                    }
                    return None;
                }
                let state = mailbox.check(now, |scope| retry(id, scope))?;
                Some(MailSyncHealth {
                    account_id: id.clone(),
                    state,
                    service_generation: generation,
                })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use conduit_types::{FolderId, ObjectType};

    fn folder(id: &str) -> CursorScope {
        CursorScope::FolderType {
            folder: FolderId(id.into()),
            ty: ObjectType::Email,
        }
    }

    #[test]
    fn quiet_mail_is_healthy_and_a_brief_outage_does_not_warn() {
        let now = Instant::now();
        let mut mailbox = Mailbox::default();
        mailbox.delivery.start(now);
        mailbox.delivery.fail(now);
        mailbox.complete(&CursorScope::Account);
        assert_eq!(
            mailbox.check(now + NO_PROGRESS, |_| panic!("unexpected check")),
            Some(MailSyncState::Healthy)
        );
        assert_eq!(
            mailbox.check(now + NO_PROGRESS * 9, |_| panic!("quiet inbox")),
            None
        );
    }

    #[test]
    fn a_stalled_attempt_needs_a_fresh_probe_and_can_recover() {
        let now = Instant::now();
        let mut mailbox = Mailbox::default();
        mailbox.delivery.start(now);
        let wake = now + NO_PROGRESS * 3;
        let mut probes = Vec::new();
        assert_eq!(mailbox.check(wake, |scope| probes.push(scope)), None);
        assert_eq!(probes, [None]);
        assert_eq!(
            mailbox.check(wake + RETRY_AFTER, |_| panic!()),
            Some(MailSyncState::Interrupted)
        );
        assert_eq!(mailbox.check(wake + NO_PROGRESS, |_| panic!()), None);
        mailbox.complete(&CursorScope::Type(ObjectType::Email));
        assert_eq!(
            mailbox.check(wake + NO_PROGRESS, |_| panic!()),
            Some(MailSyncState::Healthy)
        );
    }

    #[test]
    fn progress_and_provider_backoff_postpone_confirmation() {
        let now = Instant::now();
        let mut attempt = Attempt::default();
        attempt.start(now);
        attempt.progress(now + NO_PROGRESS);
        assert!(!attempt.check(now + NO_PROGRESS));
        attempt.fail(now + NO_PROGRESS);
        assert!(attempt.check(now + NO_PROGRESS + RETRY_AFTER));
        attempt.postpone(now + NO_PROGRESS * 2);
        assert!(!attempt.check(now + NO_PROGRESS * 2));
        assert!(!attempt.blocked);
    }

    #[test]
    fn confirmation_and_recovery_belong_to_the_same_folder() {
        let now = Instant::now();
        for failed in [
            folder("inbox"),
            CursorScope::Folder(FolderId("inbox".into())),
        ] {
            let mut mailbox = Mailbox::default();
            mailbox.folders.entry(failed.clone()).or_default().fail(now);
            mailbox.complete(&folder("archive"));
            let mut probes = Vec::new();
            assert_eq!(
                mailbox.check(now + RETRY_AFTER, |scope| probes.push(scope)),
                Some(MailSyncState::Healthy)
            );
            assert_eq!(probes, [Some(failed.clone())]);
            mailbox
                .folders
                .get_mut(&failed)
                .expect("tracked folder")
                .fail(now + RETRY_AFTER);
            assert_eq!(
                mailbox.check(now + RETRY_AFTER, |_| panic!()),
                Some(MailSyncState::FolderInterrupted)
            );
            mailbox.complete(&folder("sent"));
            assert_eq!(mailbox.check(now + NO_PROGRESS, |_| panic!()), None);
            mailbox.complete(&failed);
            assert_eq!(
                mailbox.check(now + NO_PROGRESS, |_| panic!()),
                Some(MailSyncState::Healthy)
            );
        }
    }

    #[test]
    fn repeated_inbox_polls_and_sibling_success_do_not_hide_a_stalled_first_page() {
        let monitor = Monitor::default();
        let inbox = folder("inbox");
        monitor.start_folder("one", inbox.clone());
        monitor.complete("one", &folder("sent"));
        monitor.with("one", |mailbox| {
            mailbox
                .folders
                .get_mut(&inbox)
                .expect("pending inbox")
                .pending = Some(Instant::now() - NO_PROGRESS);
        });
        monitor.start_folder("one", inbox.clone());
        let mut probes = Vec::new();
        monitor.check(1, |_| false, |_, scope| probes.push(scope));
        assert_eq!(probes, [Some(inbox.clone())]);
        monitor.with("one", |mailbox| {
            mailbox.folders.get_mut(&inbox).expect("retry").probe =
                Some(Instant::now() - RETRY_AFTER);
        });
        assert_eq!(
            monitor.check(1, |_| false, |_, _| panic!())[0].state,
            MailSyncState::FolderInterrupted
        );
        monitor.complete("one", &inbox);
        assert_eq!(
            monitor.check(1, |_| false, |_, _| panic!())[0].state,
            MailSyncState::Healthy
        );
    }

    #[test]
    fn inventory_does_not_open_a_live_check_or_clear_an_existing_failure() {
        let monitor = Monitor::default();
        monitor.progress("one", &folder("archive"), true);
        monitor.failed("one", Some(&folder("inbox")));
        monitor.progress("one", &folder("inbox"), true);
        monitor.with("one", |mailbox| {
            assert_eq!(mailbox.folders.len(), 1);
            assert!(mailbox.folders[&folder("inbox")].failed.is_some());
            assert!(mailbox.delivery.pending.is_none());
        });
    }

    #[test]
    fn an_email_type_failure_is_account_wide_and_resume_rearms_the_receipt() {
        let monitor = Monitor::default();
        let scope = CursorScope::Type(ObjectType::Email);
        monitor.failed("one", Some(&scope));
        monitor.with("one", |mailbox| {
            assert!(mailbox.folders.is_empty());
            assert!(mailbox.delivery.failed.is_some());
        });
        for _ in 0..2 {
            monitor.complete("one", &scope);
            assert_eq!(
                monitor.check(1, |_| false, |_, _| panic!())[0].state,
                MailSyncState::Healthy
            );
            monitor.pause("one");
        }
    }

    #[test]
    fn cancelled_checks_and_removed_accounts_cannot_start_an_outage() {
        let monitor = Monitor::default();
        monitor.start("left");
        monitor.cancel("left");
        monitor.with("left", |mailbox| {
            assert!(mailbox.delivery.pending.is_none());
        });
        monitor.failed("left", Some(&folder("gone")));
        monitor.retain_folders("left", |scope| scope != &folder("gone"));
        monitor.with("left", |mailbox| assert!(mailbox.folders.is_empty()));
        monitor.with("left", |mailbox| mailbox.delivery.blocked = true);
        monitor.with("right", |mailbox| mailbox.delivery.blocked = true);
        monitor.remove("left");
        let frames = monitor.check(5, |_| false, |_, _| panic!());
        assert_eq!(
            frames,
            [MailSyncHealth {
                account_id: "right".into(),
                service_generation: 5,
                state: MailSyncState::Interrupted
            }]
        );
        monitor.complete("right", &CursorScope::Account);
        assert_eq!(
            monitor.check(5, |_| false, |_, _| panic!())[0].state,
            MailSyncState::Healthy
        );
    }
}
