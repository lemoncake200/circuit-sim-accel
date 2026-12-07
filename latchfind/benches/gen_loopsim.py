#!/usr/bin/env python3
"""Loop simulation stress: shift rings of TG flops whose every stage has a
data mux (select + external input, both held inputs of the ring's loop).

    python3 gen_loopsim.py > loopsim.cdl
    latchfind loopsim.cdl --config loopsim.rules --top TOP --clock CK --hier --latches - --timing

Each ring is one clocked loop with 2 x --stages held inputs, so its loop
simulation runs every assignment (2^10 by default) from several starts; the
`--rings` masters differ by an inverter tail so the simulation cache does
not share them. `--divide` closes each ring through an odd tail (a Johnson
counter: a divider). Rules: supply V.*, nmos nch.*, pmos pch.*.
"""
import argparse

CELLS = """.SUBCKT INV a y VDD VSS
MP y a VDD VDD pch W=2u L=0.1u
MN y a VSS VSS nch W=1u L=0.1u
.ENDS
.SUBCKT NAND2 a b y VDD VSS
MP1 y a VDD VDD pch W=2u L=0.1u
MP2 y b VDD VDD pch W=2u L=0.1u
MN1 y a x VSS nch W=1u L=0.1u
MN2 x b VSS VSS nch W=1u L=0.1u
.ENDS
.SUBCKT TGLAT d q ck ckb VDD VSS
MN1 d ck n1 VSS nch W=1u L=0.1u
MP1 d ckb n1 VDD pch W=2u L=0.1u
XI1 n1 n2 VDD VSS INV
MP2 p1 n2 VDD VDD pch W=2u L=0.1u
MP3 n1 ck p1 VDD pch W=2u L=0.1u
MN3 n1 ckb s1 VSS nch W=1u L=0.1u
MN2 s1 n2 VSS VSS nch W=1u L=0.1u
XI2 n2 q VDD VSS INV
.ENDS"""


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--rings", type=int, default=12, help="ring masters (default 12)")
    ap.add_argument("--stages", type=int, default=5, help="flops per ring (default 5: 10 held inputs)")
    ap.add_argument("--divide", action="store_true", help="odd tail: each ring divides the clock")
    a = ap.parse_args()
    ns = a.stages
    ports = " ".join(f"S{s} E{s}" for s in range(ns))
    out = [CELLS]
    for k in range(a.rings):
        out.append(f".SUBCKT RING{k} CK {ports} VDD VSS")
        out.append("XB CK CKB VDD VSS INV")
        # the last stage's q reaches stage 0 through 2k inverters (+1: --divide)
        cur = f"q{ns - 1}"
        for i in range(2 * k + (1 if a.divide else 0)):
            out.append(f"XT{i} {cur} t{i} VDD VSS INV")
            cur = f"t{i}"
        for s in range(ns):
            prev = cur if s == 0 else f"q{s - 1}"
            out.append(f"XSB{s} S{s} sb{s} VDD VSS INV")
            out.append(f"XN1{s} {prev} sb{s} a{s} VDD VSS NAND2")
            out.append(f"XN2{s} E{s} S{s} b{s} VDD VSS NAND2")
            out.append(f"XN3{s} a{s} b{s} d{s} VDD VSS NAND2")
            out.append(f"XM{s} d{s} m{s} CKB CK VDD VSS TGLAT")
            out.append(f"XS{s} m{s} q{s} CK CKB VDD VSS TGLAT")
        out.append(".ENDS")
    out.append(f".SUBCKT TOP CK {ports} VDD VSS")
    for k in range(a.rings):
        out.append(f"XR{k} CK {ports} VDD VSS RING{k}")
    out.append(".ENDS")
    print("\n".join(out))


if __name__ == "__main__":
    main()
