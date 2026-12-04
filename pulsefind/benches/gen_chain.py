#!/usr/bin/env python3
"""Clock chain that alternates a closed buffer cell and an inline inverter, N stages,
with a chop pulse generator + pulsed TG latch every K stages and one at the end.
Reproduces the --hier level whose clock crosses a child per stage (one stage per round
before the fix). Usage: gen_chain.py N K cells.cdl [PAD [FILL]]"""
import sys
N, K = int(sys.argv[1]), int(sys.argv[2])
PAD = int(sys.argv[4]) if len(sys.argv) > 4 else 0  # extra inverters in BUF (cell size)
FILL = int(sys.argv[5]) if len(sys.argv) > 5 else 0  # inline data inverter pairs in TOP (level size)
o = [open(sys.argv[3]).read()]
w = o.append
w(".SUBCKT BUF A Y VDD VSS\nXA A m VDD VSS INV\nXB m Y VDD VSS INV")
for k in range(PAD):  # side load on m, no clock path out
    w(f"XP{k} m p{k} VDD VSS INV")
w(".ENDS")
w(".SUBCKT TOP CK D Q VDD VSS")
prev, nl = "CK", 0
def chop(tag, ck):
    global nl
    p = ck
    for k in range(3):
        w(f"XD{tag}_{k} {p} {tag}d{k} VDD VSS DINV"); p = f"{tag}d{k}"
    w(f"XN{tag} {ck} {p} {tag}pb VDD VSS NAND2\nXO{tag} {tag}pb {tag}p VDD VSS INV")
    w(f"XL{tag} D {tag}q {tag}p {tag}pb VDD VSS TGLAT"); nl += 1
for i in range(N):
    a, b = f"c{i}a", f"c{i}"
    w(f"XB{i} {prev} {a} VDD VSS BUF")
    w(f"MP{i} {b} {a} VDD VDD pch W=1u L=0.1u\nMN{i} {b} {a} VSS VSS nch W=0.5u L=0.1u")
    prev = b
    if K and (i + 1) % K == 0:
        chop(f"s{i}", prev)
chop("end", prev)
for k in range(FILL):  # data logic: makes each analysis of TOP cost something
    w(f"MFP{k} f{k+1} f{k} VDD VDD pch W=1u L=0.1u\nMFN{k} f{k+1} f{k} VSS VSS nch W=0.5u L=0.1u")
w(".ENDS")
print("\n".join(o))
print(f"* {nl} pulsed latches", file=sys.stderr)
