// ── ARCHITECTURE NOTE ───────────────────────────────────
//
// `lib.rs` is the crate root. Sibling modules live next to it; `main.rs` is
// a thin shim that handles the `--service` short-circuit and defers to
// `app::run()`. Tests in `tests/` import via `app::*` because of this lib
// target.
//
//   - `app`          - `App` struct + `boot/title/theme/daemon_theme`
//   - `message`      - `Message` enum
//   - `subscription` - `App::subscription`
//   - `update`       - `App::update` dispatcher
//   - `main_view`    - `App::view` + main-window rendering
//   - `helpers`      - navigation/thread loading helpers and free fns
//   - `handlers/*`   - feature-scoped handler methods on `App`
// ────────────────────────────────────────────────────────

// As of hotpath 0.21, CountingAllocator is a plain generic type the consumer
// must declare as #[global_allocator] themselves - the crate no longer wires
// it up internally under hotpath-alloc. Without this, --alloc builds fall back
// to the system allocator and track_alloc/track_dealloc never fire, so every
// measured function silently reports 0 bytes. This lives in the crate root so
// it applies to both the `app` dev binary and the `runner` (`courly`)
// binary that links `app`.
#[cfg(feature = "hotpath-alloc")]
#[global_allocator]
static ALLOC: hotpath::CountingAllocator = hotpath::CountingAllocator::new();

// Outside `hotpath-alloc` profiling builds, use mimalloc as the global
// allocator for both the UI (`app`) and Service (`courly --service`). On macOS
// Apple Silicon, system `xzone_malloc` retains freed large/small spans in
// dirty deferred-reclaim pages even after `malloc_zone_pressure_relief`;
// mimalloc actively purges freed segments back to the OS on drop and on
// `mi_collect(true)`.
#[cfg(not(feature = "hotpath-alloc"))]
#[global_allocator]
static ALLOC: mimalloc::MiMalloc = mimalloc::MiMalloc;

pub(crate) mod action_resolve;
pub(crate) mod action_wire;
mod admin_config;
mod agent_connect;
mod agent_skills;
mod app;
mod appearance;
mod attachment_drag;
mod search_history;
mod command_dispatch;
mod command_resolver;
mod component;
mod contact_photos;
mod data_dir;
#[cfg(target_os = "macos")]
mod default_mail;
mod db;
mod desktop_notifications;
mod display;
mod domain_expiry;
mod draft_files;
mod draft_wal;
mod favorites;
mod font;
mod font_install;
mod handlers;
pub mod harness;
mod helpers;
mod hidden_addresses;
mod i18n;
mod icon;
mod install_location;
mod keep_running;
#[cfg(target_os = "macos")]
mod localvault;
#[cfg(target_os = "macos")]
mod mailto;
mod main_view;
mod memory_trim;
#[cfg(target_os = "macos")]
mod menu_bar;
mod message;
mod message_grouping;
mod new_mail;
pub mod notification_queue;
mod pop_out;
mod print_message;
mod send_check;
mod sender_logos;
mod sentence_capitals;
pub mod service_client;
mod service_subscription;
mod sidebar_sections;
mod signature_html;
mod subject;
mod extension_store;
#[doc(hidden)]
pub use extension_store::verify_template_channel;
mod studio;
#[cfg(feature = "dev-seed")]
#[doc(hidden)]
pub use studio::signatures::smoke::run_signature_preview;
#[doc(hidden)]
pub use studio::smoke::run_template_preview;
mod subscription;
mod translate;
mod translation_cache;
mod translation_models;
mod ui;
use rtsk::unsubscribe;
mod update;
mod updater;
#[cfg(windows)]
mod windows_open;
mod window_state;

pub(crate) use app::PendingChord;
pub use app::{App, AppMode, Divider, ReadyApp};
pub(crate) use helpers::load_accounts;
pub use message::Message;
pub use service_client::ServiceClient;
pub use ui::label_paint::LabelPaint;

use std::path::PathBuf;

rust_i18n::i18n!("locales", fallback = "en");

pub(crate) static APP_DATA_DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
pub(crate) static DEFAULT_SCALE: std::sync::OnceLock<f32> = std::sync::OnceLock::new();

