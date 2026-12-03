//! Latch I/O extraction: for every clocked latch core latchfind found, return its
//! control nets (clock-tree or pulse nets of the conditioning root), its data inputs
//! and its storage nets.

use latchfind::analysis::{CoreClass, Report, MULTI};
use latchfind::cdl::DevKind;
use latchfind::circuit::Circuit;
use std::collections::{BTreeSet, HashMap, HashSet};

#[derive(Debug, Clone)]
pub struct Ctrl {
    pub net: u32,
    pub root: String,
    /// Some(false) = in phase with the root, Some(true) = inverted, None = unknown.
    pub inverted: Option<bool>,
}

#[derive(Debug, Clone)]
pub struct LatchIo {
    pub id: usize,
    pub class: &'static str,
    /// Root the latch is conditioned on (TOP clock, PULSE*, ONESHOT*, OSC*, DIV*).
    pub root: String,
    /// TransparentLatch: value of the root while the latch is transparent.
    pub transparent_when: Option<bool>,
    pub ctrl: Vec<Ctrl>,
    pub data: Vec<u32>,
    /// Clocks of other roots that arrive as data (phase detector, synchronizer).
    pub data_is_clock: bool,
    pub storage: Vec<u32>,
    /// Storage nets that drive logic outside the latch core (the latch outputs).
    pub out: Vec<u32>,
    /// latchfind loop the latch core belongs to (None for a dynamic latch).
    pub loop_idx: Option<usize>,
    /// Why this latch needs a human look (empty = clean). Filled by `crate::run`.
    pub review: Vec<String>,
}

