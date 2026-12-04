//! Latch list: the project's end product. For every clocked storage core,
//! the nets a partitioner needs to cut at:
//!
//! - `ctrl`    : clock-like nets controlling the core, with root and phase
//! - `data`    : where data enters. Channel entry first (the far side of a
//!               clock-gated pass device, e.g. a TG input), else the gate
//!               inputs the core is data-sensitive to (C2MOS input)
//! - `storage` : the loop nets themselves
//! - `out`     : nets driven from the storage nets outside the core's CCCs
//!
//! Output is JSON Lines (one latch per line), written without serde.

use crate::analysis::{Clk, CoreClass, Report, MULTI};
use crate::cdl::DevKind;
use crate::circuit::Circuit;
use std::collections::{BTreeSet, HashSet};

#[derive(Debug, Clone)]
pub struct CtrlNet {
    pub net: u32,
    pub root: Option<usize>,
    /// Some(false): net = root, Some(true): net = !root, None: unknown
    pub inverted: Option<bool>,
}

#[derive(Debug, Clone)]
pub struct LatchRecord {
    /// Index into `Report::loops`; usize::MAX for a dynamic latch (no loop).
    pub loop_id: usize,
    pub class: String,
    pub root: Option<usize>,
    pub transparent_when: Option<bool>,
    pub ctrl: Vec<CtrlNet>,
    pub data: Vec<u32>,
    pub storage: Vec<u32>,
    pub out: Vec<u32>,
    pub samples_clock: bool,
    pub divider: bool,
    /// Why this record deserves a look (empty = confident). Codes, shared with pulsefind:
    /// `dynamic_ctrl` (a ctrl net can float: precharged node /
    /// tri-state clock driver), `sampled_loop` (loop too wide to enumerate: verdict
    /// from samples), `dynamic_storage` (no feedback loop: charge storage),
    /// `undetermined_loop` (loop verdict not proven), `samples_clock`,
    /// `opaque_ccc` (found structurally in a CCC too wide to tabulate: a
    /// cross-coupled pair with a clocked device; low confidence),
    /// `keeper_half_latch` (clocked dynamic node with a keeper, e.g. a domino
    /// gate: not a latch, but its data must hold while the clock evaluates),
    /// `blackbox_clock` / `ac_coupled_clock` (controlled by a root made at a
    /// black box output with a clock on its input, or at a node a capacitor
    /// couples to a clock: roots `BBOX_<net>` / `ACPULSE_<net>`).
    pub review: Vec<String>,
}

