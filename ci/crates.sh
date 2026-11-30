#!/bin/sh
# Build and test every Cargo crate in the repository with the pinned toolchain.
#
#   ci/crates.sh backend   # all crates except GUI_CRATES (no system libs needed)
#   ci/crates.sh gui       # only GUI_CRATES (needs WebKitGTK 4.0 dev packages)
#   ci/crates.sh all
#
# Crates are found by their Cargo.toml (no root workspace on purpose: the GUI
# must not make the backend depend on WebKitGTK). `--locked` is used when the
# crate has a committed Cargo.lock, so CI uses exactly what was tested.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
. "$here/env.sh"
root=$(cd "$here/.." && pwd)
which=${1:-all}

is_gui() {
    for g in $GUI_CRATES; do [ "$1" = "$g" ] && return 0; done
    return 1
}

crates=$(cd "$root" && find . -name Cargo.toml -not -path '*/target*' -not -path './.git/*' \
    | sed 's|^\./||; s|/\{0,1\}Cargo.toml$||' | sort)
[ -n "$crates" ] || { echo "no crates found"; exit 1; }

status=0
for c in $crates; do
    if is_gui "$c"; then kind=gui; else kind=backend; fi
    [ "$which" = all ] || [ "$which" = "$kind" ] || continue
    dir="$root/$c"
    lock=""; [ -f "$dir/Cargo.lock" ] && lock="--locked"
    echo "::group::$c ($kind) cargo +$RUST_VERSION build/test $lock"
    if (cd "$dir" && cargo "+$RUST_VERSION" build $lock --all-targets && cargo "+$RUST_VERSION" test $lock); then
        echo "::endgroup::"
    else
        echo "::endgroup::"; echo "::error::$c failed"; status=1
    fi
done
exit $status
