#!/usr/bin/env python3
"""Stress netlist for `--hier` performance: the structures seen on the real chip.

Built from what in-house runs reported (2026-12-02/03), to find time and RSS
problems before they show up there:

- a peripheral top cell with many devices of its own (`--direct`) and thousands
  of closed child instances (`--children`) of a few hundred masters
- decoder children whose every input reaches every output (`--dec-in`,
  `--dec-out`): port pairs grow as in*out per instance
- wide bus repeater children (`--bus`: one flop per bit, diagonal port pairs)
- clocked decoders (a clock on one decoder input, latches on its outputs)
- divider counters (ripple chain of DIV2 cells, `--cnt` stages) and enabled
  ring oscillators on the clock path, TG clock muxes, clock gating cells
- the same masters clocked in many different ways (each a clock context)
- sub-blocks with their own children (`--sub`, `--sub-children`), one of them
  large enough to stay closed (`--big`: flops in a big flat level)

Usage:
  gen_stress.py [--scale S] [knobs] > stress.cdl  (rules: supply V.*, nch/pch)
  latchfind stress.cdl --config stress.rules --top PERI --clock CK --clock WCK \\
      --hier --latches out.jsonl --timing
Prints a size summary on stderr.
"""
import argparse
import random
import sys

ap = argparse.ArgumentParser()
ap.add_argument("--seed", type=int, default=1)
ap.add_argument("--scale", type=float, default=1.0, help="multiplies every count below")
ap.add_argument("--direct", type=int, default=25000, help="devices placed directly in the top cell")
ap.add_argument("--children", type=int, default=5800, help="closed child instances in the top cell")
ap.add_argument("--masters", type=int, default=300, help="distinct small logic masters")
ap.add_argument("--dec-in", type=int, default=32, help="decoder inputs")
ap.add_argument("--dec-out", type=int, default=512, help="decoder outputs")
ap.add_argument("--dec", type=int, default=200, help="decoder instances")
ap.add_argument("--bus", type=int, default=1024, help="bits of a bus repeater cell")
ap.add_argument("--busrep", type=int, default=40, help="bus repeater instances")
ap.add_argument("--cnt", type=int, default=12, help="stages of each divider counter")
ap.add_argument("--counters", type=int, default=8)
ap.add_argument("--inline-cnt", type=int, default=2,
                help="divider counters written in the top level itself: DFF children with the feedback inverter outside")
ap.add_argument("--osc", type=int, default=6, help="enabled ring oscillators on the clock path")
ap.add_argument("--sub", type=int, default=16, help="sub-blocks with their own children")
ap.add_argument("--sub-children", type=int, default=400, help="child instances in each sub-block")
ap.add_argument("--sub-ports", type=int, default=320,
                help="data bits into and out of each sub-block (a DQ block: 40 8-bit buses passing through)")
ap.add_argument("--mesh", action="store_true",
                help="every sub-block output also depends on a NAND tree of all its inputs (CRC / parity: all-to-all port pairs)")
ap.add_argument("--big", type=int, default=80000, help="flops*~20 devices in the big closed block")
ap.add_argument("--rules", default=None)
a = ap.parse_args()
for k in ("direct", "children", "masters", "dec", "busrep", "counters", "osc", "sub", "sub_children", "big"):
    setattr(a, k, max(1, int(getattr(a, k) * a.scale)))
rnd = random.Random(a.seed)
out = sys.stdout
size = {}
cur = None
stat = {"subckts": 0, "lines": 0}


def sub(name, ports):
    global cur
    cur = name
    size[name] = 0
    stat["subckts"] += 1
    out.write(f".SUBCKT {name} {' '.join(ports)}\n")


def w(s):
    for l in s.split("\n"):
        t = l.split()
        if not t:
            continue
        if t[0][0] in "Xx":
            size[cur] += size[t[-1]]
        elif t[0][0] in "Mm":
            size[cur] += 1
        stat["lines"] += 1
    out.write(s + "\n")


