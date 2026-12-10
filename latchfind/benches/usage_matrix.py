#!/usr/bin/env python3
"""Run latchfind / pulsefind on a gen_ddr3.py chip the way users do, not only
the way the CI truth check does, and check that the answers agree.

    python3 gen_ddr3.py --out D/c --rows 64 --mat-bl 16 --mat-wl 64
    python3 usage_matrix.py D/c --latchfind target/debug/latchfind \\
        --pulsefind ../pulsefind/target/debug/pulsefind

What is covered (each line of output is one check, PASS / FAIL):
  - names as people type them: lower case --top / --clock, `[n]` for a bus bit,
    a leading `/`, an instance path through ports (XPERI/CK_T is CK_T), a clock
    net inside a cell by its instance path, the same --clock twice
  - netlist / rules files as they arrive: CRLF, UTF-8 BOM, tabs, a lower-case
    netlist, cells and top in two files in either order, `.INCLUDE`
  - modes: --hier against flat (every latch storage net --hier finds is found
    flat too), --top on a sub-block against the full chip, --cache twice
  - black boxes (`blackbox =`) on cells the clock passes through: latches
    outside the black box are still found (BBOX_ roots), flat and --hier
  - input mistakes end with a message and exit code 1 / 2 / 3, never a panic:
    unknown net / cell / instance, a supply as clock, `CK:`, `CK:CK`, a missing
    option value, an unknown option, a bad rules file
  - two legs of a differential clock given as two --clock: a hint names CK_T:CK_C

The structure names (XPERI, PERI, ICLK, BUF, ...) are gen_ddr3.py's. Exit code
1 when any check fails. Netlists and outputs go to a temporary directory.
"""
import argparse
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile

ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
ap.add_argument("prefix", help="gen_ddr3.py --out PREFIX (PREFIX.cdl, .rules, .truth.json)")
ap.add_argument("--latchfind", required=True)
ap.add_argument("--pulsefind", help="also check pulsefind (slower)")
ap.add_argument("--keep", action="store_true", help="keep the temporary directory")
a = ap.parse_args()

cdl, rules = a.prefix + ".cdl", a.prefix + ".rules"
truth = json.load(open(a.prefix + ".truth.json"))
TOP = truth["top"]
CLOCKS = truth["clocks"]
tmp = tempfile.mkdtemp(prefix="usage_matrix.")
fails = []
checks = 0


def ok(name, good, why=""):
    global checks
    checks += 1
    print(("PASS " if good else "FAIL ") + name + ("" if good else f": {why}"), flush=True)
    if not good:
        fails.append(name)


def run(exe, args, out=None):
    """(exit code, stderr text); stdout to `out` (or discarded)."""
    with open(out or os.devnull, "w") as so:
        p = subprocess.run([exe] + args, stdout=so, stderr=subprocess.PIPE, text=True, errors="replace")
    return p.returncode, p.stderr


def clk_args(clocks):
    return [x for c in clocks for x in ("--clock", c)]


k = 0


def latchfind(files, *extra, cfg=None, top=TOP, clocks=CLOCKS):
    """Run latchfind; returns (code, stderr, latch records)."""
    global k
    k += 1
    out = os.path.join(tmp, f"l{k}.jsonl")
    args = list(files) + ["--config", cfg or rules] + (["--top", top] if top else []) + clk_args(clocks) + list(extra) + ["--latches", out]
    code, err = run(a.latchfind, args)
    recs = [json.loads(l) for l in open(out)] if code == 0 and os.path.exists(out) else []
    if "panicked" in err:
        ok(f"no panic: latchfind {' '.join(args[1:])}", False, err.strip().splitlines()[0])
    return code, err, recs


def nets(recs, prefix=""):
    s = set()
    for r in recs:
        s.update(n[len(prefix):] for n in r["storage"] if n.startswith(prefix))
    return s


def canon(recs):
    return sorted(json.dumps(r, sort_keys=True) for r in recs)


def same(name, recs, ref):
    a_, b_ = canon(recs), canon(ref)
    ok(name, a_ == b_ and len(a_) > 0, f"{len(a_)} latches vs {len(b_)}, {len(set(a_) ^ set(b_))} differ")


