//! Pulse-generator detection on the CCC graph.
//!
//! A. Open-loop pulse generators (chop, edge detector, delayed-clock window):
//!    a clock-like stem s reaches net R through >= 2 branches whose inversion
//!    parities differ, and R's DC (steady-state) value does not depend on s.
//!    Edge, start offset and width (in stages) come from unit-delay ordering.
//! B. Same-parity reconvergence: R depends on s, but rise/fall arrive via
//!    different branch lengths -> edge-asymmetric delay (pulse/duty modifier).
//! C. Closed-loop structures (SCCs): even-only = storage; has an odd cycle and
//!    oscillates for some constant input = oscillator (new clock root);
//!    has an odd cycle, never oscillates, emits a pulse when a clock-like input
//!    toggles = self-timed one-shot.

use crate::circuit::{Circuit, Unate, Val};
use crate::sim::Sim;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    PulseGen,          // A
    RedundantNoPulse,  // A, DC-redundant but no pulse under stage ordering
    BinateLogic,       // opposite parity but DC-dependent (logic / hazard)
    AsymmetricDelay,   // B
    Storage,           // C even-only
    Oscillator,        // C
    OneShot,           // C
    OddLoopStable,     // C, odd loop, no pulse seen
}

#[derive(Debug, Clone)]
pub struct Finding {
    pub kind: Kind,
    pub net: String,
    pub stem: String,
    pub detail: String,
    /// (edge of stem "rise"/"fall", pulse level, start stage, width in stages)
    pub pulses: Vec<(String, Val, u32, u32)>,
    pub confidence: &'static str,
}

pub struct Options { pub depth: usize, pub max_side: usize, pub min_width_intentional: u32 }
impl Default for Options { fn default() -> Self { Options { depth: 48, max_side: 6, min_width_intentional: 3 } } }

fn compose(bits: u8, u: Unate) -> u8 {
    match u.bits() { 0 => 0, 1 => bits, 2 => ((bits & 1) << 1) | ((bits >> 1) & 1), _ => if bits != 0 { 3 } else { 0 } }
}

pub struct Analysis<'a> {
    pub c: &'a Circuit,
    pub opt: Options,
    /// net -> (root index, min stage depth from root)
    pub clock: Vec<Option<(usize, u32)>>,
    pub roots: Vec<usize>,
    pub scc_id: Vec<Option<usize>>, // only nontrivial SCCs
    pub sccs: Vec<Vec<usize>>,
}

