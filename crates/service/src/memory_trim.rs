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

/// Ask mimalloc and the macOS system allocator to return freed pages to the
/// OS. Returns the number of bytes reported by `malloc_zone_pressure_relief`
/// on macOS (0 off macOS).
pub(crate) fn release_allocator_memory() -> usize {
    // SAFETY: `mi_collect(true)` forces mimalloc to purge unused segments back
    // to the OS; safe to call from any thread and a no-op if mimalloc is unused.
    unsafe { libmimalloc_sys::mi_collect(true) };

    #[cfg(target_os = "macos")]
    {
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
    {
        0
    }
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
        let pressure = Arc::new(Notify::new());
        let _pressure_guard = memory_pressure::register(Arc::clone(&pressure));
        let state = Arc::clone(&boot_state);
        run_idle_trim_loop(activity, pressure, cancel, IDLE_TRIM_DELAY, move || {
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
/// A system memory-pressure signal (`pressure`) runs `on_idle` immediately
/// regardless of whether the timer is armed or parked.
pub(crate) async fn run_idle_trim_loop<F, Fut>(
    activity: IdleActivity,
    pressure: Arc<Notify>,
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
                () = pressure.notified() => {
                    on_idle().await;
                    deadline = tokio::time::Instant::now() + delay;
                }
                () = activity.notified() => {
                    deadline = tokio::time::Instant::now() + delay;
                }
                () = tokio::time::sleep_until(deadline) => {
                    on_idle().await;
                    break;
                }
            }
        }

        loop {
            tokio::select! {
                biased;
                () = cancel.cancelled() => return,
                () = pressure.notified() => {
                    on_idle().await;
                }
                () = activity.notified() => break,
            }
        }
    }
}

#[cfg(target_os = "macos")]
mod memory_pressure {
    use std::ffi::c_void;
    use std::sync::Arc;

    use dispatch2::{
        _dispatch_source_type_memorypressure, DispatchObject as _, DispatchQueue,
        DispatchQueueGlobalPriority, DispatchRetained, DispatchSource, GlobalQueueIdentifier,
        dispatch_source_memorypressure_flags_t,
    };
    use tokio::sync::Notify;

    pub(super) struct Guard {
        source: DispatchRetained<DispatchSource>,
    }

    // SAFETY: `DispatchSource` is thread-safe for cancellation and release.
    unsafe impl Send for Guard {}

    impl Drop for Guard {
        fn drop(&mut self) {
            self.source.cancel();
        }
    }

    extern "C" fn on_pressure(context: *mut c_void) {
        if context.is_null() {
            return;
        }
        // SAFETY: `context` is the leaked `Arc<Notify>` pointer installed in
        // `register`, kept alive until `on_cancel` runs after `source.cancel()`.
        let notify = unsafe { &*context.cast::<Notify>() };
        log::info!("macOS memory pressure warning/critical received in service; trimming caches");
        notify.notify_one();
    }

    extern "C" fn on_cancel(context: *mut c_void) {
        if context.is_null() {
            return;
        }
        // SAFETY: matches `Arc::into_raw` in `register`; GCD guarantees the
        // cancel handler runs once after all event handlers have finished.
        let _ = unsafe { Arc::from_raw(context.cast::<Notify>()) };
    }

    pub(super) fn register(notify: Arc<Notify>) -> Guard {
        let queue = DispatchQueue::global_queue(GlobalQueueIdentifier::Priority(
            DispatchQueueGlobalPriority::Default,
        ));
        let mask = usize::try_from(
            dispatch_source_memorypressure_flags_t::DISPATCH_MEMORYPRESSURE_WARN.0
                | dispatch_source_memorypressure_flags_t::DISPATCH_MEMORYPRESSURE_CRITICAL.0,
        )
        .unwrap_or(0x6);
        // SAFETY: `_dispatch_source_type_memorypressure` is a valid GCD source
        // type with handle 0 and bitmask of `DISPATCH_MEMORYPRESSURE_*` flags.
        let source = unsafe {
            DispatchSource::new(
                std::ptr::addr_of!(_dispatch_source_type_memorypressure).cast_mut(),
                0,
                mask,
                Some(&queue),
            )
        };
        let context = Arc::into_raw(notify).cast_mut().cast::<c_void>();
        // SAFETY: `context` stays valid until `on_cancel` reclaims it.
        unsafe {
            source.set_context(context);
        }
        source.set_event_handler_f(on_pressure);
        source.set_cancel_handler_f(on_cancel);
        source.resume();
        Guard { source }
    }
}

#[cfg(not(target_os = "macos"))]
mod memory_pressure {
    use std::sync::Arc;
    use tokio::sync::Notify;

    pub(super) struct Guard;

    pub(super) fn register(_notify: Arc<Notify>) -> Guard {
        Guard
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[tokio::test(start_paused = true)]
    async fn activity_resets_timer_and_trim_runs_once_per_idle_period() {
        let activity = IdleActivity::new();
        let pressure = Arc::new(Notify::new());
        let cancel = CancellationToken::new();
        let trims = Arc::new(AtomicUsize::new(0));

        let trims_task = Arc::clone(&trims);
        let handle = tokio::spawn(run_idle_trim_loop(
            activity.clone(),
            Arc::clone(&pressure),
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

    #[tokio::test(start_paused = true)]
    async fn memory_pressure_triggers_trim_immediately_even_when_active() {
        let activity = IdleActivity::new();
        let pressure = Arc::new(Notify::new());
        let cancel = CancellationToken::new();
        let trims = Arc::new(AtomicUsize::new(0));

        let trims_task = Arc::clone(&trims);
        let handle = tokio::spawn(run_idle_trim_loop(
            activity.clone(),
            Arc::clone(&pressure),
            cancel.clone(),
            IDLE_TRIM_DELAY,
            move || {
                let trims = Arc::clone(&trims_task);
                async move {
                    trims.fetch_add(1, Ordering::SeqCst);
                }
            },
        ));

        tokio::task::yield_now().await;
        // Fire pressure after only 2 s (well before 10 s idle timeout).
        tokio::time::advance(Duration::from_secs(2)).await;
        pressure.notify_one();
        tokio::task::yield_now().await;
        assert_eq!(trims.load(Ordering::SeqCst), 1);

        // Wait until idle timer completes and parks, then fire pressure again.
        tokio::time::advance(Duration::from_secs(10)).await;
        tokio::task::yield_now().await;
        assert_eq!(trims.load(Ordering::SeqCst), 2);

        pressure.notify_one();
        tokio::task::yield_now().await;
        assert_eq!(trims.load(Ordering::SeqCst), 3);

        cancel.cancel();
        handle.await.expect("idle trim task exited cleanly");
    }

    #[test]
    fn memory_pressure_source_registers_and_cancels_cleanly() {
        let notify = Arc::new(Notify::new());
        let guard = memory_pressure::register(notify);
        drop(guard);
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
