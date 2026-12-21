#!/bin/sh
# Put every crate the build needs into vendor/ so cargo builds with no network
# (no crates.io, no proxy), and optionally pack the whole source for carrying
# to a machine without internet.
#
#   ci/vendor.sh                 # backend crates (latchfind pulsefind amsplan
#                                # skillview redteam): ~15 MB, regex + serde
#   ci/vendor.sh all             # + gui (Tauri v1): ~900 MB, mostly Windows-only
#                                # crates that cargo vendor cannot leave out
#   ci/vendor.sh backend OUT.tar.gz
#                                # also write OUT.tar.gz: the source of HEAD
#                                # (git archive), vendor/, .cargo/config.toml and
#                                # the git history as mls-repo.bundle
#
# Afterwards `ci/crates.sh backend` (or cargo --locked in a crate directory)
# builds offline: .cargo/config.toml at the repository root replaces crates.io
# with vendor/ for every crate below it. Run it again after a Cargo.lock change.
# Neither vendor/ nor .cargo/ is committed (.gitignore); delete both to go back
# to crates.io / the proxy.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
. "$here/env.sh"
root=$(cd "$here/.." && pwd)
which=${1:-backend}
out=${2:-}
case $which in
    backend) crates="latchfind pulsefind amsplan skillview redteam" ;;
    all) crates="latchfind pulsefind amsplan skillview redteam $GUI_CRATES" ;;
    *) echo "unknown set '$which' (backend or all)"; exit 2 ;;
esac
if command -v rustup >/dev/null 2>&1; then tc="+$RUST_VERSION"; else tc=""; fi

first=""
sync=""
for c in $crates; do
    if [ -z "$first" ]; then first="$root/$c/Cargo.toml"; else sync="$sync -s $root/$c/Cargo.toml"; fi
done
cd "$root"
rm -rf vendor
# shellcheck disable=SC2086
cargo $tc vendor -q --locked --manifest-path "$first" $sync vendor > /dev/null
mkdir -p .cargo
cat > .cargo/config.toml <<'EOF'
# Written by ci/vendor.sh: build from vendor/ instead of crates.io.
# Delete this file (and vendor/) to use crates.io or a proxy again.
[source.crates-io]
replace-with = "vendored-sources"

[source.vendored-sources]
directory = "vendor"
EOF
echo "vendor/: $(ls vendor | wc -l) crates ($which), $(du -sh vendor | cut -f1); .cargo/config.toml written"

[ -n "$out" ] || exit 0
case $out in /*) ;; *) out="$(pwd)/$out" ;; esac
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
name=mls-source-vendored
mkdir "$tmp/$name"
git archive HEAD | tar -x -C "$tmp/$name"
cp -r vendor .cargo "$tmp/$name/"
git bundle create "$tmp/$name/mls-repo.bundle" HEAD 2> /dev/null
commit=$(git rev-parse HEAD)
printf 'commit %s\nsource of this commit (git archive) + vendor/ (%s crates) + .cargo/config.toml (offline build)\nhistory: git clone mls-repo.bundle mls  (see READ_THIS/dev-guide.md)\n' \
    "$commit" "$which" > "$tmp/$name/VERSION"
tar -C "$tmp" -czf "$out" "$name"
echo "wrote $out ($(du -h "$out" | cut -f1))"
