#!/usr/bin/env python3
"""latchfind --hier vs flat on random hierarchies (gen_hier_fuzz.py).

    hier_fuzz.py --latchfind BIN [--seeds 1-300] [--depths 3,4,5] [--jobs 4]
                 [--known FILE] [--show N]

Per case: the storage nets of every latch the flat run reports (except
`opaque_ccc` candidates: a wide flat CCC that --hier splits at cell ports)
must be among those --hier reports. Prints one line per case; exits 1 when a
case outside --known misses nets or a run fails. Extra --hier nets are
listed, not counted as a failure (over-detection, not a miss).
--known (default hier_fuzz_known.txt here): cases still known to differ, one
SEED:DEPTH per line (`#` comments); see the file for what they are.
"""
import argparse
import json
import os
import subprocess
import sys
import tempfile
from concurrent.futures import ThreadPoolExecutor

HERE = os.path.dirname(os.path.abspath(__file__))
RULES = 'supply = V.*\nnmos = nch.*\npmos = pch.*\n'


def span(s):
    out = []
    for part in s.split(','):
        a, _, b = part.partition('-')
        out += list(range(int(a), int(b or a) + 1))
    return out


def latches(bin_, cdl, rules, hier):
    a = [bin_, cdl, '--top', 'TOP', '--config', rules, '--clock', 'CK', '--clock', 'WCK', '--latches', '-']
    if hier:
        a.append('--hier')
    r = subprocess.run(a, capture_output=True, text=True, timeout=600)
    if r.returncode:
        return None, r.stderr[-400:]
    return [json.loads(l) for l in r.stdout.splitlines() if l.startswith('{')], ''


def case(args, tmp, seed, depth):
    cdl = os.path.join(tmp, f'f_{seed}_{depth}.cdl')
    with open(cdl, 'w') as f:
        subprocess.run([sys.executable, os.path.join(HERE, 'gen_hier_fuzz.py'), str(seed), str(depth)], stdout=f, check=True)
    rules = os.path.join(tmp, 'rules.cfg')
    flat, e1 = latches(args.latchfind, cdl, rules, False)
    hier, e2 = latches(args.latchfind, cdl, rules, True)
    if flat is None or hier is None:
        return seed, depth, None, (e1 or e2).strip()
    fn = {n for j in flat if 'opaque_ccc' not in j['review'] for n in j['storage']}
    hn = {n for j in hier for n in j['storage']}
    every = {n for j in flat for n in j['storage']}
    miss = sorted(fn - hn)
    extra = sorted(hn - every)
    return seed, depth, (len(flat), len(hier), miss, extra), ''


def main():
    p = argparse.ArgumentParser()
    p.add_argument('--latchfind', required=True)
    p.add_argument('--seeds', default='1-300')
    p.add_argument('--depths', default='3,4,5')
    p.add_argument('--jobs', type=int, default=os.cpu_count() or 1)
    p.add_argument('--known', default=os.path.join(HERE, 'hier_fuzz_known.txt'), help='file of SEED:DEPTH cases with known misses')
    p.add_argument('--show', type=int, default=4, help='missed nets shown per case')
    args = p.parse_args()
    known = set()
    if args.known and os.path.exists(args.known):
        for line in open(args.known):
            for k in line.split('#')[0].split():
                known.add(tuple(int(x) for x in k.split(':')))
    cases = [(s, d) for s in span(args.seeds) for d in span(args.depths)]
    bad = 0
    with tempfile.TemporaryDirectory() as tmp:
        with open(os.path.join(tmp, 'rules.cfg'), 'w') as f:
            f.write(RULES)
        with ThreadPoolExecutor(args.jobs) as ex:
            res = list(ex.map(lambda c: case(args, tmp, *c), cases))
    clean = 0
    for seed, depth, r, err in res:
        tag = f'{seed}:{depth}'
        if r is None:
            print(f'{tag:>6} RUN FAILED: {err}')
            bad += 1
            continue
        nf, nh, miss, extra = r
        line = f'{tag:>6} flat {nf} hier {nh} missed nets {len(miss)} extra nets {len(extra)}'
        if miss:
            line += ('  (known)' if (seed, depth) in known else '  MISS') + ' ' + ' '.join(miss[: args.show])
            if (seed, depth) not in known:
                bad += 1
        else:
            clean += 1
            if (seed, depth) in known:
                line += '  (listed as known, now clean: drop it from --known)'
        print(line)
    print(f'{clean} of {len(res)} cases miss nothing; {bad} failing')
    sys.exit(1 if bad else 0)


if __name__ == '__main__':
    main()