/// IT-distributable wizard defaults, loaded once at boot from
/// `~/.config/courly/config.toml` (or platform equivalent). When no
/// file exists or it can't be parsed, this holds a `Default` (all
/// sub-tables `None`, no pre-fill applies).
pub(crate) static ADMIN_CONFIG: std::sync::OnceLock<admin_config::AdminConfig> =
    std::sync::OnceLock::new();

/// Returns the loaded admin config, or a default empty one if boot
/// somehow hasn't set it yet (defensive; tests run without boot).
pub(crate) fn admin_config() -> &'static admin_config::AdminConfig {
    ADMIN_CONFIG.get_or_init(admin_config::AdminConfig::default)
}

pub type RunResult = iced::Result;

#[allow(clippy::unwrap_in_result)]
pub fn run() -> RunResult {
    run_app_blocking()
}

#[allow(clippy::unwrap_in_result)]
pub fn run_app_blocking() -> RunResult {
    #[cfg(windows)]
    updater::wait_for_previous_process();
    env_logger::init();
    log::info!("Courly starting");
    i18n::init();
    install_location::install_from_download();
    #[cfg(feature = "hotpath")]
    let _hotpath = hotpath::HotpathGuardBuilder::new("courly::main")
        .percentiles(&[50.0, 95.0, 99.0])
        .functions_limit(0)
        .build();

    #[cfg(feature = "dev-seed")]
    let app_data_dir = {
        let dev_dir = dirs::data_dir()
            .expect("no data dir")
            .join(data_dir::DEV_DATA_DIR_NAME);

        let config = dev_seed::Config::load_or_default();

        // With COURLY_DEV_KEEP_SESSION set, what a relaunch reads to come
        // back to the same place survives the wipe, so that can be tried
        // on the seeded data: the seed is deterministic, the ids match.
        let kept_session = std::env::var_os("COURLY_DEV_KEEP_SESSION")
            .is_some()
            .then(|| data_dir::take_session_files(&dev_dir));

        // Always regenerate - ephemeral dev database
        if dev_dir.exists() {
            std::fs::remove_dir_all(&dev_dir).ok();
        }
        std::fs::create_dir_all(&dev_dir).expect("create dev data dir");
        if let Some(kept) = kept_session {
            data_dir::put_session_files(&dev_dir, kept);
        }

        log::info!(
            "Dev-seed: generating ephemeral database in {}",
            dev_dir.display()
        );
        dev_seed::seed_database(&config, &dev_dir).expect("dev-seed failed");

        dev_dir
    };

    #[cfg(not(feature = "dev-seed"))]
    let app_data_dir = data_dir::resolve(&dirs::data_dir().expect("no data dir"));

    // The DB is no longer opened here. Phase 1.5 makes the Service the
    // canonical owner of boot-time DB work (migrations, recovery, sweep,
    // backfill); the UI's `ReadyApp::from_boot_ready` opens its own
    // read-side ReadDbState after the Service handshake completes.

    let detected_scale = display::detect_default_scale();
    let _ = DEFAULT_SCALE.set(detected_scale);

    #[cfg(any(target_os = "linux", target_os = "windows"))]
    let system_font_family = {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .ok();
        rt.and_then(|rt| {
            let fonts = rt.block_on(system_fonts::SystemFonts::detect());
            fonts.ui.map(|f| f.family)
        })
    };
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    let system_font_family = None;
    // Windows may report a message font that is unavailable to the renderer.
    // Keep the user's UI family when present, otherwise load the bundled fallback.
    #[cfg(windows)]
    let system_font_family = system_font_family.filter(|family| {
        iced::advanced::graphics::text::font_system()
            .read()
            .is_ok_and(|fonts| fonts.families().any(|name| name == family.as_str()))
    });
    font::set_system_ui_font(system_font_family);

    contact_photos::load_async(&app_data_dir);
    sender_logos::load(&app_data_dir);
    let _ = APP_DATA_DIR.set(app_data_dir);
    let _ = ADMIN_CONFIG.set(admin_config::load().unwrap_or_default());

    let mut app = iced::daemon(App::boot, App::update, App::view)
        .title(App::title)
        .theme(App::daemon_theme)
        .scale_factor(|app, _window| app.scale_factor())
        .subscription(App::subscription)
        .default_font(font::text());

    for f in font::load() {
        app = app.font(f);
    }

    app.run()
}
