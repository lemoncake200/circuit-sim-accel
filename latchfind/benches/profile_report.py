#!/usr/bin/env python3
"""Summary of a `--profile` file (latchfind / pulsefind --hier).

  profile_report.py run.profile.jsonl [--top N]
  profile_report.py old.profile.jsonl --compare new.profile.jsonl [--top N]

Prints where the time and memory went: the run totals, the levels with the
most own time and the largest RSS growth, the masters analyzed in the most
clock contexts, and size distributions (ports, own devices, closed children,
summary port pairs). Everything is counts; masters are numbered as in the
profile (no names).

--compare: two runs of the same netlist, rules and clocks with two versions
(for a regression report). Masters are matched by number (the same netlist
numbers them the same way). Prints the run totals side by side and the
masters whose summary reach pairs, contexts, own time or unconverged levels
changed most.
"""
import json
import sys
from collections import Counter

args = [a for a in sys.argv[1:] if not a.startswith("--")]
top = 15
if "--top" in sys.argv:
    top = int(sys.argv[sys.argv.index("--top") + 1])
    args.remove(sys.argv[sys.argv.index("--top") + 1])


def load(path):
    masters, levels, run = {}, [], None
    for line in open(path):
        r = json.loads(line)
        if r["k"] == "master":
            masters[r["id"]] = r
        elif r["k"] == "level":
            levels.append(r)
        else:
            run = r
    return masters, levels, run


def compare(old, new):
    (mo, lo, ro), (mn, ln, rn) = load(old), load(new)
    if len(mo) != len(mn):
        print(f"warning: {len(mo)} vs {len(mn)} masters: not the same netlist? numbers may not match")
    print("run totals (old -> new):")
    for k in ["levels", "max_devices", "max_nets", "opened", "unconverged", "peak_mb"]:
        if ro and rn and k in ro:
            print(f"  {k:<12} {ro[k]:>12} -> {rn[k]:>12}")
    if ro and rn:
        print("  step seconds: " + ", ".join(f"{s} {a:.1f}->{b:.1f}" for s, a, b in zip(steps, ro["phase_s"], rn["phase_s"])))

    def per(levels):
        d = {}
        for r in levels:
            e = d.setdefault(r["id"], {"own_s": 0.0, "levels": 0, "unconv": 0, "rounds": 0, "edges": 0})
            e["own_s"] += r["own_s"]
            e["levels"] += 1
            e["unconv"] += r["unconverged"]
            e["rounds"] = max(e["rounds"], r["rounds"])
            e["edges"] = max(e["edges"], r["edges"])
        return d

    po, pn = per(lo), per(ln)
    rows = []
    for i in sorted(set(mo) | set(mn)):
        a, b = mo.get(i, {}), mn.get(i, {})
        x, y = po.get(i, {}), pn.get(i, {})
        rows.append((i, a, b, x, y))

    def show(title, key):
        sel = [r for r in rows if key(r) != 0]
        sel.sort(key=lambda r: -abs(key(r)))
        print(f"\n{title} (top {top} of {len(sel)}):")
        for i, a, b, x, y in sel[:top]:
            print(f"  master {i:>5}: ports {b.get('ports', a.get('ports'))}, own devices {b.get('devices', a.get('devices'))}, "
                  f"subtree {b.get('subtree', a.get('subtree'))} | reach {a.get('reach', 0)} -> {b.get('reach', 0)}, "
                  f"contexts {x.get('levels', 0)} -> {y.get('levels', 0)}, own {x.get('own_s', 0):.1f} -> {y.get('own_s', 0):.1f} s, "
                  f"max rounds {x.get('rounds', 0)} -> {y.get('rounds', 0)}, unconverged {x.get('unconv', 0)} -> {y.get('unconv', 0)}")

    show("reach pairs changed", lambda r: r[2].get("reach", 0) - r[1].get("reach", 0))
    show("own time changed", lambda r: round(r[4].get("own_s", 0) - r[3].get("own_s", 0), 1))
    show("contexts changed", lambda r: r[4].get("levels", 0) - r[3].get("levels", 0))
    show("unconverged levels changed", lambda r: r[4].get("unconv", 0) - r[3].get("unconv", 0))


