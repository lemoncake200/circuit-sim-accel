#!/usr/bin/env python3
"""Peripheral block with many pulse generators (pulsefind --hier scaling).

Unlike gen_chip.py / gen_stress.py (a few hundred pulse roots), most clock
branches here end in a pulse generator, as in a command / datapath block:

- PBLK<k> (k = 0..variants-1): a clock spine of buffer cells; on each branch an
  inline chop pulse (odd inverter chain + NAND with an enable) that drives the
  ctrl of `--lat` TG latches; every `--chain`-th pulse is chopped again (a pulse
  made from a pulse); every `--atd`-th branch has an address-transition pulse
  made from a data input (delay chain + XOR) gating a latch; plus random data
  logic between latch outputs and the next latch inputs
- SUBP: several PBLK instances on CK and on CKB, and one on a pulse it makes
- TOP: `--sub` SUBP instances on CK and WCK (the same cells on several clocks)

Usage: gen_pulse_peri.py [--pg N] [--variants N] [--sub N] [--lat N] > out.cdl
Rules: supply = V.*, nmos = nch.*, pmos = pch.*; clocks CK, WCK; top TOP.
"""
import argparse
import random

ap = argparse.ArgumentParser()
ap.add_argument("--pg", type=int, default=400, help="pulse generators per PBLK")
ap.add_argument("--variants", type=int, default=8, help="distinct PBLK masters")
ap.add_argument("--blk", type=int, default=6, help="PBLK instances per SUBP")
ap.add_argument("--sub", type=int, default=16, help="SUBP instances in TOP")
ap.add_argument("--lat", type=int, default=4, help="latches per pulse")
ap.add_argument("--chain", type=int, default=5, help="every Nth pulse is chopped again")
ap.add_argument("--atd", type=int, default=7, help="every Nth branch has a data-made pulse")
ap.add_argument("--logic", type=int, default=6, help="random gates per branch")
ap.add_argument("--seed", type=int, default=1)
ap.add_argument("--rules", default=None)
a = ap.parse_args()
rnd = random.Random(a.seed)
o = []
w = o.append
w(""".SUBCKT INV A Y VDD VSS
MP Y A VDD VDD pch W=1u L=0.1u
MN Y A VSS VSS nch W=0.5u L=0.1u
.ENDS
.SUBCKT DINV A Y VDD VSS
MP Y A VDD VDD pch W=0.4u L=0.3u
MN Y A VSS VSS nch W=0.2u L=0.3u
.ENDS
.SUBCKT NAND2 A B Y VDD VSS
MP0 Y A VDD VDD pch W=1u L=0.1u
MP1 Y B VDD VDD pch W=1u L=0.1u
MN0 Y A X VSS nch W=1u L=0.1u
MN1 X B VSS VSS nch W=1u L=0.1u
.ENDS
.SUBCKT NOR2 A B Y VDD VSS
MP0 X A VDD VDD pch W=2u L=0.1u
MP1 Y B X VDD pch W=2u L=0.1u
MN0 Y A VSS VSS nch W=0.5u L=0.1u
MN1 Y B VSS VSS nch W=0.5u L=0.1u
.ENDS
.SUBCKT XOR2 A B Y VDD VSS
XIA A AB VDD VSS INV
XIB B BB VDD VSS INV
MP0 P1 A VDD VDD pch W=1u L=0.1u
MP1 Y BB P1 VDD pch W=1u L=0.1u
MP2 P2 AB VDD VDD pch W=1u L=0.1u
MP3 Y B P2 VDD pch W=1u L=0.1u
MN0 Y A N1 VSS nch W=1u L=0.1u
MN1 N1 B VSS VSS nch W=1u L=0.1u
MN2 Y AB N2 VSS nch W=1u L=0.1u
MN3 N2 BB VSS VSS nch W=1u L=0.1u
.ENDS
.SUBCKT TGLAT D Q CK CKB VDD VSS
MP0 D CKB N1 VDD pch W=1u L=0.1u
MN0 D CK N1 VSS nch W=1u L=0.1u
XI0 N1 Q VDD VSS INV
XI1 Q N2 VDD VSS INV
MP1 N2 CK N1 VDD pch W=0.3u L=0.1u
MN1 N2 CKB N1 VSS nch W=0.3u L=0.1u
.ENDS""")

