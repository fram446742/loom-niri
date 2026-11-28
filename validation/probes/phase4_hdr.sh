#!/usr/bin/env bash
# Operator-run Phase 4 KMS/HDR/VRR probe.
#
# Default is DRY RUN. Execution requires LOOM_ALLOW_DRM=1 and a free VT number
# echoed by the user; the agent must not run --execute without authorization.
set -u

ROOT=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.." && pwd)
BINARY=${LOOM_PHASE4_BINARY:-/var/tmp/loom-phase3/target/debug/loom-niri}
CONFIG=${LOOM_PHASE4_CONFIG:-$ROOT/validation/fixtures/configs/phase4-hdr.kdl}
VT=${LOOM_PHASE4_VT:-}
OUT=${LOOM_PHASE4_OUT:-/tmp/loom-phase4-$(date +%Y%m%d-%H%M%S)}
EXECUTE=0
[ "${1:-}" = "--execute" ] && EXECUTE=1

say() { printf '%s\n' "$*"; }
die() { printf 'REFUSED: %s\n' "$*" >&2; exit 2; }

[ -x "$BINARY" ] || die "binary is missing or not executable: $BINARY"
[ -f "$CONFIG" ] || die "config is missing: $CONFIG"
"$BINARY" validate -c "$CONFIG" >/dev/null 2>&1 || die "config does not validate: $CONFIG"

say "binary: $BINARY"
say "config: $CONFIG"
say "output: $OUT"
say "planned: launch verified Loom on a free VT; DP-1 3840x2160@160, max-bpc 10, VRR, HDR on"
say "evidence: connector/output state before+after, renderer plan, JSON/JUnit, logs"
if [ "$EXECUTE" -ne 1 ]; then
    say "DRY RUN. Re-run with --execute from the free VT after explicit authorization."
    exit 0
fi

[ "${LOOM_ALLOW_DRM:-0}" = "1" ] || die "set LOOM_ALLOW_DRM=1 only after explicit authorization"
[ -n "$VT" ] || die "set LOOM_PHASE4_VT to the free VT (check fgconsole)"
if command -v fgconsole >/dev/null 2>&1; then
    current=$(fgconsole 2>/dev/null || true)
    [ "$current" = "$VT" ] || die "current VT is ${current:-unknown}, expected $VT"
fi
if pgrep -x loom-niri >/dev/null 2>&1; then
    die "a loom-niri process is already running; this script only owns the process it starts"
fi

mkdir -p "$OUT"
"$ROOT/validation/probes/kms_state.py" --out "$OUT/kms-before.json" >/dev/null
"$BINARY" --config "$CONFIG" >"$OUT/compositor.log" 2>&1 &
pid=$!
cleanup() {
    kill "$pid" 2>/dev/null || true
    wait "$pid" 2>/dev/null || true
}
trap cleanup EXIT INT TERM

socket=""
for _ in $(seq 1 200); do
    socket=$(find "${XDG_RUNTIME_DIR:-/run/user/$(id -u)}" -maxdepth 1 -name 'loom-niri.*.sock' -print -quit 2>/dev/null || true)
    [ -n "$socket" ] && break
    sleep 0.1
done
[ -n "$socket" ] || die "Loom did not create an IPC socket; see $OUT/compositor.log"

export LOOM_NIRI_SOCKET="$socket" NIRI_SOCKET="$socket"
"$BINARY" msg --json outputs >"$OUT/outputs-hdr.json"
"$ROOT/validation/probes/kms_state.py" --binary "$BINARY" --socket "$socket" --out "$OUT/kms-after.json" >/dev/null
if [ -n "${LOOM_PHASE4_HDR_CMD:-}" ]; then
    sh -c "$LOOM_PHASE4_HDR_CMD" >"$OUT/hdr-client.log" 2>&1 || true
    sleep 2
    "$BINARY" msg --json outputs >"$OUT/outputs-after-client.json"
fi
say "captured: $OUT"
say "quit Loom with Ctrl+C or switch back to the previous VT; this script kills only its own PID"
wait "$pid"