def covered(name, sub, sup):
    miss = sub - sup
    ok(name, not miss and len(sub) > 0, f"{len(miss)} of {len(sub)} storage nets missing, e.g. {sorted(miss)[:3]}")


def write(name, text, mode="w", enc=None):
    p = os.path.join(tmp, name)
    with open(p, mode, encoding=enc, newline="") as f:
        f.write(text)
    return p


# ---------------------------------------------------------------- reference
code, err, H = latchfind([cdl], "--hier")
ok("reference --hier run", code == 0 and len(H) > 0, f"exit {code}: {err[-300:]}")
code, err, F = latchfind([cdl])
ok("reference flat run", code == 0 and len(F) > 0, f"exit {code}: {err[-300:]}")
covered("--hier storage nets are all found flat", nets(H), nets(F))
text = open(cdl, encoding="utf-8", errors="replace").read()
rtext = open(rules).read()

# ---------------------------------------------------------------- names as typed
low = [c.lower() for c in CLOCKS]
same("lower-case --top and --clock (--hier)", latchfind([cdl], "--hier", top=TOP.lower(), clocks=low)[2], H)
same("lower-case --top and --clock (flat)", latchfind([cdl], top=TOP.lower(), clocks=low)[2], F)
same("--clock with a leading / (--hier)", latchfind([cdl], "--hier", clocks=["/" + c for c in CLOCKS])[2], H)
same("same --clock given twice (--hier)", latchfind([cdl], "--hier", clocks=CLOCKS + CLOCKS[:1])[2], H)
# CK_T is a port of PERI joined to the chip's CK_T: XPERI/CK_T names the same net
via = [":".join("XPERI/" + x for x in c.split(":")) for c in CLOCKS]
same("--clock through a port: XPERI/CK_T is CK_T (--hier)", latchfind([cdl], "--hier", clocks=via)[2], H)
same("--clock through a port: XPERI/CK_T is CK_T (flat)", latchfind([cdl], clocks=via)[2], F)
# a clock net made inside a cell (after the CK receiver), by its instance path
code, err, IH = latchfind([cdl], "--hier", clocks=["XPERI/ICLK"])
code2, err2, IF = latchfind([cdl], clocks=["XPERI/ICLK"])
ok("--clock XPERI/ICLK (inside PERI) finds latches, --hier and flat", len(IH) > 0 and len(IF) > 0, f"{len(IH)} / {len(IF)}: {err[-200:]}{err2[-200:]}")
covered("--clock XPERI/ICLK: --hier storage nets found flat", nets(IH), nets(IF))
same("--clock xperi/iclk (case) = XPERI/ICLK", latchfind([cdl], "--hier", clocks=["xperi/iclk"])[2], IH)
code, err, S = latchfind([cdl], "--hier", top="PERI", clocks=["ICLK"])
inner_full, inner_sub = {n for n in nets(IH, "XPERI/") if "/" in n}, {n for n in nets(S) if "/" in n}
ok("--top PERI --clock ICLK: same latches inside PERI as the full chip with --clock XPERI/ICLK",
   inner_full == inner_sub and inner_sub, f"{len(inner_full - inner_sub)} only in the full chip, {len(inner_sub - inner_full)} only in PERI")
code, err, S = latchfind([cdl], "--hier", top="PERI")
ok("--top PERI with the chip clocks: same latches inside PERI as the full chip",
   {n for n in nets(H, "XPERI/") if "/" in n} == {n for n in nets(S) if "/" in n} and len(S) > 0, f"{len(S)} latches")
# a bus bit typed with [ ]: read as <n>
code, err, _ = latchfind([cdl], "--hier", clocks=["DQ[3]"])
ok("--clock DQ[3] is read as DQ<3>", code == 0 and "read as DQ<3>" in err, f"exit {code}: {err[-200:]}")

