#!/usr/bin/env bash
# Reproducible macOS memory footprint benchmark for Courly (and optional
# comparison apps via --measure-pids).
#
# Usage:
#   scripts/measure-memory.sh [--no-build] [--runs N] [--idle-secs 60]
#                             [--dock-secs 30] [--note "label"] [--interactive]
#   scripts/measure-memory.sh --measure-pids "Label" <pid1> [pid2 ...]
#
# Uses dev-seed in an isolated temporary directory under target/ so real
# user accounts are never touched.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"
PERF_DOC="${REPO_ROOT}/docs/performance.md"

DO_BUILD=1
RUNS=2
IDLE_SECS=60
DOCK_SECS=30
NOTE=""
INTERACTIVE=0
MEASURE_PIDS_LABEL=""
MEASURE_PIDS=()

while [[ $# -gt 0 ]]; do
    case "$1" in
        --no-build)
            DO_BUILD=0
            shift
            ;;
        --runs)
            RUNS="$2"
            shift 2
            ;;
        --idle-secs)
            IDLE_SECS="$2"
            shift 2
            ;;
        --dock-secs)
            DOCK_SECS="$2"
            shift 2
            ;;
        --note)
            NOTE="$2"
            shift 2
            ;;
        --interactive)
            INTERACTIVE=1
            shift
            ;;
        --measure-pids)
            MEASURE_PIDS_LABEL="$2"
            shift 2
            while [[ $# -gt 0 ]]; do
                MEASURE_PIDS+=("$1")
                shift
            done
            ;;
        *)
            echo "Unknown argument: $1" >&2
            exit 1
            ;;
    esac
done

phys_footprint_bytes() {
    local pid="$1"
    local out
    out="$(/usr/bin/footprint -f bytes "${pid}" 2>/dev/null || true)"
    /usr/bin/python3 -c '
import re, sys
text = sys.stdin.read()
m = re.search(r"phys_footprint:\s*(\d+)\s*B", text)
if m:
    print(m.group(1))
else:
    sys.exit(1)
' <<< "${out}"
}

bytes_to_mib() {
    /usr/bin/python3 -c 'import sys; print(f"{int(sys.argv[1]) / 1048576.0:.1f}")' "$1"
}

if [[ -n "${MEASURE_PIDS_LABEL}" ]]; then
    total_bytes=0
    for pid in "${MEASURE_PIDS[@]}"; do
        b="$(phys_footprint_bytes "${pid}")"
        mib="$(bytes_to_mib "${b}")"
        echo "  PID ${pid}: ${mib} MiB (${b} B)"
        total_bytes=$((total_bytes + b))
    done
    total_mib="$(bytes_to_mib "${total_bytes}")"
    echo "${MEASURE_PIDS_LABEL}: ${total_mib} MiB total (${total_bytes} B across ${#MEASURE_PIDS[@]} process(es))"
    exit 0
fi

if [[ "${DO_BUILD}" -eq 1 ]]; then
    echo "Building courly (profile=local, features=dev-seed)..."
    (cd "${REPO_ROOT}" && cargo +1.99.0 build --profile local -p runner --features dev-seed)
fi

BIN="${REPO_ROOT}/target/local/courly"
if [[ ! -x "${BIN}" ]]; then
    echo "Binary not found at ${BIN}" >&2
    exit 1
fi

COMMIT="$(git -C "${REPO_ROOT}" rev-parse --short HEAD)"
DATE="$(date +%Y-%m-%d)"
ACTIVE_APP_PID=""
ACTIVE_TMP_HOME=""

cleanup() {
    if [[ -n "${ACTIVE_APP_PID}" ]] && kill -0 "${ACTIVE_APP_PID}" 2>/dev/null; then
        kill -TERM "${ACTIVE_APP_PID}" 2>/dev/null || true
        for _ in 1 2 3 4 5 6 7 8 9 10; do
            if ! kill -0 "${ACTIVE_APP_PID}" 2>/dev/null; then
                break
            fi
            sleep 0.5
        done
        kill -KILL "${ACTIVE_APP_PID}" 2>/dev/null || true
    fi
    if [[ -n "${ACTIVE_TMP_HOME}" ]] && [[ -d "${ACTIVE_TMP_HOME}" ]]; then
        rm -rf "${ACTIVE_TMP_HOME}"
    fi
}
trap cleanup EXIT INT TERM

find_service_pid() {
    local app_pid="$1"
    local data_marker="$2"
    local svc_pid=""
    for _ in $(seq 1 60); do
        svc_pid="$(pgrep -P "${app_pid}" -f -- "--service" | head -n 1 || true)"
        if [[ -n "${svc_pid}" ]]; then
            echo "${svc_pid}"
            return 0
        fi
        svc_pid="$(pgrep -lf courly | grep -- "--service" | grep -F "${data_marker}" | awk '{print $1}' | head -n 1 || true)"
        if [[ -n "${svc_pid}" ]]; then
            echo "${svc_pid}"
            return 0
        fi
        sleep 0.5
    done
    return 1
}

wait_for_window() {
    local app_pid="$1"
    for _ in $(seq 1 40); do
        local count
        count="$(/usr/bin/osascript -e "tell application \"System Events\" to tell (first application process whose unix id is ${app_pid}) to count of windows" 2>/dev/null || echo "0")"
        if [[ "${count}" -ge 1 ]]; then
            return 0
        fi
        sleep 0.5
    done
    return 1
}