/// All storage cores that have at least one clock-like control input.
/// `include_unclocked` also lists SR latches / bistables without clocks.
pub fn latches(ckt: &Circuit, rep: &Report, include_unclocked: bool) -> Vec<LatchRecord> {
    let mut out = vec![];
    let sup = &ckt.flat.is_supply;
    let devs = &ckt.flat.devices;
    // channel degree of each net (for "is this an internal stack node")
    let mut chan_deg = vec![0u32; sup.len()];
    for d in devs {
        match d.kind {
            DevKind::Mos => {
                chan_deg[d.pins[0] as usize] += 1;
                chan_deg[d.pins[2] as usize] += 1;
            }
            DevKind::Res => {
                chan_deg[d.pins[0] as usize] += 1;
                chan_deg[d.pins[1] as usize] += 1;
            }
            DevKind::Cap => {}
        }
    }
    let top: HashSet<u32> = ckt.flat.top_ports.iter().copied().collect();
    let stack_node = |n: u32| !ckt.gate_used[n as usize] && !top.contains(&n) && chan_deg[n as usize] <= 2;

    for (li, l) in rep.loops.iter().enumerate() {
        if !l.storage() {
            continue;
        }
        for core in &l.cores {
            let (class, root, tw) = match &core.class {
                CoreClass::TransparentLatch { root, transparent_when } => {
                    ("TransparentLatch".to_string(), (*root != MULTI).then_some(*root), Some(*transparent_when))
                }
                // a clocked dynamic node held by a keeper (domino gate): its data
                // must hold while the clock evaluates, a margin point like a
                // latch's; reported as a low-confidence `keeper_half_latch`
                CoreClass::Keeper { clocked: true } if l.parity == crate::analysis::Parity::Even && !l.divider && !l.counter => {
                    ("KeeperHalfLatch".to_string(), None, None)
                }
                CoreClass::Keeper { .. } => continue, // unclocked keeper, not a latch
                CoreClass::UnclockedBistable if !include_unclocked => continue,
                other => (format!("{other:?}"), None, None),
            };
            if core.clock_inputs.is_empty() && !include_unclocked {
                continue;
            }
            let set: HashSet<u32> = core.nets.iter().copied().collect();
            let cccs: BTreeSet<usize> = core.nets.iter().filter_map(|&n| ckt.ccc_of[n as usize]).collect();
            // a control input on a net of an opaque CCC (`Circuit::hint_analog`:
            // the bit / IO lines an IO sense amp reads) without a definite clock
            // root or phase is where data enters, not a control, as long as a
            // real control remains
            let opaque_in = |n: u32| {
                ckt.hint_analog.get(n as usize).copied().unwrap_or(false) && {
                    let c = rep.clocks[&n];
                    c.root == MULTI || c.phase.is_none()
                }
            };
            let moved: Vec<u32> = if core.clock_inputs.iter().any(|&n| !opaque_in(n)) {
                core.clock_inputs.iter().copied().filter(|&n| opaque_in(n)).collect()
            } else {
                vec![]
            };
            let ctrl_set: HashSet<u32> = core.clock_inputs.iter().copied().filter(|n| !moved.contains(n)).collect();
            let ctrl: Vec<CtrlNet> = core
                .clock_inputs
                .iter()
                .filter(|n| !moved.contains(n))
                .map(|&n| {
                    let c: Clk = rep.clocks[&n];
                    CtrlNet { net: n, root: (c.root != MULTI).then_some(c.root), inverted: c.phase }
                })
                .collect();
            // data via channel: far side of devices gated by a ctrl net
            let mut data: BTreeSet<u32> = moved.iter().copied().collect();
            for &c in &cccs {
                for &d in &ckt.cccs[c].devs {
                    let dv = &devs[d];
                    if dv.kind != DevKind::Mos || !ctrl_set.contains(&dv.pins[1]) {
                        continue;
                    }
                    for t in [dv.pins[0], dv.pins[2]] {
                        if sup[t as usize] || set.contains(&t) || stack_node(t) || ctrl_set.contains(&t) {
                            continue;
                        }
                        // a real data entry is driven from outside: some device on it is
                        // neither clock-gated nor tied to the storage nets (excludes an SA tail)
                        let driven = ckt.cccs[c].devs.iter().any(|&e| {
                            let ev = &devs[e];
                            let ch = if ev.kind == DevKind::Mos { [ev.pins[0], ev.pins[2]] } else { [ev.pins[0], ev.pins[1]] };
                            ch.contains(&t)
                                && !(ev.kind == DevKind::Mos && (ctrl_set.contains(&ev.pins[1]) || set.contains(&ev.pins[1])))
                                && !ch.iter().any(|x| set.contains(x))
                        });
                        if driven {
                            data.insert(t);
                        }
                    }
                }
            }
            if data.is_empty() {
                // data via gate: inputs of the core's CCCs that are not loop/ctrl/supply
                // (in a divider the loop is the whole ring: its feedback into a
                // stage, D = QB, is that stage's data)
                for &c in &cccs {
                    for &i in &ckt.cccs[c].inputs {
                        if !set.contains(&i)
                            && !ctrl_set.contains(&i)
                            && !sup[i as usize]
                            && (rep.loop_of[i as usize] != Some(li) || l.divider)
                        {
                            data.insert(i);
                        }
                    }
                }
            }
            if data.is_empty() {
                // data folded into the control: a gate that combines a clock with
                // data drives a ctrl net (set / reset gated by a pulse: sn =
                // !(P & D)); its data inputs are where data meets the clock
                for c in &ctrl {
                    let Some(dc) = ckt.ccc_of[c.net as usize] else { continue };
                    if cccs.contains(&dc) {
                        continue;
                    }
                    for &i in &ckt.cccs[dc].inputs {
                        if !sup[i as usize] && !rep.clocks.contains_key(&i) && !set.contains(&i) && rep.loop_of[i as usize] != Some(li) {
                            data.insert(i);
                        }
                    }
                }
            }
            let mut outs: BTreeSet<u32> = BTreeSet::new();
            for &n in &core.nets {
                for &e in &ckt.out_adj[n as usize] {
                    let t = ckt.edges[e].to;
                    if !set.contains(&t) && ckt.ccc_of[t as usize].is_some_and(|c| !cccs.contains(&c)) {
                        outs.insert(t);
                    }
                }
            }
            out.push(LatchRecord {
                loop_id: li,
                class,
                root,
                transparent_when: tw,
                ctrl,
                data: data.into_iter().collect(),
                storage: core.nets.clone(),
                out: outs.into_iter().collect(),
                samples_clock: core.samples_clock,
                divider: l.divider,
                review: vec![],
            });
        }
    }
    for d in &rep.dyn_latches {
        let mut outs: BTreeSet<u32> = BTreeSet::new();
        for &e in &ckt.out_adj[d.net as usize] {
            let t = ckt.edges[e].to;
            if ckt.ccc_of[t as usize] != ckt.ccc_of[d.net as usize] {
                outs.insert(t);
            }
        }
        out.push(LatchRecord {
            loop_id: usize::MAX,
            class: "DynamicLatch".into(),
            root: Some(d.root),
            transparent_when: Some(d.transparent_when),
            ctrl: d
                .ctrl
                .iter()
                .map(|&n| {
                    let c: Clk = rep.clocks[&n];
                    CtrlNet { net: n, root: (c.root != MULTI).then_some(c.root), inverted: c.phase }
                })
                .collect(),
            data: d.data.clone(),
            storage: vec![d.net],
            out: outs.into_iter().collect(),
            samples_clock: d.data.iter().any(|i| rep.clocks.contains_key(i) && !rep.dynamic.contains(i)),
            // a stage of a dynamic divider flop (TSPC divide-by-2)
            divider: rep.loop_of[d.net as usize].is_some_and(|l| rep.loops[l].divider),
            review: vec![],
        });
    }
    // structural candidates in CCCs too wide to tabulate
    for o in &rep.opaque_latches {
        let mut outs: BTreeSet<u32> = BTreeSet::new();
        let own = [ckt.ccc_of[o.nets[0] as usize], ckt.ccc_of[o.nets[1] as usize]];
        for n in o.nets {
            for &e in &ckt.out_adj[n as usize] {
                let t = ckt.edges[e].to;
                if ckt.ccc_of[t as usize].is_some() && !own.contains(&ckt.ccc_of[t as usize]) {
                    outs.insert(t);
                }
            }
        }
        out.push(LatchRecord {
            loop_id: usize::MAX,
            class: if o.transparent_when.is_some() { "TransparentLatch" } else { "ClockedRegenerative" }.into(),
            root: Some(o.root),
            transparent_when: o.transparent_when,
            ctrl: o
                .ctrl
                .iter()
                .map(|&n| {
                    let c: Clk = rep.clocks[&n];
                    CtrlNet { net: n, root: (c.root != MULTI).then_some(c.root), inverted: c.phase }
                })
                .collect(),
            data: o.data.clone(),
            storage: o.nets.to_vec(),
            out: outs.into_iter().collect(),
            samples_clock: false,
            divider: false,
            review: vec![],
        });
    }
    for r in out.iter_mut() {
        r.review = review(rep, r);
    }
    out
}

