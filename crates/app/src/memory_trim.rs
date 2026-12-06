//! Background cache trimming and macOS visibility / memory-pressure hooks
//! for the UI process.
//!
//! When every Courly window is minimized into the Dock, hidden (`Cmd+H` or
//! closing the main window while `keep_running` stays active), or closed,
//! the app waits [`BACKGROUND_TRIM_DELAY`] and then releases rebuildable
//! caches (rendered HTML bodies, inline image bytes, avatars, sender logos,
//! HTML font source cache, translation engines, and app-side SQLite page
//! caches) followed by `malloc_zone_pressure_relief` on macOS.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use iced::Task;
use iced::futures::SinkExt;

use crate::app::ReadyApp;
use crate::message::Message;
use crate::pop_out::PopOutWindow;

/// Delay after the app becomes hidden/minimized before caches are evicted.
pub(crate) const BACKGROUND_TRIM_DELAY: Duration = Duration::from_secs(5);

/// Coarse visibility state of Courly's windows as reported by the platform.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppVisibility {
    Visible,
    Hidden,
}

/// Approximate heap bytes owned by an iced image handle.
pub(crate) fn image_handle_bytes(handle: &iced::widget::image::Handle) -> usize {
    match handle {
        iced::widget::image::Handle::Bytes(_, bytes) => bytes.len(),
        iced::widget::image::Handle::Rgba { pixels, .. } => pixels.len(),
        iced::widget::image::Handle::Path(_, _) => 0,
    }
}

/// Return free heap pages to the OS (mimalloc + macOS system malloc zones).
pub(crate) fn release_allocator_memory() {
    // SAFETY: `mi_collect(true)` triggers a forced purge of unused mimalloc
    // segments back to the OS (`madvise`/`munmap`); safe from any thread and
    // a no-op if mimalloc holds no pages.
    unsafe { libmimalloc_sys::mi_collect(true) };

    #[cfg(target_os = "macos")]
    {
        // `malloc_zone_pressure_relief` is declared in `<malloc/malloc.h>` on
        // macOS (libSystem) but is not exported by `libc` 0.2.191. Also purge
        // system zones used by C/ObjC/Metal/SQLite allocations.
        unsafe extern "C" {
            fn malloc_zone_pressure_relief(zone: *mut std::ffi::c_void, goal: usize) -> usize;
        }
        // SAFETY: `zone = null` is documented by Apple to target all zones with
        // no lifetime or alignment preconditions.
        let _ = unsafe { malloc_zone_pressure_relief(std::ptr::null_mut(), 0) };
    }
}

/// Subscribe to native window minimize/hide/restore events.
pub(crate) fn visibility_subscription() -> iced::Subscription<AppVisibility> {
    iced::Subscription::run(|| {
        iced::stream::channel(16, async |mut output| {
            let (sender, mut receiver) = iced::futures::channel::mpsc::unbounded();
            let _guard = platform::register_visibility_observers(&sender);
            while let Some(visibility) = iced::futures::StreamExt::next(&mut receiver).await {
                if output.send(visibility).await.is_err() {
                    break;
                }
            }
        })
    })
}

/// Subscribe to macOS system memory-pressure warnings (`WARN` / `CRITICAL`).
pub(crate) fn memory_pressure_subscription() -> iced::Subscription<()> {
    iced::Subscription::run(|| {
        iced::stream::channel(8, async |mut output| {
            let (sender, mut receiver) = iced::futures::channel::mpsc::unbounded();
            let _guard = platform::register_memory_pressure(sender);
            while let Some(()) = iced::futures::StreamExt::next(&mut receiver).await {
                if output.send(()).await.is_err() {
                    break;
                }
            }
        })
    })
}

impl ReadyApp {
    /// Start the 5 s countdown to evict rebuildable caches while all windows
    /// are hidden or minimized. No-op if caches are already trimmed or a timer
    /// is already armed.
    pub(crate) fn schedule_background_trim(&mut self) -> Task<Message> {
        self.app_hidden = true;
        if self.caches_trimmed || self.background_trim_task.is_some() {
            return Task::none();
        }
        let (task, handle) = Task::perform(tokio::time::sleep(BACKGROUND_TRIM_DELAY), |()| {
            Message::BackgroundTrimElapsed
        })
        .abortable();
        self.background_trim_task = Some(handle);
        task
    }

