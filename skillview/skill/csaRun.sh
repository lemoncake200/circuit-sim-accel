#!/bin/sh
# csaRun.sh -- step B of the Virtuoso flow (csaFlow.il): analyze a CDL netlist
# with pulsefind (or latchfind) and write the margin-point file.
#
#   CSA_TOP=TOP CSA_CLOCKS="CK WCK" [CSA_RULES=rules.cfg] [CSA_BIN=/dir/of/binaries] \
#   [CSA_BACKEND=pulsefind|latchfind] [CSA_HIER=1|0] [CSA_EXTRA="--allow-undefined"] \
#   [CSA_REVIEW=0|1] sh csaRun.sh RUNDIR FILE.cdl [FILE.cdl ...]
#   sh csaRun.sh --stop RUNDIR          stop a running analysis
#
# Writes into RUNDIR:
#   result.jsonl  pulsefind --jsonl / latchfind --latches output
#   margins.tsv   skillview --margins (latch data input x ctrl net), read by csaMargin.il
#   review.tsv    only with CSA_REVIEW=1: skillview -o (highlight file for csaLoad;
#                 flattens the whole netlist, so not for a full chip)
#   status        exit code of the last step ("running" while it runs)
#   pid           pid of the running tool (for --stop)
# Progress and messages go to stdout (the SKILL side shows them and keeps run.log).
# Exit code: 0 ok, otherwise the failing tool's code (3 = cells without a
# definition or rule; see latchfind --check).
set -u

if [ "${1:-}" = "--stop" ]; then
    d=${2:?usage: csaRun.sh --stop RUNDIR}
    if [ -s "$d/pid" ]; then
        kill "$(cat "$d/pid")" 2>/dev/null && echo "[csa] stopped pid $(cat "$d/pid")"
    fi
    echo stopped > "$d/status"
    exit 0
fi

rundir=${1:?usage: csaRun.sh RUNDIR FILE.cdl...}
shift
[ $# -gt 0 ] || { echo "[csa] error: no CDL file given"; exit 2; }
: "${CSA_TOP:?CSA_TOP (top subckt) is not set}"
: "${CSA_CLOCKS:?CSA_CLOCKS (TOP clock nets) is not set}"
backend=${CSA_BACKEND:-pulsefind}
hier=${CSA_HIER:-1}
bin=${CSA_BIN:-}
tool() { if [ -n "$bin" ]; then echo "$bin/$1"; else echo "$1"; fi; }

mkdir -p "$rundir" || exit 2
for f in "$@"; do
    [ -r "$f" ] || { echo "[csa] error: cannot read $f"; echo 2 > "$rundir/status"; exit 2; }
done
[ -z "${CSA_RULES:-}" ] || [ -r "$CSA_RULES" ] || { echo "[csa] error: cannot read rules $CSA_RULES"; echo 2 > "$rundir/status"; exit 2; }
echo running > "$rundir/status"

clk=""
for c in $CSA_CLOCKS; do clk="$clk --clock $c"; done
h=""
[ "$hier" = 1 ] && h="--hier"

# run one tool in the background so --stop can kill it, wait for it
run() {
    "$@" &
    echo $! > "$rundir/pid"
    wait $!
    rc=$?
    rm -f "$rundir/pid"
    return $rc
}
fail() {
    if [ "$2" = 143 ]; then
        echo "[csa] $1 stopped"
        echo stopped > "$rundir/status"
        exit 143
    fi
    echo "[csa] $1 failed (exit $2)"
    [ "$2" = 3 ] && echo "[csa] hint: cells without a definition or rule. Add rules (see latchfind --check) or put --allow-undefined in the extra options"
    echo "$2" > "$rundir/status"
    exit "$2"
}

t0=$(date +%s)
echo "[csa] step 1/2: $backend $h on $* (top $CSA_TOP, clocks $CSA_CLOCKS)"
case $backend in
    pulsefind)
        # shellcheck disable=SC2086 # $clk $h $CSA_EXTRA are word lists on purpose
        run "$(tool pulsefind)" "$@" --top "$CSA_TOP" ${CSA_RULES:+--config "$CSA_RULES"} \
            $clk $h --jsonl --timing ${CSA_EXTRA:-} > "$rundir/result.jsonl"
        rc=$?; [ $rc = 0 ] || fail pulsefind $rc
        src="--pulses"
        ;;
    latchfind)
        # shellcheck disable=SC2086
        run "$(tool latchfind)" "$@" --top "$CSA_TOP" ${CSA_RULES:+--config "$CSA_RULES"} \
            $clk $h --latches "$rundir/result.jsonl" --timing ${CSA_EXTRA:-}
        rc=$?; [ $rc = 0 ] || fail latchfind $rc
        src="--latches"
        ;;
    *) echo "[csa] error: unknown backend $backend"; echo 2 > "$rundir/status"; exit 2 ;;
esac
echo "[csa] $(grep -c -e '"latch"' -e '"storage"' "$rundir/result.jsonl") latch records -> $rundir/result.jsonl"

echo "[csa] step 2/2: margin points"
rev=""
[ "${CSA_REVIEW:-0}" = 1 ] && rev="-o $rundir/review.tsv"
# shellcheck disable=SC2086
run "$(tool skillview)" "$@" --top "$CSA_TOP" ${CSA_RULES:+--config "$CSA_RULES"} \
    $src "$rundir/result.jsonl" --margins "$rundir/margins.tsv" $rev
rc=$?; [ $rc = 0 ] || fail skillview $rc
echo 0 > "$rundir/status"
echo "[csa] done in $(( $(date +%s) - t0 )) s: $(grep -c '^M' "$rundir/margins.tsv") margin rows -> $rundir/margins.tsv"
