#!/usr/bin/env python3
"""Random hierarchy for --hier vs flat checks.

    gen_hier_fuzz.py SEED [DEPTH] > case.cdl

Leaf cells: pulsefind/tests/netlists (cells, pulses, latches). Levels H1..H<DEPTH>
of 2-4 cells each, 2-6 instances per cell of a cell one or two levels down,
ports C0 C1 I0 I1 (inputs, wired at random to ports or nets made here) and
O0 O1 (inverters). TOP CK WCK A B: three instances of top-level cells.
Clocks: CK, WCK. Rules: supply = V.*, nmos = nch.*, pmos = pch.*.
The same SEED and DEPTH always give the same netlist.
"""
import os
import random
import re
import sys

seed = int(sys.argv[1])
depth = int(sys.argv[2]) if len(sys.argv) > 2 else 4
rnd = random.Random(seed)
base = os.path.join(os.path.dirname(os.path.abspath(__file__)), '..', '..', 'pulsefind', 'tests', 'netlists')
lib = {}
texts = []
for f in ['cells.cdl', 'pulses.cdl', 'latches.cdl']:
    t = open(os.path.join(base, f)).read()
    texts.append(t)
    for m in re.finditer(r'^\.SUBCKT (\S+) (.*)$', t, re.M):
        lib[m.group(1)] = m.group(2).split()
OUTS = {'Y', 'Q', 'P', 'OUT', 'QS'}
leaves = list(lib)
out = []
levels = [leaves]
for d in range(1, depth + 1):
    cells = []
    for c in range(rnd.randint(2, 4)):
        name = f'H{d}_{c}'
        ports = ['C0', 'C1', 'I0', 'I1', 'O0', 'O1']
        body = []
        pool = ['C0', 'C1', 'I0', 'I1']
        nets = 0
        for k in range(rnd.randint(2, 6)):
            lv = rnd.choice(levels[max(0, d - 2):d]) if rnd.random() < 0.8 else levels[d - 1]
            m = rnd.choice(lv)
            conn = []
            for p in lib[m]:
                if p in ('VDD', 'VSS'):
                    conn.append(p)
                elif p in OUTS or p.startswith('O'):
                    nets += 1
                    n = f'N{nets}'
                    conn.append(n)
                    pool.append(n)
                else:
                    conn.append(rnd.choice(pool))
            body.append(f'X{k} ' + ' '.join(conn) + f' {m}')
        body.append(f'XO0 {rnd.choice(pool)} O0 VDD VSS INV')
        body.append(f'XO1 {rnd.choice(pool)} O1 VDD VSS INV')
        lib[name] = ports + ['VDD', 'VSS']
        out.append(f'.SUBCKT {name} ' + ' '.join(lib[name]) + '\n' + '\n'.join(body) + '\n.ENDS')
        cells.append(name)
    levels.append(cells)
body = []
pool = ['CK', 'WCK', 'A', 'B']
for k in range(3):
    m = rnd.choice(levels[depth])
    conn = []
    for p in lib[m]:
        if p in ('VDD', 'VSS'):
            conn.append(p)
        elif p.startswith('O'):
            n = f'T{k}{p}'
            conn.append(n)
            pool.append(n)
        else:
            conn.append(rnd.choice(pool))
    body.append(f'X{k} ' + ' '.join(conn) + f' {m}')
out.append('.SUBCKT TOP CK WCK A B VDD VSS\n' + '\n'.join(body) + '\n.ENDS')
print('\n'.join(texts) + '\n' + '\n'.join(out))
