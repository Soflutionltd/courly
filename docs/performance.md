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

## Measurement log

| Date | Commit | Scenario | Pass | App (MiB) | Service (MiB) | Total (MiB) | Note |
| --- | --- | --- | --- | --- | --- | --- | --- |
| 2026-12-06 | `715f0ad0` | Scenario 1 (idle 60s) | 1 | 80.5 | 70.0 | 150.4 | baseline origin/main |
| 2026-12-06 | `715f0ad0` | Scenario 2 (dock 30s) | 1 | 80.4 | 70.0 | 150.4 | baseline origin/main |
| 2026-12-06 | `715f0ad0` | Scenario 1 (idle 60s) | 2 | 82.7 | 65.0 | 147.6 | baseline origin/main |
| 2026-12-06 | `715f0ad0` | Scenario 2 (dock 30s) | 2 | 75.3 | 64.9 | 140.2 | baseline origin/main |