steps = ["flatten", "build", "analyze", "opens", "children", "finish", "hook"]
if "--compare" in sys.argv:
    if len(args) != 2:
        sys.exit("usage: profile_report.py old.profile.jsonl --compare new.profile.jsonl [--top N]")
    compare(args[0], args[1])
    sys.exit(0)
masters, levels, run = load(args[0])

if run:
    print(f"run: {run['masters']} masters, {run['levels']} levels analyzed, largest level {run['max_devices']} devices / "
          f"{run['max_nets']} nets, {run['opened']} expanded, {run['unconverged']} unconverged, peak RSS {run['peak_mb']} MB")
    print("  step seconds: " + ", ".join(f"{s} {t:.1f}" for s, t in zip(steps, run["phase_s"])))


def lv(r):
    m = masters.get(r["id"], {})
    return (f"master {r['id']:>5} depth {r['depth']:>2}: {r['devices']:>8} dev {r['nets']:>8} nets {r['closed']:>6} closed "
            f"{r['opened']:>5} opened, ports {m.get('ports', '-')}, ctx {r['ctx_clk']} clk/{r['ctx_reach']} reach, "
            f"{r['flattens']} flattens {r['rounds']} rounds{' UNCONVERGED' if r['unconverged'] else ''}, "
            f"edges {r['edges']} groups {r['groups']}")


print(f"\nlevels by own time (top {top}):")
for r in sorted(levels, key=lambda r: -r["own_s"])[:top]:
    ph = ", ".join(f"{s} {t:.1f}" for s, t in zip(steps, r["phase_s"]) if t >= 0.05)
    print(f"  {r['own_s']:8.2f} s  {lv(r)}  [{ph}]")

print(f"\nRSS growth (largest steps between consecutive levels, top {top}):")
prev = None
growth = []
for r in levels:
    if prev is not None and r["peak_mb"] > prev:
        growth.append((r["peak_mb"] - prev, r))
    prev = r["peak_mb"]
for g, r in sorted(growth, key=lambda x: -x[0])[:top]:
    print(f"  +{g:6d} MB peak (now {r['peak_mb']} MB)  {lv(r)}")

ctx = Counter(r["id"] for r in levels)
print(f"\nmasters analyzed in the most contexts (top {top}):")
for i, n in ctx.most_common(top):
    m = masters.get(i, {})
    t = sum(r["own_s"] for r in levels if r["id"] == i)
    print(f"  master {i:>5}: {n:6d} contexts, {t:8.2f} s, ports {m.get('ports')}, own devices {m.get('devices')}, "
          f"subtree {m.get('subtree')}, reach pairs {m.get('reach')}")


def hist(name, vals):
    edges = [0, 1, 10, 100, 1000, 10_000, 100_000, 1_000_000, 10**12]
    c = Counter()
    for v in vals:
        for k in range(len(edges) - 1):
            if edges[k] <= v < edges[k + 1]:
                c[k] += 1
                break
    s = "  ".join(f"<{edges[k + 1]:,}: {c[k]}" for k in range(len(edges) - 1) if c[k])
    print(f"  {name:<14} {s}   (max {max(vals) if vals else 0:,})")


print("\nsize distributions over masters:")
ms = list(masters.values())
hist("ports", [m["ports"] for m in ms])
hist("own devices", [m["devices"] for m in ms])
hist("children", [sum(c for _, c in m["kids"]) for m in ms])
hist("child masters", [len(m["kids"]) for m in ms])
hist("subtree", [m["subtree"] for m in ms])
hist("reach pairs", [m["reach"] for m in ms])
hist("contexts", [m["contexts"] for m in ms])
print("size distributions over analyzed levels:")
hist("devices", [r["devices"] for r in levels])
hist("closed", [r["closed"] for r in levels])
hist("rounds", [r["rounds"] for r in levels])
hist("edges", [r["edges"] for r in levels])