    /// React to macOS warning/critical memory pressure immediately, even when
    /// the app is in the foreground.
    pub(crate) fn handle_system_memory_pressure(&mut self) -> Task<Message> {
        if let Some(handle) = self.background_trim_task.take() {
            handle.abort();
        }
        self.trim_app_caches();
        if self.app_hidden {
            return Task::none();
        }
        self.caches_trimmed = false;
        self.restore_visible_message_bodies()
    }

    /// Cancel any pending trim timer and restore evicted caches on demand when
    /// a window becomes visible or focused again.
    pub(crate) fn handle_app_foregrounded(&mut self) -> Task<Message> {
        self.app_hidden = false;
        if let Some(handle) = self.background_trim_task.take() {
            handle.abort();
        }
        if !self.caches_trimmed {
            return Task::none();
        }
        self.caches_trimmed = false;

        let mut tasks = Vec::new();

        if let Some(data_dir) = crate::APP_DATA_DIR.get().cloned() {
            crate::sender_logos::load(&data_dir);
            tasks.push(Task::perform(
                tokio::task::spawn_blocking(move || {
                    if let Err(error) = crate::contact_photos::load(&data_dir) {
                        log::warn!("Reloading contact photos failed: {error}");
                    }
                }),
                |_| Message::ContactPhotosReloaded,
            ));
        }

        if let Some(chat) = self.chat_timeline.as_mut() {
            chat.refresh_image_handles();
        }

        tasks.push(self.restore_visible_message_bodies());
        Task::batch(tasks)
    }

    fn restore_visible_message_bodies(&mut self) -> Task<Message> {
        let mut tasks = Vec::new();

        if let Some((account_id, thread_id)) = self.reading_pane.needs_inline_image_reload() {
            let db = Arc::clone(&self.db);
            let inline_store = self.inline_image_store.clone();
            let req_account = account_id.clone();
            let req_thread = thread_id.clone();
            tasks.push(Task::perform(
                async move {
                    crate::db::threads::load_thread_inline_image_bytes(
                        &db,
                        inline_store.as_ref(),
                        req_account,
                        req_thread,
                    )
                    .await
                },
                move |images| Message::ReadingPaneInlineImagesRestored {
                    account_id,
                    thread_id,
                    images,
                },
            ));
        } else {
            tasks.push(
                self.reading_pane
                    .restore_html_renders()
                    .map(Message::ReadingPane),
            );
        }

        let pop_out_ids: Vec<iced::window::Id> = self.pop_out_windows.keys().copied().collect();
        for window_id in pop_out_ids {
            if let Some(PopOutWindow::MessageView(mv)) = self.pop_out_windows.get_mut(&window_id) {
                if mv.inline_images_evicted {
                    let db = Arc::clone(&self.db);
                    let inline_store = self.inline_image_store.clone();
                    let account_id = mv.account_id.clone();
                    let thread_id = mv.thread_id.clone();
                    tasks.push(Task::perform(
                        async move {
                            crate::db::threads::load_thread_inline_image_bytes(
                                &db,
                                inline_store.as_ref(),
                                account_id,
                                thread_id,
                            )
                            .await
                        },
                        move |images| Message::PopOutInlineImagesRestored { window_id, images },
                    ));
                } else if mv.html_body.needs_render() {
                    tasks.push(crate::handlers::pop_out::message_view::start_html_render(
                        window_id, mv, true,
                    ));
                }
            }
        }

        Task::batch(tasks)
    }

