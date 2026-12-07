#!/usr/bin/env python3
"""Compare latchfind / pulsefind output with the ground truth of gen_ddr3.py.

  check_truth.py PREFIX.truth.json --latches out.jsonl [--pulses p.jsonl] [--json summary.json]

Flat net names are resolved like the tools do (the top-most name of each net,
`inst/inst/net` inside, `.GLOBAL` nets by their own name). A truth latch is
found when a reported latch has its storage net among its `storage` nets.

Prints, per truth tag (see gen_ddr3.py TAGS): how many latches exist, how many
latchfind reported, and the misses grouped by cell path (cell names along the
instance path, indices dropped). Tags that must be found / must not be reported
are marked. Reported latches that match no truth latch are listed the same way.
With --pulses: for `pulse:CK` latches, whether pulsefind gives them a
`pulse_generator` root among their ctrl roots.
"""
import argparse
import collections
import json
import re
import sys

ap = argparse.ArgumentParser()
ap.add_argument("truth")
ap.add_argument("--latches", required=True, help="latchfind --latches output (JSONL)")
ap.add_argument("--pulses", help="pulsefind --hier output (JSONL)")
ap.add_argument("--json", help="write a summary as JSON here")
ap.add_argument("--show", type=int, default=6, help="groups to list per tag")
ap.add_argument("--strict", action="store_true", help="exit 1 when a must-find latch is missed or a must-not latch is reported (by latchfind, or by pulsefind with --pulses)")
a = ap.parse_args()

T = json.load(open(a.truth))
masters = T["masters"]
glob = set(T["globals"])

truth = []  # (flat storage net, tag, cell path, note)


def walk(m, prefix, pmap, tag, path):
    mm = masters[m]

    def name(n):
        if n in pmap:
            return pmap[n]
        if n in glob:
            return n
        return prefix + n

    for net, t, note in mm["latches"]:
        truth.append((name(net), t or tag or "UNTAGGED", path + "/" + m if path else m, note))
    for iname, child, nets, itag in mm["insts"]:
        cm = masters[child]
        sub_map = {p: name(n) for p, n in zip(cm["ports"], nets)}
        walk(child, prefix + iname + "/", sub_map, itag or tag, path + "/" + m if path else m)


top = T["top"]
walk(top, "", {p: p for p in masters[top]["ports"]}, None, "")
by_net = {}
for i, (n, *_r) in enumerate(truth):
    by_net.setdefault(n, []).append(i)

lf = [json.loads(l) for l in open(a.latches) if l.strip()]
found = collections.defaultdict(list)  # truth idx -> latchfind idx
unmatched = []
for j, r in enumerate(lf):
    hit = False
    for s in r.get("storage", []):
        for i in by_net.get(s, ()):
            found[i].append(j)
            hit = True
    if not hit:
        unmatched.append(j)


def group(path):
    return re.sub(r"\d+", "#", path)


tags = sorted({t for _, t, _, _ in truth}, key=lambda t: (t not in T["must"], t in T["must_not"], t))
summary = {"truth": len(truth), "reported": len(lf), "tags": {}}
print(f"truth latches {len(truth):,}, latchfind latches {len(lf):,}, reported but not in truth {len(unmatched):,}")
print(f"{'tag':<11} {'expect':<11} {'truth':>8} {'reported':>9}  note")
for t in tags:
    idx = [i for i, x in enumerate(truth) if x[1] == t]
    rep = [i for i in idx if i in found]
    exp = "must" if t in T["must"] else "must not" if t in T["must_not"] else "optional"
    summary["tags"][t] = {"expect": exp, "truth": len(idx), "reported": len(rep)}
    print(f"{t:<11} {exp:<11} {len(idx):>8,} {len(rep):>9,}  {T['tags'].get(t, '')[:70]}")
print()
for t in tags:
    exp = summary["tags"][t]["expect"]
    if exp == "must":
        bad = [i for i, x in enumerate(truth) if x[1] == t and i not in found]
        what = "missed"
    elif exp == "must not":
        bad = [i for i, x in enumerate(truth) if x[1] == t and i in found]
        what = "reported (should not be)"
    else:
        continue
    if not bad:
        continue
    g = collections.Counter(group(truth[i][2]) for i in bad)
    ex = {}
    for i in bad:
        ex.setdefault(group(truth[i][2]), truth[i][0])
    print(f"{t}: {len(bad):,} {what}, by cell path:")
    for k, v in g.most_common(a.show):
        print(f"  {v:>7,}  {k}   e.g. {ex[k]}")
    summary["tags"][t]["groups"] = dict(g.most_common(50))
if unmatched:
    g = collections.Counter()
    ex = {}
    for j in unmatched:
        k = group("/".join(lf[j]["storage"][0].split("/")[:-1])) + " :" + lf[j].get("class", "")
        g[k] += 1
        ex.setdefault(k, lf[j]["storage"][0])
    print(f"reported, not in truth: {len(unmatched):,}, by instance path:")
    for k, v in g.most_common(a.show):
        print(f"  {v:>7,}  {k}   e.g. {ex[k]}")
    summary["unmatched_groups"] = dict(g.most_common(50))

if a.pulses:
    pr = [json.loads(l) for l in open(a.pulses) if l.strip()]
    kind = {r["name"]: r.get("kind") for r in pr if r.get("type") == "root"}
    pl = [r for r in pr if r.get("type") == "latch"]
    pnet = collections.defaultdict(list)
    for j, r in enumerate(pl):
        for s in r.get("storage", []):
            pnet[s].append(j)
    kinds = collections.Counter(kind.values())
    print(f"\npulsefind: {len(pl):,} latches, roots by kind: " + ", ".join(f"{k} {v}" for k, v in kinds.most_common()))
    for t in tags:
        idx = [i for i, x in enumerate(truth) if x[1] == t]
        if not idx:
            continue
        rep = [i for i in idx if truth[i][0] in pnet]
        pul = [i for i in rep if any(kind.get(c.get("root")) == "pulse_generator"
                                     for j in pnet[truth[i][0]] for c in pl[j].get("ctrl", []))]
        summary["tags"][t]["pulsefind_reported"] = len(rep)
        summary["tags"][t]["pulsefind_pulse_root"] = len(pul)
        print(f"  {t:<11} truth {len(idx):>8,}  reported {len(rep):>8,}  with a pulse_generator root {len(pul):>8,}")

if a.json:
    json.dump(summary, open(a.json, "w"), indent=1)
must_miss = sum(v["truth"] - v["reported"] for v in summary["tags"].values() if v["expect"] == "must")
must_not = sum(v["reported"] for v in summary["tags"].values() if v["expect"] == "must not")
print(f"\nmust-find missed: {must_miss:,}   must-not reported: {must_not:,}")
p_miss = p_not = 0
if a.pulses:
    p_miss = sum(v["truth"] - v["pulsefind_reported"] for v in summary["tags"].values() if v["expect"] == "must" and "pulsefind_reported" in v)
    p_not = sum(v["pulsefind_reported"] for v in summary["tags"].values() if v["expect"] == "must not" and "pulsefind_reported" in v)
    print(f"pulsefind must-find missed: {p_miss:,}   must-not reported: {p_not:,}")
if a.strict and (must_miss or must_not or p_miss or p_not):
    sys.exit(1)
