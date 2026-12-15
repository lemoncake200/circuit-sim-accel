#!/bin/sh
# csaCdlOut.sh -- step A of the Virtuoso flow (csaFlow.il): write a CDL netlist
# of a schematic with the Cadence `si` batch netlister.
#
#   [CSA_SI="si"] [CSA_CDSLIB=/path/cds.lib] [CSA_BASIC=auto|/path/basic]
#   [CSA_NETLISTING_MODE=Analog] sh csaCdlOut.sh SIDIR OUT.cdl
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
#
# CSA_BASIC: si needs the Cadence `basic` library (nlpglobals). When the site
# cds.lib chain does not define it, give its path, or "auto" for the standard
# place under the Virtuoso install ($(cds_root virtuoso) or $CDSHOME, then
# tools/dfII/etc/cdslib/basic). si then reads SIDIR/cds.lib: INCLUDE of
# CSA_CDSLIB followed by DEFINE basic. Empty / unset: CSA_CDSLIB as is.
# CSA_NETLISTING_MODE: CDS_Netlisting_Mode for si when the environment does
# not set it (default Analog; empty = leave it unset).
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
case $sidir in /*) ;; *) sidir=$(cd "$sidir" && pwd) || exit 2 ;; esac

# CDL netlisting mode (si reads it from the environment)
if [ -z "${CDS_Netlisting_Mode:-}" ] && [ -n "${CSA_NETLISTING_MODE-Analog}" ]; then
    CDS_Netlisting_Mode=${CSA_NETLISTING_MODE-Analog}
    export CDS_Netlisting_Mode
    echo "[csa] CDS_Netlisting_Mode=$CDS_Netlisting_Mode (not set in the environment)"
fi

# wrapper cds.lib that adds the basic library
cdslib=${CSA_CDSLIB:-}
basic=${CSA_BASIC:-}
if [ "$basic" = auto ]; then
    basic=
    root=$(cds_root virtuoso 2>/dev/null) || root=
    [ -n "$root" ] || root=${CDSHOME:-}
    [ -n "$root" ] && [ -d "$root/tools/dfII/etc/cdslib/basic" ] && basic=$root/tools/dfII/etc/cdslib/basic
    [ -n "$basic" ] || { echo "[csa] error: CSA_BASIC=auto: no basic library found (cds_root virtuoso / \$CDSHOME, tools/dfII/etc/cdslib/basic); set csaBasicLib to its path"; echo 2 > "$sidir/status"; exit 2; }
fi
if [ -n "$basic" ]; then
    [ -d "$basic" ] || { echo "[csa] error: basic library $basic is not a directory"; echo 2 > "$sidir/status"; exit 2; }
    {
        echo "-- written by csaCdlOut.sh: the site cds.lib, then the basic library"
        [ -n "$cdslib" ] && echo "INCLUDE $cdslib"
        echo "DEFINE basic $basic"
    } > "$sidir/cds.lib"
    cdslib=$sidir/cds.lib
    echo "[csa] cds.lib for si: $cdslib (adds basic $basic)"
fi

echo running > "$sidir/status"
echo "[csa] CDL export: ${CSA_SI:-si} $sidir -batch -command netlist"
cd "$sidir" || exit 2
# shellcheck disable=SC2086 # CSA_SI may hold a command with options
${CSA_SI:-si} "$sidir" -batch -command netlist ${cdslib:+-cdslib "$cdslib"} &
echo $! > "$sidir/pid"
wait $!
rc=$?
rm -f "$sidir/pid"
if [ $rc != 0 ]; then
    echo "[csa] si failed (exit $rc); see $sidir/si.log"
    if [ -z "$basic" ] && grep -qi 'basic\|nlpglobals' "$sidir/si.log" 2>/dev/null; then
        echo "[csa] hint: si.log mentions basic / nlpglobals: if the site cds.lib does not define the basic library,"
        echo "[csa]       set csaBasicLib = t (or its path) in csaConfig.il and export again"
    fi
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