    /// Evict all rebuildable UI caches, shrink UI-side SQLite page caches, and
    /// return free heap pages to macOS.
    pub(crate) fn trim_app_caches(&mut self) {
        let (mut html_bytes, mut inline_bytes) = self.reading_pane.trim_caches();

        for window in self.pop_out_windows.values_mut() {
            if let PopOutWindow::MessageView(mv) = window {
                html_bytes += mv.html_body.evict_render();
                if !mv.inline_images.is_empty() {
                    inline_bytes += mv
                        .inline_images
                        .values()
                        .map(image_handle_bytes)
                        .sum::<usize>();
                    mv.inline_images.clear();
                    mv.inline_images.shrink_to_fit();
                    mv.inline_images_evicted = true;
                }
            }
        }

        let (photos_count, photos_bytes) = crate::contact_photos::clear();
        let (logos_count, logos_bytes) = crate::sender_logos::clear();
        let (chat_count, chat_bytes) = self.chat_timeline.as_mut().map_or(
            (0, 0),
            crate::ui::chat_timeline::ChatTimeline::clear_image_handles,
        );

        mail_html::clear_font_cache();
        let translator_unloaded = crate::translate::unload_engines();

        let mut sqlite_shrunk = 0usize;
        if self.db.read_db_state().try_shrink_memory() {
            sqlite_shrunk += 1;
        }
        if self
            .body_store
            .as_ref()
            .is_some_and(rtsk::body_store::BodyStoreReadState::try_shrink_memory)
        {
            sqlite_shrunk += 1;
        }
        if self
            .inline_image_store
            .as_ref()
            .is_some_and(store::inline_image_store::InlineImageStoreReadState::try_shrink_memory)
        {
            sqlite_shrunk += 1;
        }

        let layers_cleared = if self.app_hidden {
            platform::release_hidden_window_layers()
        } else {
            0
        };
        release_allocator_memory();
        self.caches_trimmed = true;

        log::info!(
            "App memory trim: html_bodies={html_bytes}B, inline_images={inline_bytes}B, \
             contact_photos={photos_count} ({photos_bytes}B), sender_logos={logos_count} ({logos_bytes}B), \
             chat_images={chat_count} ({chat_bytes}B), sqlite_shrunk={sqlite_shrunk}/3, \
             translator_unloaded={translator_unloaded}, layers_cleared={layers_cleared}"
        );
    }

    /// Ask iced to shrink GPU swapchains for every open window while the app
    /// is minimized or hidden. Each window reconfigures its full Retina surface
    /// before drawing its next visible frame.
    pub(crate) fn suspend_window_surfaces(&self) -> Task<Message> {
        let mut tasks = Vec::with_capacity(1 + self.pop_out_windows.len());
        tasks.push(iced::window::suspend_surface(self.main_window_id));
        for &window_id in self.pop_out_windows.keys() {
            tasks.push(iced::window::suspend_surface(window_id));
        }
        Task::batch(tasks)
    }

    pub(crate) fn handle_reading_pane_inline_images_restored(
        &mut self,
        account_id: &str,
        thread_id: &str,
        images: Result<HashMap<String, mail_html::Bytes>, String>,
    ) -> Task<Message> {
        let map = match images {
            Ok(map) => map,
            Err(error) => {
                log::warn!("Reloading inline images failed: {error}");
                HashMap::new()
            }
        };
        self.reading_pane
            .restore_inline_images(account_id, thread_id, map)
            .map(Message::ReadingPane)
    }

    pub(crate) fn handle_pop_out_inline_images_restored(
        &mut self,
        window_id: iced::window::Id,
        images: Result<HashMap<String, mail_html::Bytes>, String>,
    ) -> Task<Message> {
        let Some(PopOutWindow::MessageView(mv)) = self.pop_out_windows.get_mut(&window_id) else {
            return Task::none();
        };
        mv.inline_images_evicted = false;
        match images {
            Ok(map) => {
                mv.inline_images = map
                    .into_iter()
                    .map(|(cid, bytes)| (cid, iced::widget::image::Handle::from_bytes(bytes)))
                    .collect();
            }
            Err(error) => log::warn!("Reloading pop-out inline images failed: {error}"),
        }
        let needs = mv.html_body.needs_render();
        crate::handlers::pop_out::message_view::start_html_render(window_id, mv, needs)
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use std::ptr::NonNull;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU8, Ordering};

    use block2::RcBlock;
    use iced::futures::channel::mpsc::UnboundedSender;
    use objc2::rc::Retained;
    use objc2::runtime::{AnyClass, AnyObject, NSObjectProtocol, ProtocolObject};
    use objc2::{MainThreadMarker, msg_send};
    use objc2_app_kit::{
        NSApplication, NSApplicationDidBecomeActiveNotification, NSApplicationDidHideNotification,
        NSApplicationDidUnhideNotification, NSWindowDidDeminiaturizeNotification,
        NSWindowDidMiniaturizeNotification,
    };
    use objc2_foundation::{
        NSArray, NSNotification, NSNotificationCenter, NSNotificationName, NSOperationQueue,
    };

    use super::AppVisibility;