open_newsletter_auto() {
    local app_pid="$1"
    # Select a thread in the Inbox list (j moves selection down and opens it
    # in the reading pane; pressing j a few times reaches a seeded HTML
    # newsletter / rich message).
    /usr/bin/osascript <<EOF >/dev/null 2>&1 || true
tell application "System Events"
    tell (first application process whose unix id is ${app_pid})
        set frontmost to true
        delay 0.5
        keystroke "j"
        delay 0.4
        keystroke "j"
        delay 0.4
        keystroke "j"
    end tell
end tell
EOF
}

minimize_window_auto() {
    local app_pid="$1"
    /usr/bin/osascript <<EOF >/dev/null 2>&1 || true
tell application "System Events"
    tell (first application process whose unix id is ${app_pid})
        if (count of windows) > 0 then
            set value of attribute "AXMinimized" of window 1 to true
        end if
    end tell
end tell
EOF
}

record_row() {
    local scenario="$1"
    local pass="$2"
    local app_bytes="$3"
    local svc_bytes="$4"
    local total_bytes=$((app_bytes + svc_bytes))
    local app_mib
    local svc_mib
    local total_mib
    app_mib="$(bytes_to_mib "${app_bytes}")"
    svc_mib="$(bytes_to_mib "${svc_bytes}")"
    total_mib="$(bytes_to_mib "${total_bytes}")"
    local row="| ${DATE} | \`${COMMIT}\` | ${scenario} | ${pass} | ${app_mib} | ${svc_mib} | ${total_mib} | ${NOTE} |"
    echo "${row}"
    echo "${row}" >> "${PERF_DOC}"
}

for pass in $(seq 1 "${RUNS}"); do
    echo "=== Pass ${pass}/${RUNS} (commit ${COMMIT}) ==="
    ACTIVE_TMP_HOME="${REPO_ROOT}/target/measure-memory-$$-pass${pass}"
    rm -rf "${ACTIVE_TMP_HOME}"
    mkdir -p "${ACTIVE_TMP_HOME}/Library/Application Support"

    (
        cd "${REPO_ROOT}"
        exec env HOME="${ACTIVE_TMP_HOME}" "${BIN}" >/dev/null 2>&1
    ) &
    ACTIVE_APP_PID=$!

    SVC_PID="$(find_service_pid "${ACTIVE_APP_PID}" "${ACTIVE_TMP_HOME}")"
    echo "Started app PID=${ACTIVE_APP_PID}, service PID=${SVC_PID}"

    if wait_for_window "${ACTIVE_APP_PID}"; then
        sleep 3
        if [[ "${INTERACTIVE}" -eq 1 ]]; then
            echo "Open Inbox and display an HTML newsletter, then press Enter..."
            read -r _
        else
            open_newsletter_auto "${ACTIVE_APP_PID}"
        fi
    else
        echo "Warning: could not query window via System Events (Accessibility permission?); continuing after startup wait." >&2
        sleep 5
    fi

    echo "Scenario 1: waiting ${IDLE_SECS}s idle..."
    sleep "${IDLE_SECS}"
    APP_S1="$(phys_footprint_bytes "${ACTIVE_APP_PID}")"
    SVC_S1="$(phys_footprint_bytes "${SVC_PID}")"
    record_row "Scenario 1 (idle ${IDLE_SECS}s)" "${pass}" "${APP_S1}" "${SVC_S1}"

    if [[ "${INTERACTIVE}" -eq 1 ]]; then
        echo "Minimize the Courly window into the Dock, then press Enter..."
        read -r _
    else
        minimize_window_auto "${ACTIVE_APP_PID}"
    fi

    echo "Scenario 2: waiting ${DOCK_SECS}s minimized..."
    sleep "${DOCK_SECS}"
    APP_S2="$(phys_footprint_bytes "${ACTIVE_APP_PID}")"
    SVC_S2="$(phys_footprint_bytes "${SVC_PID}")"
    record_row "Scenario 2 (dock ${DOCK_SECS}s)" "${pass}" "${APP_S2}" "${SVC_S2}"

    cleanup
    ACTIVE_APP_PID=""
    ACTIVE_TMP_HOME=""
done
