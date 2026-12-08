#!/usr/bin/env python3
"""Synthetic DRAM full chip designed like a real DDR3 device (public-spec based).

Unlike gen_chip.py / gen_stress.py (shapes that stress the analysis), this
generator builds the chip the way a DDR3 SDRAM is organized in public
datasheets and the open literature, so that every block has a job that follows
from the pins:

- pins: CK_T/CK_C, CKE, CS_N, RAS_N, CAS_N, WE_N, ODT, RESET_N, ZQ, A, BA<2:0>,
  DQ, DQS_T/DQS_C, DM (TDQS), TDQS_N (x8), VREFCA, VREFDQ, VDD/VSS, VDDQ/VSSQ
- 8 banks, 8n prefetch (BL8), page 1 KB (x8) / 2 KB (x16), row / column address
  widths from the density as in the DDR3 address tables (64 Mb is a scaled-down
  density with the same organization; 512 Mb and up follow the tables)
- clock: CK differential receiver, CKE flop, clock gating, buffer-cell tree;
  DLL (NAND delay line, fine mixer, phase detector, divided update clock,
  shift register, replica path, rise / fall split, MR1 disable, MR0 reset)
- command: receivers, ICLK flops, decode of ACT/RD/WR/PRE/REF/MRS/ZQC,
  clock-gated chop pulses, MR0-MR3 latches, AL/CL/CWL latency shifters with an
  ICLK -> DLL clock crossing, output / ODT enable, refresh counter, self
  refresh (CKE low + REF) with its own ring oscillator and divider; RDA / WRA
  auto precharge (per-bank flag + WR counter), BC4 (MR0 BL, A12), ZQCL / ZQCS,
  PASR / ASR / SRT, power-down (PPD: DLL frozen, asynchronous ODT), Qoff, MPR
- DQ extras: write leveling (DQS samples CK, result on DQ), burst order from
  CA<2:0> and MR0 A3, BC4 writes, Rtt_Nom / Rtt_WR (dynamic ODT) / ODS legs,
  TDQS / TDQS_N on x8; read DQS preamble / postamble window; CL up to
  16 taps (MR0 A2); ASR temperature sensor (comparator sampled on a self
  refresh timer edge); x4 (A11 column bit selects half of the x8-wide core)
- address: flops, bank decode, row address / refresh counter mux, column
  address latch on RD/WR
- DQ: DQS receiver with preamble gating latch, per DQ 1:8 deserializer (DQS
  rise / fall), write align latches, pipe latches with in / out pointers,
  8:1 serializer on the DLL clocks, VPERI -> VDDQ level shifters, ZQ-coded
  output legs, ODT legs; DM input slice; GIO bus keepers
- ZQ calibration: VDDQ/2 reference, clocked comparator + SR, up/down counters,
  code update latches
- bank: bank-active SR latch (ACT / PRE / precharge-all / refresh), row address
  latches, redundancy compare against fuse latches, timing chains (WL enable,
  sense enable), row decoder with VPERI -> VPP level shifters, sub-word driver
  strips, 1T1C mats, open-bitline sense amp strips with equalizer / column
  select / local IO, IO sense amps, write drivers, GIO drivers
- power: bias generator, bandgap (BJT lines), fuse-trimmed reference,
  VCORE / VPERI regulators, VBLP / VCP half-VCORE generators, VPP / VBB charge
  pumps (level detector + ring oscillator + pump caps), power-on reset, fuse
  latches loaded from power-on, ESD cells and power clamps
- every V* net is a rail that devices use as source, drain or bulk (no V* net
  that only sits on gates); signals never start with V

CDL dialect: `.GLOBAL` array rails, `*.PININFO`, `$` comments, `+` continuations,
parameterized cells and instance parameters (variants), `M=`, X-line MOS,
X-line resistors / capacitors, `R`/`C` lines, BJT `Q` and diode `D` lines
(read with a warning), metal option / e-fuse cells (undefined masters with
R=; the rules say `cell .. = short`; the 10T ones are open without a rule),
bus ports `<n:m>`, `/` before the master, lower-case keywords.

Outputs (PREFIX given with --out):
  PREFIX.cdl         netlist (top cell CHIP)
  PREFIX.rules       latchfind / pulsefind rules file
  PREFIX.truth.json  ground truth: every latch the design contains, with what
                     it is (see TAGS below) and the cells/instances needed to
                     resolve flat net names (see check_truth.py)
  PREFIX.run         suggested command lines

Usage:
  gen_ddr3.py --out chip                      # 64 Mb x8 (default)
  gen_ddr3.py --out chip --density 512        # 512 Mb x8 (JEDEC table)
  gen_ddr3.py --out t --density 1 --rows 128 --mat-bl 16 --mat-wl 64   # tiny (flat vs --hier)
  check_truth.py chip.truth.json --latches out.jsonl [--pulses p.jsonl]
"""
import argparse
import json
import math
import os
import random
import re
import sys

TAGS = {
    "clock:CK": "clocked from CK (clock tree, gated clock, DLL, divider): latchfind must report it",
    "clock:DQS": "clocked from DQS: latchfind must report it",
    "pulse:CK": "controlled by a pulse made from a CK-derived signal (chop, gated pulse): latchfind must "
    "report it; pulsefind should give a pulse root",
    "osc": "clocked only by an internal oscillator (self refresh timer): optional",
    "level": "sense amp: enabled by a level from the bank-active latch, written through the CSL pulse: optional",
    "keeper": "bus keeper written by pulse-enabled tri-state drivers: optional",
    "datapulse": "controlled by a pulse made from a data signal (code update on calibration done): optional "
    "(pulsefind data search)",
    "ls:clock": "level shifter whose input is clock-like (DLL replica, DQ / DQS output path): reported as a "
    "latch candidate under the rule that any clocked cross-coupled loop is a candidate; optional here",
    "none": "level shifter on static / data signals (row decoder, codes): not clocked, must not be reported",
    "por": "fuse latch loaded from power-on reset: not clocked by CK, must not be reported by latchfind",
}
MUST = {"clock:CK", "clock:DQS", "pulse:CK"}
MUST_NOT = {"none", "por"}

ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
ap.add_argument("--out", required=True, help="output prefix")
ap.add_argument("--density", type=float, default=64, help="Mbit (64 = default; 512..4096 follow the DDR3 tables)")
ap.add_argument("--io", type=int, default=8, choices=[4, 8, 16],
                help="x4, x8 or x16 (x4: 1 KB page, A11 column bit; x16: 2 KB page, two byte lanes)")
ap.add_argument("--rows", type=int, default=0, help="rows per bank (default: from density)")
ap.add_argument("--mat-bl", type=int, default=512, help="bit lines per mat")
ap.add_argument("--mat-wl", type=int, default=512, help="word lines per mat (multiple of 64)")
ap.add_argument("--dll-taps", type=int, default=48, help="coarse delay line units")
ap.add_argument("--red-rows", type=int, default=4, help="redundant row fuse sets per bank")
ap.add_argument("--test-modes", type=int, default=128, help="test mode latches (multiple of 32)")
ap.add_argument("--rx-tail", choices=["bias", "enable"], default="bias",
                help="input receiver tail gate: bias rail VBN (default) or enable signal RXEN")
ap.add_argument("--pipe", type=int, default=8, choices=[2, 4, 8, 16],
                help="read pipe entries per DQ bit (default 8: Johnson in-pointer, binary out-pointer; 2: one toggle flop)")
ap.add_argument("--wfifo", type=int, default=4, choices=[0, 2, 4, 8],
                help="write FIFO entries per DQ bit, DQS domain (default 4; 0: none)")
ap.add_argument("--wptr", choices=["ring", "johnson"], default="ring",
                help="write FIFO in-pointer: one-hot ring loaded by reset (default) or Johnson counter of "
                     "wfifo / 2 flops decoded to one-hot")
ap.add_argument("--wl-chain", type=int, default=8,
                help="unit delay cells (two inverter cells each) on the write-leveling monitor clock, which carries "
                     "CK or DQS (default 8; 0: none)")
ap.add_argument("--custom", default="DLL",
                help="masters written at transistor level (gate cells dissolved into one level, comma list; "
                     "default DLL; '' for none)")
ap.add_argument("--seed", type=int, default=1)
a = ap.parse_args()
rnd = random.Random(a.seed)
fmt_rnd = random.Random(a.seed * 7 + 3)

