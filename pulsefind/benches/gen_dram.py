#!/usr/bin/env python3
"""Synthetic DRAM-shaped hierarchy: TOP > A > B > C > D > SUB > MAT > ROW > BIT.
Usage: gen_dram.py nTOP nA nB nC nD > out.cdl   (instances of each child per level)
Each SUB: 4 MATs (64x64 1T1C each), 32 sense amps on SAE, a chop pulse generator
(CK -> 3 delay inverters -> NAND -> SAE), 8 pulsed TG latches, a 64-row decoder."""
import sys
cells = open(sys.argv[6]).read()
nT, nA, nB, nC, nD = map(int, sys.argv[1:6])
o = [cells]
w = o.append
w(".SUBCKT BIT WL BL VDD VSS\nM0 BL WL SN VSS nch W=0.1u L=0.05u\nC0 SN VSS 10f\n.ENDS")
bls = " ".join(f"BL{i}" for i in range(64))
w(f".SUBCKT ROW WL {bls} VDD VSS")
for i in range(64):
    w(f"XB{i} WL BL{i} VDD VSS BIT")
w(".ENDS")
wls = " ".join(f"WL{i}" for i in range(64))
w(f".SUBCKT MAT {wls} {bls} VDD VSS")
for r in range(64):
    w(f"XR{r} WL{r} {bls} VDD VSS ROW")
w(".ENDS")
w(""".SUBCKT SA BL BLB SAE VDD VSS
MP0 BL BLB PS VDD pch W=1u L=0.1u
MP1 BLB BL PS VDD pch W=1u L=0.1u
MN0 BL BLB NS VSS nch W=1u L=0.1u
MN1 BLB BL NS VSS nch W=1u L=0.1u
MN2 NS SAE VSS VSS nch W=2u L=0.1u
XI SAE SAEB VDD VSS INV
MP2 PS SAEB VDD VDD pch W=2u L=0.1u
.ENDS
.SUBCKT PGEN CK P PB VDD VSS
XD0 CK D1 VDD VSS DINV
XD1 D1 D2 VDD VSS DINV
XD2 D2 D3 VDD VSS DINV
XN CK D3 PB VDD VSS NAND2
XO PB P VDD VSS INV
.ENDS""")
w(f".SUBCKT SUB CK A0 A1 DQ0 DQ1 DQ2 DQ3 DQ4 DQ5 DQ6 DQ7 VDD VSS")
for m in range(4):

    w(f"XM{m} {wls} {' '.join(f'BL{m}_{i}' for i in range(64))} VDD VSS MAT")
w("XP CK SAE SAEB VDD VSS PGEN")
for i in range(32):
    w(f"XS{i} BL0_{i} BL0_{i+32} SAE VDD VSS SA")
for i in range(8):
    w(f"XLI{i} BL1_{i} LD{i} VDD VSS INV\nXL{i} LD{i} LQ{i} SAE SAEB VDD VSS TGLAT")
w("XAI0 A0 A0B VDD VSS INV\nXAI1 A1 A1B VDD VSS INV")
for i in range(64):
    a = "A0" if i & 1 else "A0B"
    b = "A1" if i & 2 else "A1B"
    w(f"XWD{i} {a} {b} WB{i} VDD VSS NAND2\nXWI{i} WB{i} WL{i} VDD VSS INV")
w(".ENDS")
dq = " ".join(f"DQ{i}" for i in range(8))
def level(name, child, n):
    w(f".SUBCKT {name} CK A0 A1 {dq} VDD VSS")
    w("XC0 CK CKM VDD VSS INV\nXC1 CKM CKI VDD VSS INV")
    for i in range(n):
        w(f"X{i} CKI A0 A1 {dq} VDD VSS {child}")
    w(".ENDS")
level("D", "SUB", nD); level("C", "D", nC); level("B", "C", nB); level("A", "B", nA)
w(f".SUBCKT TOP CK A0 A1 {dq} VDD VSS")
for i in range(nT):
    w(f"X{i} CK A0 A1 {dq} VDD VSS A")
w(".ENDS")
print("\n".join(o))
mos_sub = 4*64*64 + 32*9 + 5*2 + 2 + 8*8 + 4 + 64*6
print(f"* flat MOS approx {mos_sub*nD*nC*nB*nA*nT + 4*(nD*nC*nB*nA*nT)}", file=sys.stderr)
