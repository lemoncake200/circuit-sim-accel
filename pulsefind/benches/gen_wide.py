#!/usr/bin/env python3
"""One wide level: TOP holds N small 'slice' instances (each: local chop pulse generator
from a shared clock spine + pulsed TG latch + some data logic), M unique slice masters
(different delay lengths), plus a clock buffer tree. Usage: gen_wide.py N M cells.cdl"""
import sys
N, M = int(sys.argv[1]), int(sys.argv[2])
o = [open(sys.argv[3]).read()]
w = o.append
for m in range(M):
    nd = 3 + 2 * (m % 4)  # odd number of delay inverters
    w(f".SUBCKT SL{m} CK D A Q VDD VSS")
    prev = "CK"
    for k in range(nd):
        w(f"XD{k} {prev} d{k} VDD VSS DINV"); prev = f"d{k}"
    w(f"XN CK {prev} PB VDD VSS NAND2\nXO PB P VDD VSS INV")
    w("XI D DI VDD VSS INV\nXL DI Q P PB VDD VSS TGLAT")
    for k in range(m % 5 + 1):  # data logic, no clock
        w(f"XG{k} A D g{k} VDD VSS NAND2")
    w(".ENDS")
w(".SUBCKT TOP CK " + " ".join(f"D{i}" for i in range(64)) + " A VDD VSS")
# clock buffer tree: fanout 8
lv, names = 0, ["CK"]
while len(names) * 8 < N:
    nxt = []
    for i, n in enumerate(names):
        for j in range(8):
            t = f"ck{lv}_{i}_{j}"
            w(f"XB{lv}_{i}_{j}a {n} {t}m VDD VSS INV\nXB{lv}_{i}_{j}b {t}m {t} VDD VSS INV"); nxt.append(t)
    names, lv = nxt, lv + 1
for i in range(N):
    w(f"XS{i} {names[i % len(names)]} D{i % 64} A Q{i} VDD VSS SL{i % M}")
w(".ENDS")
print("\n".join(o))
