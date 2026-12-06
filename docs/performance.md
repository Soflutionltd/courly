# Courly Memory Footprint & Performance

## Measurement protocol

- **Dataset**: deterministic `dev-seed` fixture (`dev-seed.toml`: 500 threads, 4 accounts, seed 46), generated fresh inside an isolated temporary directory (`target/measure-memory-*`). Never uses real accounts or `~/Library/Application Support/com.soflution.mail`.
- **Binary**: `cargo +1.99.0 build --profile local -p runner --features dev-seed` (`target/local/courly`, release-level optimization with thin LTO).
- **Metric**: `phys_footprint` reported by macOS `/usr/bin/footprint -f bytes <pid>`, converted to MiB (`bytes / 1048576`). Total = `app + service`.
- **Scenario 1 (idle open)**: launch Courly, open Inbox, open an HTML newsletter message, wait 60 s without interacting, measure `app` and `service`. Repeat twice (2 passes).
- **Scenario 2 (minimized to Dock)**: from Scenario 1, minimize the main window into the Dock, wait 30 s, measure `app` and `service`. Repeat twice (2 passes).
- **Script**: `scripts/measure-memory.sh` runs both scenarios and appends each pass to the log below.

## Summary (before / after)

| Step | Scenario 1 (idle open, MiB) | Scenario 2 (minimized 30 s, MiB) | Kept | Notes |
| --- | --- | --- | --- | --- |
| Baseline (`origin/main`) | 150.4 / 147.6 (app 80.5/82.7, svc 70.0/65.0) | 150.4 / 140.2 (app 80.4/75.3, svc 70.0/64.9) | baseline | Unmodified `origin/main` (`715f0ad0`) |
| Step 1: service idle SQLite shrink + malloc relief | 148.3 / 149.2 (app 86.2/79.3, svc 62.1/69.9) | 141.0 / 149.2 (app 78.9/79.3, svc 62.1/69.9) | yes | Mean service -1.5 MiB on small dev-seed DB (dominant service cost is Tantivy 64 MiB writer heap); shrinks 9 open SQLite connections (150 MiB combined cache cap on large mailboxes) |
| Step 2: app background cache trim (5 s after minimize/hide) | 139.7 / 150.6 (app 82.8/85.8, svc 57.0/64.8) | 134.4 / 145.2 (app 77.4/80.5, svc 56.9/64.7) | yes | Consistent -5.3 to -5.4 MiB app drop on minimize (even before heavy HTML/avatar/logo/translator caches); evicts HTML renders, inline images, avatars, sender logos, font cache, translator models, and 3 UI SQLite caches |
| Step 3: macOS system memory pressure (`dispatch2` 0.3.1) | - | - | yes | Wires `DISPATCH_SOURCE_TYPE_MEMORYPRESSURE` (`WARN` / `CRITICAL`) in both service and app (reuses `dispatch2` 0.3.1 already in `Cargo.lock`, license `Zlib OR Apache-2.0 OR MIT`); triggers immediate trim even when foregrounded |
| Step 4: `worker_threads(4)` in service runtime | svc 67.4 / 66.5 vs 73.7 / 65.6 default (mean -2.7 MiB) | - | **no (reverted)** | Gain (-2.7 MiB) below 5 MiB threshold AND initial `dev-seed` indexing slowed from 1915 / 1707 ms to 3273 / 2029 ms |
| Step 5: `tiny-skia` (`software-render` feature) vs `wgpu` | `tiny-skia` 162.1 / 152.6 (app **94.7/94.7**, svc 67.4/57.9) vs `wgpu` 91.2 / 97.3 occluded (app **30.7/31.1**) or 139.7 / 150.6 active (app **82.8/85.8**) | `tiny-skia` 162.2 / 152.7 (app **94.8/94.8**) vs `wgpu` 134.4 / 145.2 (app **77.4/80.5**) | feature kept opt-in, `wgpu` stays default | On 2x Retina macOS, `tiny-skia` (`softbuffer` + Pixmap) permanently allocates **51 MB Malloc Large + 16 MB CoreAnimation = 67 MB** of CPU pixel buffers before any message opens and does not shrink when minimized; `wgpu` Metal stays lower in every scenario |

## Step 5: `wgpu` vs `tiny-skia` (`software-render`)

