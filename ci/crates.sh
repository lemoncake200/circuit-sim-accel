#!/bin/sh
# Build and test every Cargo crate in the repository with the pinned toolchain.
#
#   ci/crates.sh backend   # all crates except GUI_CRATES (no system libs needed)
#   ci/crates.sh gui       # only GUI_CRATES (needs WebKitGTK 4.0 dev packages)
#   ci/crates.sh all
#   ci/crates.sh backend release   # same, optimized (`--release`): tests run
#                                  # ~5-10x faster and the release binaries in
#                                  # target/release are built by the same pass
#
# Without rustup (only a rustc / cargo of the right version on PATH), the
# `+toolchain` argument is left out and the version is checked instead.
# Offline: put the crates in vendor/ (ci/vendor.sh) and the [source] lines it
# prints into .cargo/config.toml, or point ~/.cargo/config.toml at a proxy.
#
# Crates are found by their Cargo.toml (no root workspace on purpose: the GUI
# must not make the backend depend on WebKitGTK). `--locked` is used when the
# crate has a committed Cargo.lock, so CI uses exactly what was tested.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
. "$here/env.sh"
root=$(cd "$here/.." && pwd)
which=${1:-all}
profile=${2:-dev}
case $profile in
    dev) rel="" ;;
    release) rel="--release" ;;
    *) echo "unknown profile '$profile' (dev or release)"; exit 2 ;;
esac

if command -v rustup >/dev/null 2>&1; then
    tc="+$RUST_VERSION"
else
    tc=""
    have=$(rustc --version 2>/dev/null | awk '{print $2}')
    if [ "$have" != "$RUST_VERSION" ]; then
        echo "warning: no rustup, and rustc is '${have:-missing}', not $RUST_VERSION"
    fi
fi

is_gui() {
    for g in $GUI_CRATES; do [ "$1" = "$g" ] && return 0; done
    return 1
}

crates=$(cd "$root" && find . -name Cargo.toml -not -path '*/target*' -not -path './.git/*' -not -path './vendor/*' \
    | sed 's|^\./||; s|/\{0,1\}Cargo.toml$||' | sort)
[ -n "$crates" ] || { echo "no crates found"; exit 1; }

status=0
for c in $crates; do
    if is_gui "$c"; then kind=gui; else kind=backend; fi
    [ "$which" = all ] || [ "$which" = "$kind" ] || continue
    dir="$root/$c"
    lock=""; [ -f "$dir/Cargo.lock" ] && lock="--locked"
    echo "::group::$c ($kind) cargo $tc build/test $rel $lock"
    if (cd "$dir" && cargo $tc build $rel $lock --all-targets && cargo $tc test $rel $lock); then
        echo "::endgroup::"
    else
        echo "::endgroup::"; echo "::error::$c failed"; status=1
    fi
done
exit $status
