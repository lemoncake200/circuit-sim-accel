#!/bin/sh
# End-to-end test of the shell side of the Virtuoso flow (no Virtuoso needed):
# static SKILL checks, csaRun.sh with the built binaries, csaCdlOut.sh with a
# stand-in `si`. Usage: tests/flow.sh TARGET_DIR   (e.g. target/debug)
# Each script is run with every POSIX shell found (sh, dash, bash).
set -eu
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)
skill=$root/skillview/skill
prof=${1:-target/debug}
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

python3 "$here/check_skill.py" --selftest
python3 "$here/check_skill.py" "$skill"

# one directory with the three binaries, as in the release tarball
mkdir "$tmp/bin"
for t in latchfind pulsefind skillview; do
    b=$root/$t/$prof/$t
    [ -x "$b" ] || (cd "$root/$t" && cargo build -q $( [ "$prof" = target/release ] && echo --release ))
    ln -s "$b" "$tmp/bin/$t"
done
n=$here/netlists
fail() { echo "FAIL: $*"; exit 1; }
# P / N come only from the model rules (the test netlists use pch / nch)
printf 'nmos = nch.*\npmos = pch.*\n' > "$tmp/rules.cfg"
CSA_RULES=$tmp/rules.cfg
export CSA_RULES

shells=""
for s in sh dash bash; do command -v $s >/dev/null 2>&1 && shells="$shells $s"; done
for sh in $shells; do
    echo "== $sh"
    # B: pulsefind --hier -> margins.tsv
    r=$tmp/run_$sh
    CSA_BIN=$tmp/bin CSA_TOP=TOP CSA_CLOCKS=CK $sh "$skill/csaRun.sh" "$r" "$n/cells.cdl" "$n/t_hier.cdl" > "$r.log" 2>&1 \
        || { cat "$r.log"; fail "csaRun.sh pulsefind"; }
    [ "$(cat "$r/status")" = 0 ] || fail "status $(cat "$r/status")"
    [ "$(grep -c '^M' "$r/margins.tsv")" = 4 ] || { cat "$r/margins.tsv"; fail "expected 4 margin rows"; }
    grep -q "^M	0	P0	TransparentLatch	CK	XDF/XM	XDF/XM	d	XDF/XM	ck	CK	-	dd	XDF/ckb	-$" "$r/margins.tsv" \
        || { cat "$r/margins.tsv"; fail "row 0"; }
    grep -q '^\[csa\] done' "$r.log" || fail "no done line"
    [ ! -e "$r/review.tsv" ] || fail "review.tsv written without CSA_REVIEW"

    # B: latchfind flat + review file
    r=$tmp/runl_$sh
    CSA_BIN=$tmp/bin CSA_BACKEND=latchfind CSA_HIER=0 CSA_REVIEW=1 CSA_TOP=TOP CSA_CLOCKS="CK" \
        $sh "$skill/csaRun.sh" "$r" "$n/cells.cdl" "$n/t_hier.cdl" > "$r.log" 2>&1 \
        || { cat "$r.log"; fail "csaRun.sh latchfind"; }
    [ "$(grep -c '^M' "$r/margins.tsv")" = 4 ] || fail "latchfind: expected 4 margin rows"
    grep -q '^#skillview' "$r/review.tsv" || fail "no review.tsv"

    # B: a cell without definition stops the backend (exit 3) with a hint
    r=$tmp/runu_$sh
    set +e
    CSA_BIN=$tmp/bin CSA_TOP=TOP CSA_CLOCKS=CK $sh "$skill/csaRun.sh" "$r" "$n/t_hier.cdl" > "$r.log" 2>&1
    rc=$?
    set -e
    [ $rc = 3 ] || { cat "$r.log"; fail "undefined cells: exit $rc, want 3"; }
    grep -q 'allow-undefined' "$r.log" || fail "no hint"
    [ "$(cat "$r/status")" = 3 ] || fail "status"
    # ... and runs with --allow-undefined in the extra options
    CSA_BIN=$tmp/bin CSA_TOP=TOP CSA_CLOCKS=CK CSA_EXTRA=--allow-undefined \
        $sh "$skill/csaRun.sh" "$r" "$n/t_hier.cdl" > "$r.log" 2>&1 || { cat "$r.log"; fail "--allow-undefined"; }

    # --stop on a directory with nothing running
    $sh "$skill/csaRun.sh" --stop "$r" >/dev/null
    [ "$(cat "$r/status")" = stopped ] || fail "--stop status"

    # A: csaCdlOut.sh with a stand-in si that writes the netlist named in si.env
    d=$tmp/cdl_$sh
    mkdir -p "$d/si"
    printf 'simLibName = "L"\nsimCellName = "TOP"\nhnlNetlistFileName = "TOP.cdl"\n' > "$d/si/si.env"
    cat > "$tmp/fake_si" <<'SI'