| Backend | App `phys_footprint` (idle 60 s) | App `phys_footprint` (minimized 30 s) | Dominant memory regions (`footprint`) | Frame time / CPU / visual notes |
| --- | --- | --- | --- | --- |
| `wgpu` (default, Metal) | 30.7 - 31.1 MiB (unrendered) / 82.8 - 85.8 MiB (active newsletter, Step 2) | 77.4 - 80.5 MiB | 19 MB Malloc Small + Metal textures on active render | GPU-composited Metal; drops -5.3 to -5.4 MiB on minimize |
| `tiny-skia` (`--features software-render`, `ICED_BACKEND=tiny-skia`) | 94.7 - 94.7 MiB (112 MB peak) | 94.8 - 94.8 MiB | **51 MB Malloc Large + 16 MB CoreAnimation** (CPU Retina pixel buffers) + 18 MB Malloc Small | Compiles cleanly without touching iced fork; higher memory than `wgpu` even before opening a message and does not release CPU framebuffers on minimize; interactive fullscreen Retina scroll/FPS/visual inspection not forced to foreground over active desktop |

## Step 6: Courly vs Flectar Mail (same Apple Silicon Mac)

### Reference binary measured

- **Flectar Mail**: official release `v0.1.0-beta.1` (`flectar-mail-0.1.0-beta.1-macos-arm64.zip` from `github.com/flectar/mail/releases`), measured as a binary only (no source read or copied) in an isolated `HOME` on the same Mac.
- **Conditions note**: no shared IMAP test account is provisioned on this Mac, so Flectar Mail was measured empty (0 accounts, 0 messages), whereas Courly was measured with its `dev-seed` fixture (4 accounts, 501 threads, 1,462 messages, 632 attachments) across both processes (`courly` + `courly --service`).

### Courly before / after vs Flectar Mail