def ends():
    out.write(".ENDS\n")


if a.rules:
    with open(a.rules, "w") as f:
        f.write("supply = V.*\nnmos = nch.*\npmos = pch.*\n")

# ------------------------------------------------------------------ std cells
sub("INV", ["A", "Y", "VDD", "VSS"])
w("MP Y A VDD VDD pch\nMN Y A VSS VSS nch")
ends()
sub("DINV", ["A", "Y", "VDD", "VSS"])
w("MP Y A VDD VDD pch L=0.5u\nMN Y A VSS VSS nch L=0.5u")
ends()
sub("CKBUF", ["A", "Y", "VDD", "VSS"])
w("XI0 A M VDD VSS INV\nXI1 M Y VDD VSS INV")
ends()
sub("NAND2", ["A", "B", "Y", "VDD", "VSS"])
w("MP1 Y A VDD VDD pch\nMP2 Y B VDD VDD pch\nMN1 Y A X VSS nch\nMN2 X B VSS VSS nch")
ends()
sub("NOR2", ["A", "B", "Y", "VDD", "VSS"])
w("MP1 Y A X VDD pch\nMP2 X B VDD VDD pch\nMN1 Y A VSS VSS nch\nMN2 Y B VSS VSS nch")
ends()
sub("TG", ["A", "Y", "EN", "ENB", "VDD", "VSS"])
w("MN A EN Y VSS nch\nMP A ENB Y VDD pch")
ends()
sub("TINV", ["A", "Y", "EN", "ENB", "VDD", "VSS"])
w("MP1 P A VDD VDD pch\nMP2 Y ENB P VDD pch\nMN2 Y EN N VSS nch\nMN1 N A VSS VSS nch")
ends()
sub("TGLAT", ["D", "Q", "CK", "CKB", "VDD", "VSS"])
w("XT D N1 CK CKB VDD VSS TG\nXI N1 N2 VDD VSS INV\nXF N2 N1 CKB CK VDD VSS TINV\nXO N2 Q VDD VSS INV")
ends()
sub("DFF", ["D", "Q", "CK", "VDD", "VSS"])
w("XC1 CK CKB VDD VSS INV\nXC2 CKB CKI VDD VSS INV\nXM D QM CKB CKI VDD VSS TGLAT\nXS QM Q CKI CKB VDD VSS TGLAT")
ends()
sub("ICG", ["CK", "EN", "GCK", "VDD", "VSS"])
w("XCI CK CKB VDD VSS INV\nXL EN ENL CKB CK VDD VSS TGLAT\nXN CK ENL GB VDD VSS NAND2\nXO GB GCK VDD VSS INV")
ends()
sub("MUX2", ["A", "B", "S", "Y", "VDD", "VSS"])
w("XSI S SB VDD VSS INV\nXTA A Y SB S VDD VSS TG\nXTB B Y S SB VDD VSS TG")
ends()
sub("DIV2", ["CK", "Q", "VDD", "VSS"])
w("XF D Q CK VDD VSS DFF\nXI Q D VDD VSS INV")
ends()
sub("RING", ["EN", "OSC", "VDD", "VSS"])
w("XN EN R4 R0 VDD VSS NAND2\nXI0 R0 R1 VDD VSS DINV\nXI1 R1 R2 VDD VSS DINV\nXI2 R2 R3 VDD VSS DINV\n"
  "XI3 R3 R4 VDD VSS DINV\nXO R4 OSC VDD VSS INV")
ends()

# ------------------------------------------------------------------ peripheral cells
# divider counter: ripple chain of DIV2 cells (CKCNT), every stage an output
sub("CNT", ["CK"] + [f"Q{i}" for i in range(a.cnt)] + ["VDD", "VSS"])
prev = "CK"
for i in range(a.cnt):
    w(f"XD{i} {prev} Q{i} VDD VSS DIV2")
    prev = f"Q{i}"