    const STATE_UNKNOWN: u8 = 0;
    const STATE_VISIBLE: u8 = 1;
    const STATE_HIDDEN: u8 = 2;

    pub(super) struct ObserverGuard {
        tokens: Vec<Retained<ProtocolObject<dyn NSObjectProtocol>>>,
    }

    // SAFETY: Tokens are only removed on drop via `NSNotificationCenter::defaultCenter`,
    // which Apple documents as thread-safe for observer removal.
    unsafe impl Send for ObserverGuard {}

    impl Drop for ObserverGuard {
        fn drop(&mut self) {
            let center = NSNotificationCenter::defaultCenter();
            for token in self.tokens.drain(..) {
                let observer: &AnyObject = token.as_ref();
                // SAFETY: `token` was returned by `addObserverForName_object_queue_usingBlock`
                // on the same default notification center.
                unsafe {
                    center.removeObserver(observer);
                }
            }
        }
    }

    fn current_visibility() -> Option<AppVisibility> {
        let mtm = MainThreadMarker::new()?;
        let app = NSApplication::sharedApplication(mtm);
        if app.isHidden() {
            return Some(AppVisibility::Hidden);
        }
        let windows = app.windows();
        let any_visible = windows
            .iter()
            .any(|window| window.isVisible() && !window.isMiniaturized());
        if any_visible {
            Some(AppVisibility::Visible)
        } else {
            Some(AppVisibility::Hidden)
        }
    }

    /// Clear `CALayer.contents` on every hidden or minimized window's
    /// `contentView` layer tree so CoreAnimation drops its strong reference to
    /// the last presented `CAMetalLayer` IOSurface immediately.
    pub(super) fn release_hidden_window_layers() -> usize {
        let Some(mtm) = MainThreadMarker::new() else {
            return 0;
        };
        let app = NSApplication::sharedApplication(mtm);
        let app_hidden = app.isHidden();
        let windows = app.windows();
        let mut cleared = 0usize;

        for window in &windows {
            if !app_hidden && window.isVisible() && !window.isMiniaturized() {
                continue;
            }
            // SAFETY: AppKit `contentView`, `layer`, `sublayers`, and `setContents:`
            // are standard main-thread Objective-C properties on NSWindow/NSView/CALayer.
            unsafe {
                let view: Option<Retained<AnyObject>> = msg_send![&*window, contentView];
                let Some(view) = view else { continue };
                let layer: Option<Retained<AnyObject>> = msg_send![&*view, layer];
                let Some(layer) = layer else { continue };
                let _: () = msg_send![&*layer, setContents: std::ptr::null::<AnyObject>()];
                cleared += 1;
                let sublayers: Option<Retained<NSArray<AnyObject>>> = msg_send![&*layer, sublayers];
                if let Some(sublayers) = sublayers {
                    for sublayer in &sublayers {
                        let _: () =
                            msg_send![&*sublayer, setContents: std::ptr::null::<AnyObject>()];
                        cleared += 1;
                    }
                }
            }
        }

        if cleared > 0
            && let Some(ca_tx) = AnyClass::get(c"CATransaction")
        {
            // SAFETY: `+[CATransaction flush]` is a documented main-thread class method.
            unsafe {
                let _: () = msg_send![ca_tx, flush];
            }
        }
        cleared
    }

    pub(super) fn register_visibility_observers(
        sender: &UnboundedSender<AppVisibility>,
    ) -> ObserverGuard {
        let center = NSNotificationCenter::defaultCenter();
        let main_queue = NSOperationQueue::mainQueue();
        let last_state = Arc::new(AtomicU8::new(STATE_UNKNOWN));

        let names: [&NSNotificationName; 5] = unsafe {
            [
                NSWindowDidMiniaturizeNotification,
                NSWindowDidDeminiaturizeNotification,
                NSApplicationDidHideNotification,
                NSApplicationDidUnhideNotification,
                NSApplicationDidBecomeActiveNotification,
            ]
        };

        let mut tokens = Vec::with_capacity(names.len());
        for name in names {
            let tx = sender.clone();
            let last = Arc::clone(&last_state);
            let block = RcBlock::new(move |_notification: NonNull<NSNotification>| {
                let Some(visibility) = current_visibility() else {
                    return;
                };
                let encoded = match visibility {
                    AppVisibility::Visible => STATE_VISIBLE,
                    AppVisibility::Hidden => STATE_HIDDEN,
                };
                if last.swap(encoded, Ordering::Relaxed) != encoded {
                    let _ = tx.unbounded_send(visibility);
                }
            });
            // SAFETY: `main_queue` runs the callback on the main thread where
            // AppKit queries are valid, and `block` is Send + 'static.
            let token = unsafe {
                center.addObserverForName_object_queue_usingBlock(
                    Some(name),
                    None,
                    Some(&main_queue),
                    &block,
                )
            };
            tokens.push(token);
        }

        ObserverGuard { tokens }
    }