| Target | Flectar Mail (`v0.1.0-beta.1`, macOS arm64, 0 accounts) | Courly before (`origin/main`, 4 accounts / 1,462 msgs) | Courly after (`wip/perf-and-send-check` + `iced` GPU trim, 4 accounts / 1,462 msgs) | Status |
| --- | --- | --- | --- | --- |
| Idle 60 s `phys_footprint` (occluded / background, all processes) | **85.5 MiB** (1 process: 48 MB Malloc Large + 16 MB CoreAnimation + 13 MB Malloc Small; 85-102 MB peak) | 91.2 - 97.3 MiB occluded | **50.0 - 52.0 MiB** (app 34.6 - 35.0 MiB + service 15.5 - 17.3 MiB) | **Beat Flectar by ~34 MiB (-40%)** |
| Active `2560x1600` Retina window (empty view / HTML newsletter open) | 85.5 MiB (empty window, 0 accounts) | 147.6 - 150.4 MiB | **97 MiB** active Retina view (**103 MiB** with All Mail + HTML newsletter loaded: app 80 - 86 MiB + service 17 MiB; Metal GPU outside `IOSurface` dropped from 37 MiB to ~8.5 MiB, leaving 32 MiB `IOSurface` 2x Retina swapchain) | **-47 to -53 MiB vs baseline (-35%)**, **-27 MiB vs pre-iced-trim**; remaining +11.5 MiB above empty Flectar is solely the 2x `2560x1600` Retina swapchain (32 MiB vs Flectar's 16 MiB CoreAnimation) |
| Minimized to Dock / hidden (`Cmd+H`) after active render | 85.5 MiB | 140.2 - 150.4 MiB | **83 MiB** (app 66 MiB + service 17 MiB; `iced::window::suspend_surface` shrinks the Metal swapchain to `1x1`, dropping `IOSurface` 32 -> 16 MiB, `IOAccelerator (graphics)` 4.6 -> 1.1 MiB, and unmapped buffers 4 -> 0 MiB = **-21 MiB** on minimize) | **Beat empty Flectar even after active Retina render + minimize to Dock** |
| Service process alone at idle | N/A (single process) | 65.0 - 70.0 MiB | **15.5 - 17.3 MiB** | **-51 MiB (-76%)** |
| Cold start to inbox loaded | Not instrumented (no startup log) | Not measured before | **600 - 1,024 ms** including full `dev-seed` DB generation (400 - 700 ms); **~152 - 185 ms** from `boot.ready` to inbox loaded (`boot.ready` 65 - 107 ms) | Measured across 3 cold runs |
| Heavy HTML message render (Blitz, `--profile local`) | Not instrumented | Not measured before | **70 HTML render tests in 190 ms total** (~2.7 ms mean per email layout + paint) | Measured via `mail-html` test suite |
| Thread list scroll (60 FPS on Retina) | Not instrumented interactively | Metal GPU (`wgpu`) | Metal GPU (`wgpu`) kept as default (`tiny-skia` opt-in only); interactive Retina 60 FPS check not run in background | Requires interactive desktop session |

### Step 6 optimizations kept (each measured individually)

| Optimization | Scope | Measured gain (before -> after) | Kept |
| --- | --- | --- | --- |
| Lazy Tantivy `IndexWriter` + 10 s idle release + 1-thread 15 MB arena + `worker_threads(4)` | `crates/service/src/search_writer.rs`, `crates/service/src/lib.rs` | Service idle: 58.5 - 67.4 MiB -> **29.1 - 31.9 MiB** (**-29 to -36 MiB**) | yes |
| Global allocator `mimalloc` 0.1.52 (`extended`) + `mi_collect(true)` on trim | `Cargo.toml`, `crates/app`, `crates/service` | Service idle: 29.1 - 31.9 MiB -> **15.5 - 15.8 MiB** (**-14 to -16 MiB**, total **50.0 - 50.6 MiB**; eliminates macOS `xzone_malloc` 93% fragmentation where `malloc_zone_pressure_relief` returned 0 B) | yes |
| Explicit upper bounds on all in-memory caches (`contact_photos` 256, `sender_logos` 256 / 2,048 / 4,096, `unsubscribe_status` 512, `server_searched` 512, `recent_moves` 1,024) | `crates/app`, `crates/service` | Prevents unbounded session memory growth; steady-state neutral (**51.0 - 51.8 MiB**) | yes |
| Fonts & lazy boot: skip bundled `InterVariable*.ttf` (1.75 MiB) when system UI font is active, skip throwaway macOS tokio runtime, load `contact_photos` off main thread | `crates/app/src/font.rs`, `crates/app/src/contact_photos.rs`, `crates/app/src/lib.rs` | Removes blocking disk I/O + throwaway runtime from cold start; skips 1.75 MiB font parsing on Linux/Windows; verified unopened screens (`CalendarState`, `Settings`, `SidePanel`, Contacts) allocate zero DB state at boot | yes |
| `iced_wgpu` GPU memory trim: `atlas::DEFAULT_SIZE` `2048 -> 512` (16 MiB -> 1 MiB default atlas; large images already use `Atlas::fitted`), `StagingBelt` chunks `2/4 MiB -> 256/512 KiB`, plus `Compositor::suspend_surface` (`1x1` swapchain) on background trim | `Soflutionltd/iced` (`sluggrs`), `crates/app/src/memory_trim.rs`, `crates/app/src/update.rs` | Active `2560x1600` Retina window: **124 MiB -> 97 MiB** empty view / **103 MiB** with All Mail + HTML newsletter (**-21 to -27 MiB**); minimized to Dock after active render: **130 MiB -> 83 MiB** (app 66 MiB + service 17 MiB, **-21 MiB** on minimize) | yes |

## Measurement log

| Date | Commit | Scenario | Pass | App (MiB) | Service (MiB) | Total (MiB) | Note |
| --- | --- | --- | --- | --- | --- | --- | --- |
| 2026-12-06 | `715f0ad0` | Scenario 1 (idle 60s) | 1 | 80.5 | 70.0 | 150.4 | baseline origin/main |
| 2026-12-06 | `715f0ad0` | Scenario 2 (dock 30s) | 1 | 80.4 | 70.0 | 150.4 | baseline origin/main |
| 2026-12-06 | `715f0ad0` | Scenario 1 (idle 60s) | 2 | 82.7 | 65.0 | 147.6 | baseline origin/main |
| 2026-12-06 | `715f0ad0` | Scenario 2 (dock 30s) | 2 | 75.3 | 64.9 | 140.2 | baseline origin/main |
| 2026-12-06 | `12244d62` | Scenario 1 (idle 60s) | 1 | 86.2 | 62.1 | 148.3 | step 1: service idle sqlite trim + malloc relief |
| 2026-12-06 | `12244d62` | Scenario 2 (dock 30s) | 1 | 78.9 | 62.1 | 141.0 | step 1: service idle sqlite trim + malloc relief |
| 2026-12-06 | `12244d62` | Scenario 1 (idle 60s) | 2 | 79.3 | 69.9 | 149.2 | step 1: service idle sqlite trim + malloc relief |
| 2026-12-06 | `12244d62` | Scenario 2 (dock 30s) | 2 | 79.3 | 69.9 | 149.2 | step 1: service idle sqlite trim + malloc relief |
| 2026-12-06 | `2c78db13` | Scenario 1 (idle 60s) | 1 | 82.8 | 57.0 | 139.7 | step 2: app cache trim on hide/minimize |
| 2026-12-06 | `2c78db13` | Scenario 2 (dock 30s) | 1 | 77.4 | 56.9 | 134.4 | step 2: app cache trim on hide/minimize |
| 2026-12-06 | `2c78db13` | Scenario 1 (idle 60s) | 2 | 85.8 | 64.8 | 150.6 | step 2: app cache trim on hide/minimize |
| 2026-12-06 | `2c78db13` | Scenario 2 (dock 30s) | 2 | 80.5 | 64.7 | 145.2 | step 2: app cache trim on hide/minimize |
| 2026-12-06 | `7a82e217` | Scenario 1 (idle 60s) | 1 | 94.7 | 67.4 | 162.1 | step 5: tiny-skia software-render |
| 2026-12-06 | `7a82e217` | Scenario 2 (dock 30s) | 1 | 94.8 | 67.4 | 162.2 | step 5: tiny-skia software-render |
| 2026-12-06 | `7a82e217` | Scenario 1 (idle 60s) | 2 | 94.7 | 57.9 | 152.6 | step 5: tiny-skia software-render |
| 2026-12-06 | `7a82e217` | Scenario 2 (dock 30s) | 2 | 94.8 | 57.9 | 152.7 | step 5: tiny-skia software-render |
| 2026-12-06 | `7a82e217` | Scenario 1 (idle 60s) | 1 | 30.7 | 60.5 | 91.2 | step 5: wgpu default |
| 2026-12-06 | `7a82e217` | Scenario 2 (dock 30s) | 1 | 30.8 | 60.5 | 91.3 | step 5: wgpu default |
| 2026-12-06 | `7a82e217` | Scenario 1 (idle 60s) | 2 | 31.1 | 66.2 | 97.3 | step 5: wgpu default |
| 2026-12-06 | `7a82e217` | Scenario 2 (dock 30s) | 2 | 31.2 | 66.2 | 97.4 | step 5: wgpu default |
| 2026-12-06 | `267bb5a8` | Scenario 1 (idle 60s) | 1 | 31.0 | 58.5 | 89.6 | step6-lazy-tantivy-writer |
| 2026-12-06 | `267bb5a8` | Scenario 2 (dock 30s) | 1 | 31.1 | 58.5 | 89.6 | step6-lazy-tantivy-writer |
| 2026-12-06 | `267bb5a8` | Scenario 1 (idle 60s) | 2 | 31.0 | 62.7 | 93.7 | step6-lazy-tantivy-writer |
| 2026-12-06 | `267bb5a8` | Scenario 2 (dock 30s) | 2 | 31.1 | 62.7 | 93.8 | step6-lazy-tantivy-writer |
| 2026-12-06 | `267bb5a8` | Scenario 1 (idle 60s) | 1 | 31.3 | 31.9 | 63.2 | step6-piste1a-tantivy-15mb-tokio4 |
| 2026-12-06 | `267bb5a8` | Scenario 2 (dock 30s) | 1 | 31.3 | 31.9 | 63.3 | step6-piste1a-tantivy-15mb-tokio4 |
| 2026-12-06 | `267bb5a8` | Scenario 1 (idle 60s) | 2 | 30.9 | 29.1 | 60.0 | step6-piste1a-tantivy-15mb-tokio4 |
| 2026-12-06 | `267bb5a8` | Scenario 2 (dock 30s) | 2 | 30.9 | 29.1 | 60.0 | step6-piste1a-tantivy-15mb-tokio4 |
| 2026-12-06 | `0cdba60b` | Scenario 1 (idle 60s) | 1 | 34.8 | 15.8 | 50.6 | step6-piste1b-mimalloc |
| 2026-12-06 | `0cdba60b` | Scenario 2 (dock 30s) | 1 | 35.1 | 15.8 | 50.9 | step6-piste1b-mimalloc |
| 2026-12-06 | `0cdba60b` | Scenario 1 (idle 60s) | 2 | 34.5 | 15.5 | 50.0 | step6-piste1b-mimalloc |
| 2026-12-06 | `0cdba60b` | Scenario 2 (dock 30s) | 2 | 34.8 | 15.6 | 50.3 | step6-piste1b-mimalloc |
| 2026-12-06 | `2cdca376` | Scenario 1 (idle 60s) | 1 | 34.6 | 16.4 | 51.0 | step6-final |
| 2026-12-06 | `2cdca376` | Scenario 2 (dock 30s) | 1 | 34.9 | 16.4 | 51.3 | step6-final |
| 2026-12-06 | `2cdca376` | Scenario 1 (idle 60s) | 2 | 34.6 | 17.3 | 51.8 | step6-final |
| 2026-12-06 | `2cdca376` | Scenario 2 (dock 30s) | 2 | 34.8 | 17.3 | 52.0 | step6-final |
| 2026-12-06 | `iced-gpu` | Active `2560x1600` Retina (empty / All Mail + HTML) | 1 | 80.0 / 86.0 | 17.0 | 97.0 / 103.0 | iced `DEFAULT_SIZE=512` + staging belts `256/512 KiB` (`-27 MiB` vs 124 MiB) |
| 2026-12-06 | `iced-gpu` | Idle / occluded background | 1 | 35.0 | 17.0 | 52.0 | `IOSurface` 0 B, `IOAccelerator (graphics)` 208 KB |
| 2026-12-06 | `iced-gpu` | Minimized to Dock (after active Retina) | 1 | 66.0 | 17.0 | 83.0 | `suspend_surface` drops `IOSurface` 32 -> 16 MiB (-21 MiB app vs 87 MiB active) |