ends()

# decoder: a NAND tree of every input, then each output from the tree and one input
K, M = a.dec_in, a.dec_out
sub("DEC", [f"A{i}" for i in range(K)] + [f"Y{j}" for j in range(M)] + ["VDD", "VSS"])
lv = [f"A{i}" for i in range(K)]
t = 0
while len(lv) > 1:
    nx = []
    for i in range(0, len(lv) - 1, 2):
        t += 1
        w(f"XN{t} {lv[i]} {lv[i + 1]} T{t} VDD VSS NAND2")
        nx.append(f"T{t}")
    if len(lv) % 2:
        nx.append(lv[-1])
    lv = nx
for j in range(M):
    w(f"XO{j} {lv[0]} A{j % K} Y{j} VDD VSS NAND2")
ends()

# bus repeater: one flop per bit on the clock port, D<i> -> Q<i>
B = a.bus
sub("BUSREP", ["CK"] + [f"D{i}" for i in range(B)] + [f"Q{i}" for i in range(B)] + ["VDD", "VSS"])
w("XCB CK CKI VDD VSS CKBUF")
for i in range(B):
    w(f"XF{i} D{i} Q{i} CKI VDD VSS DFF")
ends()

# small logic masters: a few gates and one flop on the clock port; some also
# pass their clock on (a clock output that is a clock input of a later cell)
logic = []
for v in range(a.masters):
    name = f"LG{v}"
    sub(name, ["CK", "I0", "I1", "O", "CKO", "VDD", "VSS"])
    w(f"MP0 n0 I0 VDD VDD pch W={1 + v % 7}u\nMN0 n0 I0 VSS VSS nch W={1 + v % 5}u")
    prev = "n0"
    for k in range(1, 3 + v % 5):
        g = rnd.choice(["INV", "NAND2", "NOR2"])
        w(f"XG{k} {prev} n{k} VDD VSS INV" if g == "INV" else f"XG{k} {prev} I1 n{k} VDD VSS {g}")
        prev = f"n{k}"
    w(f"XF {prev} O CK VDD VSS DFF")
    if v % 3 == 0:
        w("XCO CK CKO VDD VSS CKBUF")
    elif v % 3 == 1:
        w("XCO CK I1 CKO VDD VSS NAND2")
    else:
        w("XCO CK CKO VDD VSS INV")
    ends()
    logic.append(name)