    pub(super) struct MemoryPressureGuard {
        source: dispatch2::DispatchRetained<dispatch2::DispatchSource>,
    }

    // SAFETY: `DispatchSource` is thread-safe for cancellation and drop.
    unsafe impl Send for MemoryPressureGuard {}

    impl Drop for MemoryPressureGuard {
        fn drop(&mut self) {
            self.source.cancel();
        }
    }

    extern "C" fn on_memory_pressure(context: *mut std::ffi::c_void) {
        if context.is_null() {
            return;
        }
        // SAFETY: `context` was created with `Box::into_raw` in
        // `register_memory_pressure` and stays live until `on_pressure_cancel`.
        let tx = unsafe { &*context.cast::<UnboundedSender<()>>() };
        log::info!("macOS memory pressure warning/critical received in app; trimming caches");
        let _ = tx.unbounded_send(());
    }

    extern "C" fn on_pressure_cancel(context: *mut std::ffi::c_void) {
        if context.is_null() {
            return;
        }
        // SAFETY: matches `Box::into_raw` in `register_memory_pressure`; GCD
        // guarantees this runs once after all event handlers complete.
        let _ = unsafe { Box::from_raw(context.cast::<UnboundedSender<()>>()) };
    }

    pub(super) fn register_memory_pressure(sender: UnboundedSender<()>) -> MemoryPressureGuard {
        use dispatch2::{
            _dispatch_source_type_memorypressure, DispatchObject as _, DispatchQueue,
            DispatchQueueGlobalPriority, DispatchSource, GlobalQueueIdentifier,
            dispatch_source_memorypressure_flags_t,
        };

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
        let context = Box::into_raw(Box::new(sender)).cast::<std::ffi::c_void>();
        // SAFETY: `context` lives until `on_pressure_cancel` frees it.
        unsafe {
            source.set_context(context);
        }
        source.set_event_handler_f(on_memory_pressure);
        source.set_cancel_handler_f(on_pressure_cancel);
        source.resume();
        MemoryPressureGuard { source }
    }
}

#[cfg(not(target_os = "macos"))]
mod platform {
    use iced::futures::channel::mpsc::UnboundedSender;

    use super::AppVisibility;

    pub(super) struct ObserverGuard;
    pub(super) struct MemoryPressureGuard;

    pub(super) fn register_visibility_observers(
        _sender: &UnboundedSender<AppVisibility>,
    ) -> ObserverGuard {
        ObserverGuard
    }

    pub(super) fn register_memory_pressure(_sender: UnboundedSender<()>) -> MemoryPressureGuard {
        MemoryPressureGuard
    }

    pub(super) fn release_hidden_window_layers() -> usize {
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn image_handle_bytes_measures_bytes_and_rgba() {
        let encoded = iced::widget::image::Handle::from_bytes(vec![1u8; 512]);
        assert_eq!(image_handle_bytes(&encoded), 512);

        let rgba = iced::widget::image::Handle::from_rgba(4, 4, vec![0u8; 64]);
        assert_eq!(image_handle_bytes(&rgba), 64);

        let path = iced::widget::image::Handle::from_path("missing.png");
        assert_eq!(image_handle_bytes(&path), 0);
    }

    #[test]
    fn evict_render_resets_state_and_marks_needs_render() {
        let mut state = crate::ui::mail_body::HtmlBodyState::default();
        assert!(!state.needs_render());
        assert!(state.set_width(640.0));
        assert!(state.needs_render());
        let _inputs = state.start().expect("inputs after width is set");
        assert!(!state.needs_render());

        let freed = state.evict_render();
        assert_eq!(freed, 0);
        assert!(state.needs_render());
    }
}
