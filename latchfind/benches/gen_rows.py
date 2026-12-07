#!/usr/bin/env python3
"""Output stress: millions of latch records through a deep, wide hierarchy.

    python3 gen_rows.py > rows.cdl
    latchfind rows.cdl --config rows.rules --top TOP --clock CK --hier --latches rows.jsonl --timing

TOP > --banks BANK > --rows ROW > --regs REG, each REG 10 TG latches, every
cell with a --bus bit bus passing through (a latch's data and out are bus
ports, named at the top). Default: 64 x 64 x 64 x 10 = 2,621,440 records.
Rules: supply V.*, nmos nch.*, pmos pch.*.
"""
import argparse

from gen_loopsim import CELLS


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--banks", type=int, default=64)
    ap.add_argument("--rows", type=int, default=64)
    ap.add_argument("--regs", type=int, default=64)
    ap.add_argument("--bus", type=int, default=200, help="bus bits through every cell (default 200)")
    a = ap.parse_args()
    d = " ".join(f"D{i}" for i in range(8))
    bus = " ".join(f"B{i}" for i in range(a.bus))
    out = [CELLS]
    q = " ".join(f"Q{i}" for i in range(8))
    out.append(f".SUBCKT REG {d} {q} {bus} CK VDD VSS")
    out.append("XB CK CKB VDD VSS INV")
    for i in range(8):
        out.append(f"XL{i} D{i} Q{i} CK CKB VDD VSS TGLAT")
    out.append("XL8 B0 Q8 CK CKB VDD VSS TGLAT")
    out.append("XL9 B1 B2 CK CKB VDD VSS TGLAT")
    out.append(".ENDS")
    out.append(f".SUBCKT ROW {d} {bus} CK VDD VSS")
    for r in range(a.regs):
        out.append(f"XR{r} {d} " + " ".join(f"Q{r}_{i}" for i in range(8)) + f" {bus} CK VDD VSS REG")
    out.append(".ENDS")
    out.append(f".SUBCKT BANK {d} {bus} CK VDD VSS")
    for r in range(a.rows):
        out.append(f"XW{r} {d} {bus} CK VDD VSS ROW")
    out.append(".ENDS")
    out.append(f".SUBCKT TOP {d} {bus} CK VDD VSS")
    for r in range(a.banks):
        out.append(f"XK{r} {d} {bus} CK VDD VSS BANK")
    out.append(".ENDS")
    print("\n".join(out))


if __name__ == "__main__":
    main()
