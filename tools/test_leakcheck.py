#!/usr/bin/env python3
"""Tests for leakcheck.py (synthetic names only). Run: python3 tools/test_leakcheck.py"""
import os
import subprocess
import sys
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
CDL = """\
.SUBCKT QZBLK9 IN OUT VDD VSS
XQ1 IN QZNET_7 VDD VSS INV
XQ2 QZNET_7 OUT VDD VSS TGLAT
MQ3 OUT IN VSS VSS qzmodel_hv W=1u L=1u
.ENDS
"""
RULES = "nmos = qzmodel_hv\nsupply = V.*\n"
DENY = "# site words\nqzcorp\n"

OK = """\
T: latchfind | TGLAT latch missed behind INV
V: 95c2ef7 rhel8
C: latchfind cells.cdl r.cdl --top T --clock CK --latches -
G: no latch
W: TransparentLatch CK=1
N:
.SUBCKT T CK D Q VDD VSS
XI CK CKB VDD VSS INV
XL D Q CK CKB VDD VSS TGLAT
.ENDS
X: --hier same, 1,293 latches in the block, total 27.7s peak 1909MB
"""

BAD = [
    ("site net", OK.replace("no latch", "no latch on QZNET_7"), "QZNET_7"),
    ("site cell, lower case", OK.replace("no latch", "no latch in qzblk9"), "QZBLK9"),
    ("model from rules", OK.replace("no latch", "model qzmodel_hv"), "QZMODEL_HV"),
    ("deny word", OK.replace("no latch", "QzCorp chip"), "deny"),
    ("path", OK.replace("r.cdl --top", "/proj/a/r.cdl --top"), "path"),
    ("home path", OK.replace("r.cdl --top", "~/w/r.cdl --top"), "path"),
    ("url", OK + "X: see https://wiki.example/x\n", "URL"),
    ("email", OK.replace("no latch", "ask a.b@example.org"), "e-mail"),
    ("big number", OK.replace("1,293", "225,088,168"), "7+ digits"),
    ("long line", OK.replace("no latch", "x" * 80), "characters"),
    ("too many lines", OK + "X: a\n" * 10, "lines (max"),
    ("long netlist", OK.replace(".ENDS\n", "XI CK CKB VDD VSS INV\n" * 10 + ".ENDS\n"), "netlist"),
]


def run(draft, tmp):
    p = os.path.join(tmp, "draft.txt")
    with open(p, "w", encoding="utf-8") as fh:
        fh.write(draft)
    cmd = [sys.executable, os.path.join(HERE, "leakcheck.py"), p,
           "--src", os.path.join(tmp, "site.cdl"), "--src", os.path.join(tmp, "site.cfg"),
           "--deny", os.path.join(tmp, "deny.txt")]
    r = subprocess.run(cmd, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, universal_newlines=True)
    return r.returncode, r.stdout


def main():
    fails = 0
    with tempfile.TemporaryDirectory() as tmp:
        for name, body in (("site.cdl", CDL), ("site.cfg", RULES), ("deny.txt", DENY)):
            with open(os.path.join(tmp, name), "w") as fh:
                fh.write(body)
        code, out = run(OK, tmp)
        if code != 0 or not out.startswith("L: ok "):
            print("FAIL clean draft:\n" + out)
            fails += 1
        stamp = out.strip()
        code, out2 = run(OK + stamp + "\n", tmp)
        if code != 0 or out2.strip() != stamp:
            print("FAIL stamp not stable:\n" + out2)
            fails += 1
        for name, draft, want in BAD:
            code, out = run(draft, tmp)
            if code != 1 or want not in out:
                print("FAIL %s (exit %d):\n%s" % (name, code, out))
                fails += 1
    print("leakcheck tests: %d failed of %d" % (fails, len(BAD) + 2))
    sys.exit(1 if fails else 0)


if __name__ == "__main__":
    main()