# big block: a flat level of flops and logic on its clock port (stays closed)
nbig = max(1, a.big // 20)
sub("BIGBLK", ["CK", "DIN", "DOUT", "VDD", "VSS"])
w("XCB CK CK0 VDD VSS CKBUF")
qs = ["DIN"]
for i in range(nbig):
    d, e = rnd.choice(qs), rnd.choice(qs)
    w(f"XL{i} {d} {e} D{i} VDD VSS NAND2\nXF{i} D{i} Q{i} CK0 VDD VSS DFF")
    qs.append(f"Q{i}")
    if len(qs) > 64:
        qs.pop(1)
w(f"XO {qs[-1]} DOUT VDD VSS INV")
ends()


def level(name, ports, nchild, ndirect, top, extra=""):
    """One peripheral level: a clock tree of its own devices and buffer cells,
    clocks through counters / oscillators / muxes / ICGs / clocked decoders,
    and `nchild` closed children clocked from all of them."""
    sub(name, ports)
    ck = ["CK"]
    if "WCK" in ports:
        ck.append("WCK")
    nbits = a.sub_ports if not top else 0
    dsig = ["DIN"] + [f"BI{i}" for i in range(nbits)]
    n = 0
    # direct devices: inverter chains on the clock (both polarities), then flops
    # built from transistors (TG latches written out)
    budget = ndirect
    prev = "CK"
    for i in range(min(64, budget // 2)):
        w(f"MPC{i} DC{i} {prev} VDD VDD pch\nMNC{i} DC{i} {prev} VSS VSS nch")
        prev = f"DC{i}"
        if i % 4 == 3:
            ck.append(prev)
        budget -= 2
    i = 0
    while budget > 20:
        c = rnd.choice(ck)
        d = rnd.choice(dsig)
        cb = f"DB{i}"
        w(f"MPB{i} {cb} {c} VDD VDD pch\nMNB{i} {cb} {c} VSS VSS nch\n"
          f"MN1_{i} {d} {c} L{i} VSS nch\nMP1_{i} {d} {cb} L{i} VDD pch\n"
          f"MP2_{i} LB{i} L{i} VDD VDD pch\nMN2_{i} LB{i} L{i} VSS VSS nch\n"
          f"MP3_{i} L{i} LB{i} F{i} VDD pch\nMP4_{i} F{i} {c} VDD VDD pch\n"
          f"MN3_{i} L{i} LB{i} G{i} VSS nch\nMN4_{i} G{i} {cb} VSS VSS nch\n"
          f"MP5_{i} Q{i} LB{i} VDD VDD pch\nMN5_{i} Q{i} LB{i} VSS VSS nch\n"
          f"MP6_{i} R{i} Q{i} VDD VDD pch\nMP7_{i} R{i} {d} VDD VDD pch\nMN6_{i} R{i} Q{i} H{i} VSS nch\nMN7_{i} H{i} {d} VSS VSS nch")
        dsig.append(f"R{i}")
        if len(dsig) > 128 + nbits:
            dsig.pop(1)
        budget -= 16
        i += 1
    # clock structures (as closed children)
    for c in range(max(1, a.counters * nchild // max(1, a.children))):
        src = rnd.choice(ck)
        qs = [f"CNT{c}_{k}" for k in range(a.cnt)]
        w(f"XCNT{c} {src} {' '.join(qs)} VDD VSS CNT")
        n += 1
        ck += qs[:3]
    for c in range(a.inline_cnt if top else 0):
        p = rnd.choice(ck)
        for k in range(a.cnt):
            q = f"IC{c}_{k}"
            w(f"XICF{c}_{k} ICD{c}_{k} {q} {p} VDD VSS DFF\nMICP{c}_{k} ICD{c}_{k} {q} VDD VDD pch\nMICN{c}_{k} ICD{c}_{k} {q} VSS VSS nch")
            n += 1
            p = q
            ck.append(q)
    for o in range(max(1, a.osc * nchild // max(1, a.children))):
        w(f"XREN{o} DIN REN{o} {ck[0]} VDD VSS DFF\nXRG{o} REN{o} OSC{o} VDD VSS RING\nXRD{o} OSC{o} OSCD{o} VDD VSS DIV2")
        n += 3
        ck += [f"OSC{o}", f"OSCD{o}"]
    for m in range(8):
        w(f"XSEL{m} DIN SEL{m} CK VDD VSS DFF\nXMX{m} {rnd.choice(ck)} {rnd.choice(ck)} SEL{m} CKM{m} VDD VSS MUX2")
        w(f"XEN{m} DIN EN{m} CK VDD VSS DFF\nXICG{m} {rnd.choice(ck)} EN{m} GCK{m} VDD VSS ICG")
        n += 4
        ck += [f"CKM{m}", f"GCK{m}"]
    # buffer-cell chains from every clock so far (deep chains of closed children)
    for j, c in enumerate(list(ck)):
        p = c
        for k in range(4):
            w(f"XCB{j}_{k} {p} CB{j}_{k} VDD VSS CKBUF")
            p = f"CB{j}_{k}"
            n += 1
        ck.append(p)
    # decoders: some with a clock on an input (decoded clocks), the rest on data
    ndec = max(1, a.dec * nchild // max(1, a.children)) if top else 0
    for d in range(ndec):
        ins = [rnd.choice(ck) if (k == 0 and d % 2 == 0) else rnd.choice(dsig) for k in range(K)]
        outs = [f"DY{d}_{j}" for j in range(M)]
        w(f"XDEC{d} {' '.join(ins)} {' '.join(outs)} VDD VSS DEC")
        n += 1
        if d % 2 == 0:
            for j in range(0, M, max(1, M // 16)):
                w(f"XDL{d}_{j} DIN DQ{d}_{j} {outs[j]} VDD VSS DFF")
                n += 1
        dsig += outs[: 4]
    # bus repeaters on wide busses, clocked from different clocks
    nbr = max(1, a.busrep * nchild // max(1, a.children)) if top else 0
    for b in range(nbr):
        src = f"BUS{b - 1}" if b and b % 4 else "BUSIN"
        ins = " ".join(f"{src}_{i}" for i in range(B))
        outs = " ".join(f"BUS{b}_{i}" for i in range(B))
        w(f"XBR{b} {rnd.choice(ck)} {ins} {outs} VDD VSS BUSREP")
        n += 1
    # the rest: small logic masters clocked from any clock (many contexts)
    while n < nchild:
        lg = rnd.choice(logic)
        c = rnd.choice(ck)
        w(f"XG{n} {c} {rnd.choice(dsig)} {rnd.choice(dsig)} GQ{n} GC{n} VDD VSS {lg}")
        dsig.append(f"GQ{n}")
        if len(dsig) > 256 + nbits:
            dsig.pop(1)
        if n % 7 == 0:
            ck.append(f"GC{n}")
        n += 1
    w(f"XO {dsig[-1]} DOUT VDD VSS INV")
    # bus bits out: each from a flop on a mix of two pool signals (all bits
    # reach all bits through the shared pool, as in a real datapath)
    tree = None
    if a.mesh and nbits:
        lv = [f"BI{i}" for i in range(nbits)]
        t = 0
        while len(lv) > 1:
            nx = []
            for i in range(0, len(lv) - 1, 2):
                t += 1
                w(f"XPT{t} {lv[i]} {lv[i + 1]} PT{t} VDD VSS NAND2")
                nx.append(f"PT{t}")
            if len(lv) % 2:
                nx.append(lv[-1])
            lv = nx
        tree = lv[0]
    for i in range(nbits):
        w(f"XBN{i} {tree or rnd.choice(dsig)} {rnd.choice(dsig)} BN{i} VDD VSS NAND2\nXBF{i} BN{i} BO{i} {rnd.choice(ck)} VDD VSS DFF")
    if extra:
        w(extra)
    ends()


bi = [f"BI{i}" for i in range(a.sub_ports)]
bo = [f"BO{i}" for i in range(a.sub_ports)]
for s in range(a.sub):
    level(f"SUB{s}", ["CK", "DIN", "DOUT"] + bi + bo + ["VDD", "VSS"], a.sub_children, 2000, False)
ports = ["CK", "WCK", "DIN", "DOUT", "VDD", "VSS"]
extra = [f"XS{s} {'CK' if s % 2 else 'WCK'} D{s} D{s + 1} {' '.join(f'SB{s}_{i}' for i in range(a.sub_ports))} "
         f"{' '.join(f'SB{s + 1}_{i}' for i in range(a.sub_ports))} VDD VSS SUB{s}" for s in range(a.sub)]
extra.append(f"XBIG CK D{a.sub} BIGQ VDD VSS BIGBLK")
level("PERI", ports, a.children, a.direct, True, "\n".join(extra))
print(
    f"[gen_stress] {stat['subckts']} subckts, {stat['lines']} lines; "
    f"PERI {size['PERI']:,}, BIGBLK {size['BIGBLK']:,}, DEC {size['DEC']:,}, BUSREP {size['BUSREP']:,}",
    file=sys.stderr,
)
