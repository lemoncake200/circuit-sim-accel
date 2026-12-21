#!/usr/bin/env python3
"""Before / after comparison of latchfind and pulsefind on synthetic chips.

    python3 tools/regress.py --base main            # build `main` in a git worktree,
                                                    # compare with this checkout's release build
    python3 tools/regress.py --base-bin A --new-bin B   # two directories that hold
                                                    # latchfind and pulsefind binaries
    options: --set quick|full  --only NAME  --work DIR (default /tmp/mls-regress)

Every change to the analysis is checked with this before it is taken in:
outputs must stay identical unless the change is meant to change them, and
time / peak RSS must not grow without a reason. For each netlist it runs
latchfind --hier --latches and pulsefind --hier, sorts the output lines and
compares them; differing lines go to WORK/<name>.<tool>.diff. Time and peak RSS
are measured per run (os.wait4).

Netlists (all synthetic, made by the generators in latchfind/benches/):
  quick: ddr3 small (as in CI), ddr3 64 Mb (rx-tail enable), stress, chip
  full:  quick + ddr3 64 Mb (rx-tail bias), ddr3 512 Mb, stress x2
Exit code 1 if any output differs or a run fails.
"""
import argparse
import os
import shutil
import subprocess
import sys
import time

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
BENCH = os.path.join(ROOT, 'latchfind', 'benches')
DDR3_CK = ['--top', 'CHIP', '--clock', 'CK_T:CK_C', '--clock', 'DQS_T:DQS_C']
PERI_CK = ['--top', 'PERI', '--clock', 'CK', '--clock', 'WCK']
CHIP_CK = ['--top', 'CHIP', '--clock', 'CK', '--clock', 'WCK']

# name -> (generator, its arguments, writes PREFIX.cdl + PREFIX.rules itself, run args)
CASES = {
    'ddr3_small': ('gen_ddr3.py', ['--rows', '64', '--mat-bl', '16', '--mat-wl', '64'], True, DDR3_CK),
    'ddr3_64_enable': ('gen_ddr3.py', ['--rx-tail', 'enable'], True, DDR3_CK),
    'stress': ('gen_stress.py', [], False, PERI_CK),
    'chip': ('gen_chip.py', [], False, CHIP_CK),
    'ddr3_64_bias': ('gen_ddr3.py', ['--rx-tail', 'bias'], True, DDR3_CK),
    'ddr3_512': ('gen_ddr3.py', ['--density', '512', '--rx-tail', 'enable'], True, DDR3_CK),
    'stress_x2': ('gen_stress.py', ['--scale', '2'], False, PERI_CK),
}
SETS = {
    'quick': ['ddr3_small', 'ddr3_64_enable', 'stress', 'chip'],
    'full': list(CASES),
}