pub fn extract(ckt: &Circuit, rep: &Report) -> Vec<LatchIo> {
    let mut out = vec![];
    // latchfind's records (what `--hier` writes): their ctrl nets and data inputs
    // are the ones reported, so a flat run and `--hier` agree
    let recs: HashMap<(usize, Vec<u32>), latchfind::latches::LatchRecord> = latchfind::latches::latches(ckt, rep, false)
        .into_iter()
        .filter(|r| r.loop_id != usize::MAX)
        .map(|r| {
            let mut k = r.storage.clone();
            k.sort_unstable();
            ((r.loop_id, k), r)
        })
        .collect();
    for (li, l) in rep.loops.iter().enumerate() {
        for core in &l.cores {
            let (class, root_idx, tw) = match &core.class {
                CoreClass::TransparentLatch { root, transparent_when } => ("TransparentLatch", Some(*root), Some(*transparent_when)),
                CoreClass::ClockedRegenerative => ("ClockedRegenerative", None, None),
                CoreClass::ClockedOther => ("ClockedOther", None, None),
                // clocked dynamic node with a keeper (domino gate): see latchfind
                CoreClass::Keeper { clocked: true } if l.storage() && l.parity == latchfind::analysis::Parity::Even && !l.divider && !l.counter => {
                    ("KeeperHalfLatch", None, None)
                }
                _ => continue, // keepers, unclocked bistables, opaque: not clock-controlled latches
            };
            if core.clock_inputs.is_empty() {
                continue;
            }
            let root_idx = root_idx.or_else(|| majority_root(rep, &core.clock_inputs));
            let set: HashSet<u32> = core.nets.iter().copied().collect();
            let cccs: BTreeSet<usize> = core.nets.iter().filter_map(|&n| ckt.ccc_of[n as usize]).collect();
            // 1. control nets: clock inputs of the conditioning root
            let mut ctrl: Vec<Ctrl> = vec![];
            for &c in &cccs {
                for &i in &ckt.cccs[c].inputs {
                    if set.contains(&i) || rep.loop_of[i as usize] == Some(li) {
                        continue;
                    }
                    let Some(ck) = rep.clocks.get(&i) else { continue };
                    let is_ctrl = match root_idx {
                        Some(r) => ck.root == r,
                        None => true,
                    };
                    if is_ctrl && !ctrl.iter().any(|x| x.net == i) {
                        ctrl.push(Ctrl { net: i, root: root_name(rep, ck.root), inverted: ck.phase });
                    }
                }
            }
            if ctrl.is_empty() {
                continue;
            }
            let ctrl_set: HashSet<u32> = ctrl.iter().map(|c| c.net).collect();
            // 2. data inputs (channel inputs through ctrl-gated pass devices, and gate inputs
            //    of storage-side devices)
            let phase: HashMap<u32, Option<bool>> = ctrl.iter().map(|c| (c.net, c.inverted)).collect();
            let mut pass_on: BTreeSet<Option<bool>> = BTreeSet::new();
            let mut data = BTreeSet::new();
            let mut data_is_clock = false;
            for &c in &cccs {
                for i in data_inputs(ckt, c, &set, &ctrl_set, &phase, &mut pass_on) {
                    if rep.loop_of[i as usize] == Some(li) && set.contains(&i) {
                        continue;
                    }
                    if rep.clocks.contains_key(&i) {
                        data_is_clock = true;
                    }
                    data.insert(i);
                }
            }
            if ctrl.is_empty() {
                continue;
            }
            let mut key = core.nets.clone();
            key.sort_unstable();
            if let Some(r) = recs.get(&(li, key)) {
                // every clocked gate input of the core is a ctrl net (a second
                // root's clock gating a pass device is a ctrl, not data), and data
                // is where data enters: a mux's output in front of a TG, not its
                // select; data gating a pulse into set / reset
                ctrl = r
                    .ctrl
                    .iter()
                    .map(|c| Ctrl { net: c.net, root: c.root.map_or_else(|| "multi".into(), |x| root_name(rep, x)), inverted: c.inverted })
                    .collect();
                data = r.data.iter().copied().collect();
                data_is_clock = data.iter().any(|i| rep.clocks.contains_key(i));
            }
            ctrl.sort_by_key(|c| c.net);
            // Fallback when latchfind could not condition the core (e.g. its data input is
            // an undriven port): if every ctrl-gated pass device into the core conducts at
            // the same root value, the latch is transparent at that value.
            let (class, tw) = match (class, tw, pass_on.len(), pass_on.iter().next()) {
                ("ClockedOther", None, 1, Some(Some(v))) => ("TransparentLatch", Some(*v)),
                other => (other.0, other.1),
            };
            out.push(LatchIo {
                id: out.len(),
                class,
                root: root_idx.map(|r| root_name(rep, r)).unwrap_or_else(|| "multi".into()),
                transparent_when: tw,
                ctrl,
                data: data.into_iter().collect(),
                data_is_clock,
                storage: core.nets.clone(),
                out: core
                    .nets
                    .iter()
                    .copied()
                    .filter(|&n| {
                        ckt.out_adj[n as usize].iter().any(|&e| {
                            let to = ckt.edges[e].to;
                            !set.contains(&to) && rep.loop_of[to as usize] != Some(li)
                        })
                    })
                    .collect(),
                loop_idx: Some(li),
                review: vec![],
            });
        }
    }
    // dynamic latches (charge storage, no loop): one net, control and data from latchfind
    for d in &rep.dyn_latches {
        out.push(LatchIo {
            id: out.len(),
            class: "DynamicLatch",
            root: root_name(rep, d.root),
            transparent_when: Some(d.transparent_when),
            ctrl: d
                .ctrl
                .iter()
                .map(|&n| Ctrl { net: n, root: root_name(rep, d.root), inverted: rep.clocks.get(&n).and_then(|c| c.phase) })
                .collect(),
            data: d.data.clone(),
            data_is_clock: d.data.iter().any(|i| rep.clocks.contains_key(i) && !rep.dynamic.contains(i)),
            storage: vec![d.net],
            out: vec![d.net],
            loop_idx: None,
            review: vec![],
        });
    }
    // structural candidates in CCCs too wide to tabulate (see latchfind)
    for o in &rep.opaque_latches {
        out.push(LatchIo {
            id: out.len(),
            class: if o.transparent_when.is_some() { "TransparentLatch" } else { "ClockedRegenerative" },
            root: root_name(rep, o.root),
            transparent_when: o.transparent_when,
            ctrl: o
                .ctrl
                .iter()
                .map(|&n| Ctrl { net: n, root: root_name(rep, o.root), inverted: rep.clocks.get(&n).and_then(|c| c.phase) })
                .collect(),
            data: o.data.clone(),
            data_is_clock: false,
            storage: o.nets.to_vec(),
            out: o.nets.to_vec(),
            loop_idx: None,
            review: vec![],
        });
    }
    out
}

fn root_name(rep: &Report, r: usize) -> String {
    if r == MULTI {
        "multi".into()
    } else {
        rep.roots[r].clone()
    }
}

fn majority_root(rep: &Report, ins: &[u32]) -> Option<usize> {
    let mut cnt: HashMap<usize, usize> = HashMap::new();
    for i in ins {
        if let Some(c) = rep.clocks.get(i) {
            if c.root != MULTI {
                *cnt.entry(c.root).or_default() += 1 + c.phase.is_some() as usize;
            }
        }
    }
    cnt.into_iter().max_by_key(|&(r, c)| (c, usize::MAX - r)).map(|(r, _)| r)
}