#!/bin/sh
# args: RUNDIR -batch -command netlist -cdslib FILE
[ "$2 $3 $4" = "-batch -command netlist" ] || { echo "bad args: $*"; exit 9; }
cat "$FAKE_SRC" > "$1/TOP.cdl"
echo "cdslib=$6 mode=${CDS_Netlisting_Mode:-}" > "$1/fake_si.args"
SI
    chmod +x "$tmp/fake_si"
    FAKE_SRC=$n/t_hier.cdl CSA_SI=$tmp/fake_si CSA_CDSLIB=/dev/null \
        $sh "$skill/csaCdlOut.sh" "$d/si" "$d/TOP.cdl" > "$d.log" 2>&1 || { cat "$d.log"; fail "csaCdlOut.sh"; }
    cmp -s "$d/TOP.cdl" "$n/t_hier.cdl" || fail "CDL copy"
    grep -q "cdslib=/dev/null mode=Analog" "$d/si/fake_si.args" || fail "default si args: $(cat "$d/si/fake_si.args")"
    # CSA_BASIC: wrapper cds.lib (site cds.lib, then basic); netlisting mode kept from the environment
    mkdir -p "$tmp/basic"
    FAKE_SRC=$n/t_hier.cdl CSA_SI=$tmp/fake_si CSA_CDSLIB=$tmp/site.lib CSA_BASIC=$tmp/basic CDS_Netlisting_Mode=Digital \
        $sh "$skill/csaCdlOut.sh" "$d/si" "$d/TOP.cdl" > "$d.log" 2>&1 || { cat "$d.log"; fail "csaCdlOut.sh CSA_BASIC"; }
    grep -q "cdslib=$d/si/cds.lib mode=Digital" "$d/si/fake_si.args" || fail "CSA_BASIC si args: $(cat "$d/si/fake_si.args")"
    [ "$(sed -n 2,3p "$d/si/cds.lib")" = "INCLUDE $tmp/site.lib
DEFINE basic $tmp/basic" ] || { cat "$d/si/cds.lib"; fail "wrapper cds.lib"; }
    # CSA_NETLISTING_MODE empty: not set
    FAKE_SRC=$n/t_hier.cdl CSA_SI=$tmp/fake_si CSA_NETLISTING_MODE= \
        $sh "$skill/csaCdlOut.sh" "$d/si" "$d/TOP.cdl" > "$d.log" 2>&1 || { cat "$d.log"; fail "csaCdlOut.sh no mode"; }
    grep -q "cdslib= mode=$" "$d/si/fake_si.args" || fail "no-mode si args: $(cat "$d/si/fake_si.args")"
    # si that writes nothing -> exit 4
    set +e
    CSA_SI=true $sh "$skill/csaCdlOut.sh" "$d/si" "$d/x.cdl" > "$d.log" 2>&1
    rc=$?
    set -e
    [ $rc = 4 ] || { cat "$d.log"; fail "empty netlist: exit $rc, want 4"; }
done
echo "flow.sh: ok ($shells)"