def make(work, name):
    gen, args, writes_out, _ = CASES[name]
    prefix = os.path.join(work, name)
    if os.path.exists(prefix + '.cdl') and os.path.exists(prefix + '.rules'):
        return prefix
    cmd = [sys.executable, os.path.join(BENCH, gen)] + args
    if writes_out:
        subprocess.run(cmd + ['--out', prefix], check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    else:
        with open(prefix + '.cdl', 'w') as f:
            subprocess.run(cmd + ['--rules', prefix + '.rules'], check=True, stdout=f, stderr=subprocess.DEVNULL)
    return prefix


def run(cmd, out_path):
    """Run cmd with stdout to out_path; return (seconds, peak RSS MB, return code, stderr tail)."""
    t0 = time.time()
    with open(out_path, 'w') as out, open(out_path + '.err', 'w') as err:
        p = subprocess.Popen(cmd, stdout=out, stderr=err)
        _, status, ru = os.wait4(p.pid, 0)
    secs = time.time() - t0
    rc = os.waitstatus_to_exitcode(status) if hasattr(os, 'waitstatus_to_exitcode') else (status >> 8)
    with open(out_path + '.err') as f:
        tail = f.read()[-300:]
    return secs, ru.ru_maxrss / 1024.0, rc, tail


def sorted_lines(path):
    with open(path) as f:
        return sorted(l for l in f.read().splitlines() if l.strip())


def build_base(ref, work):
    wt = os.path.join(work, 'base-src')
    if os.path.exists(wt):
        subprocess.run(['git', '-C', ROOT, 'worktree', 'remove', '--force', wt], check=False)
        shutil.rmtree(wt, ignore_errors=True)
    subprocess.run(['git', '-C', ROOT, 'worktree', 'add', '--detach', wt, ref], check=True)
    # offline build: reuse this checkout's vendor/ setup (ci/vendor.sh)
    if os.path.isdir(os.path.join(ROOT, '.cargo')):
        shutil.copytree(os.path.join(ROOT, '.cargo'), os.path.join(wt, '.cargo'))
        if os.path.isdir(os.path.join(ROOT, 'vendor')):
            os.symlink(os.path.join(ROOT, 'vendor'), os.path.join(wt, 'vendor'))
    out = os.path.join(work, 'base-bin')
    os.makedirs(out, exist_ok=True)
    for c in ('latchfind', 'pulsefind'):
        subprocess.run(['cargo', 'build', '--release', '--locked', '-q'], cwd=os.path.join(wt, c), check=True)
        shutil.copy(os.path.join(wt, c, 'target', 'release', c), out)
    return out


def build_new(work):
    out = os.path.join(work, 'new-bin')
    os.makedirs(out, exist_ok=True)
    for c in ('latchfind', 'pulsefind'):
        subprocess.run(['cargo', 'build', '--release', '--locked', '-q'], cwd=os.path.join(ROOT, c), check=True)
        shutil.copy(os.path.join(ROOT, c, 'target', 'release', c), out)
    return out


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument('--base', help='git ref to compare against (built in WORK/base-src)')
    ap.add_argument('--base-bin', help='directory with the old latchfind / pulsefind')
    ap.add_argument('--new-bin', help='directory with the new ones (default: build this checkout)')
    ap.add_argument('--set', default='quick', choices=sorted(SETS))
    ap.add_argument('--only', action='append', help='run only this case (repeat)')
    ap.add_argument('--work', default='/tmp/mls-regress')
    a = ap.parse_args()
    if not a.base and not a.base_bin:
        ap.error('give --base REF or --base-bin DIR')
    os.makedirs(a.work, exist_ok=True)
    base = a.base_bin or build_base(a.base, a.work)
    new = a.new_bin or build_new(a.work)
    names = a.only or SETS[a.set]
    bad = 0
    print('%-16s %-9s %9s %9s %9s %9s  %s' % ('case', 'tool', 'old s', 'new s', 'old MB', 'new MB', 'output'))
    for name in names:
        prefix = make(a.work, name)
        common = [prefix + '.cdl', '--config', prefix + '.rules'] + CASES[name][3] + ['--hier']
        for tool, extra in (('latchfind', ['--latches', '-']), ('pulsefind', [])):
            res = {}
            for side, d in (('old', base), ('new', new)):
                out = '%s.%s.%s.out' % (prefix, tool, side)
                res[side] = run([os.path.join(d, tool)] + common + extra, out) + (out,)
            o, n = res['old'], res['new']
            if o[2] or n[2]:
                verdict = 'RUN FAILED (rc %d / %d): %s' % (o[2], n[2], (n[3] if n[2] else o[3]).strip()[-150:])
                bad += 1
            else:
                lo, ln = sorted_lines(o[4]), sorted_lines(n[4])
                if lo == ln:
                    verdict = 'same (%d lines)' % len(ln)
                else:
                    so, sn = set(lo), set(ln)
                    diff = '%s.%s.diff' % (prefix, tool)
                    with open(diff, 'w') as f:
                        f.writelines('- %s\n' % l for l in sorted(so - sn))
                        f.writelines('+ %s\n' % l for l in sorted(sn - so))
                    verdict = 'DIFFERENT: %d -> %d lines, -%d +%d (%s)' % (len(lo), len(ln), len(so - sn), len(sn - so), diff)
                    bad += 1
            print('%-16s %-9s %9.1f %9.1f %9.0f %9.0f  %s' % (name, tool, o[0], n[0], o[1], n[1], verdict))
            sys.stdout.flush()
    sys.exit(1 if bad else 0)


if __name__ == '__main__':
    main()
