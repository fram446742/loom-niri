#!/usr/bin/env bash
# Start the isolated niri test session with full debug logging.
# Run this ON tty3; niri takes over the VT. The log survives after exit.
set -u
ROOT=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.." && pwd)
. "$ROOT/scripts/pending-checks/lib-guard.sh"
DIR=${1:-${NIRI_TEST_DIR:-/tmp/niri-test-session}}
guard_require_temp_dir "$DIR"
[ -f "$DIR/config.kdl" ] || { echo "missing $DIR/config.kdl; run isolated-session.sh first" >&2; exit 2; }
guard_refuse_user_config "$DIR/config.kdl"
NIRI_BIN=${NIRI_BIN:-"$ROOT/target/debug/niri"}
[ -x "$NIRI_BIN" ] || { echo "missing $NIRI_BIN; cargo build -p niri" >&2; exit 2; }
guard_refuse_system_binary "$NIRI_BIN"
LOG=${NIRI_LOG:-/tmp/niri-test-session.log}
: > "$LOG"
echo "config: $DIR/config.kdl"
echo "binary: $NIRI_BIN ($("$NIRI_BIN" --version 2>/dev/null | head -1))"
echo "log:    $LOG"
exec env NIRI_RENDERER="${NIRI_RENDERER:-vulkan}" RUST_LOG="${RUST_LOG:-niri=debug}" \
  "$NIRI_BIN" -c "$DIR" >>"$LOG" 2>&1
