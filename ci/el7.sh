#!/bin/sh
# RHEL 7.6 compatibility check: build and test the backend crates and mlsweb on
# CentOS 7.6 (glibc 2.17, gcc 4.8.5, kernel ABI 3.10), check the glibc symbol
# versions of the release binaries, and package them.
#
#   ci/el7.sh            on the CI host (or any machine with docker): fetches
#                        crates on the host, then runs `ci/el7.sh inside` in
#                        $EL7_IMAGE with the host's rustup toolchain mounted
#   ci/el7.sh inside     the part that runs in the container (offline cargo)
#
# On a real RHEL 7.6 machine none of this is needed: install rustc $RUST_VERSION
# with rustup and run `ci/crates.sh backend` (see README.md).
set -eu
here=$(cd "$(dirname "$0")" && pwd)
. "$here/env.sh"
root=$(cd "$here/.." && pwd)
BINS="latchfind/latchfind pulsefind/pulsefind amsplan/amsplan amsplan/mlsweb skillview/skillview"

if [ "${1:-}" != inside ]; then
    # Host: the container's 2018 CA bundle and yum cannot be trusted with
    # today's HTTPS, so crates are fetched here and cargo runs offline inside.
    rustup toolchain install "$RUST_VERSION" --profile minimal
    for c in latchfind pulsefind amsplan skillview redteam; do
        (cd "$root/$c" && cargo "+$RUST_VERSION" fetch --locked)
    done
    rustup_home=${RUSTUP_HOME:-$HOME/.rustup}
    cargo_home=${CARGO_HOME:-$HOME/.cargo}
    commit=${GITHUB_SHA:-$(git -C "$root" rev-parse HEAD 2>/dev/null || echo unknown)}
    exec docker run --rm \
        -v "$root:/src" -w /src \
        -v "$rustup_home:/opt/rustup" -v "$cargo_home:/opt/cargo" \
        -e RUSTUP_HOME=/opt/rustup -e CARGO_HOME=/opt/cargo \
        -e PATH=/opt/cargo/bin:/usr/sbin:/usr/bin:/sbin:/bin \
        -e MLS_COMMIT="$commit" -e CARGO_NET_OFFLINE=true -e CARGO_TERM_COLOR=always -e CARGO_INCREMENTAL=0 \
        "$EL7_IMAGE" sh /src/ci/el7.sh inside
fi

# ---------------------------------------------------------------- container
cat /etc/centos-release
ldd --version | head -1
uname -r
# Base OS + updates of exactly this minor release (no later 7.x packages).
rm -f /etc/yum.repos.d/*.repo
for r in os updates; do
    cat >> /etc/yum.repos.d/vault.repo <<REPO
[vault-$r]
name=CentOS $EL7_VAULT_RELEASE $r (vault)
baseurl=http://vault.centos.org/$EL7_VAULT_RELEASE/$r/x86_64/
gpgcheck=1
gpgkey=file:///etc/pki/rpm-gpg/RPM-GPG-KEY-CentOS-7
REPO
done
# Retried: vault.centos.org is slow and drops connections now and then.
for i in 1 2 3; do
    yum -y -q install $EL7_BUILD_PACKAGES && break
    [ $i = 3 ] && { echo "::error::yum install failed 3 times"; exit 1; }
    echo "yum install failed (try $i), retrying"; yum clean metadata; sleep 10
done
gcc --version | head -1

# What a Tauri GUI would need on this release (informational, not installed).
echo "--- WebKitGTK / GTK available in $EL7_VAULT_RELEASE (Tauri v1 needs webkitgtk4 >= 2.24):"
yum -q list available --showduplicates webkitgtk4-devel gtk3-devel 2>/dev/null | grep -E 'webkitgtk4|gtk3' || true

rustc "+$RUST_VERSION" --version
# Release profile: the tests run optimized and the same pass builds the release
# binaries that are checked and packaged below (no second build).
"$here/crates.sh" backend release

echo "--- glibc symbol versions needed (max allowed GLIBC_$EL7_MAX_GLIBC)"
status=0
for b in $BINS; do
    f="$root/${b%%/*}/target/release/${b##*/}"
    need=$(objdump -T "$f" | grep -o 'GLIBC_[0-9.]*' | sed 's/GLIBC_//' | sort -t. -k1,1n -k2,2n -u | tail -1)
    echo "${b##*/}: GLIBC_$need"
    top=$(printf '%s\n%s\n' "$need" "$EL7_MAX_GLIBC" | sort -t. -k1,1n -k2,2n | tail -1)
    [ "$top" = "$EL7_MAX_GLIBC" ] || { echo "::error::${b##*/} needs GLIBC_$need"; status=1; }
done

echo "--- smoke: release binaries on a test netlist"
nl="$root/latchfind/tests/netlists/cells.cdl $root/amsplan/tests/netlists/pipeline.cdl"
# P / N come only from the model rules (the test netlists use pch / nch)
rules=$root/amsplan/tests/netlists/models.rules
"$root/latchfind/target/release/latchfind" $nl --top TOP --clock CK --config "$rules" --report | tail -5
"$root/amsplan/target/release/amsplan" analyze $(for f in $nl; do printf -- '--netlist %s ' "$f"; done) \
    --top TOP --clock CK --rules "$rules" | head -5
"$root/amsplan/target/release/mlsweb" --help | head -1

echo "--- package"
dist=$root/dist/mls-rhel7-x86_64
rm -rf "$dist"; mkdir -p "$dist"
for b in $BINS; do cp "$root/${b%%/*}/target/release/${b##*/}" "$dist/"; done
printf 'commit %s\ntarget RHEL 7.6+ (glibc 2.17), built on %s\n' "${MLS_COMMIT:-unknown}" "$(cat /etc/centos-release)" > "$dist/VERSION"
cp -r "$root/skillview/skill" "$dist/skill"
cp -r "$root/READ_THIS" "$root/AGENTS.md" "$root/CLAUDE.md" "$dist/"
cp -r "$root/amsplan/env/example" "$dist/env"
cp "$root/amsplan/env/README.md" "$dist/env/"
for r in latchfind pulsefind amsplan skillview; do cp "$root/$r/README.md" "$dist/README-$r.md"; done
tar -C "$root/dist" -czf "$root/mls-rhel7-x86_64.tar.gz" mls-rhel7-x86_64
ls -l "$root/mls-rhel7-x86_64.tar.gz"
exit $status