def blk(k):
    nin = 16
    ins = " ".join(f"D{i}" for i in range(nin))
    outs = " ".join(f"Q{i}" for i in range(nin))
    w(f".SUBCKT PBLK{k} CK EN {ins} {outs} PO VDD VSS")
    lines = []
    L = lines.append
    # clock spine: buffer cells, branch every 2 stages
    spine = "CK"
    q_prev = [f"D{i}" for i in range(nin)]
    lat_out = []
    for p in range(a.pg):
        L(f"XS{p}a {spine} s{p}m VDD VSS INV")
        L(f"XS{p}b s{p}m s{p} VDD VSS INV")
        spine = f"s{p}"
        # branch buffer, then a chop pulse: odd delay chain + NAND (enable)
        L(f"XB{p} s{p} b{p} VDD VSS INV")
        nd = 3 + 2 * ((p + k) % 3)
        prev = f"b{p}"
        for d in range(nd):
            L(f"XD{p}_{d} {prev} d{p}_{d} VDD VSS DINV")
            prev = f"d{p}_{d}"
        L(f"XN{p} b{p} {prev} pb{p} EN VDD VSS NAND3") if False else L(f"XN{p} b{p} {prev} pb{p} VDD VSS NAND2")
        L(f"XP{p} pb{p} pp{p} VDD VSS INV")
        ctrl, ctrlb = f"pp{p}", f"pb{p}"
        if p % a.chain == 0:
            # a pulse made from a pulse: chop pp again with a shorter chain
            L(f"XE{p}_0 pp{p} e{p}_0 VDD VSS DINV")
            L(f"XE{p}_1 e{p}_0 e{p}_1 VDD VSS DINV")
            L(f"XE{p}_2 e{p}_1 e{p}_2 VDD VSS DINV")
            L(f"XF{p} pp{p} e{p}_2 qb{p} VDD VSS NAND2")
            L(f"XG{p} qb{p} qq{p} VDD VSS INV")
            ctrl, ctrlb = f"qq{p}", f"qb{p}"
        for j in range(a.lat):
            d = q_prev[(p * a.lat + j) % len(q_prev)]
            L(f"XL{p}_{j} {d} l{p}_{j} {ctrl} {ctrlb} VDD VSS TGLAT")
            lat_out.append(f"l{p}_{j}")
        # data logic from latch outputs to later latch inputs
        for g in range(a.logic):
            x = rnd.choice(lat_out[-16:])
            y = rnd.choice(lat_out[-16:] + [f"D{rnd.randrange(nin)}"])
            gate = rnd.choice(["NAND2", "NOR2"])
            L(f"XR{p}_{g} {x} {y} r{p}_{g} VDD VSS {gate}")
            q_prev[(p + g) % nin] = f"r{p}_{g}"
        if p % a.atd == 0:
            # address-transition pulse made from a data net
            src = f"r{p}_0" if a.logic else f"D{p % nin}"
            L(f"XA{p}_0 {src} a{p}_0 VDD VSS DINV")
            L(f"XA{p}_1 a{p}_0 a{p}_1 VDD VSS DINV")
            L(f"XA{p}_2 a{p}_1 a{p}_2 VDD VSS DINV")
            L(f"XX{p} {src} a{p}_2 at{p} VDD VSS XOR2")
            L(f"XAB{p} at{p} atb{p} VDD VSS INV")
            L(f"XAL{p} D{p % nin} al{p} at{p} atb{p} VDD VSS TGLAT")
    for i in range(nin):
        L(f"XO{i} {lat_out[-1 - i]} Q{i} VDD VSS INV")
    L(f"XPO pp{a.pg - 1} PO VDD VSS INV")
    o.extend(lines)
    w(".ENDS")

for k in range(a.variants):
    blk(k)
ins = " ".join(f"D{i}" for i in range(16))
w(f".SUBCKT SUBP CK EN {ins} PO VDD VSS")
w("XCI CK CKB VDD VSS INV")
for b in range(a.blk):
    ck = ["CK", "CKB", "PO0"][b % 3]
    outs = " ".join(f"Q{b}_{i}" for i in range(16))
    w(f"XB{b} {ck} EN {ins} {outs} PO{b} VDD VSS PBLK{b % a.variants}")
w("XPO PO0 PO VDD VSS INV")
w(".ENDS")
w(f".SUBCKT TOP CK WCK EN {ins} VDD VSS")
for s in range(a.sub):
    ck = ["CK", "WCK"][s % 2]
    w(f"XU{s} {ck} EN {ins} PO{s} VDD VSS SUBP")
w(".ENDS")
print("\n".join(o))
if a.rules:
    open(a.rules, "w").write("supply = V.*\nnmos = nch.*\npmos = pch.*\n")
