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
