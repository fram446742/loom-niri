#!/bin/sh
# Compile and run the read-only DRM gamma dump. Nothing outside $TMPDIR is written.
set -eu
repo=$(CDPATH= cd -- "$(dirname -- "$0")/../.." && pwd)
out=${TMPDIR:-/tmp}/loom-drm-gamma-dump.$$
trap 'rm -f "$out"' EXIT INT TERM
cc -O2 -o "$out" "$repo/validation/probes/drm_gamma_dump.c" $(pkg-config --cflags --libs libdrm)
exec "$out" "${1:-/dev/dri/card1}"
