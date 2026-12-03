#!/usr/bin/env bash
# Regenerate .SRCINFO for every packaging recipe in this tree.
#
# This only writes local files; it never publishes to the AUR. The output is
# the canonical `makepkg --printsrcinfo` result: pkgver stays 0 for the -git
# recipe because makepkg does not run pkgver() without a source checkout; the
# real version is derived from the checkout at build/install time.
set -euo pipefail

script_dir=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
# shellcheck source=lib.sh
source "$script_dir/lib.sh"

root=$(repo_root)

recipes=(
    packaging/arch
    packaging/aur/loom-niri-git
)

for recipe in "${recipes[@]}"; do
    dir=$root/$recipe
    [ -f "$dir/PKGBUILD" ] || die "missing $dir/PKGBUILD"
    # Local recipe files (desktop entry, meta README/install) must travel with
    # the PKGBUILD. Fail early instead of emitting a .SRCINFO whose sources are
    # missing.
    [ -f "$dir/loom-settings.desktop" ] || die "missing $dir/loom-settings.desktop"
    if [ "$recipe" = "packaging/arch" ]; then
        [ -f "$dir/loom-desktop.install" ] || die "missing $dir/loom-desktop.install"
        [ -f "$dir/loom-desktop.README.md" ] || die "missing $dir/loom-desktop.README.md"
    else
        [ -f "$dir/loom-desktop-git.install" ] || die "missing $dir/loom-desktop-git.install"
        [ -f "$dir/loom-desktop-git.README.md" ] || die "missing $dir/loom-desktop-git.README.md"
    fi
    printf '==> %s/.SRCINFO\n' "$recipe"
    (
        cd "$dir"
        makepkg --printsrcinfo >.SRCINFO.tmp
        mv .SRCINFO.tmp .SRCINFO
        if [ "$recipe" = "packaging/aur/loom-niri-git" ]; then
            # AUR must advertise the version a fresh clone builds. Origin has no
            # tags, so pkgver() uses its rev-count fallback there.
            pkgver="r$(git -C "$root" rev-list --count HEAD).g$(git -C "$root" rev-parse --short=7 HEAD)"
            sed -i "s/^\tpkgver = .*/\tpkgver = $pkgver/" .SRCINFO
        fi
    )
done