/// Channel terminals of a device (MOS: drain/source, resistor: both ends) and its gate.
fn chan(ckt: &Circuit, d: usize) -> Option<(u32, u32, Option<u32>)> {
    let dv = &ckt.flat.devices[d];
    match dv.kind {
        DevKind::Mos => Some((dv.pins[0], dv.pins[2], Some(dv.pins[1]))),
        DevKind::Res => Some((dv.pins[0], dv.pins[1], None)),
        DevKind::Cap => None,
    }
}

/// Data inputs of one CCC of a latch core.
///
/// Channel input: a net reached from a storage net through pass devices gated by
/// control nets, which is either externally driven (a top port, or touched by no other
/// device) or the output of a complete gate (reaches both rails through non-control
/// devices without crossing storage). Series-stack nodes reach one rail only and are
/// internal. Gate input: the gate of a device on the storage side of the CCC (not
/// behind a channel input), that is neither storage, control nor supply.
fn data_inputs(
    ckt: &Circuit,
    c: usize,
    storage: &HashSet<u32>,
    ctrl: &HashSet<u32>,
    phase: &HashMap<u32, Option<bool>>,
    pass_on: &mut BTreeSet<Option<bool>>,
) -> Vec<u32> {
    let sup = |n: u32| ckt.flat.is_supply[n as usize];
    let devs: Vec<(u32, u32, Option<u32>, usize)> =
        ckt.cccs[c].devs.iter().filter_map(|&d| chan(ckt, d).map(|(a, b, g)| (a, b, g, d))).collect();
    let is_ctrl_dev = |g: Option<u32>| g.is_some_and(|g| ctrl.contains(&g));
    // nets reached from storage through ctrl-gated devices
    let mut cand: BTreeSet<u32> = BTreeSet::new();
    let mut seen: HashSet<u32> = storage.clone();
    let mut st: Vec<u32> = storage.iter().copied().collect();
    // root value at which each ctrl-gated pass device conducts (NMOS: gate=1, PMOS: gate=0)
    let mut via: HashMap<u32, Vec<Option<bool>>> = HashMap::new();
    while let Some(x) = st.pop() {
        for &(a, b, g, d) in &devs {
            if !is_ctrl_dev(g) {
                continue;
            }
            let y = if a == x { b } else if b == x { a } else { continue };
            if sup(y) {
                continue;
            }
            let g = g.unwrap();
            let on = match (ckt.is_p[d], phase.get(&g).copied().flatten()) {
                (Some(p), Some(inv)) => Some(!p ^ inv),
                _ => None,
            };
            via.entry(y).or_default().push(on);
            if !seen.insert(y) {
                continue;
            }
            cand.insert(y);
            st.push(y);
        }
    }
    let is_port = |n: u32| ckt.flat.top_ports.contains(&n);
    let mut chan_in: Vec<u32> = vec![];
    for &x in &cand {
        // rails reachable from x through non-ctrl devices, not crossing storage
        let (mut hi, mut lo, mut other_dev) = (false, false, false);
        let mut seen2: HashSet<u32> = HashSet::from([x]);
        let mut st2 = vec![x];
        while let Some(y) = st2.pop() {
            for &(a, b, g, _) in &devs {
                if is_ctrl_dev(g) {
                    continue;
                }
                let z = if a == y { b } else if b == y { a } else { continue };
                other_dev = true;
                if sup(z) {
                    match ckt.rail[z as usize] {
                        Some(true) => hi = true,
                        Some(false) => lo = true,
                        None => {}
                    }
                    continue;
                }
                if storage.contains(&z) || !seen2.insert(z) {
                    continue;
                }
                st2.push(z);
            }
        }
        if (hi && lo) || is_port(x) || !other_dev {
            chan_in.push(x);
            pass_on.extend(via.get(&x).into_iter().flatten().copied());
        }
    }
    // storage side: nets reachable from storage over all devices, stopping at channel inputs
    let stop: HashSet<u32> = chan_in.iter().copied().collect();
    let mut side: HashSet<u32> = storage.clone();
    let mut st3: Vec<u32> = storage.iter().copied().collect();
    while let Some(x) = st3.pop() {
        for &(a, b, _, _) in &devs {
            let y = if a == x { b } else if b == x { a } else { continue };
            if sup(y) || stop.contains(&y) || !side.insert(y) {
                continue;
            }
            st3.push(y);
        }
    }
    let mut out: BTreeSet<u32> = chan_in.into_iter().collect();
    for &(a, b, g, _) in &devs {
        let Some(g) = g else { continue };
        let on_side = |n: u32| sup(n) || side.contains(&n);
        if stop.contains(&a) || stop.contains(&b) || !on_side(a) || !on_side(b) {
            continue;
        }
        if storage.contains(&g) || ctrl.contains(&g) || sup(g) {
            continue;
        }
        out.insert(g);
    }
    out.into_iter().collect()
}