# ---------------------------------------------------------------- files as they arrive
same("CRLF netlist", latchfind([write("crlf.cdl", text.replace("\n", "\r\n"))], "--hier")[2], H)
same("CRLF rules file", latchfind([cdl], "--hier", cfg=write("crlf.rules", rtext.replace("\n", "\r\n")))[2], H)
same("UTF-8 BOM netlist", latchfind([write("bom.cdl", "﻿" + text, enc="utf-8")], "--hier")[2], H)
same("UTF-8 BOM rules file", latchfind([cdl], "--hier", cfg=write("bom.rules", "﻿" + rtext, enc="utf-8"))[2], H)
same("tabs in the rules file", latchfind([cdl], "--hier", cfg=write("tab.rules", rtext.replace(" = ", "\t=\t")))[2], H)
cut = text.index(".SUBCKT PERI ")
cut = text.rindex("\n", 0, text.rindex("\n", 0, cut)) + 1  # keep the *.PININFO line with PERI
p1, p2 = write("cells.cdl", text[:cut]), write("top.cdl", text[cut:])
same("cells and top in two files", latchfind([p1, p2], "--hier")[2], H)
same("two files, top first", latchfind([p2, p1], "--hier")[2], H)
same(".INCLUDE of the cells file", latchfind([write("inc.cdl", f".INCLUDE {os.path.basename(p1)}\n" + text[cut:])], "--hier")[2], H)
code, err, L = latchfind([write("lower.cdl", text.lower())], "--hier")
ok("lower-case netlist, upper-case rules / --top / --clock: same latches",
   sorted(s.upper() for s in canon(L)) == sorted(s.upper() for s in canon(H)), f"exit {code}, {len(L)} latches: {err[-300:]}")

# ---------------------------------------------------------------- cache
cache = os.path.join(tmp, "cc")
same("--cache, first run", latchfind([cdl], "--hier", "--cache", cache)[2], H)
same("--cache, second run (from the file)", latchfind([cdl], "--hier", "--cache", cache)[2], H)

# ---------------------------------------------------------------- black boxes
masters = {}
cur = None
for line in text.splitlines():
    t = line.split()
    if not t:
        continue
    if t[0].upper() == ".SUBCKT":
        cur = t[1]
    elif t[0][0] in "Xx" and cur:
        m = [x for x in t if "=" not in x and x != "/"][-1]
        masters.setdefault(m, set()).add(t[0])
for bb in ["BUF", "CLKGEN", "DLL"]:
    cfg = write(f"bb_{bb}.rules", rtext + f"\nblackbox = {bb}\n")
    inside = masters.get(bb, set())

    def outside(recs):
        return nets([r for r in recs if not any(seg in inside for n in r["storage"] for seg in n.split("/")[:-1])])

    for mode, ref in (("--hier", H), ("flat", F)):
        extra = ["--hier"] if mode == "--hier" else []
        code, err, B = latchfind([cdl], *extra, cfg=cfg)
        miss = outside(ref) - nets(B)
        # DLL: two flops of CMD clock on a net nothing drives (DLLCLK_F is no
        # port of CMD in gen_ddr3), found only through the DLL's own loop
        if bb == "DLL":
            miss = {n for n in miss if not n.startswith("XPERI/XCMD/XF605/")}
        ok(f"blackbox = {bb} ({mode}): every latch outside it still found", code == 0 and not miss,
           f"exit {code}, {len(miss)} storage nets lost, e.g. {sorted(miss)[:3]}")

# ---------------------------------------------------------------- differential legs given apart
legs = [x for c in CLOCKS if ":" in c for x in c.split(":")][:2]
if len(legs) == 2:
    code, err, _ = latchfind([cdl], "--hier", clocks=legs)
    ok(f"--clock {legs[0]} --clock {legs[1]}: hint to give {legs[0]}:{legs[1]}", f"--clock {legs[0]}:{legs[1]}" in err, err[-300:])