LOG2 = {0: 0, 2: 1, 4: 2, 8: 3, 16: 4}
IO = a.io
IOC = max(IO, 8)  # core organization: x4 reads / writes x8 wide, A11 picks the half
NM = 2 * IOC  # mats along a word line (4 GIO bits per mat column per CSL)
G = 8 * IO  # DQ-side GIO width = prefetch 8 x IO
GC = 8 * IOC  # core GIO width
PAGE = NM * a.mat_bl
ROWS = a.rows or int(a.density * (1 << 20) / 8 / PAGE)
assert a.mat_wl % 64 == 0 and a.mat_bl % 4 == 0, "mat sizes"
assert ROWS % a.mat_wl == 0 and ROWS >= a.mat_wl, f"rows per bank {ROWS} not a multiple of mat-wl {a.mat_wl}"
NSUB = ROWS // a.mat_wl
RB = int(math.log2(ROWS))
assert 1 << RB == ROWS
NCSL = a.mat_bl // 4
CB = 3 + int(math.log2(NCSL))  # column address bits (CA<2:0> = burst order)
NA = max(RB, CB + 3, 13)  # address pins (A10 = auto precharge, A12 = BC4)
MWL = a.mat_wl // 4
NPC = a.mat_wl // 64
WLB = int(math.log2(a.mat_wl))  # RA<WLB-1:0> inside a subarray
NLANE = max(1, IO // 8)  # byte lanes (one DQS / DM each)
LW = min(IO, 8)  # DQ per lane
DMG = 2 if IO == 4 else NLANE  # core write-mask groups (x4: one per half)
GDMC = 8 * DMG
LANE = [""] if NLANE == 1 else ["L", "U"]  # x8: DQS_T, DM; x16: LDQS_T / UDQS_T, LDM / UDM
RXB = "VBN" if a.rx_tail == "bias" else "RXEN"


def dqs_pins():
    """DQS / DM pins of the byte lanes; x8 adds TDQS_N (TDQS shares the DM pin, MR1 A11)."""
    p = sum(([f"{LANE[l]}DQS_T", f"{LANE[l]}DQS_C", f"{LANE[l]}DM"] for l in range(NLANE)), [])
    return p + (["TDQS_N"] if IO == 8 else [])
BRE = re.compile(r"(.+)<(\d+)>")


def bus(b, n, lo=0):
    return [f"{b}<{i}>" for i in range(lo + n - 1, lo - 1, -1)]


def expand(tokens):
    out = []
    for t in tokens:
        m = re.fullmatch(r"(.*)<(\d+):(\d+)>", t)
        if m:
            b, h, lo = m.group(1), int(m.group(2)), int(m.group(3))
            st = -1 if h >= lo else 1
            out += [f"{b}<{i}>" for i in range(h, lo + st, st)]
        else:
            out.append(t)
    return out


# ------------------------------------------------------------------ model
class Master:
    def __init__(self, name, ports, params=None, note=None):
        self.name = name
        self.ports = expand(ports)
        assert len(set(self.ports)) == len(self.ports), (name, "duplicate port")
        self.params = params or {}
        self.note = note
        self.items = []
        self.latches = []  # (local net, default tag, note)
        self.ndev = 0
        self.nid = 0
        self.iid = 0
        self.inames = set()


LIB = {}
ORDER = []
cur = None
SUP = ["VPERI", "VSS"]


def sub(name, ports, params=None, note=None):
    global cur
    assert name not in LIB, name
    m = Master(name, ports, params, note)
    LIB[name] = m
    ORDER.append(m)
    cur = m
    return m


def n_(p="NET"):
    # auto net names: upper case like LVS-extracted netlists
    cur.nid += 1
    return f"NET{cur.nid}"


def i_(p="XI"):
    cur.iid += 1
    return f"{p}{cur.iid}"


def mos(name, d, g, s, b, model, w, l, m=1):
    cur.items.append(("M", name, d, g, s, b, model, w, l, m))
    cur.ndev += 1


def res(name, x, y, v):
    cur.items.append(("R", name, x, y, v))
    cur.ndev += 1


def xres(name, x, y, w="1u", l="10u"):
    cur.items.append(("XR", name, x, y, "rpoly", w, l))
    cur.ndev += 1


def capl(name, x, y, v):
    cur.items.append(("C", name, x, y, v))
    cur.ndev += 1


def xcap(name, x, y, w="10u", l="10u"):
    cur.items.append(("XC", name, x, y, "cmim", w, l))
    cur.ndev += 1


def bjt(name, c, b, e, m=1):
    cur.items.append(("Q", name, c, b, e, m))


def dio(name, an, ca, model):
    cur.items.append(("D", name, an, ca, model))


def switch(name, x, y, master, r):
    cur.items.append(("XS", name, x, y, master, r))


def comment(t):
    cur.items.append(("*", t))


def X(iname, master, nets, params=None, tag=None, note=None):
    nets = expand(nets)
    mm = LIB[master]
    assert len(nets) == len(mm.ports), (cur.name, iname, master, len(nets), len(mm.ports))
    assert iname not in cur.inames, (cur.name, iname)
    assert not any(x.startswith(("V", "v")) and x not in RAILS for x in nets), (cur.name, iname, nets)
    cur.inames.add(iname)
    cur.items.append(("X", iname, master, nets, params, tag, note))


def latch(net, tag=None, note=""):
    cur.latches.append((net, tag, note))


RAILS = {"VDD", "VSS", "VDDQ", "VSSQ", "VPERI", "VCORE", "VPP", "VBB", "VBLP", "VCP", "VREFCA", "VREFDQ",
         "VREFI", "VBGR", "VBN", "VBP", "VZQREF", "VRTOP", "VL", "VH"}


def g(cell, ins, out=None, params=None, tag=None, sup=None, name=None):
    """Instance of a 1-output std cell; returns the output net."""
    out = out or n_()
    X(name or i_(), cell, list(ins) + [out] + list(sup or SUP), params, tag)
    return out


def inv(x, y=None, p=None, sup=None):
    return g("INV", [x], y, p, sup=sup)


def nand2(x, y, o=None, sup=None):
    return g("NAND2", [x, y], o, sup=sup)


def nand3(x, y, z, o=None, sup=None):
    return g("NAND3", [x, y, z], o, sup=sup)


def nor2(x, y, o=None, sup=None):
    return g("NOR2", [x, y], o, sup=sup)


def nor3(x, y, z, o=None, sup=None):
    return g("NOR3", [x, y, z], o, sup=sup)


def aoi21(a1, a2, b, o=None):
    return g("AOI21", [a1, a2, b], o)


def xnor2(x, y, o=None):
    return g("XNOR2", [x, y], o)


def xor2(x, y, o=None):
    return inv(xnor2(x, y), o)


def buf(x, y=None, strong=False):
    return g("BUF", [x], y, {"wp2": "1.6u", "wn2": "0.8u"} if strong else None)


def dly(x, k, y=None):
    return g(f"DLY{k}", [x], y)


def and2(x, y, o=None):
    return inv(nand2(x, y), o)


def or2(x, y, o=None):
    return inv(nor2(x, y), o)


def johnson(ck, n, q, o, tag):
    """One-hot pointer of `n` entries: a Johnson counter of n / 2 flops on `ck`
    (cleared by RSTB, repeats every n clocks), each entry decoded from two
    neighboring flops. Returns the entry nets `o`0 .. `o`n-1."""
    J = n // 2
    jq = [f"{q}{i}" for i in range(J)]
    for i in range(J):
        dff(inv(jq[J - 1]) if i == 0 else jq[i - 1], ck, jq[i], "RSTB", tag=tag)
    out = []
    for k in range(n):
        if k == 0:
            x, y = inv(jq[0]), inv(jq[J - 1])
        elif k < J:
            x, y = jq[k - 1], inv(jq[k])
        elif k == J:
            x, y = jq[0], jq[J - 1]
        else:
            x, y = inv(jq[k - J - 1]), jq[k - J]
        out.append(and2(x, y, f"{o}{k}"))
    return out


def mux2(x0, x1, s, y=None):
    y = y or n_()
    X(i_(), "MUX2", [x0, x1, s, y] + SUP)
    return y


def tinv(x, y, en, enb, sup=None):
    X(i_(), "TINV", [x, y, en, enb] + (sup or SUP))


def tg(x, y, en, enb, sup=None):
    X(i_(), "TG", [x, y, en, enb] + (sup or SUP))


def lat(d, gt, gb, q=None, rb=None, tag=None):
    q = q or n_("q")
    if rb:
        X(i_("XL"), "LATR", [d, q, gt, gb, rb] + SUP, tag=tag)
    else:
        X(i_("XL"), "LAT", [d, q, gt, gb] + SUP, tag=tag)
    return q


def dff(d, ck, q=None, rb=None, tag=None):
    q = q or n_("q")
    if rb:
        X(i_("XF"), "DFFR", [d, q, ck, rb] + SUP, tag=tag)
    else:
        X(i_("XF"), "DFF", [d, q, ck] + SUP, tag=tag)
    return q


def tff(ck, rb, q=None, tag=None):
    q = q or n_("q")
    X(i_("XT"), "TFFR", [ck, q, rb] + SUP, tag=tag)
    return q


def srl(sb, rb, q=None, qb=None, tag=None):
    q = q or n_("q")
    qb = qb or n_("qb")
    X(i_("XS"), "SRL", [sb, rb, q, qb] + SUP, tag=tag)
    return q, qb


def icg(ck, en, gck=None, tag=None):
    gck = gck or n_("gck")
    X(i_("XG"), "ICG", [ck, en, gck] + SUP, tag=tag)
    return gck


def pgen(x, k=3, p=None, pb=None):
    p = p or n_("p")
    pb = pb or n_("pb")
    X(i_("XP"), f"PGEN{k}", [x, p, pb] + SUP)
    return p, pb


def lsup(x, vl, vh, y=None, gnd="VSS", tag="none"):
    y = y or n_("h")
    X(i_("XLS"), "LSUP", [x, y, vl, vh, gnd], tag=tag)
    return y


def mux_tree(xs, sel):
    """xs[code] with sel LSB first (len(xs) == 2 ** len(sel))."""
    lvl = list(xs)
    for b in sel:
        lvl = [mux2(lvl[2 * i], lvl[2 * i + 1], b) for i in range(len(lvl) // 2)]
    return lvl[0]


def chunks(xs, k):
    return [xs[i:i + k] for i in range(0, len(xs), k)]


def and_n(xs):
    if len(xs) == 1:
        return xs[0]
    if len(xs) == 2:
        return and2(*xs)
    if len(xs) == 3:
        return inv(nand3(*xs))
    return and_n([and_n(c) for c in chunks(xs, 3)])


def or_n(xs):
    if len(xs) == 1:
        return xs[0]
    if len(xs) == 2:
        return or2(*xs)
    if len(xs) == 3:
        return inv(nor3(*xs))
    return or_n([or_n(c) for c in chunks(xs, 3)])


def decode(bits, outs=None):
    """one-hot decode of bits (LSB first); outs: names (index = code)."""
    if not bits:
        return [g("TIEH", [], outs[0] if outs else None)]
    nb = [inv(b) for b in bits]
    res_ = []
    for c in range(1 << len(bits)):
        lits = [bits[i] if (c >> i) & 1 else nb[i] for i in range(len(bits))]
        o = and_n(lits)
        if outs:
            o = buf(o, outs[c])
        res_.append(o)
    return res_


def esd(pad, hi="VDDQ", lo="VSSQ"):
    X(i_("XESD"), "ESDIO", [pad, hi, lo])


def dcap(n=1, sup=None):
    for _ in range(n):
        X(i_("XDC"), "DCAP", list(sup or SUP))


# ------------------------------------------------------------------ std cells
def stdcells():
    global SUP
    SUP = ["VDD", "VSS"]
    sub("INV", ["A", "Y", "VDD", "VSS"], {"wp": "0.4u", "wn": "0.2u", "l": "0.05u"})
    mos("MP0", "Y", "A", "VDD", "VDD", "pch_svt", "wp", "l")
    mos("MN0", "Y", "A", "VSS", "VSS", "nch_svt", "wn", "l")
    sub("INVH", ["A", "Y", "VDD", "VSS"], {"wp": "1.2u", "wn": "0.6u"}, "thick-oxide inverter for VPP / VDDQ")
    mos("MP0", "Y", "A", "VDD", "VDD", "pch_hvt", "wp", "0.15u")
    mos("MN0", "Y", "A", "VSS", "VSS", "nch_hvt", "wn", "0.15u")
    sub("NAND2", ["A", "B", "Y", "VDD", "VSS"], {"wp": "0.4u", "wn": "0.4u"})
    mos("MP0", "Y", "A", "VDD", "VDD", "pch_svt", "wp", "0.05u")
    mos("MP1", "Y", "B", "VDD", "VDD", "pch_svt", "wp", "0.05u")
    mos("MN0", "Y", "A", "N0", "VSS", "nch_svt", "wn", "0.05u")
    mos("MN1", "N0", "B", "VSS", "VSS", "nch_svt", "wn", "0.05u")
    sub("NAND3", ["A", "B", "C", "Y", "VDD", "VSS"], {"wp": "0.4u", "wn": "0.6u"})
    for i, x in enumerate("ABC"):
        mos(f"MP{i}", "Y", x, "VDD", "VDD", "pch_svt", "wp", "0.05u")
    mos("MN0", "Y", "A", "N0", "VSS", "nch_svt", "wn", "0.05u")
    mos("MN1", "N0", "B", "N1", "VSS", "nch_svt", "wn", "0.05u")
    mos("MN2", "N1", "C", "VSS", "VSS", "nch_svt", "wn", "0.05u")
    sub("NOR2", ["A", "B", "Y", "VDD", "VSS"], {"wp": "0.8u", "wn": "0.2u"})
    mos("MP0", "P0", "A", "VDD", "VDD", "pch_svt", "wp", "0.05u")
    mos("MP1", "Y", "B", "P0", "VDD", "pch_svt", "wp", "0.05u")
    mos("MN0", "Y", "A", "VSS", "VSS", "nch_svt", "wn", "0.05u")
    mos("MN1", "Y", "B", "VSS", "VSS", "nch_svt", "wn", "0.05u")
    sub("NOR3", ["A", "B", "C", "Y", "VDD", "VSS"], {"wp": "1.2u", "wn": "0.2u"})
    mos("MP0", "P0", "A", "VDD", "VDD", "pch_svt", "wp", "0.05u")
    mos("MP1", "P1", "B", "P0", "VDD", "pch_svt", "wp", "0.05u")
    mos("MP2", "Y", "C", "P1", "VDD", "pch_svt", "wp", "0.05u")
    for i, x in enumerate("ABC"):
        mos(f"MN{i}", "Y", x, "VSS", "VSS", "nch_svt", "wn", "0.05u")
    sub("AOI21", ["A1", "A2", "B", "Y", "VDD", "VSS"])
    mos("MP0", "P0", "A1", "VDD", "VDD", "pch_svt", "0.8u", "0.05u")
    mos("MP1", "P0", "A2", "VDD", "VDD", "pch_svt", "0.8u", "0.05u")
    mos("MP2", "Y", "B", "P0", "VDD", "pch_svt", "0.8u", "0.05u")
    mos("MN0", "Y", "A1", "N0", "VSS", "nch_svt", "0.4u", "0.05u")
    mos("MN1", "N0", "A2", "VSS", "VSS", "nch_svt", "0.4u", "0.05u")
    mos("MN2", "Y", "B", "VSS", "VSS", "nch_svt", "0.2u", "0.05u")
    sub("TG", ["A", "Y", "EN", "ENB", "VDD", "VSS"])
    mos("MN0", "A", "EN", "Y", "VSS", "nch_svt", "0.3u", "0.05u")
    mos("MP0", "A", "ENB", "Y", "VDD", "pch_svt", "0.3u", "0.05u")
    sub("TINV", ["A", "Y", "EN", "ENB", "VDD", "VSS"], {"wp": "0.4u", "wn": "0.2u", "l": "0.05u"})
    mos("MP0", "P0", "A", "VDD", "VDD", "pch_svt", "wp", "l")
    mos("MP1", "Y", "ENB", "P0", "VDD", "pch_svt", "wp", "l")
    mos("MN1", "Y", "EN", "N0", "VSS", "nch_svt", "wn", "l")
    mos("MN0", "N0", "A", "VSS", "VSS", "nch_svt", "wn", "l")
    sub("XNOR2", ["A", "B", "Y", "VDD", "VSS"])
    X("XN0", "NAND2", ["A", "B", "N0", "VDD", "VSS"])
    X("XN1", "NAND2", ["A", "N0", "N1", "VDD", "VSS"])
    X("XN2", "NAND2", ["B", "N0", "N2", "VDD", "VSS"])
    X("XN3", "NAND2", ["N1", "N2", "XO", "VDD", "VSS"])
    X("XI0", "INV", ["XO", "Y", "VDD", "VSS"])
    sub("MUX2", ["A", "B", "S", "Y", "VDD", "VSS"], note="S=0: A, S=1: B")
    X("XI0", "INV", ["S", "SB", "VDD", "VSS"])
    X("XT0", "TG", ["A", "Y", "SB", "S", "VDD", "VSS"])
    X("XT1", "TG", ["B", "Y", "S", "SB", "VDD", "VSS"])
    sub("BUF", ["A", "Y", "VDD", "VSS"], {"wp2": "0.8u", "wn2": "0.4u"})
    X("XI0", "INV", ["A", "M", "VDD", "VSS"])
    X("XI1", "INV", ["M", "Y", "VDD", "VSS"], {"wp": "wp2", "wn": "wn2"})
    for k in (2, 4, 8):
        sub(f"DLY{k}", ["A", "Y", "VDD", "VSS"], note="delay chain (long channel)")
        prev = "A"
        for i in range(k):
            nxt = "Y" if i == k - 1 else f"D{i}"
            X(f"XI{i}", "INV", [prev, nxt, "VDD", "VSS"], {"l": "0.2u"})
            prev = nxt
    for k in (3, 5, 7):
        sub(f"PGEN{k}", ["A", "P", "PB", "VDD", "VSS"], note="rising-edge chop pulse")
        prev = "A"
        for i in range(k):
            X(f"XD{i}", "INV", [prev, f"D{i}", "VDD", "VSS"], {"l": "0.15u"})
            prev = f"D{i}"
        X("XN", "NAND2", ["A", prev, "PB", "VDD", "VSS"])
        X("XO", "INV", ["PB", "P", "VDD", "VSS"])
    # delay made of cells: a unit of two inverter cells, a chain of units
    sub("DLYU", ["A", "Y", "VDD", "VSS"], note="unit delay: two inverter cells")
    X("XI0", "INV", ["A", "M", "VDD", "VSS"], {"l": "0.2u"})
    X("XI1", "INV", ["M", "Y", "VDD", "VSS"], {"l": "0.2u"})
    if a.wl_chain:
        sub("DLYCH", ["A", "Y", "VDD", "VSS"], note=f"delay chain of {a.wl_chain} unit cells")
        prev = "A"
        for i in range(a.wl_chain):
            nxt = "Y" if i == a.wl_chain - 1 else f"D{i}"
            X(f"XU{i}", "DLYU", [prev, nxt, "VDD", "VSS"])
            prev = nxt
    # metal option strap on a signal path: a defined cell of resistor segments (below 10T: a connection)
    sub("SWRES", ["A", "Y"], note="option strap: three resistor segments")
    res("R1", "A", "T1", "20")
    res("R2", "T1", "T2", "20")
    res("R3", "T2", "Y", "20")
    sub("TIEH", ["Y", "VDD", "VSS"])
    mos("MN0", "T", "T", "VSS", "VSS", "nch_svt", "0.2u", "0.05u")
    mos("MP0", "Y", "T", "VDD", "VDD", "pch_svt", "0.2u", "0.05u")
    sub("TIEL", ["Y", "VDD", "VSS"])
    mos("MP0", "T", "T", "VDD", "VDD", "pch_svt", "0.2u", "0.05u")
    mos("MN0", "Y", "T", "VSS", "VSS", "nch_svt", "0.2u", "0.05u")
    sub("DCAP", ["VDD", "VSS"], note="decoupling MOS caps")
    mos("MC0", "VSS", "VDD", "VSS", "VSS", "nch_svt", "2u", "1u")
    mos("MC1", "VDD", "VSS", "VDD", "VDD", "pch_svt", "2u", "1u")
    # storage cells
    sub("LAT", ["D", "Q", "G", "GB", "VDD", "VSS"], note="TG latch, transparent when G=1")
    X("XT", "TG", ["D", "N1", "G", "GB", "VDD", "VSS"])
    X("XI", "INV", ["N1", "N2", "VDD", "VSS"])
    X("XF", "TINV", ["N2", "N1", "GB", "G", "VDD", "VSS"], {"wp": "0.2u", "wn": "0.1u", "l": "0.08u"})
    X("XO", "INV", ["N2", "Q", "VDD", "VSS"])
    latch("N1")
    sub("LATR", ["D", "Q", "G", "GB", "RB", "VDD", "VSS"], note="TG latch with reset")
    X("XT", "TG", ["D", "N1", "G", "GB", "VDD", "VSS"])
    X("XN", "NAND2", ["N1", "RB", "N2", "VDD", "VSS"])
    X("XF", "TINV", ["N2", "N1", "GB", "G", "VDD", "VSS"], {"wp": "0.2u", "wn": "0.1u", "l": "0.08u"})
    X("XO", "INV", ["N2", "Q", "VDD", "VSS"])
    latch("N1")
    sub("DFF", ["D", "Q", "CK", "VDD", "VSS"])
    X("XC1", "INV", ["CK", "CKB", "VDD", "VSS"])
    X("XC2", "INV", ["CKB", "CKI", "VDD", "VSS"])
    X("XM", "LAT", ["D", "QM", "CKB", "CKI", "VDD", "VSS"])
    X("XS", "LAT", ["QM", "Q", "CKI", "CKB", "VDD", "VSS"])
    sub("DFFR", ["D", "Q", "CK", "RB", "VDD", "VSS"])
    X("XC1", "INV", ["CK", "CKB", "VDD", "VSS"])
    X("XC2", "INV", ["CKB", "CKI", "VDD", "VSS"])
    X("XM", "LATR", ["D", "QM", "CKB", "CKI", "RB", "VDD", "VSS"])
    X("XS", "LATR", ["QM", "Q", "CKI", "CKB", "RB", "VDD", "VSS"])
    sub("TFFR", ["CK", "Q", "RB", "VDD", "VSS"], note="toggle flop (divide by 2)")
    X("XF", "DFFR", ["D", "Q", "CK", "RB", "VDD", "VSS"])
    X("XI", "INV", ["Q", "D", "VDD", "VSS"])
    sub("SRL", ["SB", "RB", "Q", "QB", "VDD", "VSS"], note="NAND SR latch")
    X("XN0", "NAND2", ["SB", "QB", "Q", "VDD", "VSS"])
    X("XN1", "NAND2", ["RB", "Q", "QB", "VDD", "VSS"])
    latch("Q")
    sub("ICG", ["CK", "EN", "GCK", "VDD", "VSS"], note="clock gate: EN latched while CK low")
    X("XI0", "INV", ["CK", "CKB", "VDD", "VSS"])
    X("XL", "LAT", ["EN", "ENL", "CKB", "CK", "VDD", "VSS"])
    X("XN", "NAND2", ["CK", "ENL", "GB", "VDD", "VSS"])
    X("XO", "INV", ["GB", "GCK", "VDD", "VSS"], {"wp": "1.2u", "wn": "0.6u"})
    sub("LSUP", ["IN", "OUT", "VL", "VH", "VSS"], note="level shifter VL -> VH")
    X("XI", "INV", ["IN", "INB", "VL", "VSS"])
    mos("MN0", "X1", "IN", "VSS", "VSS", "nch_hvt", "0.8u", "0.15u")
    mos("MN1", "X2", "INB", "VSS", "VSS", "nch_hvt", "0.8u", "0.15u")
    mos("MP0", "X1", "X2", "VH", "VH", "pch_hvt", "0.2u", "0.15u")
    mos("MP1", "X2", "X1", "VH", "VH", "pch_hvt", "0.2u", "0.15u")
    X("XO", "INVH", ["X1", "OUT", "VH", "VSS"])
    latch("X1", None, "level shifter (tag on the instance: input clock-like or not)")
    sub("RXAMP", ["INP", "INN", "Y", "VDD", "VSS", RXB],
        note="input receiver: PMOS mirror diff amp, tail " + ("bias (VBN)" if RXB == "VBN" else "enable (RXEN)"))
    mos("MN0", "O1", "INP", "T", "VSS", "nch_svt", "2u", "0.1u")
    mos("MN1", "O2", "INN", "T", "VSS", "nch_svt", "2u", "0.1u")
    mos("MN2", "T", RXB, "VSS", "VSS", "nch_svt", "1u", "0.3u")
    mos("MP0", "O1", "O1", "VDD", "VDD", "pch_svt", "1u", "0.1u")
    mos("MP1", "O2", "O1", "VDD", "VDD", "pch_svt", "1u", "0.1u")
    X("XI0", "INV", ["O2", "YB", "VDD", "VSS"])
    X("XI1", "INV", ["YB", "Y", "VDD", "VSS"])
    sub("SACMP", ["CK", "INP", "INN", "OP", "ON", "VDD", "VSS"], note="clocked comparator (StrongARM)")
    mos("MN0", "T", "CK", "VSS", "VSS", "nch_svt", "2u", "0.1u")
    mos("MN1", "XA", "INP", "T", "VSS", "nch_svt", "2u", "0.1u")
    mos("MN2", "XB", "INN", "T", "VSS", "nch_svt", "2u", "0.1u")
    mos("MN3", "ON", "OP", "XA", "VSS", "nch_svt", "1u", "0.05u")
    mos("MN4", "OP", "ON", "XB", "VSS", "nch_svt", "1u", "0.05u")
    mos("MP0", "ON", "OP", "VDD", "VDD", "pch_svt", "1u", "0.05u")
    mos("MP1", "OP", "ON", "VDD", "VDD", "pch_svt", "1u", "0.05u")
    mos("MP2", "ON", "CK", "VDD", "VDD", "pch_svt", "0.5u", "0.05u")
    mos("MP3", "OP", "CK", "VDD", "VDD", "pch_svt", "0.5u", "0.05u")
    mos("MP4", "XA", "CK", "VDD", "VDD", "pch_svt", "0.5u", "0.05u")
    mos("MP5", "XB", "CK", "VDD", "VDD", "pch_svt", "0.5u", "0.05u")
    latch("OP")
    sub("SAFFSR", ["CK", "D", "DB", "Q", "QB", "VDD", "VSS"],
        note="sense-amp flip-flop whose sense pair resets itself: once a side falls, NO sets RST / RSTB, which cuts the tail and precharges the pair")
    mos("MP0", "A", "CK", "VDD", "VDD", "pch_svt", "0.5u", "0.05u")
    mos("MP1", "AB", "CK", "VDD", "VDD", "pch_svt", "0.5u", "0.05u")
    mos("MP2", "A", "RSTB", "VDD", "VDD", "pch_svt", "0.5u", "0.05u")
    mos("MP3", "AB", "RSTB", "VDD", "VDD", "pch_svt", "0.5u", "0.05u")
    mos("MP4", "A", "AB", "VDD", "VDD", "pch_svt", "1u", "0.05u")
    mos("MP5", "AB", "A", "VDD", "VDD", "pch_svt", "1u", "0.05u")
    mos("MN0", "A", "AB", "XA", "VSS", "nch_svt", "1u", "0.05u")
    mos("MN1", "AB", "A", "XB", "VSS", "nch_svt", "1u", "0.05u")
    mos("MN2", "XA", "D", "S", "VSS", "nch_svt", "2u", "0.05u")
    mos("MN3", "XB", "DB", "S", "VSS", "nch_svt", "2u", "0.05u")
    mos("MN4", "S", "CK", "T", "VSS", "nch_svt", "2u", "0.05u")
    mos("MN5", "T", "RSTB", "VSS", "VSS", "nch_svt", "2u", "0.05u")
    X("XNO", "NAND2", ["A", "AB", "NO", "VDD", "VSS"])
    X("XSB", "NAND2", ["NO", "CK", "SETB", "VDD", "VSS"])
    X("XR0", "NAND2", ["SETB", "RSTB", "RST", "VDD", "VSS"])
    X("XR1", "NAND2", ["RST", "CK", "RSTB", "VDD", "VSS"])
    X("XAD", "INV", ["A", "AD", "VDD", "VSS"])
    X("XADB", "INV", ["AB", "ADB", "VDD", "VSS"])
    X("XQ0", "NOR2", ["AD", "QB", "Q", "VDD", "VSS"])
    X("XQ1", "NOR2", ["ADB", "Q", "QB", "VDD", "VSS"])
    latch("A")
    latch("RST")
    latch("Q")
    sub("IOSA", ["MIO", "MIOB", "EN", "Y", "VDD", "VSS"], note="IO sense amp (latch type)")
    mos("MP0", "X1", "X2", "VDD", "VDD", "pch_svt", "1u", "0.05u")
    mos("MP1", "X2", "X1", "VDD", "VDD", "pch_svt", "1u", "0.05u")
    mos("MN0", "X1", "X2", "A1", "VSS", "nch_svt", "1u", "0.05u")
    mos("MN1", "X2", "X1", "A2", "VSS", "nch_svt", "1u", "0.05u")
    mos("MN2", "A1", "MIO", "T", "VSS", "nch_svt", "2u", "0.05u")
    mos("MN3", "A2", "MIOB", "T", "VSS", "nch_svt", "2u", "0.05u")
    mos("MN4", "T", "EN", "VSS", "VSS", "nch_svt", "2u", "0.05u")
    mos("MP2", "X1", "EN", "VDD", "VDD", "pch_svt", "0.5u", "0.05u")
    mos("MP3", "X2", "EN", "VDD", "VDD", "pch_svt", "0.5u", "0.05u")
    X("XO", "INV", ["X2", "Y", "VDD", "VSS"])
    latch("X1")
    sub("FUSELAT", ["FPREB", "FLOAD", "FN", "FO", "VDD", "VSS"], note="fuse latch: precharge, load through fuse")
    mos("MP0", "N1", "FPREB", "VDD", "VDD", "pch_svt", "0.4u", "0.05u")
    mos("MN0", "N1", "FLOAD", "FN", "VSS", "nch_svt", "0.4u", "0.05u")
    X("XI0", "INV", ["N1", "N2", "VDD", "VSS"])
    X("XI1", "INV", ["N2", "N1", "VDD", "VSS"], {"wp": "0.12u", "wn": "0.12u", "l": "0.3u"})
    X("XI2", "INV", ["N2", "FO", "VDD", "VSS"])
    latch("N1", "por", "fuse latch")
    sub("ESDIO", ["PAD", "VDDQ", "VSSQ"], note="pad ESD")
    mos("MN0", "PAD", "VSSQ", "VSSQ", "VSSQ", "nch_esd", "40u", "0.2u", 4)
    mos("MP0", "PAD", "VDDQ", "VDDQ", "VDDQ", "pch_esd", "40u", "0.2u", 4)
    dio("D0", "VSSQ", "PAD", "ndio")
    dio("D1", "PAD", "VDDQ", "pdio")
    sub("PCLAMP", ["VDD", "VSS"], note="RC-triggered power clamp")
    xres("XR0", "VDD", "RC", "1u", "200u")
    xcap("XC0", "RC", "VSS", "20u", "20u")
    X("XI0", "INV", ["RC", "G1", "VDD", "VSS"])
    X("XI1", "INV", ["G1", "G2", "VDD", "VSS"])
    X("XI2", "INV", ["G2", "G3", "VDD", "VSS"], {"wp": "8u", "wn": "4u"})
    mos("MN0", "VDD", "G3", "VSS", "VSS", "nch_esd", "500u", "0.2u", 8)
    sub("OPAMP", ["INP", "INN", "OUT", "VDD", "VSS", "VBN"], note="two-stage op amp")
    mos("MN0", "O1", "INP", "T", "VSS", "nch_svt", "4u", "0.5u")
    mos("MN1", "O2", "INN", "T", "VSS", "nch_svt", "4u", "0.5u")
    mos("MN2", "T", "VBN", "VSS", "VSS", "nch_svt", "2u", "1u")
    mos("MP0", "O1", "O1", "VDD", "VDD", "pch_svt", "2u", "0.5u")
    mos("MP1", "O2", "O1", "VDD", "VDD", "pch_svt", "2u", "0.5u")
    mos("MP2", "OUT", "O2", "VDD", "VDD", "pch_svt", "8u", "0.3u")
    mos("MN3", "OUT", "VBN", "VSS", "VSS", "nch_svt", "2u", "1u")
    capl("CC", "O2", "OUT", "0.5p")
    SUP = ["VPERI", "VSS"]


# ------------------------------------------------------------------ array
def array_cells():
    global SUP
    sub("BIT", ["WL", "BL"], note="1T1C cell (VBB bulk, VCP plate: .GLOBAL)")
    mos("M0", "BL", "WL", "SN", "VBB", "nch_cell", "0.03u", "0.04u")
    capl("C0", "SN", "VCP", "18f")
    sub("ROW", ["WL"] + bus("BL", a.mat_bl))
    for i in range(a.mat_bl):
        X(f"XB{i}", "BIT", ["WL", f"BL<{i}>"])
    sub("MAT", bus("WL", a.mat_wl) + bus("BL", a.mat_bl))
    for r in range(a.mat_wl):
        X(f"XR{r}", "ROW", [f"WL<{r}>"] + bus("BL", a.mat_bl))
    sub("SWD", ["MWLB", "PXID", "PXIB", "WL", "VPP"], note="sub-word driver")
    mos("MP0", "WL", "MWLB", "PXID", "VPP", "pch_hvt", "0.3u", "0.1u")
    mos("MN0", "WL", "MWLB", "VBB", "VBB", "nch_hvt", "0.2u", "0.1u")
    mos("MN1", "WL", "PXIB", "VBB", "VBB", "nch_hvt", "0.1u", "0.1u")
    # strip j drives the rows of parity j%2 into mats j-1 and j
    nhalf = a.mat_wl // 2
    for p in (0, 1):
        sub(f"SWDS{p}", bus("MWLB", MWL) + bus("PXID", 4) + bus("PXIB", 4) + bus("WLS", nhalf) + ["VPP"])
        for k in range(nhalf):
            r = 2 * k + p
            X(f"XW{k}", "SWD", [f"MWLB<{r // 4}>", f"PXID<{r % 4}>", f"PXIB<{r % 4}>", f"WLS<{k}>", "VPP"])
    sub("SUBARRAY", sum((bus(f"BL{j}_", a.mat_bl) for j in range(NM)), []) + bus("MWLB", MWL) + bus("PXID", 4)
        + bus("PXIB", 4) + ["VPP"], note="one row of mats with sub-word driver strips")
    for j in range(NM + 1):
        X(f"XSW{j}", f"SWDS{j % 2}", bus("MWLB", MWL) + bus("PXID", 4) + bus("PXIB", 4) + bus(f"WLS{j}_", nhalf) + ["VPP"])
    for j in range(NM):
        wls = []
        for r in range(a.mat_wl - 1, -1, -1):
            s = j if r % 2 == j % 2 else j + 1
            wls.append(f"WLS{s}_<{r // 2}>")
        X(f"XMAT{j}", "MAT", wls + bus(f"BL{j}_", a.mat_bl))
    # sense amp strips (open bit line): BLU from the mat above, BLD from the mat below
    sub("SA", ["BL", "BLB", "SAP", "SAN", "BLEQ", "CSL", "LIO", "LIOB", "VCORE"],
        note="bit line sense amp + equalizer + column select (VBLP, VBB: .GLOBAL)")
    mos("MP0", "BL", "BLB", "SAP", "VCORE", "pch_svt", "0.2u", "0.06u")
    mos("MP1", "BLB", "BL", "SAP", "VCORE", "pch_svt", "0.2u", "0.06u")
    mos("MN0", "BL", "BLB", "SAN", "VBB", "nch_svt", "0.3u", "0.06u")
    mos("MN1", "BLB", "BL", "SAN", "VBB", "nch_svt", "0.3u", "0.06u")
    mos("MN2", "BL", "BLEQ", "BLB", "VBB", "nch_svt", "0.1u", "0.06u")
    mos("MN3", "BL", "BLEQ", "VBLP", "VBB", "nch_svt", "0.1u", "0.06u")
    mos("MN4", "BLB", "BLEQ", "VBLP", "VBB", "nch_svt", "0.1u", "0.06u")
    mos("MN5", "BL", "CSL", "LIO", "VBB", "nch_svt", "0.2u", "0.05u")
    mos("MN6", "BLB", "CSL", "LIOB", "VBB", "nch_svt", "0.2u", "0.05u")
    latch("BL", "level", "bit line sense amp")
    nsa = a.mat_bl // 2
    for kind in ("T", "M", "B"):
        ports = []
        if kind != "T":
            ports += bus("BLU", nsa)
        if kind != "B":
            ports += bus("BLD", nsa)
        sub(f"SAS{kind}", ports + bus("CSL", NCSL) + bus("MIO", 2) + bus("MIOB", 2)
            + ["SANEN", "SAPENB", "BLEQ", "IOSW", "VCORE", "VPERI", "VSS"],
            note={"T": "top edge strip (upper side dummy)", "M": "", "B": "bottom edge strip (lower side dummy)"}[kind] or None)
        mos("MPD", "SAP", "SAPENB", "VCORE", "VCORE", "pch_svt", "20u", "0.06u")
        mos("MND", "SAN", "SANEN", "VSS", "VSS", "nch_svt", "10u", "0.06u")
        for k in range(2):
            mos(f"MSW{k}", f"LIO<{k}>", "IOSW", f"MIO<{k}>", "VSS", "nch_svt", "2u", "0.05u")
            mos(f"MSB{k}", f"LIOB<{k}>", "IOSW", f"MIOB<{k}>", "VSS", "nch_svt", "2u", "0.05u")
            mos(f"MPL{k}", f"LIO<{k}>", "IOSW", "VPERI", "VPERI", "pch_svt", "1u", "0.05u")
            mos(f"MPB{k}", f"LIOB<{k}>", "IOSW", "VPERI", "VPERI", "pch_svt", "1u", "0.05u")
        for i in range(nsa):
            u = f"DBU<{i}>" if kind == "T" else f"BLU<{i}>"
            d = f"DBD<{i}>" if kind == "B" else f"BLD<{i}>"
            X(f"XSA{i}", "SA", [u, d, "SAP", "SAN", "BLEQ", f"CSL<{i // 2}>", f"LIO<{i % 2}>", f"LIOB<{i % 2}>", "VCORE"])
    for kind in ("T", "M", "B"):
        ports = []
        if kind != "T":
            ports += sum((bus(f"BLU{j}_", nsa) for j in range(NM)), [])
        if kind != "B":
            ports += sum((bus(f"BLD{j}_", nsa) for j in range(NM)), [])
        sub(f"SASROW{kind}", ports + bus("CSL", NCSL) + bus("MIO", 2 * NM) + bus("MIOB", 2 * NM)
            + ["SANEN", "SAPENB", "BLEQ", "IOSW", "VCORE", "VPERI", "VSS"])
        for j in range(NM):
            nets = []
            if kind != "T":
                nets += bus(f"BLU{j}_", nsa)
            if kind != "B":
                nets += bus(f"BLD{j}_", nsa)
            X(f"XS{j}", f"SAS{kind}", nets + bus("CSL", NCSL) + [f"MIO<{2 * j + 1}>", f"MIO<{2 * j}>",
                                                                  f"MIOB<{2 * j + 1}>", f"MIOB<{2 * j}>"]
              + ["SANEN", "SAPENB", "BLEQ", "IOSW", "VCORE", "VPERI", "VSS"])


# ------------------------------------------------------------------ bank
def rowdec():
    sub("ROWDEC", bus("PA", 4) + bus("PB", 4) + bus("PCS", NPC) + bus("PXS", 4) + bus("MWLB", MWL)
        + bus("PXID", 4) + bus("PXIB", 4) + ["VPERI", "VPP", "VSS"], note="main word line decoder + VPP drivers")
    for m in range(MWL):
        d = nand3(f"PA<{m % 4}>", f"PB<{(m // 4) % 4}>", f"PCS<{m // 16}>")
        h = lsup(d, "VPERI", "VPP")
        x = g("INVH", [h], None, sup=["VPP", "VSS"])
        g("INVH", [x], f"MWLB<{m}>", {"wp": "4u", "wn": "2u"}, sup=["VPP", "VSS"])
    for k in range(4):
        h = lsup(f"PXS<{k}>", "VPERI", "VPP")
        x = g("INVH", [h], None, sup=["VPP", "VSS"])
        g("INVH", [x], f"PXID<{k}>", {"wp": "8u", "wn": "4u"}, sup=["VPP", "VSS"])
        inv(f"PXS<{k}>", f"PXIB<{k}>")
    dcap(4)


def bankctl():
    nred = a.red_rows
    fa = sum((bus(f"FA{k}_", RB + 1) for k in range(nred)), [])
    outs = (bus("PA", 4) + bus("PB", 4) + sum((bus(f"PCS{s}_", NPC) + bus(f"PXS{s}_", 4) for s in range(NSUB)), [])
            + sum(([f"SANEN{r}", f"SAPENB{r}", f"BLEQ{r}", f"IOSW{r}"] for r in range(NSUB + 1)), [])
            + bus("CSL", NCSL) + ["IOSAE", "WDEN", "GIOEN", "GIOENB"])
    sub("BANKCTL", ["ACTP", "PREP", "PALLP", "RDP", "WRP", "RFP", "BSEL", "APP"] + bus("RA", RB) + bus("CA", CB - 3, 3)
        + fa + outs + ["VPERI", "VSS"], note="bank control: active latch, row address latch, timing, decode")
    setb = aoi21("ACTP", "BSEL", "RFP", "SETB")
    # precharge: PRE to this bank, precharge all, or this bank's auto precharge (RDA / WRA)
    rstb = aoi21("PREP", "BSEL", or2("PALLP", "APP"), "RSTB")
    bact, _ = srl(setb, rstb, "BACT", "BACTB", tag="pulse:CK")
    actg = inv(setb, "ACTG")
    ral = [lat(f"RA<{i}>", actg, setb, f"RAL<{i}>", tag="pulse:CK") for i in range(RB)]
    # redundancy: compare the latched row address with each fuse set
    hits = []
    for k in range(nred):
        eq = [xnor2(ral[i], f"FA{k}_<{i}>") for i in range(RB)]
        hits.append(and_n(eq + [f"FA{k}_<{RB}>"]))
    normen = inv(or_n(hits), "NORMEN")
    wlen = and2(dly(dly(bact, 8), 4), normen, "WLEN")
    sanen = dly(dly(bact, 8), 8, "SANEN")
    sapen = dly(sanen, 2, "SAPEN")
    # subarray select from RAL<RB-1:WLB>
    sbits = ral[WLB:]
    sel = decode(sbits)
    pa = decode(ral[2:4], bus("PA", 4)[::-1])
    pb = decode(ral[4:6], bus("PB", 4)[::-1])
    pc = decode(ral[6:WLB])
    px = decode(ral[0:2])
    for s in range(NSUB):
        se = and2(sel[s], wlen)
        for c in range(NPC):
            and2(pc[c], se, f"PCS{s}_<{c}>")
        for k in range(4):
            and2(px[k], se, f"PXS{s}_<{k}>")
    for r in range(NSUB + 1):
        act = or_n([sel[x] for x in (r - 1, r) if 0 <= x < NSUB])
        and2(sanen, act, f"SANEN{r}")
        nand2(sapen, act, f"SAPENB{r}")
        nand2(bact, act, f"BLEQ{r}")
        and2(bact, act, f"IOSW{r}")
    # column: CSL = predecode & CSL pulse
    colg = inv(nand2(or2("RDP", "WRP"), "BSEL"), "COLG")
    cslp, cslpb = pgen(dly(colg, 2), 5, "CSLP", "CSLPB")
    cab = [f"CA<{i}>" for i in range(3, CB)]
    groups = chunks(cab, max(1, math.ceil(len(cab) / 3)))
    pre = [decode(gr) for gr in groups]
    for c in range(NCSL):
        lits = []
        rem = c
        for gi, gr in enumerate(groups):
            lits.append(pre[gi][rem % (1 << len(gr))])
            rem >>= len(gr)
        n = nand3(*lits) if len(lits) == 3 else nand2(*lits) if len(lits) == 2 else inv(lits[0])
        nor2(n, cslpb, f"CSL<{c}>", sup=None)
    rdg = inv(nand2("RDP", "BSEL"), "RDG")
    pgen(dly(rdg, 4), 3, "IOSAE")
    wrg = inv(nand2("WRP", "BSEL"), "WRG")
    pgen(dly(wrg, 2), 5, "WDEN")
    buf(dly("IOSAE", 2), "GIOEN")
    inv("GIOEN", "GIOENB")
    dcap(8)


def ioblk():
    sub("IOBLK", bus("MIO", GC) + bus("MIOB", GC) + bus("GIO", GC) + bus("GDM", GDMC)
        + ["IOSAE", "WDEN", "GIOEN", "GIOENB", "VPERI", "VSS"], note="IO sense amps, write drivers, GIO drivers")
    pcb = or2("IOSAE", "WDEN", "PCB")
    wem = [and2("WDEN", inv(f"GDM<{d}>")) for d in range(GDMC)]
    wemb = [inv(w) for w in wem]
    for q in range(GC):
        d = q % 8 + 8 * (q // (GC // DMG))
        rd = n_("rd")
        X(f"XSA{q}", "IOSA", [f"MIO<{q}>", f"MIOB<{q}>", "IOSAE", rd] + SUP, tag="pulse:CK")
        tinv(rd, f"GIO<{q}>", "GIOEN", "GIOENB")
        d1 = and2(f"GIO<{q}>", wem[d])
        d0 = nor2(f"GIO<{q}>", wemb[d])
        mos(f"MWB{q}", f"MIOB<{q}>", d1, "VSS", "VSS", "nch_svt", "2u", "0.05u")
        mos(f"MWT{q}", f"MIO<{q}>", d0, "VSS", "VSS", "nch_svt", "2u", "0.05u")
        mos(f"MPT{q}", f"MIO<{q}>", pcb, "VPERI", "VPERI", "pch_svt", "1u", "0.05u")
        mos(f"MPB{q}", f"MIOB<{q}>", pcb, "VPERI", "VPERI", "pch_svt", "1u", "0.05u")
    dcap(4)


BANK_IN = ["ACTP", "PREP", "PALLP", "RDP", "WRP", "RFP"]


def bank():
    nred = a.red_rows
    fa = sum((bus(f"FA{k}_", RB + 1) for k in range(nred)), [])
    sub("BANK", BANK_IN + ["BSEL", "APP"] + bus("RA", RB) + bus("CA", CB - 3, 3) + fa + bus("GIO", GC) + bus("GDM", GDMC)
        + ["VPERI", "VCORE", "VPP", "VSS"], note=f"bank: {NSUB} x {NM} mats of {a.mat_wl} x {a.mat_bl}")
    ctl = (bus("PA", 4) + bus("PB", 4) + sum((bus(f"PCS{s}_", NPC) + bus(f"PXS{s}_", 4) for s in range(NSUB)), [])
           + sum(([f"SANEN{r}", f"SAPENB{r}", f"BLEQ{r}", f"IOSW{r}"] for r in range(NSUB + 1)), [])
           + bus("CSL", NCSL) + ["IOSAE", "WDEN", "GIOEN", "GIOENB"])
    X("XCTL", "BANKCTL", BANK_IN + ["BSEL", "APP"] + bus("RA", RB) + bus("CA", CB - 3, 3) + fa + ctl + ["VPERI", "VSS"])
    for s in range(NSUB):
        X(f"XRD{s}", "ROWDEC", bus("PA", 4) + bus("PB", 4) + bus(f"PCS{s}_", NPC) + bus(f"PXS{s}_", 4)
          + bus(f"MWLB{s}_", MWL) + bus(f"PXID{s}_", 4) + bus(f"PXIB{s}_", 4) + ["VPERI", "VPP", "VSS"])
        X(f"XSUB{s}", "SUBARRAY", sum((bus(f"BL{s}_{j}_", a.mat_bl) for j in range(NM)), [])
          + bus(f"MWLB{s}_", MWL) + bus(f"PXID{s}_", 4) + bus(f"PXIB{s}_", 4) + ["VPP"])
    nsa = a.mat_bl // 2
    for r in range(NSUB + 1):
        kind = "T" if r == 0 else "B" if r == NSUB else "M"
        nets = []
        if kind != "T":  # BLU: even bit lines of subarray r-1
            for j in range(NM):
                nets += [f"BL{r - 1}_{j}_<{2 * i}>" for i in range(nsa - 1, -1, -1)]
        if kind != "B":  # BLD: odd bit lines of subarray r
            for j in range(NM):
                nets += [f"BL{r}_{j}_<{2 * i + 1}>" for i in range(nsa - 1, -1, -1)]
        mio = []
        miob = []
        for x in range(2 * NM - 1, -1, -1):
            j, k = divmod(x, 2)
            mio.append(f"MIO<{4 * j + (r % 2) * 2 + k}>")
            miob.append(f"MIOB<{4 * j + (r % 2) * 2 + k}>")
        X(f"XSS{r}", f"SASROW{kind}", nets + bus("CSL", NCSL) + mio + miob
          + [f"SANEN{r}", f"SAPENB{r}", f"BLEQ{r}", f"IOSW{r}", "VCORE", "VPERI", "VSS"])
    X("XIO", "IOBLK", bus("MIO", GC) + bus("MIOB", GC) + bus("GIO", GC) + bus("GDM", GDMC)
      + ["IOSAE", "WDEN", "GIOEN", "GIOENB", "VPERI", "VSS"])
    for i in range(4):
        X(f"XDCP{i}", "DCAP", ["VPP", "VSS"])
        X(f"XDCC{i}", "DCAP", ["VCORE", "VSS"])


def core():
    nred = a.red_rows
    fab = lambda b: sum((bus(f"FA{b}_{k}_", RB + 1) for k in range(nred)), [])
    common = BANK_IN + bus("RA", RB) + bus("CA", CB - 3, 3)
    sub("BANKQ", common + bus("BSEL", 4) + bus("APP", 4) + sum((fab(b) for b in range(4)), []) + bus("GIO", GC) + bus("GDM", GDMC)
        + ["VPERI", "VCORE", "VPP", "VSS"], note="four banks with command repeaters")
    rep = {}
    for s in BANK_IN:
        rep[s] = buf(buf(s, strong=True), f"{s}R", strong=True)
    for b in range(4):
        X(f"XBK{b}", "BANK", [rep[s] for s in BANK_IN] + [f"BSEL<{b}>", f"APP<{b}>"] + bus("RA", RB) + bus("CA", CB - 3, 3) + fab(b)
          + bus("GIO", GC) + bus("GDM", GDMC) + ["VPERI", "VCORE", "VPP", "VSS"])
    sub("CORE", common + bus("BSEL", 8) + bus("APP", 8) + sum((fab(b) for b in range(8)), []) + bus("GIO", GC) + bus("GDM", GDMC)
        + ["VPERI", "VCORE", "VPP", "VSS"], note="eight banks")
    for h in range(2):
        X(f"XQ{h}", "BANKQ", common + [f"BSEL<{4 * h + b}>" for b in range(3, -1, -1)]
          + [f"APP<{4 * h + b}>" for b in range(3, -1, -1)]
          + sum(([x.replace(f"FA{b}_", f"FA{4 * h + b}_") for x in fab(b)] for b in range(4)), [])
          + bus("GIO", GC) + bus("GDM", GDMC) + ["VPERI", "VCORE", "VPP", "VSS"])


# ------------------------------------------------------------------ peri
def clkgen():
    sub("CLKGEN", ["CK_T", "CK_C", "CKE", "RESET_N", "CLKIN", "ICLK", "CKERX", "CKEQ", "RSTB", "VREFCA", RXB,
                   "VDD", "VDDQ", "VSSQ", "VPERI", "VSS"], note="CK / CKE / RESET_N input, clock gating")
    for p in ("CK_T", "CK_C", "CKE", "RESET_N"):
        esd(p)
    X("XRCK", "RXAMP", ["CK_T", "CK_C", "CLKRX", "VPERI", "VSS", RXB])
    X("XRCE", "RXAMP", ["CKE", "VREFCA", "CKERX", "VPERI", "VSS", RXB])
    r = inv(inv("RESET_N", sup=["VDD", "VSS"]), sup=["VDD", "VSS"])
    lsx = buf(r, "RSTB0")
    buf(lsx, "RSTB", strong=True)
    dff("CKERX", "CLKRX", "CKEQ", "RSTB", tag="clock:CK")
    icg("CLKRX", "CKEQ", "ICLK0", tag="clock:CK")
    # power-down exit flop clocked through an option strap cell; the strap's output carries MOS
    # capacitors (gate on it; drain tied to source) and a mux with a static select
    X("XSW", "SWRES", [nand2("ICLK0", "CKEQ"), "FTB"])
    mos("MCF0", "VSS", "FTB", "VSS", "VSS", "nch_svt", "2u", "1u")
    mos("MCF1", "VPERI", "FTB", "VPERI", "VPERI", "pch_svt", "2u", "1u")
    ftm = mux2("FTB", g("TIEL", []), g("TIEL", []), "FTBM")
    dff("CKERX", inv(ftm), "PDXQ", "RSTB", tag="clock:CK")
    buf(buf("ICLK0", strong=True), "ICLK", strong=True)
    buf(buf("CLKRX"), "CLKIN", strong=True)
    dcap(6)


def dll():
    T = a.dll_taps
    sub("DLL", ["CLKIN", "DLLEN", "DLLRST", "RSTB", "DLLCLK_R", "DLLCLK_F", "LOCK", "VPERI", "VDDQ", "VSS"],
        note="delay locked loop: coarse NAND delay line, fine mixer, replica, phase detector")
    ref = icg("CLKIN", "DLLEN", "REFCLK", tag="clock:CK")
    th = g("TIEH", [], "TH")
    rbb = and2("RSTB", inv("DLLRST"), "SRB")
    # update clock: REFCLK / 16
    d = ref
    for i in range(4):
        d = tff(inv(d) if i else d, rbb, f"UD{i}", tag="clock:CK")
    upd = buf(d, "UPDCLK")
    # coarse delay line
    sel = [f"S<{k}>" for k in range(T)]
    y = th
    for k in range(T - 1, -1, -1):
        x = nand2(ref, sel[k])
        c = nand2(x, y)
        y = nand2(c, th, f"Y{k}")
    early = y
    late = inv(inv(early))
    fc = [f"F<{i}>" for i in range(4)]
    fcb = [inv(f) for f in fc]
    for i in range(4):
        tinv(early, "MIX", fc[i], fcb[i])
        tinv(late, "MIX", fcb[i], fc[i])
    out0 = inv("MIX", "DLLOUT")
    buf(buf(out0, strong=True), "DLLCLK_R", strong=True)
    buf(inv(out0), "DLLCLK_F", strong=True)
    # replica of the input / output path
    rp = lsup(dly(out0, 8), "VPERI", "VDDQ", tag="ls:clock")
    rp = g("INVH", [rp], None, sup=["VDDQ", "VSS"])
    fb = dly(inv(rp), 4, "FBCLK")
    pd = dff(fb, ref, "PD", rbb, tag="clock:CK")
    pd1 = dff(pd, upd, "PD1", rbb, tag="clock:CK")
    pd2 = dff(pd1, upd, "PD2", rbb, tag="clock:CK")
    up = and2(pd1, pd2, "UP")
    for k in range(T):
        left = sel[k + 1] if k + 1 < T else th
        right = sel[k - 1] if k else g("TIEL", [], "TL")
        dff(mux2(right, left, up), upd, sel[k], rbb, tag="clock:CK")
    prev = up
    for i in range(4):
        prev = dff(prev, upd, fc[i], rbb, tag="clock:CK")
    dff(xnor2(pd1, pd2), upd, "LOCK", rbb, tag="clock:CK")
    dcap(6)


CMD_OUT = (["ACTP", "PREP", "PALLP", "RDP", "WRP", "RFP", "REFM", "ZQCP", "ZQL", "PINP", "WALIGN", "DQSEN", "OE", "DQSOE",
            "ODTEN", "DODT", "DLLEN", "DLLRST", "MRSP", "WLVL", "MPREN", "BC4", "RBT", "TDQSEN"]
           + bus("RTTN", 3) + bus("RTTW", 2) + bus("ODS", 2) + bus("APP", 8) + bus("PASRM", 8))


def cmd():
    sub("CMD", ["CS_N", "RAS_N", "CAS_N", "WE_N", "ODT", "VREFCA", RXB, "ICLK", "CKERX", "CKEQ", "RSTB", "DLLCLK_R"]
        + bus("AQ", NA) + bus("BADEC", 8) + ["OPTX8"] + CMD_OUT + bus("RCNT", RB) + ["VDDQ", "VSSQ", "VPERI", "VSS"],
        note="command decode, mode registers, latency, auto precharge, refresh / self refresh, power-down")
    q = {}
    rxs = {}
    for p in ("CS_N", "RAS_N", "CAS_N", "WE_N", "ODT"):
        esd(p)
        rx = n_("rx")
        X(i_("XRX"), "RXAMP", [p, "VREFCA", rx, "VPERI", "VSS", RXB])
        rxs[p] = rx
        q[p] = dff(rx, "ICLK", p.replace("_N", "") + "Q", "RSTB", tag="clock:CK")
    cs, ras, cas, we = (inv(q[p]) for p in ("CS_N", "RAS_N", "CAS_N", "WE_N"))
    nras, ncas, nwe = q["RAS_N"], q["CAS_N"], q["WE_N"]
    # NOP / DES decode to nothing; RD / WR carry A10 (auto precharge) and A12 (BC4 on the fly);
    # PRE carries A10 (all banks); ZQC carries A10 (long / short)
    dec = {
        "ACT": [cs, ras, ncas, nwe], "RD": [cs, nras, cas, nwe], "WR": [cs, nras, cas, we],
        "PRE": [cs, ras, ncas, we], "REF": [cs, ras, cas, nwe], "MRS": [cs, ras, cas, we], "ZQC": [cs, nras, ncas, we],
    }
    iclkd = dly("ICLK", 2, "ICLKD")
    pul = {}
    for c, lits in dec.items():
        d = and_n(lits)
        gck = and2(d, iclkd, f"{c}G")  # clock gated by the decoded command
        pul[c], _ = pgen(gck, 3, f"{c}P0")
    # mode registers MR0..MR3 (written by MRS, selected by BA)
    mr = {}
    for k in range(4):
        gk = and2(pul["MRS"], f"BADEC<{k}>", f"MRSEL{k}")
        gkb = inv(gk)
        mr[k] = [lat(f"AQ<{i}>", gk, gkb, f"MR{k}_{i}", "RSTB", tag="pulse:CK") for i in range(NA)]
    # MR0: A1:A0 BL, A3 read burst type, A6:A4 + A2 CL, A8 DLL reset, A11:A9 WR (auto precharge), A12 PPD
    # MR1: A0 DLL disable, A1 / A5 ODS, A2 / A6 / A9 Rtt_Nom, A4:A3 AL, A7 write leveling, A11 TDQS, A12 Qoff
    # MR2: A2:A0 PASR, A5:A3 CWL, A6 ASR, A7 SRT, A10:A9 Rtt_WR
    # MR3: A1:A0 MPR location (only 00, the fixed pattern), A2 MPR enable
    cl = [mr[0][4], mr[0][5], mr[0][6], mr[0][2]]  # A2: CL 12 and up
    al = [mr[1][3], mr[1][4]]
    mpr = buf(mr[3][2], "MPREN")
    buf(mr[1][7], "WLVL")
    buf(mr[0][3], "RBT")
    buf(mr[1][11] if IO == 8 else g("TIEL", []), "TDQSEN")
    for i, b in enumerate((mr[1][2], mr[1][6], mr[1][9])):
        buf(b, f"RTTN<{i}>")
    for i, b in enumerate((mr[2][9], mr[2][10])):
        buf(b, f"RTTW<{i}>")
    for i, b in enumerate((mr[1][1], mr[1][5])):
        buf(b, f"ODS<{i}>")
    buf(pul["ACT"], "ACTP", strong=True)
    buf(and2(pul["RD"], inv(mpr)), "RDP", strong=True)  # MPR read: no array access
    buf(pul["WR"], "WRP", strong=True)
    buf(pul["ZQC"], "ZQCP", strong=True)
    buf(pul["PRE"], "PREP", strong=True)
    buf(pul["MRS"], "MRSP", strong=True)
    # A10 / A12 of the command, held until the next one
    colp = or2(pul["RD"], pul["WR"], "COLP")
    colpb = inv(colp)
    a12l = lat("AQ<12>", colp, colpb, "A12L", "RSTB", tag="pulse:CK")
    zqb = inv(pul["ZQC"])
    lat("AQ<10>", pul["ZQC"], zqb, "ZQL", "RSTB", tag="pulse:CK")
    # BL: 00 BL8, 01 BC4 / BL8 by A12 (A12 low = BC4), 10 BC4
    bl0, bl1 = mr[0][0], mr[0][1]
    bc4 = or2(and2(bl1, inv(bl0)), and_n([inv(bl1), bl0, inv(a12l)]), "BC4")

    def latency(src, n, sel, taps0, name):
        """shift src on ICLK n stages; tap taps0 + code(sel)"""
        s = src
        t = []
        for i in range(n):
            s = dff(s, "ICLK", f"{name}{i}", "RSTB", tag="clock:CK")
            t.append(s)
        return t, mux_tree(t[taps0:taps0 + (1 << len(sel))], sel)

    def additive(src, name):
        """posted CAS: AL = 0, CL - 1 or CL - 2 (MR1 A4:A3; 11 reserved = 0)"""
        t, clm1 = latency(src, 19, cl, 3, name)
        clm2 = mux_tree(t[2:18], cl)
        return mux_tree([src, clm1, clm2, src], al)

    # refresh: REF, self refresh (REF while CKE low) with its own oscillator
    ckeb = inv("CKERX")
    srm, _ = srl(nand2(pul["REF"], ckeb), inv("CKERX"), "SRMODE", "SRMODEB", tag="pulse:CK")
    r = n_("ro")
    first = nand2(srm, r)
    prev = first
    for i in range(4):
        prev = inv(prev, r if i == 3 else None, {"l": "0.5u"})
    t = r
    sr = []
    for i in range(6):
        t = tff(t if i == 0 else inv(t), "RSTB", f"SRD{i}", tag="osc")
        sr.append(t)
    # on-die temperature sensor for ASR: diode-connected device against a divider, compared on a
    # self refresh timer edge, held in an SR latch
    xres("XTS0", "VPERI", "TSN", "1u", "60u")
    mos("MTS0", "TSN", "TSN", "VSS", "VSS", "nch_svt", "2u", "1u")
    xres("XTR0", "VPERI", "TREF", "1u", "40u")
    xres("XTR1", "TREF", "VSS", "1u", "20u")
    X(i_("XTCMP"), "SACMP", [sr[2], "TSN", "TREF", "TCP", "TCN", "VPERI", "VSS"], tag="osc")
    hot, _ = srl("TCP", "TCN", "TEMPHI", "TEMPLO", tag="osc")
    # SRT (extended temperature range), or ASR when the sensor reads hot: refresh twice as often
    srp, _ = pgen(mux2(sr[5], sr[4], or2(mr[2][7], and2(mr[2][6], hot))), 5, "SRP")
    rfp = or2(pul["REF"], srp, "RFP0")
    buf(rfp, "RFP", strong=True)
    or2(rfp, dly(dly(rfp, 8), 8), "REFM")
    c = rfp
    for i in range(RB):
        c = tff(c if i == 0 else inv(c), "RSTB", f"RCNT<{i}>", tag="pulse:CK")
    rfend, _ = pgen(dly(dly(rfp, 8), 8), 3, "RFENDP")
    or2(and2(pul["PRE"], "AQ<10>"), rfend, "PALLP")
    # PASR (self refresh only): banks left out of the refresh
    pb = [inv(b) for b in mr[2][0:3]]
    keep = {0: range(8), 1: range(4), 2: range(2), 3: range(1), 4: range(2, 8), 5: range(4, 8), 6: range(6, 8),
            7: range(7, 8)}
    codes = [and_n([mr[2][i] if (c_ >> i) & 1 else pb[i] for i in range(3)]) for c_ in range(8)]
    for k in range(8):
        off = [codes[c_] for c_ in range(8) if k not in keep[c_]]
        and2(srm, or_n(off), f"PASRM<{k}>")
    # auto precharge per bank: RDA / WRA (A10) sets a flag; after WR (MR0 A11:A9) ICLK cycles the
    # bank gets its own precharge pulse (read: same counter, tRTP folded into WR)
    for k in range(8):
        sb = nand3(colp, "AQ<10>", f"BADEC<{k}>")
        app = f"APP<{k}>"
        apf, _ = srl(sb, and2(inv(app), "RSTB"), f"APF{k}", None, tag="pulse:CK")
        _, tap = latency(apf, 12, [mr[0][9], mr[0][10], mr[0][11]], 4, f"AP{k}_")
        pgen(and2(tap, iclkd), 3, app)
    # read latency: RL = AL + CL, shifted on ICLK, crossing to the DLL clock, output enable
    rd = additive(pul["RD"], "RA")
    taps, rdlat = latency(rd, 20, cl, 4, "RL")
    o = dff(rdlat, "DLLCLK_R", "RDD", "RSTB", tag="clock:CK")
    oes = [o]
    for i in range(4):
        o = dff(o, "DLLCLK_R", f"OE{i}", "RSTB", tag="clock:CK")
        oes.append(o)
    # data window OE0..OE3 (BC4: half the burst); DQS drives low one cycle before it (preamble, RDD) and
    # half a cycle after it (postamble, falling DLL clock); Qoff (MR1 A12): outputs off
    pst = dff(o, "DLLCLK_F", "PST", "RSTB", tag="clock:CK")
    oe = or2(or2(oes[1], oes[2]), and2(or2(oes[3], oes[4]), inv(bc4)))
    qon = inv(mr[1][12])
    buf(and2(oe, qon), "OE", strong=True)
    buf(and2(or_n([oe, oes[0], pst]), qon), "DQSOE", strong=True)
    buf(dly(pul["RD"], 4), "PINP", strong=True)
    # write latency WL = AL + CWL, DQS preamble window, write align pulse, dynamic ODT window
    wr = additive(pul["WR"], "WA")
    wt, wlat = latency(wr, 12, [mr[2][3], mr[2][4], mr[2][5]], 3, "WL")
    buf(dff(or2(wlat, wt[2]), "ICLK", None, "RSTB", tag="clock:CK"), "DQSEN")
    dff(or_n([wlat, wt[2], dly(wlat, 4)]), "ICLK", "DODT", "RSTB", tag="clock:CK")
    wag = and2(dly(wlat, 2), iclkd, "WAG")
    pgen(wag, 5, "WALIGN")
    # ODT: synchronous (ODTLon = CWL + AL - 2) on ICLK / DLL clock; asynchronous while in power-down
    # with the DLL off (precharge power-down, PPD = 0) and in DLL-off mode
    o = additive(q["ODT"], "OA")
    o = dff(o, "ICLK", "ODT1", "RSTB", tag="clock:CK")
    o = dff(o, "ICLK", "ODT2", "RSTB", tag="clock:CK")
    o = dff(o, "DLLCLK_R", "ODT3", "RSTB", tag="clock:CK")
    dlloff = or2(mr[1][0], and2(inv("CKEQ"), inv(mr[0][12])), "DLLOFF")
    buf(mux2(o, rxs["ODT"], dlloff), "ODTEN")
    # DLL: MR1 A0 off; frozen in power-down unless PPD (fast exit) keeps it running
    inv(dlloff, "DLLEN")
    buf(mr[0][8], "DLLRST")  # MR0 A8 = DLL reset
    nand2(pul["MRS"], "OPTX8", "MRSOPT")  # bonding option used by the mode logic
    dcap(12)


def addr():
    sub("ADDR", bus("A", NA) + bus("BA", 3) + ["VREFCA", RXB, "ICLK", "RSTB", "RDP", "WRP", "REFM"] + bus("RCNT", RB)
        + bus("PASRM", 8) + bus("AQ", NA) + bus("BADEC", 8) + bus("BSEL", 8) + bus("RA", RB) + bus("CA", CB - 3, 3) + bus("CAB", 3)
        + (["CA11L"] if IO == 4 else []) + ["VDDQ", "VSSQ", "VPERI", "VSS"],
        note="address input, bank decode, row / column address")
    pins = [(f"A<{i}>", f"AQ<{i}>") for i in range(NA)] + [(f"BA<{i}>", f"BAQ{i}") for i in range(3)]
    for p, o in pins:
        esd(p)
        rx = n_("rx")
        X(i_("XRX"), "RXAMP", [p, "VREFCA", rx, "VPERI", "VSS", RXB])
        if p.startswith("BA"):
            # bank address: sampled by a self-resetting sense-amp flip-flop
            X(i_("XSF"), "SAFFSR", ["ICLK", rx, inv(rx), o, n_(), "VPERI", "VSS"], tag="clock:CK")
        else:
            dff(rx, "ICLK", o, "RSTB", tag="clock:CK")
    bd = decode(["BAQ0", "BAQ1", "BAQ2"], [f"BADEC<{k}>" for k in range(8)])
    for k in range(8):
        or2(bd[k], and2("REFM", inv(f"PASRM<{k}>")), f"BSEL<{k}>")
    for i in range(RB):
        buf(mux2(f"AQ<{i}>", f"RCNT<{i}>", "REFM"), f"RA<{i}>", strong=True)
    casg = or2("RDP", "WRP", "CASG")
    casgb = inv(casg)
    for i in range(CB):
        o = f"CA<{i}>" if i >= 3 else f"CAB<{i}>"
        lat(f"AQ<{i}>", casg, casgb, o, "RSTB", tag="pulse:CK")
    if IO == 4:  # x4: A11 is a column address bit (which half of the x8-wide core access)
        lat("AQ<11>", casg, casgb, "CA11L", "RSTB", tag="pulse:CK")
    dcap(8)


def zqcal():
    sub("ZQCAL", ["ZQ", "ICLK", "ZQCP", "ZQL", "RSTB"] + bus("PCODE", 5) + bus("NCODE", 5) + ["VDDQ", "VSSQ", "VPERI", "VSS"],
        note="ZQ calibration")
    esd("ZQ")
    xres("XR0", "VDDQ", "VZQREF", "1u", "40u")
    xres("XR1", "VZQREF", "VSSQ", "1u", "40u")
    zqen, _ = srl(inv("ZQCP"), "DONEB", "ZQEN", "ZQENB", tag="pulse:CK")
    zck = icg("ICLK", zqen, "ZQCK", tag="clock:CK")
    zck2 = tff(zck, "RSTB", "ZQCK2", tag="clock:CK")
    X("XCMP", "SACMP", [zck2, "ZQ", "VZQREF", "CP", "CN", "VPERI", "VSS"], tag="clock:CK")
    cmp_, _ = srl("CP", "CN", "CMPQ", "CMPQB", tag="clock:CK")
    for nm_ in ("PC", "NC"):
        carry = cmp_
        for i in range(5):
            qn = f"{nm_}Q{i}"
            dff(xnor2(qn, carry), zck2, qn, "RSTB", tag="clock:CK")
            carry = and2(carry, qn)
    t = zck2
    zc = []
    for i in range(9):
        t = tff(t if i == 0 else inv(t), "RSTB", f"ZC{i}", tag="clock:CK")
        zc.append(t)
    done = buf(mux2(zc[5], zc[8], "ZQL"), "DONE")  # ZQCS 64 / ZQCL 512 cycles
    inv(done, "DONEB")
    upd, updb = pgen(done, 5, "ZUPD", "ZUPDB")
    for i in range(5):
        lat(f"PCQ{i}", upd, updb, f"PCODE<{i}>", "RSTB", tag="datapulse")
        lat(f"NCQ{i}", upd, updb, f"NCODE<{i}>", "RSTB", tag="datapulse")
    for i in range(5):  # calibration legs on the ZQ pin
        h = lsup(f"PCODE<{i}>", "VPERI", "VDDQ")
        mos(f"MZP{i}", "ZQ", h, "VDDQ", "VDDQ", "pch_svt", f"{2 ** i}u", "0.05u")
    dcap(4)


NTM = a.test_modes


def tmrs():
    sub("TMRS", ["MRSP", "TMBA", "RSTB"] + bus("AQ", NA) + bus("TM", NTM) + ["VPERI", "VSS"],
        note="test mode registers: MRS with a reserved bank address, A<6:0> selects, A<7> sets / clears")
    tmset = and2("MRSP", "TMBA", "TMSET")
    tmsetb = inv(tmset, "TMSETB")
    g0 = decode([f"AQ<{i}>" for i in range(3)])
    g1 = decode([f"AQ<{i}>" for i in range(3, 5)])
    g2 = decode([f"AQ<{i}>" for i in range(5, 7)])
    for k in range(NTM):
        n = nand3(g0[k % 8], g1[(k // 8) % 4], g2[(k // 32) % 4])
        gk = nor2(n, tmsetb)
        lat("AQ<7>", gk, inv(gk), f"TM<{k}>", "RSTB", tag="pulse:CK")
    dcap(4)


def fusebox():
    nred = a.red_rows
    outs = sum((bus(f"FA{b}_{k}_", RB + 1) for b in range(8) for k in range(nred)), [])
    sub("FUSEBOX", ["PWRUP"] + outs + bus("TRIM", 3) + ["VPERI", "VSS"], note="redundancy / trim fuses, loaded at power-up")
    fpreb = buf(dly("PWRUP", 8), "FPREB", strong=True)
    fload, _ = pgen(dly(fpreb, 8), 7, "FLOAD")
    nets = outs + bus("TRIM", 3)
    loads = []
    for i, o in enumerate(nets):
        if i % 16 == 0:
            loads.append(buf(fload, None, strong=True))
        fn = f"FN{i}"
        switch(f"XEF{i}", fn, "VSS", "EFUSE", "100T" if rnd.random() < 0.3 else "50")
        X(f"XFL{i}", "FUSELAT", [fpreb, loads[-1], fn, o] + SUP)
    dcap(4)


def dqslice():
    P, W = a.pipe, a.wfifo
    ports = (["DQ", "VREFDQ", RXB, "DQSI", "DQSIB", "WALIGN", "WALIGNB"] + bus("PIN", P) + bus("PINB", P) + bus("POUT", LOG2[P])
             + bus("WP", W) + bus("WPB", W) + bus("WSEL", LOG2[W]) + [
              "RSEL0", "RSEL1", "RSEL2", "FSEL0", "FSEL1", "FSEL2", "DLLCLK_R", "DLLCLK_F", "OE", "OEB", "ODTEN", "DODT", "GIOWEN", "GIOWENB", "GIOWENH",
              "GIOWENHB", "WLVL", "WLQ", "MPREN", "ODS0"] + bus("RTTN", 3) + bus("RTTW", 2) + ["RSTB"]
             + bus("PCODE", 5) + bus("NCODE", 5) + bus("GIO", 8) + ["VDDQ", "VSSQ", "VPERI", "VSS"])
    sub("DQSLICE", ports, note="one DQ: receiver, 1:8 deserializer, pipe, 8:1 serializer, output / ODT legs")
    esd("DQ")
    X("XRX", "RXAMP", ["DQ", "VREFDQ", "DIN", "VPERI", "VSS", RXB])
    rs = ["DIN"]
    fs = ["DIN"]
    for i in range(4):
        rs.append(dff(rs[-1], "DQSI", f"R{i}", "RSTB", tag="clock:DQS"))
        fs.append(dff(fs[-1], "DQSIB", f"F{i}", "RSTB", tag="clock:DQS"))
    burst = [rs[4], fs[4], rs[3], fs[3], rs[2], fs[2], rs[1], fs[1]]
    if W:
        # write FIFO (DQS -> CK crossing): entry k is open while the DQS-domain ring pointer is on it;
        # the CK side reads the entry its own counter selects
        ent = [[lat(burst[j], f"WP<{k}>", f"WPB<{k}>", f"WF{k}_{j}", "RSTB", tag="clock:DQS") for j in range(8)]
               for k in range(W)]
        burst = [mux_tree([ent[k][j] for k in range(W)], bus("WSEL", LOG2[W])) for j in range(8)]
    for j in range(8):
        w = lat(burst[j], "WALIGN", "WALIGNB", f"W{j}", "RSTB", tag="pulse:CK")
        # BC4 writes only the first four beats
        tinv(w, f"GIO<{j}>", *(("GIOWEN", "GIOWENB") if j < 4 else ("GIOWENH", "GIOWENHB")))
    rdq = []
    for j in range(8):
        # entry k is written while the in-pointer is on it
        ps = [lat(f"GIO<{j}>", f"PIN<{k}>", f"PINB<{k}>", f"P{k}_{j}", "RSTB", tag="pulse:CK") for k in range(P)]
        m = mux_tree(ps, bus("POUT", LOG2[P]))
        # MPR (MR3 A2): the predefined pattern 0101... instead of the array data
        rdq.append(or2(m, "MPREN") if j % 2 else and2(m, inv("MPREN")))
    # column of the rising / falling beat (burst order, see DQBLK)
    rise = mux_tree(rdq, ["RSEL0", "RSEL1", "RSEL2"])
    fall = mux_tree(rdq, ["FSEL0", "FSEL1", "FSEL2"])
    dr = dff(rise, "DLLCLK_R", "DR", "RSTB", tag="clock:CK")
    df = dff(fall, "DLLCLK_F", "DF", "RSTB", tag="clock:CK")
    ser = mux2(df, dr, "DLLCLK_R", "DSER")
    # write leveling (MR1 A7): DQ drives the CK level DQS sampled, outputs on
    ser = mux2(ser, "WLQ", "WLVL")
    oe = or2("OE", "WLVL")
    puh = lsup(nand2(ser, oe), "VPERI", "VDDQ", "PUH", tag="ls:clock")
    pdh = lsup(nor2(ser, inv(oe)), "VPERI", "VDDQ", "PDH", tag="ls:clock")
    hq = ["VDDQ", "VSSQ"]
    for k in range(5):
        # MR1 ODS: RZQ/7 drops the largest leg
        pk, nk = (f"PCODE<{k}>", f"NCODE<{k}>") if k < 4 else (and2("PCODE<4>", inv("ODS0")), and2("NCODE<4>", inv("ODS0")))
        pc = lsup(pk, "VPERI", "VDDQ")
        nc = lsup(nk, "VPERI", "VDDQ")
        gp = nand2(inv(puh, sup=hq), pc, sup=hq)
        gn = nor2(pdh, inv(nc, sup=hq), sup=hq)
        mos(f"MOP{k}", "DQ", gp, "VDDQ", "VDDQ", "pch_svt", "4u", "0.05u", 1 << k)
        mos(f"MON{k}", "DQ", gn, "VSSQ", "VSSQ", "nch_svt", "2u", "0.05u", 1 << k)
    # ODT legs: Rtt_Nom (MR1), during a write window Rtt_WR (MR2, dynamic ODT) when it is set
    rttw_on = or2("RTTW<0>", "RTTW<1>")
    dyn = and2("DODT", rttw_on)
    for i in range(3):
        nom = f"RTTN<{i}>"
        wrb = f"RTTW<{i}>" if i < 2 else g("TIEL", [])
        oh = lsup(and2("ODTEN", mux2(nom, wrb, dyn)), "VPERI", "VDDQ", f"ODTH{i}")
        mos(f"MTP{i}", "DQ", inv(oh, sup=hq), "VDDQ", "VDDQ", "pch_svt", "8u", "0.05u", 1 << i)
        mos(f"MTN{i}", "DQ", oh, "VSSQ", "VSSQ", "nch_svt", "4u", "0.05u", 1 << i)
    dcap(2, ["VDDQ", "VSSQ"])
    dcap(2)

    sub("DMSLICE", ["DM", "VREFDQ", RXB, "DQSI", "DQSIB", "WALIGN", "WALIGNB", "GIOWEN", "GIOWENB", "TDQSEN", "ODTEN",
                    "RSTB"]
        + bus("GDM", 8) + ["VDDQ", "VSSQ", "VPERI", "VSS"], note="data mask input")
    esd("DM")
    X("XRX", "RXAMP", ["DM", "VREFDQ", "DIN", "VPERI", "VSS", RXB])
    rs = ["DIN"]
    fs = ["DIN"]
    for i in range(4):
        rs.append(dff(rs[-1], "DQSI", f"R{i}", "RSTB", tag="clock:DQS"))
        fs.append(dff(fs[-1], "DQSIB", f"F{i}", "RSTB", tag="clock:DQS"))
    burst = [rs[4], fs[4], rs[3], fs[3], rs[2], fs[2], rs[1], fs[1]]
    for j in range(8):
        w = lat(burst[j], "WALIGN", "WALIGNB", f"W{j}", "RSTB", tag="pulse:CK")
        tinv(and2(w, inv("TDQSEN")), f"GDM<{j}>", "GIOWEN", "GIOWENB")
    th = lsup(and2("ODTEN", "TDQSEN"), "VPERI", "VDDQ", "TDQSH")
    mos("MTP", "DM", inv(th, sup=["VDDQ", "VSSQ"]), "VDDQ", "VDDQ", "pch_svt", "8u", "0.05u", 4)
    mos("MTN", "DM", th, "VSSQ", "VSSQ", "nch_svt", "4u", "0.05u", 4)


def dqblk():
    lanes = list(range(NLANE))
    dqs = dqs_pins()
    sub("DQBLK", bus("DQ", IO) + dqs + ["VREFDQ", RXB, "ICLK", "DLLCLK_R", "DLLCLK_F", "OE", "DQSOE", "ODTEN", "DODT", "WALIGN",
                                         "DQSEN", "PINP", "WLVL", "MPREN", "BC4", "RBT", "TDQSEN"] + bus("RTTN", 3)
        + bus("RTTW", 2) + bus("ODS", 2) + bus("CAB", 3) + ["RSTB"] + bus("PCODE", 5) + bus("NCODE", 5)
        + bus("GIO", G) + bus("GDM", 8 * NLANE) + ["VDDQ", "VSSQ", "VPERI", "VSS"], note="DQ / DQS / DM data path")
    hq = ["VDDQ", "VSSQ"]
    oeb = inv("OE", "OEB")
    wal = buf("WALIGN", "WAL", strong=True)
    walb = inv(wal, "WALB")
    gw = buf(dly(wal, 4), "GIOWEN", strong=True)
    gwb = inv(gw, "GIOWENB")
    gwh = and2(gw, inv("BC4"), "GIOWENH")
    gwhb = inv(gwh, "GIOWENHB")
    # read pipe pointers (pulse domain) and serializer counter (DLL clock domain)
    P, W = a.pipe, a.wfifo
    if P == 2:
        ptr = tff("PINP", "RSTB", "PTR", tag="pulse:CK")
        pins = [and2("PINP", inv(ptr), "PIN0"), and2("PINP", ptr, "PIN1")]
    else:
        # in-pointer: Johnson counter of P / 2 flops on the read pulse (period P), decoded to one-hot;
        # the pipe latches are enabled by the decoded pointer itself
        pins = johnson("PINP", P, "JP", "PIN", "pulse:CK")
    pinbs = [inv(x, f"{x}B") for x in pins]
    sck = icg("DLLCLK_R", "OE", "SCK", tag="clock:CK")
    bs0 = tff(sck, "OE", "BS0", tag="clock:CK")
    bs1 = tff(inv(bs0), "OE", "BS1", tag="clock:CK")
    # out-pointer: binary counter, one step per burst
    pout = [tff(inv(bs1), "RSTB", "POUT0", tag="clock:CK")]
    for i in range(1, LOG2[P]):
        pout.append(tff(inv(pout[-1]), "RSTB", f"POUT{i}", tag="clock:CK"))
    # write FIFO read side (CK domain): binary counter on the write align pulse
    wsel = []
    for i in range(LOG2[W]):
        wsel.append(tff(wal if i == 0 else inv(wsel[-1]), "RSTB", f"WSEL{i}", tag="pulse:CK"))
    # burst order from the start column CA<2:0> (MR0 A3: 0 sequential, 1 interleave), taken into the
    # serializer clock domain. Beat i = 2 * (2 * BS1 + BS0) + (0 rise / 1 fall) reads column
    # 4 * (C2 ^ BS1) + low, low = C1C0 + (i mod 4) (sequential) or C1C0 ^ (i mod 4) (interleave)
    cq = [dff(f"CAB<{i}>", sck, f"CABQ{i}", "RSTB", tag="clock:CK") for i in range(3)]
    hi = xor2(cq[2], bs1, "BSN")
    l1 = xor2(cq[1], bs0)
    rsel = [buf(cq[0], "RSEL0"), buf(l1, "RSEL1"), buf(hi, "RSEL2")]
    fsel = [inv(cq[0], "FSEL0"), mux2(xor2(l1, cq[0]), l1, "RBT", "FSEL1"), buf(hi, "FSEL2")]
    for l in lanes:
        t, c, dm = f"{LANE[l]}DQS_T", f"{LANE[l]}DQS_C", f"{LANE[l]}DM"
        esd(t)
        esd(c)
        rx = n_("dqsrx")
        X(i_("XRX"), "RXAMP", [t, c, rx, "VPERI", "VSS", RXB])
        rxb = inv(rx)
        en = lat("DQSEN", rxb, rx, f"DQSENL{l}", "RSTB", tag="clock:DQS")  # preamble gating, open while DQS low
        # write leveling: DQS rising edge samples CK; the result goes out on this lane's DQ
        wlq = dff("ICLK", rx, f"WLQ{l}", "RSTB", tag="clock:DQS")
        dg = and2(rx, or2(en, "WLVL"))
        dqsi = buf(buf(dg, strong=True), f"DQSI{l}", strong=True)
        dqsib = buf(inv(dg), f"DQSIB{l}", strong=True)
        wps = []
        if W:
            # write FIFO in-pointer: one step per BL8 burst (DQS / 4), a ring of W flops loaded with a
            # single 1 by reset (stage 0 is set while RSTB is low, the others are cleared)
            wck = tff(inv(tff(dqsi, "RSTB", f"WD{l}", tag="clock:DQS")), "RSTB", f"WCK{l}", tag="clock:DQS")
            if a.wptr == "johnson":
                wps = johnson(wck, W, f"WJ{l}_", f"WP{l}_", "clock:DQS")
            else:
                wps = [f"WP{l}_{k}" for k in range(W)]
                dff(or2(wps[W - 1], inv("RSTB")), wck, wps[0], tag="clock:DQS")
                for k in range(1, W):
                    dff(wps[k - 1], wck, wps[k], "RSTB", tag="clock:DQS")
        wpbs = [inv(x) for x in wps]
        if l == 0 and a.wl_chain:
            # write-leveling monitor: CK or DQS (static select) through a delay made of cells; its flop
            # sees a clock of two roots, passed from cell to cell
            wlck = g("DLYCH", [mux2("ICLK", dqsi, "WLVL")])
            dff(rx, wlck, "WLMON", "RSTB", tag="clock:CK")
        # DQS output: toggles with the DLL clock in the data window, driven low (DQS_C high) in the
        # preamble / postamble, off otherwise
        dqsoeb = inv("DQSOE")
        for pin, dv in ((t, and2("DLLCLK_R", "OE")), (c, nand2("DLLCLK_R", "OE"))):
            puh = lsup(nand2(dv, "DQSOE"), "VPERI", "VDDQ", tag="ls:clock")
            pdh = lsup(nor2(dv, dqsoeb), "VPERI", "VDDQ", tag="ls:clock")
            mos(i_("MQP"), pin, puh, "VDDQ", "VDDQ", "pch_svt", "40u", "0.05u")
            mos(i_("MQN"), pin, pdh, "VSSQ", "VSSQ", "nch_svt", "20u", "0.05u")
        for b in range(LW):
            k = 8 * l + b
            X(f"XDQ{k}", "DQSLICE", [f"DQ<{k}>", "VREFDQ", RXB, dqsi, dqsib, wal, walb] + pins + pinbs + pout + wps + wpbs + wsel + [
                                     *rsel, *fsel, "DLLCLK_R", "DLLCLK_F", "OE", oeb, "ODTEN", "DODT", gw, gwb, gwh, gwhb,
                                     "WLVL", wlq, "MPREN", "ODS<0>"] + bus("RTTN", 3) + bus("RTTW", 2) + ["RSTB"]
              + bus("PCODE", 5) + bus("NCODE", 5) + [f"GIO<{8 * k + j}>" for j in range(7, -1, -1)]
              + ["VDDQ", "VSSQ", "VPERI", "VSS"])
        X(f"XDM{l}", "DMSLICE", [dm, "VREFDQ", RXB, dqsi, dqsib, wal, walb, gw, gwb, "TDQSEN", "ODTEN", "RSTB"]
          + [f"GDM<{8 * l + j}>" for j in range(7, -1, -1)] + ["VDDQ", "VSSQ", "VPERI", "VSS"])
    if IO == 8:  # TDQS_N: termination only (MR1 A11)
        esd("TDQS_N")
        th = lsup(and2("ODTEN", "TDQSEN"), "VPERI", "VDDQ", "TDQSNH")
        mos("MTDP", "TDQS_N", inv(th, sup=hq), "VDDQ", "VDDQ", "pch_svt", "8u", "0.05u", 4)
        mos("MTDN", "TDQS_N", th, "VSSQ", "VSSQ", "nch_svt", "4u", "0.05u", 4)
    for i in range(G):  # GIO bus keepers
        k = inv(f"GIO<{i}>", f"K{i}")
        inv(k, f"GIO<{i}>", {"wp": "0.1u", "wn": "0.1u", "l": "0.4u"})
        latch(f"K{i}", "keeper", "GIO bus keeper")
    dcap(8)


def peri():
    nred = a.red_rows
    fa = sum((bus(f"FA{b}_{k}_", RB + 1) for b in range(8) for k in range(nred)), [])
    lanes = list(range(NLANE))
    dqs = dqs_pins()
    pins = (["CK_T", "CK_C", "CKE", "CS_N", "RAS_N", "CAS_N", "WE_N", "ODT", "RESET_N", "ZQ"] + bus("A", NA) + bus("BA", 3)
            + bus("DQ", IO) + dqs)
    sub("PERI", pins + ["VREFCA", "VREFDQ", "PWRUP"] + BANK_IN + bus("BSEL", 8) + bus("APP", 8) + bus("RA", RB) + bus("CA", CB - 3, 3)
        + fa + bus("TRIM", 3) + bus("GIO", GC) + bus("GDM", GDMC) + (["VBN"] if RXB == "VBN" else [])
        + ["VDD", "VDDQ", "VSSQ", "VPERI", "VSS"], note="peripheral circuits")
    if RXB == "RXEN":
        buf(buf("PWRUP"), "RXEN", strong=True)
    X("XCLK", "CLKGEN", ["CK_T", "CK_C", "CKE", "RESET_N", "CLKIN", "ICLK", "CKERX", "CKEQ", "RSTB", "VREFCA", RXB,
                         "VDD", "VDDQ", "VSSQ", "VPERI", "VSS"])
    # ICLK distribution: buffer cells, one branch per block
    t = "ICLK"
    for i in range(4):
        t = buf(t, f"ICLKT{i}", strong=True)
    br = {b: buf(buf(t, strong=True), f"ICLK_{b}", strong=True) for b in ("C", "A", "Z", "D")}
    # bonding option (metal option cells)
    switch("XMO0", "OPTX8", "VPERI", "MOPT", "0.01" if IO == 8 else "10T")
    switch("XMO1", "OPTX8", "VSS", "MOPT", "10T" if IO == 8 else "0.01")
    X("XDLL", "DLL", ["CLKIN", "DLLEN", "DLLRST", "RSTB", "DLLCLK_R", "DLLCLK_F", "LOCK", "VPERI", "VDDQ", "VSS"])
    X("XCMD", "CMD", ["CS_N", "RAS_N", "CAS_N", "WE_N", "ODT", "VREFCA", RXB, br["C"], "CKERX", "CKEQ", "RSTB",
                       "DLLCLK_R"] + bus("AQ", NA) + bus("BADEC", 8) + ["OPTX8"] + CMD_OUT + bus("RCNT", RB)
      + ["VDDQ", "VSSQ", "VPERI", "VSS"])
    X("XTM", "TMRS", ["MRSP", "BADEC<4>", "RSTB"] + bus("AQ", NA) + bus("TM", NTM) + ["VPERI", "VSS"])
    X("XADR", "ADDR", bus("A", NA) + bus("BA", 3) + ["VREFCA", RXB, br["A"], "RSTB", "RDP", "WRP", "REFM"] + bus("RCNT", RB)
      + bus("PASRM", 8) + bus("AQ", NA) + bus("BADEC", 8) + bus("BSEL", 8) + bus("RA", RB) + bus("CA", CB - 3, 3) + bus("CAB", 3)
      + (["CA11L"] if IO == 4 else []) + ["VDDQ", "VSSQ", "VPERI", "VSS"])
    X("XZQ", "ZQCAL", ["ZQ", br["Z"], "ZQCP", "ZQL", "RSTB"] + bus("PCODE", 5) + bus("NCODE", 5) + ["VDDQ", "VSSQ", "VPERI", "VSS"])
    X("XFUS", "FUSEBOX", ["PWRUP"] + fa + bus("TRIM", 3) + ["VPERI", "VSS"])
    gq, gm = ("GIOX", "GDMX") if IO == 4 else ("GIO", "GDM")
    if IO == 4:  # column select switches: DQ-side GIO to one half of the core GIO; the other half's writes masked
        h1 = buf("CA11L", "CAH1", strong=True)
        h0 = inv(h1, "CAH0")
        for j in range(G):
            tg(f"GIOX<{j}>", f"GIO<{j}>", h0, h1)
            tg(f"GIOX<{j}>", f"GIO<{j + G}>", h1, h0)
        for k in range(8):
            or2(f"GDMX<{k}>", h1, f"GDM<{k}>")
            or2(f"GDMX<{k}>", h0, f"GDM<{k + 8}>")
    X("XDQ", "DQBLK", bus("DQ", IO) + dqs + ["VREFDQ", RXB, br["D"], "DLLCLK_R", "DLLCLK_F", "OE", "DQSOE", "ODTEN", "DODT",
                                              "WALIGN", "DQSEN", "PINP", "WLVL", "MPREN", "BC4", "RBT", "TDQSEN"]
      + bus("RTTN", 3) + bus("RTTW", 2) + bus("ODS", 2) + bus("CAB", 3) + ["RSTB"] + bus("PCODE", 5) + bus("NCODE", 5)
      + bus(gq, G) + bus(gm, 8 * NLANE) + ["VDDQ", "VSSQ", "VPERI", "VSS"])
    for p in ("VREFCA", "VREFDQ"):
        esd(p)
    dcap(16)


def pwrgen():
    global SUP
    SUP = ["VDD", "VSS"]
    sub("PWRGEN", ["VDD", "VSS", "VDDQ", "VSSQ"] + bus("TRIM", 3)
        + ["VPERI", "VCORE", "VPP", "VBB", "VBLP", "VCP", "VREFI", "VBGR", "VBN", "VBP", "PWRUP"],
        note="internal supplies: bias, bandgap, reference, regulators, pumps, power-on reset")
    # bias
    xres("XRB", "VDD", "VBN", "1u", "100u")
    mos("MBN", "VBN", "VBN", "VSS", "VSS", "nch_svt", "2u", "1u")
    mos("MBP", "VBP", "VBP", "VDD", "VDD", "pch_svt", "2u", "1u")
    mos("MBM", "VBP", "VBN", "VSS", "VSS", "nch_svt", "2u", "1u")
    # bandgap
    bjt("Q1", "VSS", "VSS", "QE1")
    bjt("Q2", "VSS", "VSS", "QE2", 8)
    bjt("Q3", "VSS", "VSS", "QE3")
    mos("MG0", "BA", "OPO", "VDD", "VDD", "pch_svt", "4u", "1u")
    mos("MG1", "BB", "OPO", "VDD", "VDD", "pch_svt", "4u", "1u")
    mos("MG2", "VBGR", "OPO", "VDD", "VDD", "pch_svt", "4u", "1u")
    res("R0", "BA", "QE1", "10k")
    res("R1", "BB", "RX", "10k")
    res("R2", "RX", "QE2", "1.2k")
    res("R3", "VBGR", "QE3", "11k")
    X("XOA", "OPAMP", ["BA", "BB", "OPO", "VDD", "VSS", "VBN"])
    # reference with fuse trim: follower + ladder, TG tap select
    X("XOR", "OPAMP", ["VBGR", "T4", "RG", "VDD", "VSS", "VBN"])
    mos("MRT", "VRTOP", "RG", "VDD", "VDD", "pch_svt", "10u", "0.5u")
    prev = "VRTOP"
    taps = []
    for k in range(7, -1, -1):
        nxt = f"T{k}" if k else "VSS"
        xres(f"XRL{k}", prev, nxt, "1u", "20u")
        if k:
            taps.append(nxt)
        prev = nxt
    tb = [inv(f"TRIM<{i}>") for i in range(3)]
    for c in range(8):
        lits = [f"TRIM<{i}>" if (c >> i) & 1 else tb[i] for i in range(3)]
        s = inv(nand3(*lits))
        tg(taps[c % len(taps)] if c < len(taps) else "VRTOP", "VREFI", s, inv(s))
    # regulators: VCORE (array), VPERI (peripheral logic)
    for r_, fbn in (("VCORE", "FBC"), ("VPERI", "FBP")):
        pg = f"PG{r_[1:]}"
        X(f"XO{r_[1:]}", "OPAMP", ["VREFI", fbn, pg, "VDD", "VSS", "VBN"])
        mos(f"MP{r_[1:]}", r_, pg, "VDD", "VDD", "pch_svt", "200u", "0.2u", 20)
        xres(f"XF{r_[1:]}A", r_, fbn, "1u", "50u")
        xres(f"XF{r_[1:]}B", fbn, "VSS", "1u", "50u")
        capl(f"CC{r_[1:]}", pg, r_, "2p")
    # half-VCORE generators: bit line precharge, cell plate
    for r_ in ("VBLP", "VCP"):
        hm = f"H{r_[1:]}"
        xres(f"X{r_[1:]}A", "VCORE", hm, "1u", "80u")
        xres(f"X{r_[1:]}B", hm, "VSS", "1u", "80u")
        mos(f"MN{r_[1:]}", "VCORE", hm, r_, "VSS", "nch_na", "20u", "0.5u")
        mos(f"MP{r_[1:]}", "VSS", hm, r_, "VCORE", "pch_svt", "20u", "0.5u")
    # VPP pump: level detector, enabled ring oscillator, two-phase pump
    def pump(name, rail, pos):
        div = f"{name}DIV"
        xres(f"X{name}D0", rail, div, "1u", "60u")
        xres(f"X{name}D1", div, "VSS" if pos else "VDD", "1u", "60u")
        X(f"X{name}CMP", "OPAMP", ["VREFI", div, f"{name}CO", "VDD", "VSS", "VBN"] if pos else [div, "VREFI", f"{name}CO", "VDD", "VSS", "VBN"])
        en = inv(inv(f"{name}CO"), f"{name}EN")
        r = f"{name}R4"
        prev = nand2(en, r)
        for i in range(4):
            prev = inv(prev, r if i == 3 else None, {"l": "0.3u"})
        p1 = buf(r, f"{name}P1", strong=True)
        p2 = inv(r, f"{name}P2", {"wp": "4u", "wn": "2u"})
        for k, ph in ((0, p1), (1, p2)):
            nd = f"{name}N{k}"
            xcap(f"X{name}C{k}", ph, nd, "40u", "40u")
            if pos:
                mos(f"M{name}A{k}", "VDD", "VDD", nd, "VSS", "nch_na", "10u", "0.3u")
                mos(f"M{name}T{k}", nd, nd, rail, "VSS", "nch_na", "10u", "0.3u")
            else:
                mos(f"M{name}A{k}", nd, nd, "VSS", rail, "nch_svt", "10u", "0.3u")
                mos(f"M{name}T{k}", rail, rail, nd, rail, "nch_svt", "10u", "0.3u")
    pump("PP", "VPP", True)
    pump("BB", "VBB", False)
    for i in range(4):
        mos(f"MCP{i}", "VSS", "VPP", "VSS", "VSS", "nch_hvt", "50u", "2u")
        mos(f"MCC{i}", "VSS", "VCORE", "VSS", "VSS", "nch_svt", "50u", "2u")
    # power-on reset
    xres("XPR0", "VDD", "PD1", "1u", "100u")
    xres("XPR1", "PD1", "VSS", "1u", "100u")
    mos("MPO0", "PO", "PD1", "VSS", "VSS", "nch_svt", "1u", "0.5u")
    mos("MPO1", "PO", "VSS", "VDD", "VDD", "pch_svt", "0.2u", "2u")
    buf(dly(inv("PO"), 8), "PWRUP")
    X("XCL0", "PCLAMP", ["VDD", "VSS"])
    X("XCL1", "PCLAMP", ["VDDQ", "VSSQ"])
    SUP = ["VPERI", "VSS"]


def chip():
    nred = a.red_rows
    fa = sum((bus(f"FA{b}_{k}_", RB + 1) for b in range(8) for k in range(nred)), [])
    lanes = list(range(NLANE))
    dqs = dqs_pins()
    pins = (["CK_T", "CK_C", "CKE", "CS_N", "RAS_N", "CAS_N", "WE_N", "ODT", "RESET_N", "ZQ"] + bus("A", NA) + bus("BA", 3)
            + bus("DQ", IO) + dqs)
    sub("CHIP", pins + ["VREFCA", "VREFDQ", "VDD", "VSS", "VDDQ", "VSSQ"], note=f"DDR3-like {a.density:g} Mb x{IO}")
    X("XPWR", "PWRGEN", ["VDD", "VSS", "VDDQ", "VSSQ"] + bus("TRIM", 3)
      + ["VPERI", "VCORE", "VPP", "VBB", "VBLP", "VCP", "VREFI", "VBGR", "VBN", "VBP", "PWRUP"])
    X("XPERI", "PERI", pins + ["VREFCA", "VREFDQ", "PWRUP"] + BANK_IN + bus("BSEL", 8) + bus("APP", 8) + bus("RA", RB) + bus("CA", CB - 3, 3)
      + fa + bus("TRIM", 3) + bus("GIO", GC) + bus("GDM", GDMC) + (["VBN"] if RXB == "VBN" else [])
      + ["VDD", "VDDQ", "VSSQ", "VPERI", "VSS"])
    X("XCORE", "CORE", BANK_IN + bus("RA", RB) + bus("CA", CB - 3, 3) + bus("BSEL", 8) + bus("APP", 8) + fa + bus("GIO", GC)
      + bus("GDM", GDMC) + ["VPERI", "VCORE", "VPP", "VSS"])


# ------------------------------------------------------------------ build
stdcells()
array_cells()
rowdec()
bankctl()
ioblk()
bank()
core()
clkgen()
dll()
cmd()
addr()
zqcal()
tmrs()
fusebox()
dqslice()
dqblk()
peri()
pwrgen()
chip()



# ------------------------------------------------------------------ custom (transistor-level) blocks
def dissolve(mname):
    """Write master `mname` at transistor level: every instance in it is replaced by its devices
    (recursively), nets inside named `<instance>_<net>`, parameters evaluated, truth latches moved up."""
    m = LIB[mname]
    items, latches, ndev = [], list(m.latches), 0

    def inline(child, iname, nets, params, tag, env_up):
        nonlocal ndev
        cm = LIB[child]
        pmap = dict(zip(cm.ports, nets))
        env = dict(cm.params)
        env.update({k: env_up.get(v, v) for k, v in (params or {}).items()})

        def nm(x):
            if x in pmap:
                return pmap[x]
            if x in RAILS or x in ("VBB", "VCP", "VBLP"):
                return x
            return f"{iname}_{x}"

        for net, t, note in cm.latches:
            latches.append((nm(net), t or tag, note))
        for it in cm.items:
            k = it[0]
            if k == "M":
                _, d_, d, gt, s_, b, model, w, l, mult = it
                items.append(("M", f"{d_}_{iname}", nm(d), nm(gt), nm(s_), nm(b), model, env.get(w, w), env.get(l, l), mult))
                ndev += 1
            elif k in ("R", "C"):
                items.append((k, f"{it[1]}_{iname}", nm(it[2]), nm(it[3]), it[4]))
                ndev += 1
            elif k in ("XR", "XC"):
                items.append((k, f"{it[1]}_{iname}", nm(it[2]), nm(it[3])) + tuple(it[4:]))
                ndev += 1
            elif k in ("Q", "D"):
                items.append((k, f"{it[1]}_{iname}") + tuple(nm(x) if j < (3 if k == "Q" else 2) else x
                                                               for j, x in enumerate(it[2:])))
            elif k == "XS":
                items.append(("XS", f"{it[1]}_{iname}", nm(it[2]), nm(it[3]), it[4], it[5]))
            elif k == "X":
                _, ci, cmaster, cnets, cparams, ctag, _note = it
                inline(cmaster, f"{iname}_{ci}", [nm(x) for x in cnets], cparams, ctag or tag, env)

    for it in m.items:
        if it[0] == "X":
            _, iname, master, nets, params, tag, _note = it
            inline(master, iname, nets, params, tag, dict(m.params))
        else:
            items.append(it)
            ndev += it[0] in ("M", "R", "C", "XR", "XC")
    m.items, m.latches, m.ndev = items, latches, ndev
    m.note = (m.note or "") + " (transistor level)"


for _m in filter(None, a.custom.split(",")):
    dissolve(_m)

# ------------------------------------------------------------------ sizes
size = {}


def flat(m):
    if m in size:
        return size[m]
    mm = LIB[m]
    n = mm.ndev
    for it in mm.items:
        if it[0] == "X":
            n += flat(it[2])
    size[m] = n
    return n


flat("CHIP")

# ------------------------------------------------------------------ write CDL
GLOBALS = ["VBB", "VCP", "VBLP"]


def compress(nets):
    out = []
    i = 0
    while i < len(nets):
        m = BRE.fullmatch(nets[i])
        if m:
            b, k = m.group(1), int(m.group(2))
            j = i + 1
            while j < len(nets):
                m2 = BRE.fullmatch(nets[j])
                if not m2 or m2.group(1) != b or int(m2.group(2)) != k - (j - i):
                    break
                j += 1
            if j - i >= 2:
                out.append(f"{b}<{k}:{k - (j - i - 1)}>")
                i = j
                continue
        out.append(nets[i])
        i += 1
    return out


stat = {"lines": 0, "x": 0, "m": 0}


def emit(f, toks, cont_at=100):
    # a `$` comment runs to the end of its physical line: keep it with its text
    toks = list(toks)
    if "$" in toks:
        i = toks.index("$")
        toks[i:] = [" ".join(toks[i:])]
    line = ""
    first = True
    for t in toks:
        if line and len(line) + len(t) + 1 > cont_at:
            f.write(line + "\n")
            stat["lines"] += 1
            line = "+ " + t
            first = False
            continue
        line = t if not line else line + " " + t
    f.write(line + "\n")
    stat["lines"] += 1


def kv(k, v):
    return f"{k}={v}"


def write_master(f, m):
    f.write("\n")
    if m.note:
        f.write(f"* {m.note}\n")
    if len(m.ports) <= 40:
        f.write("*.PININFO " + " ".join(p + ":B" for p in m.ports) + "\n")
    kw = ".subckt" if fmt_rnd.random() < 0.1 else ".SUBCKT"
    head = [kw, m.name] + compress(m.ports)
    if m.params:
        if m.name in ("NAND3", "TINV"):
            head.append("PARAM:")
        head += [kv(k, v) for k, v in m.params.items()]
    emit(f, head)
    for it in m.items:
        k = it[0]
        r = fmt_rnd.random()
        if k == "*":
            f.write(f"* {it[1]}\n")
        elif k == "M":
            _, nm, d, gt, s, b, model, w, l, mult = it
            wk, lk = ("w", "l") if r < 0.3 else ("W", "L")
            tail = [kv(wk, w), kv(lk, l)] + ([f"M={mult}"] if mult > 1 else [])
            if r > 0.88:  # X-line MOS (4 nodes + model)
                emit(f, ["X" + nm, d, gt, s, b, model] + tail)
                stat["x"] += 1
            else:
                emit(f, [nm, d, gt, s, b, model] + tail + (["$[" + model + "]"] if r < 0.05 else []))
                stat["m"] += 1
        elif k == "R":
            emit(f, [it[1], it[2], it[3], it[4]])
        elif k == "C":
            emit(f, [it[1], it[2], it[3], it[4]])
        elif k in ("XR", "XC"):
            _, nm, x, y, model, w, l = it
            emit(f, [nm, x, y, model, kv("w", w), kv("l", l)])
            stat["x"] += 1
        elif k == "Q":
            _, nm, c, b, e, mult = it
            emit(f, [nm, c, b, e, "pnp10"] + ([f"M={mult}"] if mult > 1 else []))
        elif k == "D":
            _, nm, an, ca, model = it
            emit(f, [nm, an, ca, model, "area=1p"])
        elif k == "XS":
            _, nm, x, y, master, rv = it
            emit(f, [nm, x, y, master, f"R={rv}"])
            stat["x"] += 1
        elif k == "X":
            _, nm, master, nets, params, tag, note = it
            toks = [nm] + compress(nets)
            if r < 0.15:
                toks += ["/", master]
            else:
                toks.append(master)
            if params:
                toks += [kv(k2, v2) for k2, v2 in params.items()]
            if r > 0.97:
                toks += ["$", "inst"]
            emit(f, toks)
            stat["x"] += 1
    f.write(".ENDS\n" if fmt_rnd.random() < 0.8 else f".ENDS {m.name}\n")


with open(a.out + ".cdl", "w") as f:
    f.write(f"* gen_ddr3.py: synthetic DDR3-like DRAM, {a.density:g} Mb x{IO}, {ROWS} rows x {PAGE} bits per bank, 8 banks\n")
    f.write("* (public-spec based organization; not a real product netlist)\n")
    f.write(".PARAM vnom=1.5\n")
    f.write(".GLOBAL " + " ".join(GLOBALS) + "\n")
    for m in ORDER:
        write_master(f, m)

with open(a.out + ".rules", "w") as f:
    f.write("supply = V.*\nnmos = nch.*\npmos = pch.*\nres = rpoly.*\ncap = cmim.*\ncell EFUSE|MOPT = short\n")
    if RXB == "VBN":
        # the receivers' tail bias: on (without it the clock stops at the receiver and the tools ask)
        f.write("rail_high = VBN\n")

clocks = ["CK_T:CK_C"] + [f"{x}DQS_T:{x}DQS_C" for x in LANE]
ck_args = " ".join(f"--clock {c}" for c in clocks)
with open(a.out + ".run", "w") as f:
    p = a.out
    f.write(f"latchfind {p}.cdl --config {p}.rules --top CHIP {ck_args} --hier --latches {p}.latches.jsonl --timing\n")
    f.write(f"pulsefind {p}.cdl --config {p}.rules --top CHIP {ck_args} --hier > {p}.pulses.jsonl\n")
    ct = os.path.join(os.path.dirname(os.path.abspath(__file__)), "check_truth.py")
    f.write(f"python3 {ct} {p}.truth.json --latches {p}.latches.jsonl --pulses {p}.pulses.jsonl\n")

# ------------------------------------------------------------------ ground truth
has = {}


def has_latch(m):
    if m in has:
        return has[m]
    mm = LIB[m]
    v = bool(mm.latches) or any(has_latch(it[2]) for it in mm.items if it[0] == "X")
    has[m] = v
    return v


has_latch("CHIP")
cnt_memo = {}


def count(m, tag):
    key = (m, tag)
    if key in cnt_memo:
        return cnt_memo[key]
    mm = LIB[m]
    c = {}
    for net, t, _ in mm.latches:
        tt = t or tag or "UNTAGGED"
        c[tt] = c.get(tt, 0) + 1
    for it in mm.items:
        if it[0] == "X" and has_latch(it[2]):
            for k, v in count(it[2], it[5] or tag).items():
                c[k] = c.get(k, 0) + v
    cnt_memo[key] = c
    return c


totals = count("CHIP", None)
truth = {
    "generator": "gen_ddr3.py",
    "args": vars(a),
    "top": "CHIP",
    "clocks": clocks,
    "globals": GLOBALS,
    "tags": TAGS,
    "must": sorted(MUST),
    "must_not": sorted(MUST_NOT),
    "totals": totals,
    "masters": {},
}
for m in ORDER:
    if not has_latch(m.name):
        continue
    truth["masters"][m.name] = {
        "ports": m.ports,
        "latches": [[n, t, note] for n, t, note in m.latches],
        "insts": [[it[1], it[2], it[3], it[5]] for it in m.items if it[0] == "X" and has[it[2]]],
    }
with open(a.out + ".truth.json", "w") as f:
    json.dump(truth, f, separators=(",", ":"))

print(
    f"[gen_ddr3] {a.density:g} Mb x{IO}: {ROWS} rows x {PAGE} bits/bank, {NSUB} x {NM} mats of {a.mat_wl}x{a.mat_bl}, "
    f"RA {RB} bits, CA {CB} bits, A pins {NA}\n"
    f"[gen_ddr3] {len(ORDER)} subckts, {stat['lines']:,} lines ({stat['x']:,} X, {stat['m']:,} M), "
    f"flattened {size['CHIP']:,} devices (PERI {size['PERI']:,}, BANK {size['BANK']:,}, PWRGEN {size['PWRGEN']:,})\n"
    f"[gen_ddr3] truth latches: " + ", ".join(f"{k} {v:,}" for k, v in sorted(totals.items())),
    file=sys.stderr,
)
assert "UNTAGGED" not in totals, "untagged latch instances"
