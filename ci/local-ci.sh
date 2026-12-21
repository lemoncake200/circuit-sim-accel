#!/bin/sh
# The checks of .github/workflows/ci.yml, run by hand on a development machine
# (RHEL 8 or any Linux with rustc 1.88 and python3). Use it before every change
# is taken in, when no GitHub Actions is available.
#
#   ci/local-ci.sh            # backend job: build + test (debug assertions),
#                             # leakcheck self-test, synthetic DDR3 truth check,
#                             # usage matrix, --hier vs flat fuzz, SKILL checks
#   ci/local-ci.sh gui        # + the el8 GUI steps: release build + test of every
#                             # crate, gui fmt / clippy, Xvfb smoke test
#   ci/local-ci.sh quick      # only build + test of the backend crates
#
# Offline: crates come from ~/.cargo/config.toml (proxy) or vendor/
# (ci/vendor.sh). The RHEL 7 job is ci/el7.sh (needs docker) and is not run here.
# Exits non-zero at the first failing step; the step name is printed.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/.." && pwd)
. "$here/env.sh"
what=${1:-backend}
cd "$root"

step() { echo; echo "=== $*"; }

# Same profile as the CI backend job: debug assertions and overflow checks on,
# optimized enough that the netlist tests take seconds.
CARGO_PROFILE_DEV_OPT_LEVEL=${CARGO_PROFILE_DEV_OPT_LEVEL:-1}
CARGO_INCREMENTAL=${CARGO_INCREMENTAL:-0}
export CARGO_PROFILE_DEV_OPT_LEVEL CARGO_INCREMENTAL

step "build + test backend crates (ci/crates.sh backend)"
"$here/crates.sh" backend
[ "$what" = quick ] && { echo; echo "local CI (quick): OK"; exit 0; }

lf=latchfind/target/debug/latchfind
pf=pulsefind/target/debug/pulsefind

step "issue text checker self-test (tools/test_leakcheck.py)"
python3 tools/test_leakcheck.py

step "synthetic DDR3 chip: truth check and usage matrix"
d=$(mktemp -d)
trap 'rm -rf "$d"' EXIT
python3 latchfind/benches/gen_ddr3.py --out "$d/c" --rows 64 --mat-bl 16 --mat-wl 64
"$lf" "$d/c.cdl" --config "$d/c.rules" --top CHIP \
    --clock CK_T:CK_C --clock DQS_T:DQS_C --hier --latches "$d/c.jsonl"
"$pf" "$d/c.cdl" --config "$d/c.rules" --top CHIP \
    --clock CK_T:CK_C --clock DQS_T:DQS_C --hier > "$d/p.jsonl"
python3 latchfind/benches/check_truth.py "$d/c.truth.json" --latches "$d/c.jsonl" --pulses "$d/p.jsonl" --strict
python3 latchfind/benches/usage_matrix.py "$d/c" --latchfind "$lf" --pulsefind "$pf"

step "--hier vs flat on random hierarchies (latchfind/benches/hier_fuzz.py)"
python3 latchfind/benches/hier_fuzz.py --latchfind "$lf" > "$d/fuzz.txt" || { grep -E 'MISS|FAILED' "$d/fuzz.txt"; tail -1 "$d/fuzz.txt"; exit 1; }
grep 'now clean' "$d/fuzz.txt" || true
tail -1 "$d/fuzz.txt"

step "SKILL static checks and Virtuoso flow scripts (skillview/tests/flow.sh)"
skillview/tests/flow.sh target/debug

if [ "$what" = gui ]; then
    step "all crates, release (ci/crates.sh all release)"
    "$here/crates.sh" all release
    step "gui fmt + clippy"
    if command -v rustup >/dev/null 2>&1; then tc="+$RUST_VERSION"; else tc=""; fi
    (cd gui && cargo $tc fmt --check && cargo $tc clippy --locked --all-targets -- -D warnings)
    step "GUI smoke test (Xvfb)"
    "$here/gui-smoke.sh" gui/target/release/mlsgui
fi

echo
echo "local CI ($what): OK"
