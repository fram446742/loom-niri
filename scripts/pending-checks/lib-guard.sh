#!/usr/bin/env bash
# Shared refusal rules for the manual pending-check scripts.
#
# Source this file; never copy the checks into individual scripts. The rules
# match validation/harness/guards.py: no system binary, no user config, no
# production socket, no DRM seat without explicit authorization.

set -u

guard_fail() {
    printf 'REFUSED: %s\n' "$*" >&2
    exit 2
}

guard_refuse_system_binary() {
    case "${1:-}" in
        /usr/bin/*|/usr/local/bin/*|/bin/*|/sbin/*|/usr/sbin/*)
            guard_fail "system-installed binary $1; point NIRI_BIN at a build from this tree" ;;
        "") guard_fail "empty NIRI_BIN" ;;
    esac
}

guard_refuse_user_config() {
    case "${1:-}" in
        "${HOME:-/nonexistent}"/.config/niri|"${HOME:-/nonexistent}"/.config/niri/*|\
        "${HOME:-/nonexistent}"/.config/loom-niri|"${HOME:-/nonexistent}"/.config/loom-niri/*)
            guard_fail "user configuration $1; use a fixture under validation/fixtures" ;;
    esac
}

guard_require_temp_dir() {
    local dir=${1:-}
    case "$dir" in
        /tmp/loom-*|/tmp/niri-test-*) ;;
        "${TMPDIR:-/nonexistent}"/loom-*) ;;
        *) guard_fail "test directory $dir is not an authorized temporary path" ;;
    esac
    case "$dir" in
        */.config/*) guard_fail "test directory $dir is under a configuration directory" ;;
    esac
}

guard_require_private_socket() {
    local socket=${NIRI_SOCKET:-${LOOM_NIRI_SOCKET:-}}
    [ -n "$socket" ] || guard_fail "NIRI_SOCKET is unset; select the isolated test session explicitly"
    case "$socket" in
        /run/user/*)
            if [ "${LOOM_ALLOW_PRODUCTION:-0}" != "1" ]; then
                guard_fail "production socket $socket; set LOOM_ALLOW_PRODUCTION=1 only after approval"
            fi
            printf 'WARNING: using production compositor socket %s\n' "$socket" >&2
            ;;
    esac
}

guard_require_drm_auth() {
    [ "${LOOM_ALLOW_DRM:-0}" = "1" ] || guard_fail \
        "takeover of DRM/KMS requires LOOM_ALLOW_DRM=1 and explicit user authorization"
}