impl<'a> Analysis<'a> {
    pub fn new(c: &'a Circuit, roots: &[usize], opt: Options) -> Analysis<'a> {
        let n = c.names.len();
        // net graph successors
        let mut clock: Vec<Option<(usize, u32)>> = vec![None; n];
        let mut q = VecDeque::new();
        for (ri, &r) in roots.iter().enumerate() { clock[r] = Some((ri, 0)); q.push_back(r); }
        while let Some(x) = q.pop_front() {
            let (ri, d) = clock[x].unwrap();
            for (o, _) in succ(c, x) { if clock[o].is_none() { clock[o] = Some((ri, d + 1)); q.push_back(o); } }
        }
        let (scc_id, sccs) = tarjan(c);
        Analysis { c, opt, clock, roots: roots.to_vec(), scc_id, sccs }
    }

    fn name(&self, n: usize) -> String { self.c.names[n].clone() }

    pub fn run(&self) -> Vec<Finding> {
        let mut out = self.open_loop();
        out.extend(self.loops());
        out
    }

    // ---------------- A/B: open-loop reconvergence ----------------
    fn open_loop(&self) -> Vec<Finding> {
        let c = self.c;
        // best[R] = (stem depth, finding)
        let mut best: BTreeMap<usize, ((u8, u32), Finding)> = BTreeMap::new();
        let stems: Vec<usize> = (0..c.names.len())
            .filter(|&x| self.clock[x].is_some() && self.scc_id[x].is_none() && c.fanout[x].len() >= 2)
            .collect();
        for &s in &stems {
            // forward parity propagation from s (stop at loop nets)
            let mut bits = vec![0u8; c.names.len()];
            let mut depth = vec![u32::MAX; c.names.len()];
            bits[s] = 1; depth[s] = 0;
            let mut q = VecDeque::from([s]);
            let mut reached: BTreeSet<usize> = BTreeSet::new();
            while let Some(x) = q.pop_front() {
                reached.insert(x);
                if depth[x] as usize >= self.opt.depth || (x != s && self.scc_id[x].is_some()) { continue; }
                for (o, u) in succ(c, x) {
                    let nb = bits[o] | compose(bits[x], u);
                    let nd = depth[o].min(depth[x] + 1);
                    if nb != bits[o] || nd != depth[o] { bits[o] = nb; depth[o] = nd; q.push_back(o); }
                }
            }
            for r in reached {
                if r == s || bits[r] == 0 || self.scc_id[r].is_some() { continue; }
                let ci = match c.driver[r] { Some(ci) => ci, None => continue };
                let contrib: Vec<u8> = c.cccs[ci].inputs.iter()
                    .filter(|&&i| bits[i] != 0 && (self.scc_id[i].is_none() || i == s))
                    .map(|&i| compose(bits[i], c.unate_of(ci, r, i))).filter(|&b| b != 0).collect();
                if contrib.len() < 2 { continue; }
                let all = contrib.iter().fold(0, |a, b| a | b);
                let opposite = all == 3 && contrib.iter().all(|&b| b != 3);
                let same = all != 3;
                if !(opposite || same) { continue; }
                if let Some(f) = self.reconv(s, r, &bits, opposite) {
                    let sd = self.clock[s].map(|x| x.1).unwrap_or(0);
                    let key = (rank(&f), sd);
                    let keep = match best.get(&r) { Some((k, _)) => key > *k, None => true };
                    if keep { best.insert(r, (key, f)); }
                }
            }
        }
        best.into_values().map(|(_, f)| f).collect()
    }

    /// Analyze stem s reconverging at r. `opposite`: branches of opposite parity.
    fn reconv(&self, s: usize, r: usize, fwd: &[u8], opposite: bool) -> Option<Finding> {
        let c = self.c;
        // backward cone of r restricted to nets forward-reachable from s
        let mut cone: BTreeSet<usize> = BTreeSet::new();
        let mut st = vec![r];
        while let Some(x) = st.pop() {
            if x == s || !cone.insert(x) { continue; }
            if let Some(ci) = c.driver[x] {
                for &i in &c.cccs[ci].inputs { if fwd[i] != 0 && self.scc_id[i].is_none() || i == s { st.push(i); } }
            }
        }
        let region: Vec<usize> = cone.iter().filter_map(|&x| c.driver[x]).collect::<BTreeSet<_>>().into_iter().collect();
        let mut side: BTreeSet<usize> = BTreeSet::new();
        for &ci in &region { for &i in &c.cccs[ci].inputs { if i != s && !cone.contains(&i) { side.insert(i); } } }
        let side: Vec<usize> = side.into_iter().collect();
        let enumerate = side.len() <= self.opt.max_side;
        let combos = if enumerate { 1usize << side.len() } else { 1 };

        let settle = |sv: Val, sa: usize| -> Option<Sim> {
            let mut sim = Sim::new(c, &region);
            let mut ch = vec![(s, sv)];
            for (j, &n) in side.iter().enumerate() { ch.push((n, if enumerate { Val::from_bool((sa >> j) & 1 == 1) } else { Val::X })); }
            let tr = sim.run(&ch, 4 * self.opt.depth as u32 + 16);
            if tr.settled { Some(sim) } else { None }
        };

        let mut dc_dep = false;
        let mut dc_binary = false;
        let mut pulses: Vec<(String, Val, u32, u32)> = vec![];
        let mut enables: BTreeSet<String> = BTreeSet::new();
        let mut delays: Vec<(u32, u32)> = vec![]; // (rise arrival, fall arrival) for same-parity
        for sa in 0..combos {
            let s0 = settle(Val::Zero, sa)?;
            let s1 = settle(Val::One, sa)?;
            let (r0, r1) = (s0.vals[r], s1.vals[r]);
            if matches!(r0, Val::X | Val::Z) || matches!(r1, Val::X | Val::Z) { continue; }
            dc_binary = true;
            if r0 != r1 { dc_dep = true; }
            let mut arr = (0, 0);
            for (edge, mut sim, to) in [("rise", s0, Val::One), ("fall", s1, Val::Zero)] {
                let init = sim.vals[r];
                let tr = sim.run(&[(s, to)], 4 * self.opt.depth as u32 + 16);
                let w = tr.waveform(r, init);
                let last = w.last().unwrap().0;
                if edge == "rise" { arr.0 = last } else { arr.1 = last }
                if let Some((lvl, t0, width)) = pulse_of(&w, init) {
                    if !pulses.iter().any(|p| p.0 == edge) { pulses.push((edge.into(), lvl, t0, width)); }
                    if enumerate && !side.is_empty() {
                        let cond: Vec<String> = side.iter().enumerate().map(|(j, &n)| format!("{}={}", self.name(n), (sa >> j) & 1)).collect();
                        enables.insert(cond.join(","));
                    }
                }
            }
            delays.push(arr);
        }
        if !dc_binary { return None; }
        let stem_off = self.clock[s].map(|x| x.1).unwrap_or(0);
        let root = self.clock[s].map(|x| self.name(self.roots[x.0])).unwrap_or_default();
        let mut detail = format!("root {root}, stem at stage {stem_off}, {} side input(s)", side.len());
        if !enables.is_empty() && enables.len() < combos { detail += &format!(", pulses when {}", enables.into_iter().collect::<Vec<_>>().join(" | ")); }
        if !enumerate { detail += " (side inputs not enumerated: X)"; }
        let minw = pulses.iter().map(|p| p.3).min().unwrap_or(0);
        let (kind, confidence) = if opposite && !dc_dep {
            if pulses.is_empty() { (Kind::RedundantNoPulse, "low") }
            else if minw >= self.opt.min_width_intentional { (Kind::PulseGen, "high") } else { (Kind::PulseGen, "low: short, may be an incidental hazard") }
        } else if opposite {
            (Kind::BinateLogic, if pulses.is_empty() { "n/a" } else { "hazard possible" })
        } else {
            let asym = delays.iter().any(|&(a, b)| a != b);
            if !asym { return None; }
            let d = delays.iter().map(|(a, b)| format!("rise->{a}, fall->{b}")).collect::<Vec<_>>().join("; ");
            detail += &format!(", arrival stages {d}");
            (Kind::AsymmetricDelay, "high")
        };
        Some(Finding { kind, net: self.name(r), stem: self.name(s), detail, pulses, confidence })
    }

    // ---------------- C: loops ----------------
    fn loops(&self) -> Vec<Finding> {
        let c = self.c;
        let mut out = vec![];
        for (k, scc) in self.sccs.iter().enumerate() {
            let (even, odd, complete) = cycle_parities(c, scc, &self.scc_id, k);
            let in_scc: BTreeSet<usize> = scc.iter().copied().collect();
            let scc_cccs: BTreeSet<usize> = scc.iter().filter_map(|&x| c.driver[x]).collect();
            // upstream cone (bounded) feeding the loop
            let mut up: BTreeSet<usize> = BTreeSet::new();
            let mut frontier: Vec<usize> = scc_cccs.iter().flat_map(|&ci| c.cccs[ci].inputs.clone()).filter(|i| !in_scc.contains(i)).collect();
            for _ in 0..self.opt.depth {
                let mut next = vec![];
                for x in frontier.drain(..) {
                    if let Some(ci) = c.driver[x] {
                        if scc_cccs.contains(&ci) || self.scc_id[x].is_some() { continue; }
                        if up.insert(ci) { next.extend(c.cccs[ci].inputs.iter().copied()); }
                    }
                }
                frontier = next;
                if frontier.is_empty() { break; }
            }
            let region: Vec<usize> = scc_cccs.iter().chain(up.iter()).copied().collect();
            let driven: BTreeSet<usize> = region.iter().flat_map(|&ci| c.cccs[ci].outputs.clone()).collect();
            let bnd: Vec<usize> = region.iter().flat_map(|&ci| c.cccs[ci].inputs.clone()).filter(|i| !driven.contains(i)).collect::<BTreeSet<_>>().into_iter().collect();
            let netname = self.name(scc[0]);
            let base = format!("loop of {} nets, cycles: even={} odd={}{}", scc.len(), even, odd, if complete { "" } else { " (enumeration capped)" });
            if !odd {
                out.push(Finding { kind: Kind::Storage, net: netname, stem: String::new(), detail: base, pulses: vec![], confidence: "high" });
                continue;
            }
            if bnd.len() > self.opt.max_side {
                out.push(Finding { kind: Kind::OddLoopStable, net: netname, stem: String::new(), detail: base + ", too many boundary inputs to enumerate", pulses: vec![], confidence: "unknown" });
                continue;
            }
            let upv: Vec<usize> = up.iter().copied().collect();
            let patterns = init_patterns(scc.len());
            // returns settled sim (or None if oscillating)
            let settle = |assign: usize, pat: &Vec<bool>, seed: u64| -> Option<Sim> {
                let mut sim = Sim::new(c, &upv);
                if seed != 0 {
                    let mut x = seed;
                    for d in sim.delay.iter_mut() { x ^= x << 13; x ^= x >> 7; x ^= x << 17; *d = 1 + (x % 3) as u32; }
                }
                let ch: Vec<(usize, Val)> = bnd.iter().enumerate().map(|(j, &n)| (n, Val::from_bool((assign >> j) & 1 == 1))).collect();
                sim.run(&ch, 4 * self.opt.depth as u32);
                for (i, &x) in scc.iter().enumerate() { sim.vals[x] = Val::from_bool(pat[i]); }
                for &ci in &region { sim.in_region[ci] = true; }
                let tr = sim.run(&[], 400);
                if tr.settled { Some(sim) } else { None }
            };
            let mut osc_when: Vec<String> = vec![];
            let mut pulses = vec![];
            let mut trig = String::new();
            for a in 0..(1usize << bnd.len()) {
                let mut stable: Option<Sim> = None;
                let mut osc = false;
                // An input assignment oscillates only if some initial state fails to settle under
                // every delay assignment tried (uniform + random 1..3 per CCC). Races of an even
                // (cross-coupled) loop under uniform delay are delay-dependent and get filtered.
                for p in &patterns {
                    let mut any_settled = false;
                    for seed in [0u64, 0x2545F4914F6CDD1D, 0x9E3779B97F4A7C15, 0xD1B54A32D192ED03, 0x5851F42D4C957F2D] {
                        if let Some(s) = settle(a, p, seed) {
                            any_settled = true;
                            if stable.is_none() && scc.iter().all(|&x| matches!(s.vals[x], Val::Zero | Val::One)) {
                                let mut s = s;
                                for d in s.delay.iter_mut() { *d = 1; }
                                stable = Some(s);
                            }
                            break;
                        }
                    }
                    if !any_settled { osc = true; break; }
                }
                let cond = bnd.iter().enumerate().map(|(j, &n)| format!("{}={}", self.name(n), (a >> j) & 1)).collect::<Vec<_>>().join(",");
                if osc { osc_when.push(cond); continue; }
                // trigger test: toggle each clock-like boundary input
                if let Some(s) = stable {
                    for (j, &b) in bnd.iter().enumerate() {
                        if self.clock[b].is_none() { continue; }
                        let mut sim = Sim::new(c, &region);
                        sim.vals = s.vals.clone();
                        // settle under unit delay first (the stable state came from a random-delay run)
                        if !sim.run(&[], 400).settled { continue; }
                        let base = sim.vals.clone();
                        let from = (a >> j) & 1 == 1;
                        let tr = sim.run(&[(b, Val::from_bool(!from))], 400);
                        if !tr.settled { continue; }
                        for &x in scc {
                            let w = tr.waveform(x, base[x]);
                            if let Some((lvl, t0, width)) = pulse_of(&w, base[x]) {
                                let edge = if from { "fall" } else { "rise" };
                                if !pulses.iter().any(|p: &(String, Val, u32, u32)| p.0 == edge && p.3 >= width) {
                                    pulses.retain(|p: &(String, Val, u32, u32)| p.0 != edge);
                                    pulses.push((edge.to_string(), lvl, t0, width));
                                    trig = format!("{} on net {}", self.name(b), self.name(x));
                                }
                            }
                        }
                    }
                }
            }
            let (kind, detail, conf) = if !osc_when.is_empty() {
                (Kind::Oscillator, format!("{base}, oscillates when {}", osc_when.join(" | ")), "high")
            } else if !pulses.is_empty() {
                (Kind::OneShot, format!("{base}, never oscillates for constant inputs; pulse triggered by {trig}"), if even { "high" } else { "medium" })
            } else {
                (Kind::OddLoopStable, base, "unknown")
            };
            out.push(Finding { kind, net: netname, stem: String::new(), detail, pulses, confidence: conf });
        }
        out
    }
}

/// A waveform that leaves `init` and finally returns to it: (level, start, width).
/// Level is the first binary value seen other than init, else X.
fn pulse_of(w: &[(u32, Val)], init: Val) -> Option<(Val, u32, u32)> {
    if w.len() < 3 || w.last().unwrap().1 != init { return None; }
    let t0 = w[1].0;
    let t1 = w.last().unwrap().0;
    let lvl = w[1..w.len() - 1].iter().map(|x| x.1).find(|&v| v != init && matches!(v, Val::Zero | Val::One)).unwrap_or(Val::X);
    Some((lvl, t0, t1 - t0))
}

fn rank(f: &Finding) -> u8 {
    match (&f.kind, f.confidence) {
        (Kind::PulseGen, "high") => 5,
        (Kind::PulseGen, _) => 4,
        (Kind::RedundantNoPulse, _) => 3,
        (Kind::AsymmetricDelay, _) => 2,
        _ => 1,
    }
}

fn init_patterns(n: usize) -> Vec<Vec<bool>> {
    let mut v = vec![vec![false; n], vec![true; n], (0..n).map(|i| i % 2 == 0).collect(), (0..n).map(|i| i % 2 == 1).collect()];
    let mut x: u64 = 0x9E3779B97F4A7C15;
    for _ in 0..8 {
        v.push((0..n).map(|_| { x ^= x << 13; x ^= x >> 7; x ^= x << 17; x & 1 == 1 }).collect());
    }
    v
}

/// Successors in the net graph: (output net, unateness of output in this input).
pub fn succ(c: &Circuit, x: usize) -> Vec<(usize, Unate)> {
    let mut v = vec![];
    for &ci in &c.fanout[x] {
        let cc = &c.cccs[ci];
        let i = cc.inputs.iter().position(|&n| n == x).unwrap();
        for (o, &on) in cc.outputs.iter().enumerate() {
            let u = cc.unate[o][i];
            if u != Unate::None { v.push((on, u)); }
        }
    }
    v
}

fn tarjan(c: &Circuit) -> (Vec<Option<usize>>, Vec<Vec<usize>>) {
    let n = c.names.len();
    let adj: Vec<Vec<usize>> = (0..n).map(|x| succ(c, x).into_iter().map(|p| p.0).collect()).collect();
    let mut index = vec![usize::MAX; n];
    let mut low = vec![0; n];
    let mut on = vec![false; n];
    let mut st = vec![];
    let mut idx = 0;
    let mut comps = vec![];
    for root in 0..n {
        if index[root] != usize::MAX { continue; }
        // iterative DFS: (node, next child pos)
        let mut call = vec![(root, 0usize)];
        index[root] = idx; low[root] = idx; idx += 1; st.push(root); on[root] = true;
        while let Some(&mut (v, ref mut pos)) = call.last_mut() {
            if *pos < adj[v].len() {
                let w = adj[v][*pos];
                *pos += 1;
                if index[w] == usize::MAX {
                    index[w] = idx; low[w] = idx; idx += 1; st.push(w); on[w] = true;
                    call.push((w, 0));
                } else if on[w] { low[v] = low[v].min(index[w]); }
            } else {
                call.pop();
                if let Some(&(p, _)) = call.last() { low[p] = low[p].min(low[v]); }
                if low[v] == index[v] {
                    let mut comp = vec![];
                    loop { let w = st.pop().unwrap(); on[w] = false; comp.push(w); if w == v { break; } }
                    let self_loop = comp.len() == 1 && adj[v].contains(&v);
                    if comp.len() > 1 || self_loop { comp.sort(); comps.push(comp); }
                }
            }
        }
    }
    let mut id = vec![None; n];
    for (k, comp) in comps.iter().enumerate() { for &x in comp { id[x] = Some(k); } }
    (id, comps)
}

/// Enumerate simple cycles (capped) and report (has even cycle, has odd cycle, enumeration complete).
fn cycle_parities(c: &Circuit, scc: &[usize], scc_id: &[Option<usize>], k: usize) -> (bool, bool, bool) {
    let pos: BTreeMap<usize, usize> = scc.iter().enumerate().map(|(i, &x)| (x, i)).collect();
    let adj: Vec<Vec<(usize, Unate)>> = scc.iter().map(|&x| succ(c, x).into_iter().filter(|(o, _)| scc_id[*o] == Some(k)).map(|(o, u)| (pos[&o], u)).collect()).collect();
    let (mut even, mut odd) = (false, false);
    let mut budget: u64 = 200_000;
    for start in 0..scc.len() {
        // DFS over nodes > start
        let mut stack: Vec<(usize, usize, u8)> = vec![(start, 0, 1)];
        let mut onpath = vec![false; scc.len()];
        onpath[start] = true;
        while let Some(&mut (v, ref mut i, bits)) = stack.last_mut() {
            if budget == 0 { return (even, odd, false); }
            budget -= 1;
            if *i >= adj[v].len() { onpath[v] = false; stack.pop(); continue; }
            let (w, u) = adj[v][*i];
            *i += 1;
            let nb = compose(bits, u);
            if w == start { if nb & 1 != 0 { even = true; } if nb & 2 != 0 { odd = true; } continue; }
            if w > start && !onpath[w] { onpath[w] = true; stack.push((w, 0, nb)); }
        }
        if even && odd { break; }
    }
    (even, odd, true)
}
