//! Idle SQLite page-cache shrinking and allocator pressure relief for the
//! Service process.
//!
//! Activity (IPC requests/notifications, sync notifications, search writes)
//! resets a one-shot 10 s timer. Once the Service stays quiet for 10 s, it runs
//! a single non-blocking pass of `PRAGMA shrink_memory` across every open
//! SQLite connection, followed by macOS `malloc_zone_pressure_relief`, then
//! parks until new activity occurs.

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::Notify;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use crate::boot::BootSharedState;

/// Inactivity window before running a one-shot memory trim pass.
pub(crate) const IDLE_TRIM_DELAY: Duration = Duration::from_secs(10);

/// Cheaply cloneable signal notified on Service activity.
#[derive(Clone, Default)]
pub(crate) struct IdleActivity {
    notify: Arc<Notify>,
}

impl IdleActivity {
    pub(crate) fn new() -> Self {
        Self {
            notify: Arc::new(Notify::new()),
        }
    }

    /// Record Service activity, resetting or arming the idle trim timer.
    pub(crate) fn record(&self) {
        self.notify.notify_one();
    }

    async fn notified(&self) {
        self.notify.notified().await;
    }
}

/// Ask the macOS system allocator to return freed pages to the OS across all
/// malloc zones. Returns the number of bytes released (0 off macOS).
#[cfg(target_os = "macos")]
pub(crate) fn release_allocator_memory() -> usize {
    // `libc` 0.2.191 does not expose `malloc_zone_pressure_relief`, so declare
    // the standard `<malloc/malloc.h>` symbol from libSystem directly.
    unsafe extern "C" {
        fn malloc_zone_pressure_relief(zone: *mut std::ffi::c_void, goal: usize) -> usize;
    }
    // SAFETY: a null zone requests pressure relief across all malloc zones;
    // goal = 0 asks the allocator to release as many free pages as possible.
    unsafe { malloc_zone_pressure_relief(std::ptr::null_mut(), 0) }
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn release_allocator_memory() -> usize {
    0
}

/// Shrink every currently-idle SQLite connection owned by the Service and
/// return freed allocator pages to the OS.
pub(crate) async fn trim_service_memory(boot_state: &Arc<BootSharedState>) {
    let state = Arc::clone(boot_state);
    match tokio::task::spawn_blocking(move || {
        let shrunk = state.shrink_sqlite_caches();
        let released = release_allocator_memory();
        (shrunk, released)
    })
    .await
    {
        Ok((shrunk, released)) => {
            log::debug!(
                "service memory trim: shrunk {shrunk} SQLite connection(s), released {released} allocator byte(s)"
            );
        }
        Err(error) => {
            log::warn!("service memory trim task failed: {error}");
        }
    }
}

/// Spawn the post-ready idle trim task. Registers no outbound sender clones,
/// respects `boot_state.shutdown_token()`, and is also aborted cleanly by
/// `Subsystems::abort_startup_tasks`.
pub(crate) fn spawn_idle_trim(boot_state: Arc<BootSharedState>) -> JoinHandle<()> {
    tokio::spawn(async move {
        let cancel = boot_state.shutdown_token().clone();
        let ready = tokio::select! {
            biased;
            () = cancel.cancelled() => return,
            res = boot_state.wait_for_ready() => res,
        };
        if ready.is_err() {
            return;
        }
        let activity = boot_state.idle_activity();
        let state = Arc::clone(&boot_state);
        run_idle_trim_loop(activity, cancel, IDLE_TRIM_DELAY, move || {
            let state = Arc::clone(&state);
            async move {
                trim_service_memory(&state).await;
            }
        })
        .await;
    })
}

/// Core idle timer state machine.
///
/// Starts armed (so post-boot caches are trimmed once the Service settles),
/// waits for `delay` without new activity, runs `on_idle` once, and then parks
/// without polling until `activity.record()` fires again or `cancel` triggers.
pub(crate) async fn run_idle_trim_loop<F, Fut>(
    activity: IdleActivity,
    cancel: CancellationToken,
    delay: Duration,
    mut on_idle: F,
) where
    F: FnMut() -> Fut,
    Fut: Future<Output = ()>,
{
    loop {
        let mut deadline = tokio::time::Instant::now() + delay;
        loop {
            tokio::select! {
                biased;
                () = cancel.cancelled() => return,
                () = activity.notified() => {
                    deadline = tokio::time::Instant::now() + delay;
                }
                () = tokio::time::sleep_until(deadline) => {
                    on_idle().await;
                    break;
                }
            }
        }

        tokio::select! {
            biased;
            () = cancel.cancelled() => return,
            () = activity.notified() => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[tokio::test(start_paused = true)]
    async fn activity_resets_timer_and_trim_runs_once_per_idle_period() {
        let activity = IdleActivity::new();
        let cancel = CancellationToken::new();
        let trims = Arc::new(AtomicUsize::new(0));

        let trims_task = Arc::clone(&trims);
        let handle = tokio::spawn(run_idle_trim_loop(
            activity.clone(),
            cancel.clone(),
            IDLE_TRIM_DELAY,
            move || {
                let trims = Arc::clone(&trims_task);
                async move {
                    trims.fetch_add(1, Ordering::SeqCst);
                }
            },
        ));

        // Let the loop arm its initial 10 s deadline.
        tokio::task::yield_now().await;

        // Activity at t = 6 s pushes the deadline to t = 16 s.
        tokio::time::advance(Duration::from_secs(6)).await;
        assert_eq!(trims.load(Ordering::SeqCst), 0);
        activity.record();
        tokio::task::yield_now().await;

        // At t = 12 s (6 s after last activity), still no trim.
        tokio::time::advance(Duration::from_secs(6)).await;
        assert_eq!(trims.load(Ordering::SeqCst), 0);

        // At t = 16 s (10 s after last activity), trim fires once.
        tokio::time::advance(Duration::from_secs(4)).await;
        tokio::task::yield_now().await;
        assert_eq!(trims.load(Ordering::SeqCst), 1);

        // Staying idle for another 60 s must not loop or fire a second trim.
        tokio::time::advance(Duration::from_secs(60)).await;
        tokio::task::yield_now().await;
        assert_eq!(trims.load(Ordering::SeqCst), 1);

        // New activity arms the timer again for one more trim 10 s later.
        activity.record();
        tokio::task::yield_now().await;
        tokio::time::advance(Duration::from_secs(9)).await;
        tokio::task::yield_now().await;
        assert_eq!(trims.load(Ordering::SeqCst), 1);

        tokio::time::advance(Duration::from_secs(1)).await;
        tokio::task::yield_now().await;
        assert_eq!(trims.load(Ordering::SeqCst), 2);

        // Cancellation exits the loop immediately.
        cancel.cancel();
        handle.await.expect("idle trim task exited cleanly");
    }

    #[test]
    fn try_shrink_memory_skips_busy_connection_and_succeeds_when_idle() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = store::body_store::BodyStoreReadState::init(dir.path()).expect("init store");
        let conn = store.conn();
        let guard = conn.lock().expect("lock connection");
        assert!(
            !store.try_shrink_memory(),
            "busy connection must be skipped without blocking"
        );
        drop(guard);
        assert!(
            store.try_shrink_memory(),
            "idle connection must run PRAGMA shrink_memory"
        );
    }
}
