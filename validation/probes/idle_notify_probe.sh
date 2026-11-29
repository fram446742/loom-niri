#!/bin/sh
# Compile (into $TMPDIR) and run the ext-idle-notify probe against the current
# Wayland session. Usage: idle_notify_probe.sh [timeout_ms] [duration_s]
set -eu
repo=$(CDPATH= cd -- "$(dirname -- "$0")/../.." && pwd)
xml=/usr/share/wayland-protocols/staging/ext-idle-notify/ext-idle-notify-v1.xml
[ -f "$xml" ] || { echo "missing $xml (wayland-protocols package)" >&2; exit 2; }
command -v wayland-scanner >/dev/null || { echo "missing wayland-scanner" >&2; exit 2; }
work=${TMPDIR:-/tmp}/loom-idle-probe.$$
trap 'rm -rf "$work"' EXIT INT TERM
mkdir -p "$work"
wayland-scanner client-header "$xml" "$work/client.h"
wayland-scanner private-code "$xml" "$work/client.c"
cc -O2 -I"$work" -o "$work/probe" "$repo/validation/probes/idle_notify_probe.c" "$work/client.c" \
   $(pkg-config --cflags --libs wayland-client)
exec "$work/probe" "${1:-3000}" "${2:-10}"