fn review(rep: &Report, r: &LatchRecord) -> Vec<String> {
    let mut v = vec![];
    if r.ctrl.iter().any(|c| rep.dynamic.contains(&c.net)) {
        v.push("dynamic_ctrl");
    }
    if let Some(l) = rep.loops.get(r.loop_id) {
        if l.sampled {
            v.push("sampled_loop");
        } else if l.verdict == crate::analysis::Verdict::Undetermined {
            v.push("undetermined_loop");
        }
    } else if rep.opaque_latches.iter().any(|o| r.storage == o.nets) {
        v.push("opaque_ccc");
    } else {
        v.push("dynamic_storage");
    }
    if r.samples_clock {
        v.push("samples_clock");
    }
    if r.class == "KeeperHalfLatch" {
        v.push("keeper_half_latch");
    }
    // roots made for clocks no logic edge carries (low confidence)
    let kind = |p: &str| {
        r.ctrl.iter().filter_map(|c| c.root).chain(r.root).any(|x| rep.roots.get(x).is_some_and(|n| n.rsplit('/').next().unwrap_or("").starts_with(p)))
    };
    if kind(crate::analysis::BBOX_ROOT) {
        v.push("blackbox_clock");
    }
    if kind(crate::analysis::ACPULSE_ROOT) {
        v.push("ac_coupled_clock");
    }
    v.into_iter().map(String::from).collect()
}

pub fn js(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + 2);
    o.push('"');
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            c if (c as u32) < 0x20 => o.push_str(&format!("\\u{:04x}", c as u32)),
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

/// One JSON object per line. Net lists are sorted by name (the same order as `--hier`).
pub fn to_jsonl(ckt: &Circuit, rep: &Report, recs: &[LatchRecord]) -> String {
    let nm = |n: &u32| js(ckt.flat.name(*n));
    let list = |v: &[u32]| format!("[{}]", v.iter().map(nm).collect::<Vec<_>>().join(","));
    let root = |r: Option<usize>| r.and_then(|r| rep.roots.get(r)).map(|n| js(n)).unwrap_or_else(|| "null".into());
    let opt = |b: Option<bool>| b.map(|b| (b as u8).to_string()).unwrap_or_else(|| "null".into());
    let mut s = String::new();
    for r in recs {
        let mut ctrl: Vec<&CtrlNet> = r.ctrl.iter().collect();
        ctrl.sort_by(|a, b| ckt.flat.name(a.net).cmp(ckt.flat.name(b.net)));
        let sorted = |v: &[u32]| {
            let mut v = v.to_vec();
            v.sort_by(|a, b| ckt.flat.name(*a).cmp(ckt.flat.name(*b)));
            v
        };
        let ctrl = ctrl
            .iter()
            .map(|c| format!("{{\"net\":{},\"root\":{},\"inverted\":{}}}", nm(&c.net), root(c.root), opt(c.inverted)))
            .collect::<Vec<_>>()
            .join(",");
        s.push_str(&format!(
            "{{\"class\":{},\"root\":{},\"transparent_when\":{},\"ctrl\":[{}],\"data\":{},\"storage\":{},\"out\":{},\"samples_clock\":{},\"divider\":{},\"review\":[{}]}}\n",
            js(&r.class),
            root(r.root),
            opt(r.transparent_when),
            ctrl,
            list(&sorted(&r.data)),
            list(&sorted(&r.storage)),
            list(&sorted(&r.out)),
            r.samples_clock,
            r.divider,
            r.review.iter().map(|x| js(x)).collect::<Vec<_>>().join(",")
        ));
    }
    s
}
