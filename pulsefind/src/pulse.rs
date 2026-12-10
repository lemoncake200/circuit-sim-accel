//! Pulse-generator detection on latchfind's signed CCC graph.
//!
//! A. Open-loop pulse generator (chop, edge detector, delayed-clock window):
//!    a clock-like stem `s` reaches net `R` through >= 2 branches whose inversion
//!    parities differ, and R's Boolean steady state does not depend on `s` for any
//!    side-input value. Edge, start and width (in stages) come from unit-delay ordering.
//! B. Same-parity reconvergence with different branch lengths: edge-asymmetric delay.
//! C. Loops that touch the clock tree and contain an odd cycle: oscillator (fails to
//!    settle for some constant input under every delay assignment tried) or
//!    self-timed one-shot (always settles, pulses when a clock-like input toggles).
//!    Even-only loops are storage and left to latchfind.

use crate::sim::{pulse_of, Graph, Sim};
use latchfind::analysis::{Report, MULTI};
use latchfind::circuit::{Circuit, Pol, Val};
use latchfind::fx::FxHashSet;
use std::collections::{BTreeMap, BTreeSet, HashSet, VecDeque};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    PulseGen,
    RedundantNoPulse,
    BinateLogic,
    AsymmetricDelay,
    Oscillator,
    OneShot,
    OddLoopStable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edge {
    Rise,
    Fall,
}