# ---------------------------------------------------------------- mistakes: a message, never a panic
inner = "NET7"  # made inside several cells (PWRGEN, CLKGEN, DLL), not in CHIP
errs = [
    ("unknown clock net", [cdl, "--config", rules, "--top", TOP, "--clock", "NOPE"], 2, "not found"),
    ("clock net only inside cells: names the instance path", [cdl, "--config", rules, "--top", TOP, "--clock", inner], 2, "/" + inner),
    ("unknown instance on the path", [cdl, "--config", rules, "--top", TOP, "--clock", "XPERI/XNOPE/ICLK"], 2, "no instance XNOPE"),
    ("supply as clock", [cdl, "--config", rules, "--top", TOP, "--clock", "VDD"], 2, "supply"),
    ("empty pair leg", [cdl, "--config", rules, "--top", TOP, "--clock", "CK_T:"], 2, "differential pair"),
    ("pair of one net", [cdl, "--config", rules, "--top", TOP, "--clock", "CK_T:CK_T"], 2, "same net"),
    ("unknown top", [cdl, "--config", rules, "--top", "NOPE", "--clock", "CK_T"], 1, "top NOPE not found"),
    ("option without its value", [cdl, "--config", rules, "--top", TOP, "--clock", "CK_T", "--latches"], 1, "needs a value"),
    ("unknown option", [cdl, "--config", rules, "--top", TOP, "--clock", "CK_T", "--bogus"], 1, "unknown option"),
    ("missing rules file", [cdl, "--config", os.path.join(tmp, "none.rules"), "--top", TOP, "--clock", "CK_T"], 1, "none.rules"),
    ("bad regex in rules", [cdl, "--config", write("bad.rules", rtext + "\nblackbox = (\n"), "--top", TOP, "--clock", "CK_T"], 1, "bad regex"),
    ("unknown key in rules", [cdl, "--config", write("key.rules", rtext + "\nblakbox = X\n"), "--top", TOP, "--clock", "CK_T"], 1, "unknown key"),
    ("missing netlist file", [os.path.join(tmp, "none.cdl"), "--config", rules, "--top", TOP, "--clock", "CK_T"], 1, "none.cdl"),
]
for mode in ([], ["--hier"]):
    for name, args, want, text_ in errs:
        code, err = run(a.latchfind, args + mode)
        ok(f"latchfind {' '.join(mode) or 'flat'}: {name} -> exit {want} with a message",
           code == want and text_ in err and "panicked" not in err, f"exit {code}: {err.strip()[-300:]}")

# ---------------------------------------------------------------- pulsefind
if a.pulsefind:
    def pulsefind(*extra, clocks=CLOCKS, top=TOP):
        global k
        k += 1
        out = os.path.join(tmp, f"p{k}.jsonl")
        args = [cdl, "--config", rules, "--top", top] + clk_args(clocks) + list(extra)
        code, err = run(a.pulsefind, args, out)
        if "panicked" in err:
            ok(f"no panic: pulsefind {' '.join(args[1:])}", False, err.strip().splitlines()[0])
        return code, err, open(out).read().splitlines()

    code, err, PH = pulsefind("--hier")
    ok("pulsefind --hier reference", code == 0 and len(PH) > 0, f"exit {code}: {err[-300:]}")
    code, err, PL = pulsefind("--hier", top=TOP.lower(), clocks=low)
    ok("pulsefind --hier: lower-case --top / --clock", sorted(PL) == sorted(PH), f"{len(PL)} lines vs {len(PH)}")
    code, err, PV = pulsefind("--hier", clocks=via)
    ok("pulsefind --hier: --clock through a port", sorted(PV) == sorted(PH), f"{len(PV)} lines vs {len(PH)}")
    code, err, PI = pulsefind("--hier", clocks=["XPERI/ICLK"])
    ok("pulsefind --hier: --clock XPERI/ICLK", code == 0 and len(PI) > 0, f"exit {code}: {err[-300:]}")
    for mode in ([], ["--hier"]):
        for name, args, want, text_ in errs[:7]:
            args = [x for x in args]
            code, err = run(a.pulsefind, args + mode)
            ok(f"pulsefind {' '.join(mode) or 'flat'}: {name} -> exit {want} with a message",
               code == want and text_ in err and "panicked" not in err, f"exit {code}: {err.strip()[-300:]}")

print(f"\n{checks - len(fails)} of {checks} checks passed" + (f"; failed: {', '.join(fails)}" if fails else ""))
if a.keep:
    print(f"files in {tmp}")
else:
    shutil.rmtree(tmp, ignore_errors=True)
sys.exit(1 if fails else 0)
