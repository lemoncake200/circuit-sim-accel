#!/bin/sh
# csaCdlOut.sh -- step A of the Virtuoso flow (csaFlow.il): write a CDL netlist
# of a schematic with the Cadence `si` batch netlister.
#
#   [CSA_SI="si"] [CSA_CDSLIB=/path/cds.lib] sh csaCdlOut.sh SIDIR OUT.cdl
#   sh csaCdlOut.sh --stop SIDIR
#
# SIDIR must hold the si.env written by csaFlow.il (simLibName / simCellName /
# simViewName / simSimulator "auCdl" / hnlNetlistFileName ...). The netlister
# writes hnlNetlistFileName inside SIDIR; this script then copies it to OUT.cdl.
#
# The `si` command line used here (si RUNDIR -batch -command netlist -cdslib
# FILE) is the usual batch form, NOT checked on IC23.1. A site that netlists
# differently sets csaCdlCommandFn in csaConfig.il instead (then this script
# is not used).
set -u

if [ "${1:-}" = "--stop" ]; then
    d=${2:?usage: csaCdlOut.sh --stop SIDIR}
    [ -s "$d/pid" ] && kill "$(cat "$d/pid")" 2>/dev/null && echo "[csa] stopped pid $(cat "$d/pid")"
    echo stopped > "$d/status"
    exit 0
fi

sidir=${1:?usage: csaCdlOut.sh SIDIR OUT.cdl}
out=${2:?usage: csaCdlOut.sh SIDIR OUT.cdl}
[ -r "$sidir/si.env" ] || { echo "[csa] error: no si.env in $sidir"; exit 2; }
# the netlist file name the netlister will write (hnlNetlistFileName = "name")
name=$(sed -n 's/^[[:space:]]*hnlNetlistFileName[[:space:]]*=[[:space:]]*"\(.*\)".*/\1/p' "$sidir/si.env" | tail -1)
[ -n "$name" ] || { echo "[csa] error: si.env has no hnlNetlistFileName"; exit 2; }
case $name in /*) net=$name ;; *) net=$sidir/$name ;; esac
rm -f "$net"
echo running > "$sidir/status"
echo "[csa] CDL export: ${CSA_SI:-si} $sidir -batch -command netlist"
cd "$sidir" || exit 2
# shellcheck disable=SC2086 # CSA_SI may hold a command with options
${CSA_SI:-si} "$sidir" -batch -command netlist ${CSA_CDSLIB:+-cdslib "$CSA_CDSLIB"} &
echo $! > "$sidir/pid"
wait $!
rc=$?
rm -f "$sidir/pid"
if [ $rc != 0 ]; then
    echo "[csa] si failed (exit $rc); see $sidir/si.log"
    echo $rc > "$sidir/status"
    exit $rc
fi
if [ ! -s "$net" ]; then
    echo "[csa] si finished but wrote no netlist $net; see $sidir/si.log"
    echo 4 > "$sidir/status"
    exit 4
fi
[ "$net" = "$out" ] || cp "$net" "$out" || { echo 2 > "$sidir/status"; exit 2; }
echo 0 > "$sidir/status"
echo "[csa] CDL written: $out ($(wc -l < "$out") lines)"