impl Edge {
    pub fn as_str(self) -> &'static str {
        match self {
            Edge::Rise => "rise",
            Edge::Fall => "fall",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pulse {
    /// Edge of the stem (or trigger) that produces the pulse.
    pub edge: Edge,
    /// Level of the net during the pulse.
    pub level: Val,
    /// Stages after the stem edge.
    pub start: u32,
    /// Width in stages.
    pub width: u32,
}

#[derive(Debug, Clone)]
pub struct Finding {
    pub kind: Kind,
    /// Output net of the structure (reconvergence net, or chosen loop net).
    pub net: u32,
    /// Clock-like stem (open loop) or trigger input (loops); None if not applicable.
    pub stem: Option<u32>,
    /// Name of the clock root the stem belongs to.
    pub root: String,
    /// Stages from the root to the stem.
    pub stem_stage: u32,
    /// The stem is a clock-tree net (else a data net, e.g. address-transition detector).
    pub from_clock: bool,
    /// Side-input values under which pulses occur, when not all of them do.
    pub condition: Option<String>,
    /// The same as (net, value) lists, one per mode (alternatives of `condition`).
    pub cond: Vec<Vec<(u32, bool)>>,
    pub pulses: Vec<Pulse>,
    pub confidence: &'static str,
    pub detail: String,
    /// The analysis hit a size limit (side inputs not enumerated, too many loop inputs),
    /// so the verdict may be incomplete.
    pub limited: bool,
}

#[derive(Debug, Clone, Copy)]
pub struct Options {
    /// Search depth (stages) from clock-tree stems.
    pub depth: usize,
    /// Search depth from non-clock stems (pulses made from data, e.g. address-transition
    /// detectors); 0 disables.
    pub data_depth: usize,
    pub max_side: usize,
    /// Most reconvergence points examined from non-clock stems per analyzed
    /// circuit (a level with `--hier`); 0 = no limit. Random logic that a data
    /// stem fans into has a reconvergence at almost every gate, and each one is
    /// simulated for every side-input setting: without a limit one large logic
    /// level can take hours. Clock stems are never limited. When the limit is
    /// hit, the remaining data stems are skipped and the run says so.
    pub data_budget: usize,
    /// Look only for pulses that can control a latch: stems and reconvergence
    /// points that reach a latch control (`latchfind::summary::ctrl_reach`).
    /// Off with `--all-findings`.
    pub latch_only: bool,
}

impl Default for Options {
    fn default() -> Self {
        Options { depth: 48, data_depth: 16, max_side: 6, data_budget: 20_000, latch_only: true }
    }
}

fn bits(p: Pol) -> u8 {
    match p {
        Pol::Pos => 1,
        Pol::Neg => 2,
        Pol::Bin | Pol::Unk => 3,
    }
}

fn compose(b: u8, p: Pol) -> u8 {
    match bits(p) {
        1 => b,
        2 => ((b & 1) << 1) | ((b >> 1) & 1),
        _ => {
            if b != 0 {
                3
            } else {
                0
            }
        }
    }
}

/// What the toggle search found on one odd loop (see `Detector::loops`): the
/// boundary inputs it oscillates for, and the widest pulse a clock input makes.
/// It depends only on the circuit, the loop and which boundary inputs are
/// clocks, so `--hier` reuses it across contexts and rounds of a level.
#[derive(Clone)]
pub struct LoopCore {
    osc_when: Vec<String>,
    best: Option<(Pulse, u32, u32)>,
}

/// Toggle-search results by loop (see [`Detector::with_loop_memo`]).
pub type LoopMemo = std::cell::RefCell<latchfind::fx::FxHashMap<u64, LoopCore>>;

/// What the mode simulations of one reconvergence region found (see
/// `Detector::reconv`). They read nothing but the region's logic, which nets
/// are the stem, the output and the side inputs, and constants, so a region of
/// the same shape (the same pulse generator on another clock branch, or
/// another stem of the same branch whose path to it has the same shape) gets
/// the same answer: see [`ReconvMemo`].
#[derive(Clone, Debug, PartialEq)]
struct ModeSims {
    binary_modes: usize,
    dep_modes: usize,
    pulses: Vec<Pulse>,
    /// Side-input assignments (bit j = side input j) of the modes that pulse.
    pulse_modes: Vec<usize>,
    arrivals: Vec<(u32, u32)>,
    unsettled: bool,
}

/// [`ModeSims`] by region shape: a 128-bit hash of the region with its nets
/// numbered in a fixed order (stem, output, side inputs, then as the region's
/// CCCs list them) and each CCC's truth table. Tables are told apart by
/// address, so the memo holds them (an address is never reused while held).
#[derive(Default)]
pub struct ReconvMemo {
    map: latchfind::fx::FxHashMap<u128, ModeSims>,
    pins: latchfind::fx::FxHashMap<usize, std::sync::Arc<latchfind::circuit::Table>>,
    /// Lookups answered from the memo, and regions simulated.
    pub hits: usize,
    pub misses: usize,
}

/// Entries kept before a [`ReconvMemo`] starts over (a few hundred bytes each).
const RECONV_MEMO_MAX: usize = 100_000;

pub struct Detector<'a> {
    ckt: &'a Circuit,
    g: &'a Graph,
    rep: &'a Report,
    opt: Options,
    stage: Vec<u32>,
    /// net -> (successor, polarity): latchfind's edges plus structural ones.
    succ: Vec<Vec<(u32, Pol)>>,
    /// net -> (predecessor, polarity).
    pred: Vec<Vec<(u32, Pol)>>,
    /// Reconvergence points examined from data stems, and data stems skipped
    /// once `Options::data_budget` was used up.
    data_used: std::cell::Cell<usize>,
    data_skipped: std::cell::Cell<usize>,
    /// Per root of `rep`: its nets are data here (see [`Detector::new_from_data`]).
    from_data: Vec<bool>,
    /// Per net: can reach a latch control (empty = every net); see [`Detector::with_ctrl`].
    ctrl: Vec<bool>,
    /// Loop results kept across searches, and a fingerprint of this circuit.
    loop_memo: Option<(&'a LoopMemo, u64)>,
    /// Region simulations kept across searches (see [`Detector::with_reconv_memo`]),
    /// else for this search only.
    reconv_memo: Option<&'a std::cell::RefCell<ReconvMemo>>,
    own_memo: std::cell::RefCell<ReconvMemo>,
    /// Simulate again every region the memo answers and panic on a difference
    /// (tests; see [`Detector::with_memo_check`]).
    check_memo: bool,
}

impl<'a> Detector<'a> {
    pub fn new(ckt: &'a Circuit, g: &'a Graph, rep: &'a Report, top: &[String], opt: Options) -> Detector<'a> {
        Self::new_from_data(ckt, g, rep, top, opt, vec![])
    }

    /// [`Detector::new`] where nets clocked by roots with `from_data[root]`
    /// (pulse roots made from data nets, found earlier in `--hier`) count as
    /// data nets, as in a flat run, which searches once with the TOP clocks:
    /// such a root clocking a block of logic does not make every net of it a
    /// clock stem.
    pub fn new_from_data(ckt: &'a Circuit, g: &'a Graph, rep: &'a Report, top: &[String], opt: Options, from_data: Vec<bool>) -> Detector<'a> {
        let is_clock = |n: u32| rep.clocks.get(&n).is_some_and(|c| c.root == MULTI || !from_data.get(c.root).copied().unwrap_or(false));
        // stage depth of clock-like nets from the TOP clocks
        let nn = ckt.flat.net_names.len();
        let mut stage = vec![u32::MAX; nn];
        let mut q = VecDeque::new();
        for t in top.iter().flat_map(|t| t.split(':')) {
            if let Some(n) = ckt.flat.net(t) {
                stage[n as usize] = 0;
                q.push_back(n);
            }
        }
        while let Some(x) = q.pop_front() {
            for &e in &ckt.out_adj[x as usize] {
                let to = ckt.edges[e].to;
                if stage[to as usize] == u32::MAX && is_clock(to) {
                    stage[to as usize] = stage[x as usize] + 1;
                    q.push_back(to);
                }
            }
        }
        // latchfind's edges come from single-input sensitivity. An input that only acts
        // together with its complement (TG mux select S and !S, tri-state EN/ENB) can get no
        // edge at all, so every other input -> output pair of a tabulated CCC is added as a
        // binate structural edge. The Boolean checks on the region decide what it means.
        let mut succ: Vec<Vec<(u32, Pol)>> = vec![vec![]; nn];
        let mut pred: Vec<Vec<(u32, Pol)>> = vec![vec![]; nn];
        let mut have: HashSet<(u32, u32)> = HashSet::new();
        for ed in &ckt.edges {
            if have.insert((ed.from, ed.to)) {
                succ[ed.from as usize].push((ed.to, ed.pol));
                pred[ed.to as usize].push((ed.from, ed.pol));
            }
        }
        for (c, cc) in ckt.cccs.iter().enumerate() {
            if ckt.tables[c].is_none() {
                continue;
            }
            for &o in &cc.outputs {
                for &i in &cc.inputs {
                    if i != o && have.insert((i, o)) {
                        succ[i as usize].push((o, Pol::Bin));
                        pred[o as usize].push((i, Pol::Bin));
                    }
                }
            }
        }
        Detector { ckt, g, rep, opt, stage, succ, pred, data_used: Default::default(), data_skipped: Default::default(), from_data, ctrl: vec![], loop_memo: None, reconv_memo: None, own_memo: Default::default(), check_memo: false }
    }

    /// (reconvergence points examined from data stems, data stems skipped
    /// because `Options::data_budget` ran out) of the last `run`.
    pub fn data_work(&self) -> (usize, usize) {
        (self.data_used.get(), self.data_skipped.get())
    }

    /// Search only from and to nets with `ctrl[n]` (nets that can reach a
    /// latch control): a pulse elsewhere controls no latch.
    pub fn with_ctrl(mut self, ctrl: Vec<bool>) -> Self {
        self.ctrl = ctrl;
        self
    }

    /// Reuse odd-loop toggle results from `memo` for circuits with the same
    /// `ckt_key` (the caller's fingerprint of the circuit: same nets and devices).
    pub fn with_loop_memo(mut self, memo: &'a LoopMemo, ckt_key: u64) -> Self {
        self.loop_memo = Some((memo, ckt_key));
        self
    }

    /// Keep region simulations in `memo` (shared by the searches of a run;
    /// see [`ReconvMemo`]).
    pub fn with_reconv_memo(mut self, memo: &'a std::cell::RefCell<ReconvMemo>) -> Self {
        self.reconv_memo = Some(memo);
        self
    }

    /// Tests: every region simulation the memo answers is simulated again and
    /// must agree (the memo is keyed by region shape, see [`ReconvMemo`]).
    pub fn with_memo_check(mut self) -> Self {
        self.check_memo = true;
        self
    }

    fn to_ctrl(&self, n: u32) -> bool {
        self.ctrl.get(n as usize).copied().unwrap_or(true)
    }

    /// A clock net for the search (see [`Detector::new_from_data`]).
    fn is_clock(&self, n: u32) -> bool {
        self.rep.clocks.get(&n).is_some_and(|c| c.root == MULTI || !self.from_data.get(c.root).copied().unwrap_or(false))
    }

    fn in_loop(&self, n: u32) -> bool {
        self.rep.loop_of[n as usize].is_some()
    }

    fn root_name(&self, n: u32) -> String {
        match self.rep.clocks.get(&n).filter(|_| self.is_clock(n)) {
            Some(c) if c.root != MULTI => self.rep.roots.get(c.root).cloned().unwrap_or_else(|| format!("?{}", c.root)),
            Some(_) => "multi".into(),
            None => "data".into(),
        }
    }

    fn name(&self, n: u32) -> String {
        self.ckt.flat.name(n).to_string()
    }

    pub fn run(&self) -> Vec<Finding> {
        let t = std::time::Instant::now();
        let mut v = self.open_loop();
        crate::stats::time(crate::stats::Step::OpenLoop, t);
        let t = std::time::Instant::now();
        v.extend(self.loops());
        crate::stats::time(crate::stats::Step::Loops, t);
        v
    }

    // ---------------- A/B ----------------
    fn open_loop(&self) -> Vec<Finding> {
        let ckt = self.ckt;
        let mut best: BTreeMap<u32, ((u8, u8, u8, u8, u32), Finding)> = BTreeMap::new();
        let nn = ckt.flat.net_names.len() as u32;
        let mut stems: Vec<(u32, usize)> = (0..nn)
            .filter(|&n| !self.in_loop(n) && !ckt.flat.is_supply[n as usize] && self.g.fanout[n as usize].len() >= 2)
            .filter_map(|n| {
                if self.is_clock(n) {
                    Some((n, self.opt.depth))
                } else if self.opt.data_depth > 0 {
                    Some((n, self.opt.data_depth))
                } else {
                    None
                }
            })
            .collect();
        // clock stems first: the data budget never cuts them (the kept finding per
        // net does not depend on this order: clock and data findings never tie)
        stems.sort_by_key(|&(n, _)| (!self.is_clock(n), n));
        // parity bits (0 = not reached) and depth of each net from the current
        // stem; `seen` lists the nets set, to clear them for the next stem
        let mut bitsm: Vec<u8> = vec![0; nn as usize];
        let mut depth: Vec<u32> = vec![u32::MAX; nn as usize];
        let mut seen: Vec<u32> = vec![];
        for &(s, max_depth) in &stems {
            if !self.to_ctrl(s) {
                continue;
            }
            let data = !self.is_clock(s);
            if data && self.opt.data_budget > 0 && self.data_used.get() >= self.opt.data_budget {
                self.data_skipped.set(self.data_skipped.get() + 1);
                continue;
            }
            for &x in &seen {
                bitsm[x as usize] = 0;
                depth[x as usize] = u32::MAX;
            }
            seen.clear();
            bitsm[s as usize] = 1;
            depth[s as usize] = 0;
            seen.push(s);
            let mut q = VecDeque::from([s]);
            while let Some(x) = q.pop_front() {
                let dx = depth[x as usize];
                if dx as usize >= max_depth || (x != s && self.in_loop(x)) {
                    continue;
                }
                let bx = bitsm[x as usize];
                for &(o, pol) in &self.succ[x as usize] {
                    let ob = bitsm[o as usize];
                    let od = depth[o as usize];
                    let nb = ob | compose(bx, pol);
                    let nd = od.min(dx + 1);
                    if nb != ob || nd != od {
                        if ob == 0 {
                            seen.push(o);
                        }
                        bitsm[o as usize] = nb;
                        depth[o as usize] = nd;
                        q.push_back(o);
                    }
                }
            }
            // in net order, as the kept finding per net does not depend on it
            // but the data budget does
            seen.sort_unstable();
            for &r in &seen {
                if r == s || self.in_loop(r) || !self.to_ctrl(r) {
                    continue;
                }
                let Some(c) = ckt.ccc_of[r as usize] else { continue };
                // (parity bits of the input, bits after the gate)
                let contrib: Vec<(u8, u8)> = self.pred[r as usize]
                    .iter()
                    .filter(|&&(f, _)| bitsm[f as usize] != 0 && (!self.in_loop(f) || f == s))
                    .map(|&(f, pol)| (bitsm[f as usize], compose(bitsm[f as usize], pol)))
                    .filter(|&(_, b)| b != 0)
                    .collect();
                let _ = c;
                if contrib.len() < 2 {
                    continue;
                }
                let all = contrib.iter().fold(0, |a, b| a | b.1);
                // First point where both parities meet: each branch arrives with one parity
                // (a binate gate such as a mux with the stem as select may create both),
                // so nets that merely inherit an earlier reconvergence are skipped.
                let opposite = all == 3 && contrib.iter().all(|&(b, _)| b != 3);
                let same = all != 3;
                if !(opposite || same) {
                    continue;
                }
                if data {
                    self.data_used.set(self.data_used.get() + 1);
                }
                crate::stats::reconv(data);
                if let Some(f) = self.reconv(s, r, &bitsm, opposite) {
                    // which stem to report for a net: a pulse under every side
                    // input first, then on more edges, then the nearest stem
                    let key = (rank(&f), f.from_clock as u8, f.condition.is_none() as u8, f.pulses.len() as u8, self.stage[s as usize].min(10_000));
                    let keep = match best.get(&r) {
                        Some((k, _)) => key > *k,
                        None => true,
                    };
                    if keep {
                        best.insert(r, (key, f));
                    }
                }
            }
        }
        best.into_values().map(|(_, f)| f).collect()
    }

    /// `fwd[n]`: parity bits of net `n` from stem `s` (0 = not reached).
    fn reconv(&self, s: u32, r: u32, fwd: &[u8], opposite: bool) -> Option<Finding> {
        let ckt = self.ckt;
        let mut cone: FxHashSet<u32> = FxHashSet::default();
        let mut st = vec![r];
        while let Some(x) = st.pop() {
            if x == s || !cone.insert(x) {
                continue;
            }
            for &(i, _) in &self.pred[x as usize] {
                if i == s || (fwd[i as usize] != 0 && !self.in_loop(i)) {
                    st.push(i);
                }
            }
        }
        let mut region: BTreeSet<usize> = cone.iter().filter_map(|&x| ckt.ccc_of[x as usize]).collect();
        let side_of = |region: &BTreeSet<usize>| -> Vec<u32> {
            let driven: FxHashSet<u32> = region.iter().flat_map(|&c| ckt.cccs[c].outputs.iter().copied()).collect();
            let mut v: Vec<u32> = vec![];
            for &c in region {
                for &i in &ckt.cccs[c].inputs {
                    if i != s && !driven.contains(&i) {
                        v.push(i);
                    }
                }
            }
            v.sort_unstable();
            v.dedup();
            v
        };
        // Pull small side logic into the region (a few stages), so that e.g. EN and
        // its inverted copy are one side input (a clock and its inverted copy too:
        // never set to opposite-impossible values), and tie-offs become constants.
        for _ in 0..4 {
            let mut grew = false;
            for x in side_of(&region) {
                if self.in_loop(x) {
                    continue;
                }
                let Some(c) = ckt.ccc_of[x as usize] else { continue };
                let cc = &ckt.cccs[c];
                if region.contains(&c) || cc.inputs.len() > 4 || cc.outputs.contains(&s) || ckt.tables[c].is_none() {
                    continue;
                }
                region.insert(c);
                grew = true;
            }
            if !grew {
                break;
            }
        }
        let side = side_of(&region);
        let region: Vec<usize> = region.into_iter().collect();
        let enumerate = side.len() <= self.opt.max_side;
        let combos = if enumerate { 1usize << side.len() } else { 1 };
        let tmax = 4 * self.opt.depth as u32 + 16;
        let key = self.region_key(s, r, &region, &side, opposite, enumerate, tmax);
        let memo = self.reconv_memo.unwrap_or(&self.own_memo);
        let known = memo.borrow().map.get(&key).cloned();
        let sims = match known {
            Some(m) => {
                memo.borrow_mut().hits += 1;
                if self.check_memo {
                    let fresh = self.mode_sims(s, r, &region, &side, enumerate, combos, tmax);
                    assert_eq!(m, fresh, "region memo differs from a simulation at net {}", self.name(r));
                }
                m
            }
            None => {
                let m = self.mode_sims(s, r, &region, &side, enumerate, combos, tmax);
                let mut mm = memo.borrow_mut();
                mm.misses += 1;
                if mm.map.len() >= RECONV_MEMO_MAX {
                    mm.map.clear();
                    mm.pins.clear();
                }
                for &c in &region {
                    if let Some(t) = &ckt.tables[c] {
                        mm.pins.entry(std::sync::Arc::as_ptr(t) as usize).or_insert_with(|| t.clone());
                    }
                }
                mm.map.insert(key, m.clone());
                m
            }
        };
        let ModeSims { binary_modes, dep_modes, pulses, pulse_modes, arrivals, unsettled } = sims;
        let mut enables: BTreeSet<String> = BTreeSet::new();
        let mut cond_sets: BTreeSet<Vec<(u32, bool)>> = BTreeSet::new();
        for &sa in &pulse_modes {
            let cond: Vec<String> = side.iter().enumerate().map(|(j, &n)| format!("{}={}", self.name(n), (sa >> j) & 1)).collect();
            enables.insert(cond.join(","));
            cond_sets.insert(side.iter().enumerate().map(|(j, &n)| (n, (sa >> j) & 1 == 1)).collect());
        }
        if binary_modes == 0 {
            // no side-input mode gave R a 0/1 value: branches of opposite parity meet,
            // so it may be a pulse generator; a root flagged `size_limited`
            // rather than nothing
            // only when a limit decided it: side inputs not enumerated (X), a
            // CCC without a table, a mode that did not settle; an X the logic
            // itself gives (a tri-state output while it is off) is an answer
            // ... and only where no clock already gets through (latchfind
            // carries the clock on: the latches there are found, a clock-select
            // mux is not a pulse)
            let limit = !enumerate || unsettled || region.iter().any(|&c| ckt.tables[c].is_none());
            if !opposite || !limit || self.rep.clocks.contains_key(&r) {
                return None;
            }
            return Some(Finding {
                kind: Kind::PulseGen,
                net: r,
                stem: Some(s),
                root: self.root_name(s),
                stem_stage: self.stage[s as usize],
                from_clock: self.is_clock(s),
                condition: None,
                cond: vec![],
                pulses: vec![],
                confidence: "unknown",
                detail: format!("{} side input(s), no mode with a 0/1 output: pulse not confirmed", side.len()),
                limited: true,
            });
        }
        let pulse_modes = enables.len();
        let conditional = !enables.is_empty() && pulse_modes < combos;
        let condition = conditional.then(|| enables.into_iter().collect::<Vec<_>>().join(" | "));
        let cond: Vec<Vec<(u32, bool)>> = if conditional { cond_sets.into_iter().collect() } else { vec![] };
        let mut detail = format!("{} side input(s)", side.len());
        if !pulses.is_empty() && dep_modes > 0 {
            detail += ", passes the stem through in the other modes (mode-dependent)";
        }
        if !enumerate {
            detail += " (not enumerated: X)";
        }
        // R7: branches of opposite parity meet and a stem edge makes a pulse on
        // the output (in some mode): a pulse generator, whatever its width
        let (kind, confidence) = if opposite && !pulses.is_empty() {
            (Kind::PulseGen, "high")
        } else if opposite && dep_modes == 0 {
            // no pulse under unit delays (equally long branches): not a root
            (Kind::RedundantNoPulse, "low")
        } else if opposite {
            (Kind::BinateLogic, "n/a")
        } else {
            if !arrivals.iter().any(|&(a, b)| a != b) {
                return None;
            }
            let d = arrivals.iter().map(|(a, b)| format!("rise->{a}, fall->{b}")).collect::<Vec<_>>().join("; ");
            detail += &format!(", arrival stages {d}");
            (Kind::AsymmetricDelay, "high")
        };
        Some(Finding {
            kind,
            net: r,
            stem: Some(s),
            root: self.root_name(s),
            stem_stage: self.stage[s as usize],
            from_clock: self.is_clock(s),
            condition,
            cond,
            pulses,
            confidence,
            detail,
            limited: !enumerate,
        })
    }

    /// The region with its nets numbered in a fixed order: stem, output,
    /// side inputs (in their order), then as the CCCs (in region order) list
    /// their inputs and outputs; each CCC by its table and its numbered pins.
    /// Two regions with equal keys simulate alike (see [`ModeSims`]).
    #[allow(clippy::too_many_arguments)]
    fn region_key(&self, s: u32, r: u32, region: &[usize], side: &[u32], opposite: bool, enumerate: bool, tmax: u32) -> u128 {
        use std::hash::{Hash, Hasher};
        let ckt = self.ckt;
        let mut local: latchfind::fx::FxHashMap<u32, u32> = latchfind::fx::FxHashMap::default();
        let id = |n: u32, local: &mut latchfind::fx::FxHashMap<u32, u32>| -> u64 {
            let k = local.len() as u32;
            *local.entry(n).or_insert(k) as u64
        };
        let mut v: Vec<u64> = vec![opposite as u64, enumerate as u64, tmax as u64, side.len() as u64, region.len() as u64];
        v.push(id(s, &mut local));
        v.push(id(r, &mut local));
        for &n in side {
            v.push(id(n, &mut local));
        }
        for &c in region {
            let cc = &ckt.cccs[c];
            v.push(ckt.tables[c].as_ref().map(|t| std::sync::Arc::as_ptr(t) as usize as u64).unwrap_or(u64::MAX));
            v.push(cc.inputs.len() as u64);
            for &n in &cc.inputs {
                v.push(id(n, &mut local));
            }
            v.push(cc.outputs.len() as u64);
            for &n in &cc.outputs {
                v.push(id(n, &mut local));
            }
        }
        let mut a = std::collections::hash_map::DefaultHasher::new();
        let mut b = std::collections::hash_map::DefaultHasher::new();
        0x5a5au16.hash(&mut a);
        0xa5a5_a5a5_a5a5u64.hash(&mut b);
        v.hash(&mut a);
        v.hash(&mut b);
        ((a.finish() as u128) << 64) | b.finish() as u128
    }

    /// Per side-input assignment ("mode"): is R's steady state independent of
    /// the stem, and does a stem edge produce a pulse on R?
    #[allow(clippy::too_many_arguments)]
    fn mode_sims(&self, s: u32, r: u32, region: &[usize], side: &[u32], enumerate: bool, combos: usize, tmax: u32) -> ModeSims {
        let ckt = self.ckt;
        let settle = |sv: Val, sa: usize| -> Option<Sim> {
            let mut sim = Sim::new(ckt, self.g, region);
            let mut ch = vec![(s, sv)];
            for (j, &n) in side.iter().enumerate() {
                ch.push((n, if enumerate { Val::from_bit((sa >> j) & 1 == 1) } else { Val::X }));
            }
            sim.run(&ch, tmax).settled.then_some(sim)
        };
        let mut binary_modes = 0usize;
        let mut dep_modes = 0usize;
        let mut pulses: Vec<Pulse> = vec![];
        let mut pulse_modes: BTreeSet<usize> = BTreeSet::new();
        let mut arrivals: Vec<(u32, u32)> = vec![];
        // a mode that did not settle (a limit, not an answer)
        let mut unsettled = false;
        for sa in 0..combos {
            let (Some(s0), Some(s1)) = (settle(Val::Zero, sa), settle(Val::One, sa)) else {
                unsettled = true;
                continue;
            };
            let (r0, r1) = (s0.get(r), s1.get(r));
            if !r0.is_bin() || !r1.is_bin() {
                continue;
            }
            binary_modes += 1;
            let dep = r0 != r1;
            if dep {
                dep_modes += 1;
            }
            let mut arr = (0, 0);
            for (edge, mut sim, to) in [(Edge::Rise, s0, Val::One), (Edge::Fall, s1, Val::Zero)] {
                let init = sim.get(r);
                let tr = sim.run(&[(s, to)], tmax);
                let w = tr.waveform(r, init);
                let last = w.last().unwrap().0;
                match edge {
                    Edge::Rise => arr.0 = last,
                    Edge::Fall => arr.1 = last,
                }
                if let (false, Some((level, start, width))) = (dep, pulse_of(&w, init)) {
                    if !pulses.iter().any(|p| p.edge == edge) {
                        pulses.push(Pulse { edge, level, start, width });
                    }
                    if enumerate && !side.is_empty() {
                        pulse_modes.insert(sa);
                    }
                }
            }
            if dep {
                arrivals.push(arr);
            }
        }
        ModeSims { binary_modes, dep_modes, pulses, pulse_modes: pulse_modes.into_iter().collect(), arrivals, unsettled }
    }

    // ---------------- C ----------------
    fn loops(&self) -> Vec<Finding> {
        let ckt = self.ckt;
        let mut out = vec![];
        for (li, l) in self.rep.loops.iter().enumerate() {
            let touches_clock = l.nets.iter().any(|n| self.is_clock(*n) || self.rep.reach_top[*n as usize]);
            let (even, odd, complete) = cycle_parities(ckt, self.rep, li);
            if !odd || l.divider {
                continue; // storage (incl. clocked counters / dividers): latchfind's business
            }
            let in_loop: HashSet<u32> = l.nets.iter().copied().collect();
            let loop_cccs: BTreeSet<usize> = l.nets.iter().filter_map(|&n| ckt.ccc_of[n as usize]).collect();
            let mut up: BTreeSet<usize> = BTreeSet::new();
            let mut frontier: Vec<u32> = loop_cccs
                .iter()
                .flat_map(|&c| ckt.cccs[c].inputs.clone())
                .filter(|i| !in_loop.contains(i))
                .collect();
            for _ in 0..self.opt.depth {
                let mut next = vec![];
                for x in frontier.drain(..) {
                    if self.in_loop(x) {
                        continue;
                    }
                    if let Some(c) = ckt.ccc_of[x as usize] {
                        if !loop_cccs.contains(&c) && up.insert(c) {
                            next.extend(ckt.cccs[c].inputs.iter().copied());
                        }
                    }
                }
                frontier = next;
                if frontier.is_empty() {
                    break;
                }
            }
            let region: Vec<usize> = loop_cccs.iter().chain(up.iter()).copied().collect();
            let driven: HashSet<u32> = region.iter().flat_map(|&c| ckt.cccs[c].outputs.clone()).collect();
            let bnd: Vec<u32> = region
                .iter()
                .flat_map(|&c| ckt.cccs[c].inputs.clone())
                .filter(|i| !driven.contains(i))
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect();
            let base = format!(
                "loop of {} nets, cycles even={even} odd={odd}{}",
                l.nets.len(),
                if complete { "" } else { " (enumeration capped)" }
            );
            let mk = |kind, net, detail: String, pulses, confidence, stem: Option<u32>| Finding {
                kind,
                net,
                stem,
                root: stem.map(|s| self.root_name(s)).unwrap_or_default(),
                stem_stage: stem.map(|s| self.stage[s as usize]).unwrap_or(u32::MAX),
                from_clock: stem.is_some_and(|s| self.is_clock(s)),
                condition: None,
                cond: vec![],
                pulses,
                confidence,
                detail,
                limited: !complete,
            };
            if bnd.len() > self.opt.max_side {
                if touches_clock {
                    let mut f = mk(Kind::OddLoopStable, l.nets[0], base + ", too many boundary inputs", vec![], "unknown", None);
                    f.limited = true;
                    out.push(f);
                }
                continue;
            }
            let upv: Vec<usize> = up.iter().copied().collect();
            let memo_key = self.loop_memo.map(|(_, ck)| {
                use std::hash::{Hash, Hasher};
                let mut h = std::collections::hash_map::DefaultHasher::new();
                ck.hash(&mut h);
                l.nets.hash(&mut h);
                region.hash(&mut h);
                // the region's logic itself (a level built with other rail values
                // from its parent has the same nets but other tables)
                for &c in &region {
                    ckt.cccs[c].inputs.hash(&mut h);
                    ckt.cccs[c].outputs.hash(&mut h);
                    ckt.tables[c].as_ref().map(|t| &t.vals).hash(&mut h);
                }
                for &b in &bnd {
                    (b, self.is_clock(b)).hash(&mut h);
                }
                h.finish()
            });
            let known = memo_key.and_then(|k| self.loop_memo.and_then(|(m, _)| m.borrow().get(&k).cloned()));
            let LoopCore { osc_when, best } = match known {
                Some(c) => c,
                None => {
                    let c = self.toggle_loop(l, &region, &upv, &bnd);
                    if let (Some(k), Some((m, _))) = (memo_key, self.loop_memo) {
                        let mut m = m.borrow_mut();
                        if m.len() >= 4096 {
                            m.clear();
                        }
                        m.insert(k, c.clone());
                    }
                    c
                }
            };
            if !osc_when.is_empty() {
                out.push(mk(
                    Kind::Oscillator,
                    l.nets[0],
                    format!("{base}, oscillates when {}", osc_when.join(" | ")),
                    vec![],
                    "high",
                    None,
                ));
            } else if let Some((p, x, b)) = best {
                out.push(mk(
                    Kind::OneShot,
                    x,
                    format!("{base}, never oscillates for constant inputs, triggered by {}", self.name(b)),
                    vec![p],
                    if even { "high" } else { "medium" },
                    Some(b),
                ));
            } else if touches_clock {
                out.push(mk(Kind::OddLoopStable, l.nets[0], base, vec![], "unknown", None));
            }
        }
        out
    }

    /// Toggle search on one odd loop: settle it for every boundary assignment
    /// (from several loop patterns and delay seeds), then toggle each clock
    /// input and look for a pulse on the loop nets.
    fn toggle_loop(&self, l: &latchfind::analysis::Loop, region: &[usize], upv: &[usize], bnd: &[u32]) -> LoopCore {
        let ckt = self.ckt;
        {
            let patterns = init_patterns(l.nets.len());
            let settle = |assign: usize, pat: &[bool], seed: u64| -> Option<Sim> {
                let mut sim = Sim::new(ckt, self.g, upv);
                if seed != 0 {
                    let mut x = seed;
                    for &c in region {
                        x ^= x << 13;
                        x ^= x >> 7;
                        x ^= x << 17;
                        sim.delay.insert(c, 1 + (x % 3) as u32);
                    }
                }
                let ch: Vec<(u32, Val)> =
                    bnd.iter().enumerate().map(|(j, &n)| (n, Val::from_bit((assign >> j) & 1 == 1))).collect();
                sim.run(&ch, 4 * self.opt.depth as u32);
                for (i, &x) in l.nets.iter().enumerate() {
                    sim.vals.insert(x, Val::from_bit(pat[i]));
                }
                sim.region = region.iter().copied().collect();
                sim.run(&[], 400).settled.then_some(sim)
            };
            let mut osc_when: Vec<String> = vec![];
            let mut best: Option<(Pulse, u32, u32)> = None; // pulse, loop net, trigger
            for a in 0..(1usize << bnd.len()) {
                let mut stable: Option<Sim> = None;
                let mut osc = false;
                for p in &patterns {
                    let mut any = false;
                    for seed in [0u64, 0x2545F4914F6CDD1D, 0x9E3779B97F4A7C15, 0xD1B54A32D192ED03, 0x5851F42D4C957F2D] {
                        if let Some(sm) = settle(a, p, seed) {
                            any = true;
                            if stable.is_none() && l.nets.iter().all(|&x| sm.get(x).is_bin()) {
                                let mut sm = sm;
                                sm.delay.clear();
                                stable = Some(sm);
                            }
                            break;
                        }
                    }
                    if !any {
                        osc = true;
                        break;
                    }
                }
                if osc {
                    osc_when.push(
                        bnd.iter().enumerate().map(|(j, &n)| format!("{}={}", self.name(n), (a >> j) & 1)).collect::<Vec<_>>().join(","),
                    );
                    continue;
                }
                let Some(sm) = stable else { continue };
                for (j, &b) in bnd.iter().enumerate() {
                    if !self.is_clock(b) {
                        continue;
                    }
                    let mut sim = sm.clone();
                    if !sim.run(&[], 400).settled {
                        continue;
                    }
                    let base_v = sim.vals.clone();
                    let from = (a >> j) & 1 == 1;
                    let tr = sim.run(&[(b, Val::from_bit(!from))], 400);
                    if !tr.settled {
                        continue;
                    }
                    for &x in &l.nets {
                        let init = base_v.get(&x).copied().unwrap_or(Val::X);
                        if let Some((level, start, width)) = pulse_of(&tr.waveform(x, init), init) {
                            let edge = if from { Edge::Fall } else { Edge::Rise };
                            if best.as_ref().is_none_or(|(p, _, _)| width > p.width) {
                                best = Some((Pulse { edge, level, start, width }, x, b));
                            }
                        }
                    }
                }
            }
            LoopCore { osc_when, best }
        }
    }
}

fn rank(f: &Finding) -> u8 {
    match (f.kind, f.confidence) {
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
        v.push(
            (0..n)
                .map(|_| {
                    x ^= x << 13;
                    x ^= x >> 7;
                    x ^= x << 17;
                    x & 1 == 1
                })
                .collect(),
        );
    }
    v
}

/// Enumerate simple cycles of loop `li` (capped): (has even cycle, has odd cycle, complete).
pub fn cycle_parities(ckt: &Circuit, rep: &Report, li: usize) -> (bool, bool, bool) {
    let nets = &rep.loops[li].nets;
    let pos: BTreeMap<u32, usize> = nets.iter().enumerate().map(|(i, &x)| (x, i)).collect();
    let adj: Vec<Vec<(usize, Pol)>> = nets
        .iter()
        .map(|&x| {
            ckt.out_adj[x as usize]
                .iter()
                .map(|&e| &ckt.edges[e])
                .filter(|ed| pos.contains_key(&ed.to))
                .map(|ed| (pos[&ed.to], ed.pol))
                .collect()
        })
        .collect();
    let (mut even, mut odd) = (false, false);
    let mut budget: u64 = 200_000;
    for start in 0..nets.len() {
        let mut stack: Vec<(usize, usize, u8)> = vec![(start, 0, 1)];
        let mut onpath = vec![false; nets.len()];
        onpath[start] = true;
        while let Some(&mut (v, ref mut i, b)) = stack.last_mut() {
            if budget == 0 {
                return (even, odd, false);
            }
            budget -= 1;
            if *i >= adj[v].len() {
                onpath[v] = false;
                stack.pop();
                continue;
            }
            let (w, p) = adj[v][*i];
            *i += 1;
            let nb = compose(b, p);
            if w == start {
                even |= nb & 1 != 0;
                odd |= nb & 2 != 0;
                continue;
            }
            if w > start && !onpath[w] {
                onpath[w] = true;
                stack.push((w, 0, nb));
            }
        }
        if even && odd {
            break;
        }
    }
    (even, odd, true)
}

/// Extension helpers on latchfind's Val.
pub trait ValExt {
    fn from_bit(b: bool) -> Val;
    fn is_bin(self) -> bool;
    fn ch(self) -> char;
}

impl ValExt for Val {
    fn from_bit(b: bool) -> Val {
        if b {
            Val::One
        } else {
            Val::Zero
        }
    }
    fn is_bin(self) -> bool {
        matches!(self, Val::Zero | Val::One)
    }
    fn ch(self) -> char {
        match self {
            Val::Zero => '0',
            Val::One => '1',
            Val::X => 'X',
            Val::Z => 'Z',
        }
    }
}
