//! Loop / latch / clock analysis on top of `Circuit` (rules R4-R6, R8 of the
//! rule set the user approved on 2026-12-04; see the repo README).
//!
//! - Loops are the SCCs of the net graph. A loop with an even cycle (parity
//!   Even or Mixed) can store (R4); an odd one with no clock entering is a
//!   free oscillator (warned, never a root).
//! - Clocks (R5): from the `--clock` nets, a gate or loop output is a clock when
//!   moving one root's clock inputs together, with every other input held at
//!   each value, makes it go 0 and 1. A gate or loop whose inputs are one
//!   root's clocks only passes the clock unless its output is a fixed
//!   constant (an unknown value X counts as moving: a level shifter's fight,
//!   an oscillation). "One root's clocks only" means clocks that are all a
//!   function of one net ([`Clk::src`]: the root itself, or one gated clock
//!   net and its copies), so moving them together loses nothing: CK & D and
//!   CK & !D are not (a gated D latch).
//!   A loop whose output repeats every 2 or more clock periods (any period:
//!   a divider, a FIFO pointer ring) is a divider: its nets get a root of
//!   their own.
//! - Latches (R6): a loop that can store with a clock entering. Not a latch
//!   when its inputs are one root's clocks only and it follows that clock
//!   (level shifter, SR pulse generator: the clock is an input, not a
//!   control). Also a net with no loop that floats in one clock phase and
//!   follows its data in the other (dynamic latch).
//! - What cannot be decided (R8: a gate group without a table, a loop too wide
//!   to simulate, a black box) passes clocks with unknown phase and is listed
//!   for review.
//!
//! Device sizes and fight resolution are never used: every MOS is equally
//! strong and a fight is X.

use crate::circuit::{Circuit, Pol, Val};
use crate::fx::{FxHashMap as HashMap, FxHashSet as HashSet};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

/// A loop with more held (non-clock) inputs than this, or more nets than
/// [`MAX_LOOP_NETS`], is not simulated (R8: undecided).
pub const MAX_HELD_INPUTS: usize = 12;
pub const MAX_LOOP_NETS: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Parity {
    Even,
    Odd,
    Mixed,
}

#[derive(Debug, Clone, PartialEq)]
pub enum CoreClass {
    /// Data passes in one clock phase, loop holds in the other.
    TransparentLatch { root: usize, transparent_when: bool },
    /// Clocked, phase of transparency not decided (fight, several roots, no
    /// table).
    ClockedOther,
    UnclockedBistable,
}

#[derive(Debug, Clone)]
pub struct Core {
    pub nets: Vec<u32>,
    pub class: CoreClass,
    pub clock_inputs: Vec<u32>,
    /// A data input of this core is itself a clock of another root (phase detector, sync).
    pub samples_clock: bool,
}

#[derive(Debug, Clone)]
pub struct Loop {
    pub nets: Vec<u32>,
    pub parity: Parity,
    /// Inputs of the loop's CCCs that none of them drives (supplies left out).
    pub window_inputs: Vec<u32>,
    /// Odd only and no clock enters, or it does not settle with its clocks
    /// held: an oscillator (warned, never a root).
    pub oscillator: bool,
    /// Reached from a given clock through any logic.
    pub osc_from_top: bool,
    /// Its output repeats every 2 or more clock periods: a root of its own (`DIV<n>`).
    pub divider: bool,
    /// One root's clocks are its only inputs and it follows that clock (level
    /// shifter, SR pulse generator): the clock is an input, not a control, so
    /// it is not a latch.
    pub pass: bool,
    /// Too wide to simulate or without a table (R8): clocks entering pass on
    /// with unknown phase; latches in it carry a review code.
    pub undecided: bool,
    /// Odd, a clock enters, it settles, and some of its nets do not follow:
    /// they keep the clock with unknown phase (self-reset, one-shot); latches
    /// in it carry `self_timed_loop`.
    pub self_timed: bool,
    /// Has an even cycle (R4): its parity is not odd, or with its clocks held
    /// in one phase a part of it is a loop whose parity is not odd (the
    /// latches of a divider ring). Set after the clocks are known.
    pub even: bool,
    /// Those parts (see [`split_cores`]).
    pub cores: Vec<Core>,
}

impl Loop {
    /// Can store (an even cycle) and is not a clock-only pass stage.
    pub fn storage(&self) -> bool {
        self.even && !self.pass
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Clk {
    pub root: usize, // usize::MAX = several roots
    pub phase: Option<bool>,
    /// The one net this clock is a function of: [`UNGATED`] for the root
    /// itself, else the last net on the way from the root where another input
    /// entered (an enable, data: a gated clock). Clocks with the same `src`
    /// move together whatever the other inputs do; clocks with different ones
    /// need not (CK & D, CK & !D). R5 / R6 "the inputs are only one root's
    /// clocks": inputs with one `src`.
    pub src: u32,
}

/// [`Clk::src`] of a root's own clock.
pub const UNGATED: u32 = u32::MAX;
/// [`SrcBy`] keys: a CCC's evaluation (`| ccc index`), a seeded value; an
/// edge from one input net is keyed by that net.
const CCC_KEY: u64 = 1 << 40;
const LOOP_KEY: u64 = 1 << 41;
const SEED_KEY: u64 = u64::MAX;

/// `Clk::src` of each propagated net per source (a CCC evaluated with the
/// root's clocks, or an edge from one input net), the latest value of each:
/// see [`propagate`]. Most nets have one source, kept inline; a net with
/// several keeps a count per value (a hub net can have thousands).
struct SrcBy {
    one: Vec<(u64, u32)>,
    more: HashMap<u32, SrcMany>,
}

#[derive(Default)]
struct SrcMany {
    by: HashMap<u64, u32>,
    count: HashMap<u32, u32>,
}

impl SrcMany {
    fn set(&mut self, key: u64, src: u32) {
        if let Some(old) = self.by.insert(key, src) {
            if old == src {
                return;
            }
            let c = self.count.get_mut(&old).unwrap();
            *c -= 1;
            if *c == 0 {
                self.count.remove(&old);
            }
        }
        *self.count.entry(src).or_insert(0) += 1;
    }
    fn value(&self) -> Option<u32> {
        if self.count.len() == 1 {
            self.count.keys().next().copied()
        } else {
            None
        }
    }
}

const NO_SRC: u64 = u64::MAX - 1;
const GATED: u64 = u64::MAX - 2;

impl SrcBy {
    fn new(nn: usize) -> SrcBy {
        SrcBy { one: vec![(NO_SRC, 0); nn], more: HashMap::default() }
    }
    fn clear(&mut self) {
        self.one.iter_mut().for_each(|x| *x = (NO_SRC, 0));
        self.more.clear();
    }
    /// A source that gates net `o` at itself for good: its `src` is `o`
    /// whatever the others give.
    fn gate(&mut self, o: u32) -> Option<u32> {
        self.one[o as usize] = (GATED, 0);
        self.more.remove(&o);
        None
    }
    /// Source `key` of net `o` now gives `src`; `had`: the net's value before
    /// its first source. The net's `src`: the one value all its sources give,
    /// else None (several: gated at the net itself).
    fn set(&mut self, o: u32, key: u64, src: u32, had: Option<u32>) -> Option<u32> {
        let slot = &mut self.one[o as usize];
        if slot.0 == GATED {
            return None;
        }
        if slot.0 == NO_SRC {
            *slot = (key, src);
            match had {
                Some(h) if h != src => {
                    let m = self.more.entry(o).or_default();
                    m.set(SEED_KEY, h);
                    m.set(key, src);
                    return None;
                }
                _ => return Some(src),
            }
        }
        if let Some(m) = self.more.get_mut(&o) {
            m.set(key, src);
            return m.value();
        }
        if slot.0 == key {
            slot.1 = src;
            return Some(src);
        }
        let first = *slot;
        let m = self.more.entry(o).or_default();
        m.set(first.0, first.1);
        m.set(key, src);
        m.value()
    }
}

impl Clk {
    /// A root's own net (ungated).
    pub fn root(root: usize, phase: Option<bool>) -> Clk {
        Clk { root, phase, src: UNGATED }
    }
}

/// A clock root found by another analysis (e.g. a pulse generator output).
#[derive(Debug, Clone)]
pub struct Derived {
    pub net: u32,
    pub name: String,
    /// Clear the oscillator flag of the loop containing `net` (self-timed one-shot).
    pub clear_osc: bool,
}

pub struct Report {
    /// Nets seeded as roots (TOP clocks, derived roots); propagation never
    /// overwrites them.
    pub pinned: HashSet<u32>,
    pub loops: Vec<Loop>,
    pub loop_of: Vec<Option<usize>>,
    pub roots: Vec<String>,
    pub clocks: HashMap<u32, Clk>,
    pub reach_top: Vec<bool>,
    /// Clock-like nets that can float (precharged / dynamic nodes, tri-state clock
    /// drivers). Still clock-like (they pulse with the clock), flagged because their
    /// timing is margin-critical and they hold charge while floating.
    pub dynamic: HashSet<u32>,
    /// Dynamic nets held at a constant in one phase of their clock root
    /// (precharge): (root value, net value). Lets a dynamic latch whose
    /// precharged input comes from another cell (`--hier`) see it as fixed.
    pub pre: HashMap<u32, (bool, bool)>,
    /// Dynamic (charge-storage) latches: nets that float in one clock phase and
    /// follow their data in the other (dynamic TG / C2MOS latch, TSPC stage).
    pub dyn_latches: Vec<DynLatch>,
    /// Cross-coupled pairs with a clocked device on them inside CCCs too wide
    /// to tabulate (wide pass mux into a latch, bit-line sense amps with their
    /// cells): found structurally, reported as low-confidence candidates.
    pub opaque_latches: Vec<OpaqueLatch>,
    /// [`Seeds::edges`] by source net.
    pub box_edges: HashMap<u32, Vec<(u32, Pol)>>,
    /// [`Seeds::groups`], and their ids by input net.
    pub box_groups: Vec<EdgeGroup>,
    pub group_of: HashMap<u32, Vec<u32>>,
    /// [`Seeds::box_src`] by output net.
    pub box_src: HashMap<u32, Vec<BoxSrc>>,
    /// Nets whose clock came from a MOS channel (R5 source / drain, see
    /// `channel_clocks`), not from the gate evaluation.
    pub by_chan: HashSet<u32>,
}

/// A latch with no feedback loop: its output net holds charge while its clock
/// is in the hold phase.
#[derive(Debug, Clone)]
pub struct DynLatch {
    pub net: u32,
    pub root: usize,
    pub transparent_when: bool,
    /// Clock inputs of `root` that control it.
    pub ctrl: Vec<u32>,
    /// Inputs the net follows in the transparent phase.
    pub data: Vec<u32>,
}

/// See [`Report::opaque_latches`].
#[derive(Debug, Clone)]
pub struct OpaqueLatch {
    /// The cross-coupled pair.
    pub nets: [u32; 2],
    pub root: usize,
    /// From clocked pass devices into the pair (None: clocked only through its
    /// enable / tail, a sense amp).
    pub transparent_when: Option<bool>,
    pub ctrl: Vec<u32>,
    pub data: Vec<u32>,
}

pub const MULTI: usize = usize::MAX;

pub(crate) fn tarjan(adj: &[Vec<u32>]) -> Vec<Vec<u32>> {
    tarjan_with(adj.len(), |v| &adj[v], 1)
}

/// Strongly connected components of the graph on `0..n` with successors
/// `adj(v)`, in [`tarjan`]'s order; components smaller than `min` are
/// skipped (without building them: a big level has a singleton per net).
pub(crate) fn tarjan_with<'g>(n: usize, adj: impl Fn(usize) -> &'g [u32], min: usize) -> Vec<Vec<u32>> {
    let (mut index, mut low, mut on) = (vec![u32::MAX; n], vec![0u32; n], vec![false; n]);
    let (mut st, mut out, mut idx) = (vec![], vec![], 0u32);
    let mut call: Vec<(usize, usize)> = vec![];
    for s in 0..n {
        if index[s] != u32::MAX {
            continue;
        }
        index[s] = idx;
        low[s] = idx;
        idx += 1;
        st.push(s);
        on[s] = true;
        call.push((s, 0));
        while let Some(&(v, i)) = call.last() {
            let a = adj(v);
            if i < a.len() {
                call.last_mut().unwrap().1 += 1;
                let w = a[i] as usize;
                if index[w] == u32::MAX {
                    index[w] = idx;
                    low[w] = idx;
                    idx += 1;
                    st.push(w);
                    on[w] = true;
                    call.push((w, 0));
                } else if on[w] {
                    low[v] = low[v].min(index[w]);
                }
            } else {
                call.pop();
                if let Some(&(p, _)) = call.last() {
                    low[p] = low[p].min(low[v]);
                }
                if low[v] == index[v] {
                    // the component is the stack from `v` up, listed from the top
                    let pos = st.iter().rposition(|&x| x == v).unwrap();
                    for &w in &st[pos..] {
                        on[w] = false;
                    }
                    if st.len() - pos >= min {
                        out.push(st[pos..].iter().rev().map(|&w| w as u32).collect());
                    }
                    st.truncate(pos);
                }
            }
        }
    }
    out
}

fn combine(phase: Option<bool>, pol: Pol) -> Option<bool> {
    match pol {
        Pol::Pos => phase,
        Pol::Neg => phase.map(|p| !p),
        _ => None,
    }
}

pub fn analyze(ckt: &Circuit, top_clocks: &[String]) -> Result<Report, String> {
    analyze_with(ckt, top_clocks, &[])
}

/// Like `analyze`, plus extra clock roots found elsewhere (pulse generators, one-shots).
/// Each derived net starts a new root with phase +, and keeps it: clock propagation
/// from upstream never merges into it.
pub fn analyze_with(ckt: &Circuit, top_clocks: &[String], derived: &[Derived]) -> Result<Report, String> {
    let seeds = Seeds::from_specs(ckt, top_clocks)?;
    Ok(analyze_seeded(ckt, &seeds, derived))
}

/// Where clock propagation starts: root names, nets with their clock value, and
/// nets only known to be reached from a clock (for oscillator detection).
/// `--clock` specs give one root per spec; hierarchical analysis (`hier.rs`)
/// seeds a cell's ports with the clocks its parent sees there.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct Seeds {
    pub roots: Vec<String>,
    pub clocks: Vec<(u32, Clk)>,
    pub reach: Vec<u32>,
    /// Seeded clocks that can float (see `Report::dynamic`).
    pub dynamic: Vec<u32>,
    /// Seeded precharge values (see `Report::pre`).
    pub pre: Vec<(u32, (bool, bool))>,
    /// Extra signal edges (from, to, polarity) followed like device edges by
    /// clock propagation and reachability: `--hier` crosses closed children
    /// through their summaries this way, in the same traversal.
    pub edges: Vec<(u32, u32, Pol)>,
    /// Edges in bulk: every net of `ins` to every net of `outs` (a closed
    /// child whose outputs all depend on the same inputs: a decoder, a bus
    /// cell), kept as one group instead of ins x outs pairs.
    pub groups: Vec<EdgeGroup>,
    /// Nets a closed child drives with a clock of an input's root: their
    /// [`Clk::src`] from the child's analysis. A clock crossing a child by
    /// any other edge gets the output net as its `src`.
    pub box_src: Vec<(u32, BoxSrc)>,
    /// Nets whose clock is fixed: a TOP clock is its own root whatever else
    /// drives it (a bidirectional pad: DQS written by the output driver).
    /// Propagation never overwrites them.
    pub pinned: Vec<(u32, Clk)>,
}

/// See [`Seeds::box_src`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum BoxSrc {
    /// This `src`.
    Fixed(u32),
    /// That of the clock on this input net (the child passes it on).
    From(u32),
}

/// See [`Seeds::groups`].
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct EdgeGroup {
    pub ins: Vec<u32>,
    pub outs: Vec<u32>,
    pub pol: Pol,
}

impl Seeds {
    /// Group ids by input net.
    pub fn group_index(&self) -> HashMap<u32, Vec<u32>> {
        let mut m: HashMap<u32, Vec<u32>> = HashMap::default();
        for (g, e) in self.groups.iter().enumerate() {
            for &i in &e.ins {
                m.entry(i).or_default().push(g as u32);
            }
        }
        m
    }
}

impl Seeds {
    /// `CK_t:CK_c` = differential pair: one root, the second net inverted.
    pub fn from_specs(ckt: &Circuit, top_clocks: &[String]) -> Result<Seeds, String> {
        let mut s = Seeds::default();
        for spec in top_clocks {
            let mut parts = spec.split(':');
            let name = parts.next().unwrap_or("").to_string();
            s.roots.push(name.clone());
            let r = s.roots.len() - 1;
            let n = ckt.flat.net(&name).ok_or(format!("clock net {name} not found"))?;
            s.clocks.push((n, Clk::root(r, Some(false))));
            s.pinned.push((n, Clk::root(r, Some(false))));
            for comp in parts {
                let m = ckt.flat.net(comp).ok_or(format!("clock net {comp} not found"))?;
                s.clocks.push((m, Clk::root(r, Some(true))));
                s.pinned.push((m, Clk::root(r, Some(true))));
            }
        }
        Ok(s)
    }
}

/// Index of root `name`, added if new. A root this level creates (OSC, derived)
/// can already be a seed root of the same name: `--hier` seeds a level with the
/// roots it found in the previous round, so a child that passes one back keeps it.
fn root_index(roots: &mut Vec<String>, name: String) -> usize {
    match roots.iter().position(|r| *r == name) {
        Some(i) => i,
        None => {
            roots.push(name);
            roots.len() - 1
        }
    }
}

/// `analyze_with` from explicit seeds.
/// What does not depend on the seeds: the loops (SCCs of the logic graph),
/// their parity and window inputs. A `--hier` level is analyzed again for
/// each round of its children's outputs; this is computed once per level.
pub struct Structure {
    loops: Vec<Loop>,
    loop_of: Vec<Option<usize>>,
    /// [`split_cores`] per loop, with what it read: a level is analyzed once
    /// per round with the same structure, and a loop's cores depend only on
    /// the clocks (root, phase) on the inputs of its CCCs.
    cores: std::cell::RefCell<HashMap<usize, CoreMemo>>,
}

struct CoreMemo {
    /// Inputs of the loop's CCCs.
    inputs: Vec<u32>,
    /// Their clocks when `cores` was found.
    key: Vec<Option<(usize, Option<bool>)>>,
    cores: Vec<Core>,
}

impl Structure {
    pub fn new(ckt: &Circuit) -> Structure {
        let nn = ckt.flat.net_names.len();
        // loops are cut at nets a flat build puts in an opaque CCC through
        // closed children or outside this cell (`Circuit::hint_analog`), as
        // that CCC cuts them there
        // successors per net in one array (a big level has a few hundred
        // thousand nets)
        let mut off: Vec<usize> = Vec::with_capacity(nn + 1);
        let mut to: Vec<u32> = Vec::with_capacity(ckt.edges.len());
        off.push(0);
        for n in 0..nn {
            if !ckt.hint_analog.get(n).copied().unwrap_or(false) {
                let k = to.len();
                to.extend(ckt.out_adj[n].iter().filter(|&&e| !ckt.influence_only[e]).map(|&e| ckt.edges[e].to));
                to[k..].sort_unstable();
                let mut w = k;
                for r in k..to.len() {
                    if r == k || to[r] != to[w - 1] {
                        to[w] = to[r];
                        w += 1;
                    }
                }
                to.truncate(w);
            }
            off.push(to.len());
        }
        let mut loops = vec![];
        let mut loop_of = vec![None; nn];
        // a net on its own CCC's gate (diode, mirror) is not a loop
        for comp in tarjan_with(nn, |v| &to[off[v]..off[v + 1]], 2) {
            let mut nets = comp;
            nets.sort();
            for &n in &nets {
                loop_of[n as usize] = Some(loops.len());
            }
            let window_inputs = window_inputs(ckt, &loop_cccs(ckt, &nets));
            loops.push(Loop {
                parity: parity(ckt, &nets),
                nets,
                window_inputs,
                oscillator: false,
                osc_from_top: false,
                divider: false,
                pass: false,
                undecided: false,
                self_timed: false,
                even: false,
                cores: vec![],
            });
        }
        Structure { loops, loop_of, cores: Default::default() }
    }
}

pub fn analyze_seeded(ckt: &Circuit, seeds: &Seeds, derived: &[Derived]) -> Report {
    analyze_structured(ckt, &Structure::new(ckt), seeds, derived, &mut SimCache::default())
}

/// `analyze_seeded` on a level whose `Structure` is already computed, with a
/// loop-simulation cache the caller keeps between analyses (see [`SimCache`]).
pub fn analyze_structured(ckt: &Circuit, st: &Structure, seeds: &Seeds, derived: &[Derived], sim: &mut SimCache) -> Report {
    let nn = ckt.flat.net_names.len();
    let loops = st.loops.clone();
    let loop_of = st.loop_of.clone();
    // ------------------------------------------------ reachability (any logic edge)
    let mut roots: Vec<String> = vec![];
    let mut clocks: HashMap<u32, Clk> = HashMap::default();
    let mut reach = vec![false; nn];
    let mut q = VecDeque::new();
    roots.extend(seeds.roots.iter().cloned());
    for &(n, c) in &seeds.clocks {
        let merged = match clocks.get(&n) {
            None => c,
            Some(old) => merge_clk(*old, c, n),
        };
        clocks.insert(n, merged);
    }
    for n in seeds.clocks.iter().map(|x| x.0).chain(seeds.reach.iter().copied()) {
        if !reach[n as usize] {
            reach[n as usize] = true;
            q.push_back(n);
        }
    }
    let mut extra: HashMap<u32, Vec<u32>> = HashMap::default();
    for &(a, b, _) in &seeds.edges {
        extra.entry(a).or_default().push(b);
    }
    let group_of = seeds.group_index();
    let mut fired = vec![false; seeds.groups.len()];
    while let Some(n) = q.pop_front() {
        let via_box = extra.get(&n).into_iter().flatten().map(|&t| t as usize);
        let mut via_grp: Vec<usize> = vec![];
        for &g in group_of.get(&n).into_iter().flatten() {
            if !std::mem::replace(&mut fired[g as usize], true) {
                via_grp.extend(seeds.groups[g as usize].outs.iter().map(|&t| t as usize));
            }
        }
        for t in ckt.out_adj[n as usize].iter().map(|&e| ckt.edges[e].to as usize).chain(via_box).chain(via_grp) {
            if !reach[t] {
                reach[t] = true;
                q.push_back(t as u32);
            }
        }
    }
    // ------------------------------------------------ roots found elsewhere (pulses)
    let mut pinned = HashSet::default();
    for &(n, c) in &seeds.pinned {
        clocks.insert(n, c);
        pinned.insert(n);
    }
    for d in derived {
        let r = root_index(&mut roots, d.name.clone());
        // a root on an odd loop (a ring): the whole ring carries it, phases
        // relative to the finding's net
        if let Some(li) = loop_of[d.net as usize].filter(|&li| loops[li].parity == Parity::Odd && !d.clear_osc) {
            let mut nets = loops[li].nets.clone();
            if let Some(p) = nets.iter().position(|&x| x == d.net) {
                nets.swap(0, p);
            }
            seed_loop_root(ckt, &nets, r, &mut clocks);
            pinned.extend(nets);
            continue;
        }
        clocks.insert(d.net, Clk::root(r, Some(false)));
        pinned.insert(d.net);
    }
    let dynamic: HashSet<u32> = seeds.dynamic.iter().copied().collect();
    let pre: HashMap<u32, (bool, bool)> = seeds.pre.iter().copied().collect();
    let mut box_edges: HashMap<u32, Vec<(u32, Pol)>> = HashMap::default();
    for &(a, b, p) in &seeds.edges {
        box_edges.entry(a).or_default().push((b, p));
    }
    let mut rep = Report {
        pinned,
        loops,
        loop_of,
        roots,
        clocks,
        reach_top: reach,
        dynamic,
        pre,
        dyn_latches: vec![],
        opaque_latches: vec![],
        box_edges,
        box_groups: seeds.groups.clone(),
        group_of: seeds.group_index(),
        box_src: seeds.box_src.iter().fold(HashMap::default(), |mut m, &(o, b)| {
            m.entry(o).or_insert_with(Vec::new).push(b);
            m
        }),
        by_chan: HashSet::default(),
    };
    // ------------------------------------------------ clock fixpoint (R5)
    // Loops are decided on the clocks of a whole pass, and a pass starts again
    // from the seeds with the loops' outputs of the pass before: a loop is
    // never decided on half its clock inputs (one that becomes a clock only
    // through another loop decided later in the same pass), so the result
    // does not depend on the order loops or clocks are found in, and a cell
    // analyzed with its context (`--hier`) gets what a flat run gets.
    let base_clocks = rep.clocks.clone();
    let base_dynamic = rep.dynamic.clone();
    let mut memo: HashMap<usize, (Vec<Option<Clk>>, std::rc::Rc<LoopResponse>)> = HashMap::default();
    let mut applied: Vec<Option<std::rc::Rc<LoopResponse>>> = vec![None; rep.loops.len()];
    let mut capped = true;
    let mut src_by = SrcBy::new(nn);
    // R5 source / drain only once the loops have nothing more
    let mut chan = false;
    for _ in 0..256 {
        // clocks with the loops' outputs fixed (only grows)
        for _ in 0..256 {
            propagate(ckt, &mut rep, &mut src_by);
            let b = opaque_clock_sources(ckt, &mut rep);
            if !b && !(chan && channel_clocks(ckt, &mut rep)) {
                break;
            }
        }
        let next = loops_decide(ckt, &mut rep, &mut memo, sim);
        if next == applied {
            if chan {
                capped = false;
                break;
            }
            chan = true;
            continue;
        }
        // a loop whose outputs only grew: the clocks so far stay true, so the
        // pass goes on from them (the same as starting again, cheaper)
        let grew = applied.iter().zip(&next).all(|(o, n)| match (o, n) {
            (None, _) => true,
            (Some(_), None) => false,
            (Some(o), Some(n)) => {
                o.divider == n.divider && o.follow.iter().all(|f| n.follow.iter().any(|g| g.0 == f.0 && g.1 == f.1 && g.2 == f.2))
            }
        });
        applied = next;
        if !grew {
            // roots made on the way (a black box output, `opaque_clock_sources`)
            // stay: their nets are pinned, nothing else gives them a clock
            let made: Vec<(u32, Clk)> =
                rep.pinned.iter().filter(|n| !base_clocks.contains_key(n)).filter_map(|&n| rep.clocks.get(&n).map(|c| (n, *c))).collect();
            rep.clocks = base_clocks.clone();
            rep.clocks.extend(made);
            rep.dynamic = base_dynamic.clone();
            rep.by_chan.clear();
            src_by.clear();
        }
        loops_apply(ckt, &mut rep, &applied, &mut src_by);
    }
    if capped {
        bump(&FIXPOINT_CAPPED, 1);
    }
    // ------------------------------------------------ loops: oscillators, latches (R4, R6)
    for li in 0..rep.loops.len() {
        let clocked = rep.loops[li].window_inputs.iter().any(|i| rep.clocks.contains_key(i));
        let l = &mut rep.loops[li];
        // an odd loop no clock enters, or one that oscillates with its clocks held
        l.oscillator = (l.parity == Parity::Odd && !clocked && !l.divider) || (l.oscillator && !l.divider);
        l.osc_from_top = l.nets.iter().any(|&n| rep.reach_top[n as usize]);
    }
    for d in derived.iter().filter(|d| d.clear_osc) {
        if let Some(li) = rep.loop_of[d.net as usize] {
            rep.loops[li].oscillator = false;
        }
    }
    // R4: the even cycles; with a clock entering, also the even parts left
    // when the clock is held in one phase
    for li in 0..rep.loops.len() {
        let l = &rep.loops[li];
        let clocked = l.window_inputs.iter().any(|i| rep.clocks.contains_key(i));
        if l.parity == Parity::Odd && !clocked {
            continue;
        }
        let odd = l.parity == Parity::Odd;
        let cores: Vec<Core> = split_cores_memo(ckt, st, &rep, li).into_iter().filter(|c| !odd || parity(ckt, &c.nets) != Parity::Odd).collect();
        let l = &mut rep.loops[li];
        l.even = !cores.is_empty();
        l.cores = if l.pass { vec![] } else { cores };
    }
    let dyn_nets: Vec<u32> = rep.dynamic.iter().copied().collect();
    for n in dyn_nets {
        if let Some(p) = precharge(ckt, &rep, n) {
            rep.pre.insert(n, p);
        }
    }
    rep.dyn_latches = dynamic_latches(ckt, &rep);
    rep.opaque_latches = opaque_latches(ckt, &rep);
    rep
}

/// Two clock values on one net: one root with one phase, else the phase (or
/// the root) is unknown. Two `src` give the net itself as the `src`.
pub fn merge_clk(old: Clk, new: Clk, at: u32) -> Clk {
    let src = if old.src == new.src { old.src } else { at };
    if old.root != new.root {
        // several roots: never the root itself
        Clk { root: MULTI, phase: None, src: if src == UNGATED { at } else { src } }
    } else if old.phase != new.phase {
        Clk { root: old.root, phase: None, src }
    } else {
        Clk { src, ..old }
    }
}


/// What moving one root's clocks does to a loop ([`loop_response`]).
#[derive(Debug, Default, PartialEq)]
struct LoopResponse {
    /// Loop nets that follow the clock: (net, root, phase relative to the
    /// root, `src`).
    follow: Vec<(u32, usize, Option<bool>, u32)>,
    /// Some loop net repeats every 2 or more clock periods (a divider).
    divider: bool,
    /// The loop's inputs are this root's clocks with one `src` only, and it
    /// follows them.
    pass: bool,
    /// Not simulated (R8).
    undecided: bool,
    /// Some run did not settle: an oscillator inside the loop.
    unsettled: bool,
    /// Odd, settles, and some net does not follow: it keeps the clock with
    /// unknown phase (a self-timed loop, `self_timed_loop`).
    self_timed: bool,
    /// Roots entering the loop.
    roots: Vec<usize>,
}

/// R5 / R6 on one loop. Its clock inputs are grouped by root (several roots
/// or an unknown root: one group `MULTI`). For each group, those inputs move
/// together, cycle after cycle until the loop's state repeats (at most
/// [`MAX_CYCLES`]; a clock input of unknown phase: each relative phase is
/// tried, at most 2^3 per group) while every other input of the loop's CCCs
/// is held at each of its values, from an all-0 and an all-1 start and from
/// the state left by one held input at its other value (a released reset).
/// The loop nets are read after each half cycle; over the repeating part a
/// net
/// - with the same value throughout does not follow;
/// - that alternates every half cycle follows the clock (phase from its value
///   while the root is 1);
/// - that repeats every 2 or more cycles makes the loop a divider;
/// - that is X, or no repeat within [`MAX_CYCLES`], or in a run that does not settle (an
///   oscillation inside the loop: the loop is also an oscillator, never a
///   root of its own, R4), follows (phase unknown) only when the loop's
///   inputs are the group's clocks alone, all with one [`Clk::src`] (a
///   level shifter's fight; sizes decide nothing). A loop that oscillates is
///   never a pass stage.
/// A loop with a CCC without a table, more than [`MAX_LOOP_NETS`] nets or more
/// than [`MAX_HELD_INPUTS`] held inputs is not simulated: `undecided`, and its
/// nets follow every entering root with unknown phase. A net whose run stops
/// before it knows (`GaveUp`: no repeat within [`MAX_CYCLES`], or the budget
/// spent) makes the loop `undecided` too, and follows with unknown phase.
fn loop_response(ckt: &Circuit, rep: &Report, li: usize, sim: &mut SimMemo) -> LoopResponse {
    let l = &rep.loops[li];
    let mut res = LoopResponse::default();
    let inputs = &l.window_inputs;
    let mut groups: Vec<(usize, Vec<(u32, Option<bool>)>)> = vec![];
    // per root: the one `src` of its inputs, or None (several)
    let mut src: HashMap<usize, Option<u32>> = HashMap::default();
    for &i in inputs {
        let Some(c) = rep.clocks.get(&i) else { continue };
        let ph = if c.root == MULTI { None } else { c.phase };
        let e = src.entry(c.root).or_insert(Some(c.src));
        if *e != Some(c.src) {
            *e = None;
        }
        match groups.iter_mut().find(|g| g.0 == c.root) {
            Some(g) => g.1.push((i, ph)),
            None => groups.push((c.root, vec![(i, ph)])),
        }
    }
    groups.sort_by_key(|g| g.0);
    res.roots = groups.iter().map(|g| g.0).collect();
    if groups.is_empty() {
        return res;
    }
    let w = loop_cccs(ckt, &l.nets);
    let too_wide = |g: &[(u32, Option<bool>)]| inputs.len() - g.len() > MAX_HELD_INPUTS;
    if w.is_empty()
        || w.iter().any(|&c| ckt.tables[c].is_none())
        || l.nets.len() > MAX_LOOP_NETS
        || groups.iter().any(|g| too_wide(&g.1))
    {
        res.undecided = true;
        let root = if groups.len() == 1 { groups[0].0 } else { MULTI };
        res.follow = l.nets.iter().map(|&n| (n, root, None, n)).collect();
        return res;
    }
    for (root, g) in &groups {
        // R5 / R6: the loop's inputs are this root's clocks with one `src`
        let one_src = src[root].filter(|_| g.len() == inputs.len());
        let clock_only = one_src.is_some();
        let unk: Vec<usize> = (0..g.len()).filter(|&k| g[k].1.is_none()).collect();
        let n = unk.len().min(4);
        let combos = if n == 0 { 1 } else { 1usize << (n - 1) };
        let mut follow: Vec<Option<Option<bool>>> = vec![None; l.nets.len()];
        let mut followed = false;
        for a in 0..combos {
            let list: Vec<(u32, bool)> = g
                .iter()
                .enumerate()
                .map(|(k, &(i, p))| match p {
                    Some(p) => (i, p),
                    None => (i, unk.iter().position(|&u| u == k).is_some_and(|x| x >= 1 && x < n && a >> (x - 1) & 1 == 1)),
                })
                .collect();
            let held: Vec<u32> = inputs.iter().copied().filter(|i| !list.iter().any(|(n, _)| n == i)).collect();
            let rr = match merge_held(ckt, rep, &w, &held, &list) {
                Some((wx, hx)) => simulate_memo(ckt, &wx, &l.nets, &hx, &list, sim),
                None => simulate_memo(ckt, &w, &l.nets, &held, &list, sim),
            };
            for &(j, kind) in rr.iter() {
                let p = match kind {
                    NetMove::Const => continue,
                    NetMove::Divides => {
                        res.divider = true;
                        continue;
                    }
                    NetMove::Follows(p) if n == 0 => Some(p),
                    NetMove::Follows(_) => None,
                    // the run stopped before it knew (no repeat within
                    // `MAX_CYCLES`, or the loop's budget ran out): not a
                    // reason to stop the clock here, so the net keeps it with
                    // unknown phase and the loop is listed for review
                    NetMove::GaveUp => {
                        res.undecided = true;
                        None
                    }
                    NetMove::Unknown if clock_only => None,
                    // an oscillation is an X too (R4: warned, no root of its own)
                    NetMove::Unsettled => {
                        res.unsettled = true;
                        if !clock_only {
                            continue;
                        }
                        None
                    }
                    NetMove::Unknown => continue,
                };
                followed = true;
                follow[j] = Some(match follow[j] {
                    None => p,
                    Some(q) if q == p => q,
                    Some(_) => None,
                });
            }
        }
        if clock_only && followed && !res.divider && !res.unsettled && !res.undecided {
            res.pass = true;
        }
        // an odd loop the clock enters that settles (self-reset, one-shot):
        // a net back at its value each half cycle may still pulse in between,
        // which unit delays cannot show, so it keeps the clock with unknown
        // phase (R5: the clock does not stop in a loop) and the loop is listed
        if l.parity == Parity::Odd && !res.divider && !res.unsettled {
            for (j, f) in follow.iter_mut().enumerate() {
                if f.is_none() && !rep.pinned.contains(&l.nets[j]) {
                    *f = Some(None);
                    res.self_timed = true;
                }
            }
        }
        for (j, f) in follow.into_iter().enumerate() {
            if let Some(p) = f {
                res.follow.push((l.nets[j], *root, if *root == MULTI { None } else { p }, one_src.unwrap_or(l.nets[j])));
            }
        }
    }
    res
}

/// Held inputs of a loop window that are gates of one another (`RS` and
/// `RSTB` with `RS = !RSTB`) are not independent: holding them apart
/// simulates states the circuit never reaches, and a reset released once
/// ([`simulate_loop`]'s third start) flips only one of them. Such a held net's
/// gate is taken into the window, its inputs held in its place, while that
/// adds no held input (an inverter or buffer chain, a gate of nets already
/// held). Only gates outside every loop, with a table, at least one input,
/// and no clock input or other loop's net among them (a source with no input,
/// such as a reference divider, stays held at both values).
/// Returns the wider window and its held inputs when they are fewer than
/// `held`, else None (the window as it was).
fn merge_held(ckt: &Circuit, rep: &Report, w: &[usize], held: &[u32], list: &[(u32, bool)]) -> Option<(Vec<usize>, Vec<u32>)> {
    if held.len() < 2 {
        return None;
    }
    let sup = &ckt.flat.is_supply;
    let mut ext: Vec<usize> = w.to_vec();
    let mut cur: BTreeSet<u32> = held.iter().copied().collect();
    loop {
        let mut changed = false;
        for h in cur.clone() {
            if !cur.contains(&h) || ext.len() >= w.len() + MAX_LOOP_NETS {
                continue;
            }
            let Some(c) = ckt.ccc_of[h as usize] else { continue };
            if ext.contains(&c) || ckt.tables[c].is_none() {
                continue;
            }
            let cc = &ckt.cccs[c];
            if cc.nets.iter().any(|&n| rep.loop_of[n as usize].is_some()) {
                continue;
            }
            let ins: Vec<u32> = cc.inputs.iter().copied().filter(|&i| !sup[i as usize] && !cc.nets.contains(&i)).collect();
            if ins.is_empty() || ins.iter().any(|i| rep.clocks.contains_key(i) || list.iter().any(|(n, _)| n == i)) {
                continue;
            }
            let inside = |i: u32| ext.iter().any(|&e| ckt.cccs[e].nets.contains(&i));
            // another loop's net is state of its own: it stays a held input
            if ins.iter().any(|&i| rep.loop_of[i as usize].is_some() && !inside(i)) {
                continue;
            }
            let mut next: BTreeSet<u32> = cur.iter().copied().filter(|n| !cc.nets.contains(n)).collect();
            for &i in &ins {
                if !inside(i) {
                    next.insert(i);
                }
            }
            if next.len() <= cur.len() {
                ext.push(c);
                cur = next;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    if cur.len() >= held.len() {
        return None;
    }
    ext.sort();
    Some((ext, cur.into_iter().collect()))
}

/// How one loop net moved over the last cycles of [`simulate_loop`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NetMove {
    Const,
    /// Alternates every half cycle; the value while the root is 1 is the
    /// inverse of this (phase `true` = inverted).
    Follows(bool),
    Divides,
    /// X, or no regular pattern.
    Unknown,
    /// The run stopped before its state repeated ([`MAX_CYCLES`]) or the
    /// loop's budget ([`MAX_HALF_CYCLES`]) ran out.
    GaveUp,
    /// The run did not settle in some half cycle.
    Unsettled,
}

/// [`simulate_loop`] results by the loop's wiring: the same cell repeated on a
/// level (a sense amp per bit line pair) is simulated once, and so is the same
/// cell analyzed again in another round or another clock context (`--hier`
/// re-analyzes a level per round and a master per context, which is where most
/// of the run's loop simulation would otherwise be repeated).
///
/// The key names each gate group by its truth table's address, so the cache
/// keeps that table alive (`keep`): a table freed and another allocated at the
/// same address would make a stale key match. Tables come from
/// [`crate::cache::CccCache`], which holds them for the whole run, so `keep`
/// usually adds one pointer per shape.
#[derive(Default)]
pub struct SimCache {
    map: HashMap<Vec<usize>, std::rc::Rc<Vec<(usize, NetMove)>>>,
    keep: HashMap<usize, std::sync::Arc<crate::circuit::Table>>,
    pub hits: usize,
    pub misses: usize,
}

/// Loop simulation done so far: wall time in microseconds, runs (one clock
/// sequence from one start), and cache hits. `--timing` prints these: on a big
/// netlist they say how much of the run is loop simulation and how much of it
/// the cache saved.
pub static SIM_USECS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
pub static SIM_RUNS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
pub static SIM_HITS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
pub static SIM_MISSES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn bump(c: &std::sync::atomic::AtomicU64, n: u64) {
    c.fetch_add(n, std::sync::atomic::Ordering::Relaxed);
}

/// Analyses whose clock fixpoint (clocks through loops, R5) still changed
/// after its 256 passes: clocks there may be incomplete ([`warn_capped`]).
pub static FIXPOINT_CAPPED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// stderr: a warning when some analysis stopped its clock fixpoint at the pass
/// limit (clocks and latches past it may be missing there).
pub fn warn_capped() {
    let n = FIXPOINT_CAPPED.load(std::sync::atomic::Ordering::Relaxed);
    if n > 0 {
        eprintln!("[warn] clock propagation through loops was still changing after 256 passes in {n} analysis(es): clocks and latches past those loops may be missing");
    }
}

/// `(seconds, runs, hits, misses)` of loop simulation so far.
pub fn sim_stats() -> (f64, u64, u64, u64) {
    let g = |c: &std::sync::atomic::AtomicU64| c.load(std::sync::atomic::Ordering::Relaxed);
    (g(&SIM_USECS) as f64 / 1e6, g(&SIM_RUNS), g(&SIM_HITS), g(&SIM_MISSES))
}

/// Entries kept; past this the cache starts over (a bound on its memory, not a
/// limit expected to be hit: one entry per loop shape and clock pattern).
const SIM_CACHE_MAX: usize = 1 << 18;

impl SimCache {
    fn get(&mut self, key: &[usize]) -> Option<std::rc::Rc<Vec<(usize, NetMove)>>> {
        match self.map.get(key) {
            Some(r) => {
                self.hits += 1;
                bump(&SIM_HITS, 1);
                Some(r.clone())
            }
            None => {
                self.misses += 1;
                bump(&SIM_MISSES, 1);
                None
            }
        }
    }
    fn insert(&mut self, key: Vec<usize>, tables: &[std::sync::Arc<crate::circuit::Table>], r: std::rc::Rc<Vec<(usize, NetMove)>>) {
        if self.map.len() >= SIM_CACHE_MAX {
            self.map.clear();
            self.keep.clear();
        }
        for t in tables {
            self.keep.entry(std::sync::Arc::as_ptr(t) as usize).or_insert_with(|| t.clone());
        }
        self.map.insert(key, r);
    }
}

type SimMemo = SimCache;

/// [`simulate_loop`] through `memo`. The key is everything the run depends
/// on: per CCC its shape (CCCs with one shape evaluate alike) and the slots
/// of its nets and inputs, in the slot order `simulate_loop` uses (held
/// inputs, clock inputs, then the CCCs' nets), the clock phases, the loop
/// nets' slots.
fn simulate_memo(ckt: &Circuit, w: &[usize], nets: &[u32], held: &[u32], list: &[(u32, bool)], memo: &mut SimMemo) -> std::rc::Rc<Vec<(usize, NetMove)>> {
    let mut slot: HashMap<u32, usize> = HashMap::default();
    for &i in held.iter().chain(list.iter().map(|(n, _)| n)) {
        let k = slot.len();
        slot.insert(i, k);
    }
    for &c in w {
        for &n in &ckt.cccs[c].nets {
            let k = slot.len();
            slot.entry(n).or_insert(k);
        }
    }
    let mut key: Vec<usize> = vec![held.len(), list.len()];
    let mut tables: Vec<std::sync::Arc<crate::circuit::Table>> = vec![];
    key.extend(list.iter().map(|&(_, p)| p as usize));
    for &c in w {
        let cc = &ckt.cccs[c];
        let Some(t) = ckt.tables[c].as_ref() else {
            let t0 = std::time::Instant::now();
            let r = std::rc::Rc::new(simulate_loop(ckt, w, nets, held, list));
            bump(&SIM_USECS, t0.elapsed().as_micros() as u64);
            return r;
        };
        key.push(std::sync::Arc::as_ptr(t) as usize);
        tables.push(t.clone());
        key.push(cc.nets.len());
        key.extend(cc.nets.iter().map(|n| slot[n]));
        key.push(cc.inputs.len());
        // an input outside the window's slots reads as X (`settle`'s `get`)
        key.extend(cc.inputs.iter().map(|n| slot.get(n).copied().unwrap_or(usize::MAX)));
    }
    key.extend(nets.iter().map(|n| slot[n]));
    if let Some(r) = memo.get(&key) {
        return r;
    }
    let t0 = std::time::Instant::now();
    let r = std::rc::Rc::new(simulate_loop(ckt, w, nets, held, list));
    bump(&SIM_USECS, t0.elapsed().as_micros() as u64);
    memo.insert(key, &tables, r.clone());
    r
}

/// Runs the loop's CCCs (`w`) with the clock inputs `list` (net, value when
/// the root is 0) moving and each assignment of `held`; per loop net and
/// run, how it moved (see [`loop_response`]).
///
/// A run goes until the state after a full clock cycle repeats (at most
/// [`MAX_CYCLES`]): from then on it repeats forever, so a net's move is read
/// over that repeating part, whatever its length (a divider by 5 or more, a
/// pointer ring). Starts: all 0 and all 1, and for each held input the state
/// the run ends in with that input at its other value (a reset or enable
/// released once: a one-hot ring loaded by its reset).
fn simulate_loop(ckt: &Circuit, w: &[usize], nets: &[u32], held: &[u32], list: &[(u32, bool)]) -> Vec<(usize, NetMove)> {
    let mut slot: HashMap<u32, usize> = HashMap::default();
    for &i in held.iter().chain(list.iter().map(|(n, _)| n)) {
        let k = slot.len();
        slot.insert(i, k);
    }
    let first_state = slot.len();
    for &c in w {
        for &n in &ckt.cccs[c].nets {
            if !slot.contains_key(&n) {
                let k = slot.len();
                slot.insert(n, k);
            }
        }
    }
    let nslots = slot.len();
    let loop_slots: Vec<usize> = nets.iter().map(|n| slot[n]).collect();
    let win = Window::new(ckt, w, &slot);
    let mut evals = EvalMemo::default();
    // per loop net, the kinds of move seen (each once: the caller merges
    // them as a set)
    let mut seen: Vec<Vec<NetMove>> = vec![vec![]; nets.len()];
    let nheld = held.len();
    let m = nets.len();
    // half cycles left for this loop (see `MAX_HALF_CYCLES`)
    let mut budget = MAX_HALF_CYCLES;
    // one run from `val` (held inputs set): per loop net its move, and the
    // state it ends in (None: it did not settle)
    let mut run = |mut val: Vec<Option<bool>>, budget: &mut usize| -> (Vec<NetMove>, Option<Vec<Option<bool>>>) {
        bump(&SIM_RUNS, 1);
        // state after each full cycle -> its cycle number
        let mut at: HashMap<Vec<Option<bool>>, usize> = HashMap::default();
        // loop net values after each half cycle, `m` per half cycle
        let mut trace: Vec<Option<bool>> = vec![];
        for cyc in 0..MAX_CYCLES {
            for r in [false, true] {
                if *budget == 0 {
                    return (vec![NetMove::GaveUp; m], None);
                }
                *budget -= 1;
                for (k, &(_, p)) in list.iter().enumerate() {
                    val[nheld + k] = Some(r ^ p);
                }
                if !settle(ckt, &win, &mut val, nslots - first_state, &mut evals) {
                    return (vec![NetMove::Unsettled; m], None);
                }
                trace.extend(loop_slots.iter().map(|&k| val[k]));
            }
            let state = val[first_state..].to_vec();
            if let Some(&c0) = at.get(&state) {
                // half cycles c0+1 ..= cyc repeat forever; t[1] is a value
                // while the root is 1
                let rep = &trace[2 * (c0 + 1) * m..];
                let n = rep.len() / m.max(1);
                let moves = (0..m)
                    .map(|j| {
                        let t = |i: usize| rep[i * m + j];
                        if (0..n).any(|i| t(i).is_none()) {
                            NetMove::Unknown
                        } else if (0..n).all(|i| t(i) == t(0)) {
                            NetMove::Const
                        } else if (0..n).all(|i| t(i) == t((i + 2) % n)) {
                            NetMove::Follows(t(1) == Some(false))
                        } else {
                            NetMove::Divides
                        }
                    })
                    .collect();
                return (moves, Some(val));
            }
            at.insert(state, cyc);
        }
        (vec![NetMove::GaveUp; m], Some(val))
    };
    let start = |v: u64, from: Option<&Vec<Option<bool>>>, init: bool| -> Vec<Option<bool>> {
        let mut val: Vec<Option<bool>> = match from {
            Some(f) => f.clone(),
            None => vec![Some(init); nslots],
        };
        for b in 0..nheld {
            val[b] = Some(v >> b & 1 == 1);
        }
        val
    };
    // A net that divides in one run makes the loop a divider, and a divider's
    // other moves are not used (`loop_response`): the rest is not run.
    let mut add = |moves: Vec<NetMove>| -> bool {
        for (j, mv) in moves.into_iter().enumerate() {
            if !seen[j].contains(&mv) {
                seen[j].push(mv);
            }
            if mv == NetMove::Divides {
                return true;
            }
        }
        false
    };
    let done = |seen: Vec<Vec<NetMove>>| -> Vec<(usize, NetMove)> { seen.into_iter().enumerate().flat_map(|(j, v)| v.into_iter().map(move |m| (j, m))).collect() };
    // end states of the uniform starts, per assignment and start
    let mut ends: Vec<[Option<Vec<Option<bool>>>; 2]> = vec![];
    for v in 0..1u64 << nheld {
        let mut e: [Option<Vec<Option<bool>>>; 2] = [None, None];
        for init in [false, true] {
            let (mv, end) = run(start(v, None, init), &mut budget);
            if add(mv) {
                drop(add);
                return done(seen);
            }
            e[init as usize] = end;
        }
        ends.push(e);
    }
    for v in 0..1u64 << nheld {
        let mut tried: Vec<Vec<Option<bool>>> = vec![];
        for b in 0..nheld {
            for e in ends[(v ^ 1 << b) as usize].iter().flatten() {
                let s = start(v, Some(e), false);
                if tried.contains(&s) {
                    continue;
                }
                let (mv, _) = run(s.clone(), &mut budget);
                tried.push(s);
                if add(mv) {
                    drop(add);
                    return done(seen);
                }
            }
        }
    }
    drop(add);
    done(seen)
}

/// Clock cycles a loop run goes before its state must repeat; beyond, its
/// nets read as unknown.
const MAX_CYCLES: usize = 256;

/// Half cycles one loop's whole simulation may run (every start of every held
/// assignment together). A wide loop that counts could otherwise cost
/// 2^12 assignments x starts x [`MAX_CYCLES`]; past this bound every net of
/// the loop reads as unknown, as in a run whose state never repeats, so the
/// loop keeps its clocks with unknown phase and is listed for review.
const MAX_HALF_CYCLES: usize = 1 << 20;

/// The window CCCs of one [`simulate_loop`], in slot terms: per CCC the
/// slots its evaluation reads (gates and sources with a slot; every other
/// net it reads is a rail or X, the same in every evaluation) and its outputs
/// (index in [`Circuit::eval`]'s result, slot).
struct Window {
    cccs: Vec<WinCcc>,
}

struct WinCcc {
    c: usize,
    reads: Vec<usize>,
    /// The net of each read slot.
    nets: Vec<u32>,
    outs: Vec<(usize, usize)>,
}

impl Window {
    fn new(ckt: &Circuit, w: &[usize], slot: &HashMap<u32, usize>) -> Window {
        let devs = &ckt.flat.devices;
        let sup = &ckt.flat.is_supply;
        let cccs = w
            .iter()
            .map(|&c| {
                let cc = &ckt.cccs[c];
                let mut reads: Vec<usize> = vec![];
                let mut nets: Vec<u32> = vec![];
                let mut read = |n: u32, gate: bool| {
                    if sup[n as usize] || (!gate && cc.local.contains_key(&n)) {
                        return;
                    }
                    if let Some(&k) = slot.get(&n) {
                        if !reads.contains(&k) {
                            reads.push(k);
                            nets.push(n);
                        }
                    }
                };
                for &d in &cc.devs {
                    let dv = &devs[d];
                    match dv.kind {
                        crate::cdl::DevKind::Mos => {
                            read(dv.pins[1], true);
                            read(dv.pins[0], false);
                            read(dv.pins[2], false);
                        }
                        crate::cdl::DevKind::Res => {
                            read(dv.pins[0], false);
                            read(dv.pins[1], false);
                        }
                        crate::cdl::DevKind::Cap => {}
                    }
                }
                let outs = cc.outputs.iter().map(|o| (cc.local[o], slot[o])).collect();
                WinCcc { c, reads, nets, outs }
            })
            .collect();
        Window { cccs }
    }
}

/// [`Circuit::eval`] results of one [`simulate_loop`] by window CCC and the
/// values it reads (two bits per read slot): a run evaluates the same few
/// input patterns over and over. Per output: 0 / 1, 2 = X, 3 = Z.
#[derive(Default)]
struct EvalMemo {
    map: HashMap<(u32, u128), Box<[u8]>>,
}

/// Reads with more slots than fit the key are evaluated every time.
const EVAL_KEY_SLOTS: usize = 64;

/// Relax the window CCCs to a settled state (one changed net at a time, in a
/// fixed order, with a rotation when one net keeps changing). False when it
/// does not settle.
fn settle(ckt: &Circuit, win: &Window, val: &mut [Option<bool>], state: usize, memo: &mut EvalMemo) -> bool {
    let w = &win.cccs;
    let mut start = 0usize;
    let mut last: (usize, u32) = (usize::MAX, 0);
    for _ in 0..64 * (state + 1) {
        let mut commit: Option<(usize, Option<bool>)> = None;
        'scan: for k in 0..w.len() {
            let wi = (start + k) % w.len();
            let wc = &w[wi];
            let fresh: Box<[u8]>;
            let cached = if wc.reads.len() <= EVAL_KEY_SLOTS {
                let mut key: u128 = 0;
                for &s in &wc.reads {
                    key = key << 2 | val[s].map_or(2, |b| b as u128);
                }
                match memo.map.get(&(wi as u32, key)) {
                    Some(r) => Some(&**r),
                    None => {
                        let r = eval_outs(ckt, wc, val);
                        Some(&**memo.map.entry((wi as u32, key)).or_insert(r))
                    }
                }
            } else {
                None
            };
            let out: &[u8] = match cached {
                Some(r) => r,
                None => {
                    fresh = eval_outs(ckt, wc, val);
                    &fresh
                }
            };
            for (oi, &(_, k)) in wc.outs.iter().enumerate() {
                let nv = match out[oi] {
                    1 => Some(true),
                    0 => Some(false),
                    3 => continue,
                    _ => None,
                };
                if val[k] != nv {
                    commit = Some((k, nv));
                    last = if last.0 == k { (k, last.1 + 1) } else { (k, 1) };
                    start = if last.1 >= 3 { wi + 1 } else { 0 };
                    break 'scan;
                }
            }
        }
        match commit {
            Some((k, nv)) => val[k] = nv,
            None => return true,
        }
    }
    false
}

/// One window CCC's outputs under `val` (codes as in [`EvalMemo`]).
fn eval_outs(ckt: &Circuit, wc: &WinCcc, val: &[Option<bool>]) -> Box<[u8]> {
    // every net the evaluation reads that has a slot is in `reads`; the
    // others read as X (supplies are handled by `eval`)
    let get = |n: u32| -> Option<bool> {
        if ckt.flat.is_supply[n as usize] {
            ckt.rail[n as usize]
        } else {
            wc.nets.iter().position(|&x| x == n).and_then(|i| val[wc.reads[i]])
        }
    };
    let r = ckt.eval(wc.c, &get);
    wc.outs
        .iter()
        .map(|&(l, _)| match r[l] {
            Val::Zero => 0,
            Val::One => 1,
            Val::X => 2,
            Val::Z => 3,
        })
        .collect()
}

/// [`loop_response`] of every loop a clock enters, on the clocks as they
/// are now (`memo`: per loop, the last inputs and response). Sets the loop
/// flags; a divider stays one (its own root's clocks come back on its inputs).
fn loops_decide(
    ckt: &Circuit,
    rep: &mut Report,
    memo: &mut HashMap<usize, (Vec<Option<Clk>>, std::rc::Rc<LoopResponse>)>,
    sim: &mut SimMemo,
) -> Vec<Option<std::rc::Rc<LoopResponse>>> {
    let mut out = vec![None; rep.loops.len()];
    for (li, slot) in out.iter_mut().enumerate() {
        let l = &rep.loops[li];
        if l.divider {
            *slot = memo.get(&li).map(|m| m.1.clone());
            continue;
        }
        let key: Vec<Option<Clk>> = l.window_inputs.iter().map(|i| rep.clocks.get(i).copied()).collect();
        if key.iter().all(|c| c.is_none()) {
            continue;
        }
        let r = match memo.get(&li) {
            Some((k, r)) if *k == key => r.clone(),
            _ => {
                let r = std::rc::Rc::new(loop_response(ckt, rep, li, sim));
                memo.insert(li, (key, r.clone()));
                r
            }
        };
        let l = &mut rep.loops[li];
        l.pass = r.pass;
        l.undecided = r.undecided;
        l.self_timed = r.self_timed;
        l.oscillator = r.unsettled;
        l.divider = r.divider;
        *slot = Some(r);
    }
    out
}

/// Puts the loops' outputs on the clocks: followers get the clock, a divider
/// gets a root of its own (`DIV<loop>`).
fn loops_apply(ckt: &Circuit, rep: &mut Report, applied: &[Option<std::rc::Rc<LoopResponse>>], src_by: &mut SrcBy) {
    for (li, r) in applied.iter().enumerate() {
        let Some(r) = r else { continue };
        if r.divider {
            let root = root_index(&mut rep.roots, format!("DIV{li}"));
            let nets = rep.loops[li].nets.clone();
            seed_loop_root(ckt, &nets, root, &mut rep.clocks);
            continue;
        }
        for &(n, root, phase, src) in &r.follow {
            if rep.pinned.contains(&n) {
                continue;
            }
            let nc = Clk { root, phase, src };
            let mut merged = match rep.clocks.get(&n) {
                None => nc,
                Some(old) => merge_clk(*old, nc, n),
            };
            let had = rep.clocks.get(&n).map(|c| c.src);
            merged.src = src_by.set(n, LOOP_KEY | li as u64, src, had).unwrap_or(n);
            if merged.root == MULTI && merged.src == UNGATED {
                merged.src = n;
            }
            rep.clocks.insert(n, merged);
        }
    }
}

/// Cap on data nets listed for one opaque candidate (a bit line's cells).
const OPAQUE_MAX_DATA: usize = 64;

/// See [`Report::opaque_latches`]. In each CCC without a truth table: net pairs
/// (a, b) where a device gated by a reaches b and one gated by b reaches a,
/// directly or through one stack node (inverter pair, tri-state feedback,
/// sense-amp pair). F = the other channel nodes of the devices gated by a or b (stack and
/// tail nodes). Clocked devices on a / b whose other side is outside F are pass
/// paths in (ctrl, data = their other side, transparent phase from their
/// type); clocked devices on F are enables (ctrl only). Unclocked pass devices
/// into a / b give the data of an enable-only pair (cells, column select).
fn opaque_latches(ckt: &Circuit, rep: &Report) -> Vec<OpaqueLatch> {
    let f = &ckt.flat;
    let sup = &f.is_supply;
    let mut out = vec![];
    if !ckt.tables.iter().any(|t| t.is_none()) {
        return out;
    }
    // MOS devices by gate and by (non-supply) channel terminal, all CCCs (the
    // pair's other half is often a gate of its own CCC): CSR arrays
    let nn = f.net_names.len();
    let csr = |keys: &dyn Fn(&crate::cdl::Device) -> Vec<u32>| -> (Vec<u32>, Vec<u32>) {
        let mut start = vec![0u32; nn + 1];
        for d in f.devices.iter().filter(|d| d.kind == crate::cdl::DevKind::Mos) {
            for k in keys(d) {
                start[k as usize + 1] += 1;
            }
        }
        for i in 0..nn {
            start[i + 1] += start[i];
        }
        let mut fill = start.clone();
        let mut v = vec![0u32; start[nn] as usize];
        for (di, d) in f.devices.iter().enumerate().filter(|(_, d)| d.kind == crate::cdl::DevKind::Mos) {
            for k in keys(d) {
                v[fill[k as usize] as usize] = di as u32;
                fill[k as usize] += 1;
            }
        }
        (start, v)
    };
    let (gs, gv) = csr(&|d| if sup[d.pins[1] as usize] { vec![] } else { vec![d.pins[1]] });
    let (cs, cv) = csr(&|d| [d.pins[0], d.pins[2]].into_iter().filter(|&t| !sup[t as usize]).collect());
    let by_gate = |n: u32| gv[gs[n as usize] as usize..gs[n as usize + 1] as usize].iter().map(|&d| d as usize);
    let by_chan = |n: u32| cv[cs[n as usize] as usize..cs[n as usize + 1] as usize].iter().map(|&d| d as usize);
    let other = |d: usize, t: u32| -> u32 {
        let p = &f.devices[d].pins;
        if p[0] == t {
            p[2]
        } else {
            p[0]
        }
    };
    // nets one or two channel steps from the devices gated by g
    let near = |g: u32| -> Vec<u32> {
        let mut v = vec![];
        for d in by_gate(g) {
            let p = &f.devices[d].pins;
            for t in [p[0], p[2]] {
                if sup[t as usize] {
                    continue;
                }
                v.push(t);
                // through a stack node only (tri-state feedback), not a tail
                // shared by several pairs
                if t != g && by_chan(t).count() == 2 {
                    v.extend(by_chan(t).filter(|&e| e != d).map(|e| other(e, t)));
                }
            }
        }
        v.retain(|&x| x != g && !sup[x as usize]);
        v.sort_unstable();
        v.dedup();
        v
    };
    let clk = |n: u32| rep.clocks.get(&n).is_some_and(|k| k.root != MULTI && k.phase.is_some());
    let mut pairs: Vec<[u32; 2]> = vec![];
    for (c, cc) in ckt.cccs.iter().enumerate() {
        if ckt.tables[c].is_some() {
            continue;
        }
        for &a in &cc.nets {
            if sup[a as usize] || gs[a as usize] == gs[a as usize + 1] {
                continue;
            }
            for b in near(a) {
                if gs[b as usize] != gs[b as usize + 1] && near(b).binary_search(&a).is_ok() {
                    pairs.push(if a < b { [a, b] } else { [b, a] });
                }
            }
        }
    }
    pairs.sort_unstable();
    pairs.dedup();
    for pr in pairs {
        let [a, b] = pr;
        let mut fset: HashSet<u32> = HashSet::default();
        for g in pr {
            for d in by_gate(g) {
                let p = &f.devices[d].pins;
                for t in [p[0], p[2]] {
                    if !sup[t as usize] && t != a && t != b {
                        fset.insert(t);
                    }
                }
            }
        }
        let (mut ctrl, mut data, mut cell_data) = (BTreeSet::new(), BTreeSet::new(), BTreeSet::new());
        let mut on_when: Vec<(u32, bool)> = vec![]; // (gate, device on when gate = this)
        for n in pr.iter().copied().chain(fset.iter().copied()) {
            for d in by_chan(n) {
                let g = f.devices[d].pins[1];
                if g == a || g == b {
                    continue;
                }
                let x = other(d, n);
                let into_pair = n == a || n == b;
                let outside = x != a && x != b && !fset.contains(&x) && !sup[x as usize];
                if clk(g) {
                    ctrl.insert(g);
                    if into_pair && outside {
                        data.insert(x);
                        if let Some(p) = ckt.is_p[d] {
                            on_when.push((g, !p));
                        }
                    }
                } else if into_pair && outside && !clk(x) {
                    cell_data.insert(x);
                }
            }
        }
        if ctrl.is_empty() {
            continue;
        }
        let cl: Vec<u32> = ctrl.iter().copied().collect();
        let Some((root, list)) = clock_condition(rep, &cl) else { continue };
        // root value that turns every clocked pass device into the pair on
        let tw = {
            let rs: Vec<bool> = on_when.iter().filter_map(|&(g, v)| list.iter().find(|x| x.0 == g).map(|&(_, ph)| v ^ ph)).collect();
            (!rs.is_empty() && rs.iter().all(|&r| r == rs[0])).then(|| rs[0])
        };
        if data.is_empty() {
            data = cell_data;
        }
        out.push(OpaqueLatch {
            nets: pr,
            root,
            transparent_when: tw,
            ctrl: list.iter().map(|x| x.0).collect(),
            data: data.into_iter().take(OPAQUE_MAX_DATA).collect(),
        });
    }
    out
}

/// A dynamic net driven to a constant by its clock inputs alone in one phase
/// of its root (TSPC / domino precharge): (root value, net value).
fn precharge(ckt: &Circuit, rep: &Report, n: u32) -> Option<(bool, bool)> {
    let k = rep.clocks.get(&n)?;
    let c = ckt.ccc_of[n as usize]?;
    let clk: Vec<u32> = ckt.cccs[c].inputs.iter().copied().filter(|i| rep.clocks.get(i).is_some_and(|k| k.root != MULTI && k.phase.is_some()) && !rep.dynamic.contains(i)).collect();
    let (root, list) = clock_condition(rep, &clk)?;
    if root != k.root {
        return None;
    }
    [false, true].into_iter().find_map(|r| const_under(ckt, n, usize::MAX, &assign(&list, r)).map(|v| (r, v)))
}

impl Report {
    /// Oscillators (odd loops no clock enters, loops that do not settle):
    /// never clock roots (R4). A
    /// clock source made inside (ring oscillator, PLL / DLL VCO) shows up here
    /// and can be passed as an extra `--clock`. Each as its sorted net list.
    pub fn free_oscillators(&self) -> Vec<&[u32]> {
        self.loops.iter().filter(|l| l.oscillator).map(|l| l.nets.as_slice()).collect()
    }
}

/// Value of net `j` forced by its driving CCC alone when the clocks in `fixed`
/// take their values (e.g. a precharged node during precharge), if constant.
fn const_under(ckt: &Circuit, j: u32, skip: usize, fixed: &[(u32, bool)]) -> Option<bool> {
    let cj = ckt.ccc_of[j as usize]?;
    if cj == skip {
        return None;
    }
    let t = ckt.tables[cj].as_ref()?;
    let cc = &ckt.cccs[cj];
    let oi = cc.outputs.iter().position(|&x| x == j)?;
    let fx: Vec<(usize, bool)> = fixed.iter().filter_map(|(n, v)| cc.inputs.iter().position(|x| x == n).map(|p| (p, *v))).collect();
    if fx.is_empty() {
        return None;
    }
    let no = cc.outputs.len();
    let mut val = None;
    for r in 0..1usize << cc.inputs.len() {
        if fx.iter().any(|&(p, v)| (r >> p & 1 == 1) != v) {
            continue;
        }
        let v = match t.vals[r * no + oi] {
            Val::Zero => false,
            Val::One => true,
            _ => return None,
        };
        if val.is_some_and(|x| x != v) {
            return None;
        }
        val = Some(v);
    }
    val
}

/// Dynamic latches: a CCC output outside any storage loop that floats for every
/// data value in one phase of a clock root (hold) and follows its data in the
/// other (transparent). Clocks of the root that are themselves dynamic
/// (precharged nodes) carry data and are not control; inputs driven to a
/// constant by the clock alone (TSPC precharge) are substituted per phase.
fn dynamic_latches(ckt: &Circuit, rep: &Report) -> Vec<DynLatch> {
    let mut out = vec![];
    for (c, cc) in ckt.cccs.iter().enumerate() {
        let Some(t) = &ckt.tables[c] else { continue };
        let clk: Vec<u32> = cc
            .inputs
            .iter()
            .copied()
            .filter(|i| rep.clocks.get(i).is_some_and(|k| k.root != MULTI && k.phase.is_some()) && !rep.dynamic.contains(i))
            .collect();
        if clk.is_empty() {
            continue;
        }
        let ni = cc.inputs.len();
        let no = cc.outputs.len();
        // every root of the clock inputs, the one with most inputs first: which
        // root is control must not depend on the order roots were numbered in
        // (`--hier` numbers a cell's roots by its ports), and a clock of another
        // root is data here (a clock sampled by a clock)
        let mut found = vec![false; no];
        for (root, list) in clock_conditions(rep, &clk) {
            // per phase: (mask, value) of the inputs fixed by the clock
            let fixed: Vec<(usize, usize)> = (0..2)
                .map(|r| {
                    let a = assign(&list, r == 1);
                    let (mut m, mut v) = (0usize, 0usize);
                    for (jj, &j) in cc.inputs.iter().enumerate() {
                        let b = if let Some(&(_, b)) = a.iter().find(|x| x.0 == j) {
                            Some(b)
                        } else if ckt.flat.is_supply[j as usize] {
                            None
                        } else {
                            const_under(ckt, j, c, &a).or_else(|| {
                                let &(pr, pv) = rep.pre.get(&j)?;
                                (pr == (r == 1) && rep.clocks.get(&j).is_some_and(|k| k.root == root)).then_some(pv)
                            })
                        };
                        if let Some(b) = b {
                            m |= 1 << jj;
                            if b {
                                v |= 1 << jj;
                            }
                        }
                    }
                    (m, v)
                })
                .collect();
            for (oi, &o) in cc.outputs.iter().enumerate() {
                if found[oi]
                    || ckt.flat.is_supply[o as usize]
                    || rep.loop_of[o as usize].is_some_and(|l| rep.loops[l].storage() || rep.loops[l].oscillator)
                {
                    continue;
                }
                let mut all_z = [true; 2];
                let mut data: [BTreeSet<u32>; 2] = [BTreeSet::new(), BTreeSet::new()];
                for (r, &(m, v)) in fixed.iter().enumerate() {
                    for row in 0..1usize << ni {
                        if row & m != v {
                            continue;
                        }
                        let a = t.vals[row * no + oi];
                        if a != Val::Z {
                            all_z[r] = false;
                        }
                        for jj in 0..ni {
                            if m >> jj & 1 == 1 || row >> jj & 1 == 1 {
                                continue;
                            }
                            let b = t.vals[(row | 1 << jj) * no + oi];
                            if matches!((a, b), (Val::Zero, Val::One) | (Val::One, Val::Zero)) {
                                data[r].insert(cc.inputs[jj]);
                            }
                        }
                    }
                }
                for h in 0..2 {
                    if all_z[h] && !all_z[1 - h] && !data[1 - h].is_empty() {
                        found[oi] = true;
                        out.push(DynLatch {
                            net: o,
                            root,
                            transparent_when: h == 0,
                            ctrl: list.iter().map(|x| x.0).collect(),
                            data: data[1 - h].iter().copied().collect(),
                        });
                    }
                }
            }
        }
    }
    out
}

/// Signed balance check: Even if every cycle has an even number of inversions.
fn parity(ckt: &Circuit, nets: &[u32]) -> Parity {
    let set: HashSet<u32> = nets.iter().copied().collect();
    let mut col: HashMap<u32, u8> = HashMap::default();
    let mut mixed = false;
    let mut nbr: HashMap<u32, Vec<(u32, u8)>> = HashMap::default();
    for &n in nets {
        for &e in &ckt.out_adj[n as usize] {
            let ed = &ckt.edges[e];
            if !set.contains(&ed.to) {
                continue;
            }
            let s = match ed.pol {
                Pol::Pos => 0,
                Pol::Neg => 1,
                _ => {
                    mixed = true;
                    continue;
                }
            };
            nbr.entry(ed.from).or_default().push((ed.to, s));
            nbr.entry(ed.to).or_default().push((ed.from, s));
        }
    }
    for &s in nets {
        if col.contains_key(&s) {
            continue;
        }
        col.insert(s, 0);
        let mut q = VecDeque::from([s]);
        while let Some(x) = q.pop_front() {
            let cx = col[&x];
            for &(y, sg) in nbr.get(&x).map(|v| v.as_slice()).unwrap_or(&[]) {
                match col.get(&y) {
                    None => {
                        col.insert(y, cx ^ sg);
                        q.push_back(y);
                    }
                    Some(&cy) if cy != cx ^ sg => return Parity::Odd,
                    _ => {}
                }
            }
        }
    }
    if mixed { Parity::Mixed } else { Parity::Even }
}

fn loop_cccs(ckt: &Circuit, nets: &[u32]) -> Vec<usize> {
    let mut v: Vec<usize> = nets.iter().filter_map(|&n| ckt.ccc_of[n as usize]).collect();
    v.sort();
    v.dedup();
    v
}

fn window_inputs(ckt: &Circuit, w: &[usize]) -> Vec<u32> {
    let produced: HashSet<u32> = w.iter().flat_map(|&c| ckt.cccs[c].nets.iter().copied()).collect();
    let mut s: BTreeSet<u32> = BTreeSet::new();
    for &c in w {
        for &i in &ckt.cccs[c].inputs {
            if !produced.contains(&i) && !ckt.flat.is_supply[i as usize] {
                s.insert(i);
            }
        }
    }
    s.into_iter().collect()
}

/// Root name prefixes of [`opaque_clock_sources`] (low confidence).
pub const BBOX_ROOT: &str = "BBOX";

///
/// True if any was added.
fn opaque_clock_sources(ckt: &Circuit, rep: &mut Report) -> bool {
    let f = &ckt.flat;
    let sup = &f.is_supply;
    let clk = |rep: &Report, n: u32| rep.clocks.get(&n).is_some_and(|k| k.root != MULTI);
    // Nets a pull-up / pull-down drives at this level: a MOS channel (or
    // resistor) path to a supply, through nets that only channels touch (a
    // series stack). A
    // channel that only passes the net on (a flop's D through a pass gate, a
    // TG into a latch) does not drive it: such a net is still undriven here.
    let mut chan: Option<HashMap<u32, Vec<u32>>> = None;
    let mut gate_of: Option<Vec<bool>> = None;
    let mut box_port: Option<Vec<bool>> = None;
    let mut add: Vec<(u32, &str)> = vec![];
    for &(_, inst) in &f.blackboxes {
        let ports = &f.instances[inst].ports;
        if !ports.iter().any(|&(_, p)| !sup[p as usize] && clk(rep, p)) {
            continue;
        }
        let chan = chan.get_or_insert_with(|| {
            // MOS channels and resistors (a driver through a series resistor)
            let mut m: HashMap<u32, Vec<u32>> = HashMap::default();
            for dv in &f.devices {
                let (a, b) = match dv.kind {
                    crate::cdl::DevKind::Mos => (dv.pins[0], dv.pins[2]),
                    crate::cdl::DevKind::Res => (dv.pins[0], dv.pins[1]),
                    crate::cdl::DevKind::Cap => continue,
                };
                if a != b {
                    m.entry(a).or_default().push(b);
                    m.entry(b).or_default().push(a);
                }
            }
            m
        });
        let gate_of = gate_of.get_or_insert_with(|| {
            let mut g = vec![false; f.net_names.len()];
            for dv in f.devices.iter().filter(|dv| dv.kind == crate::cdl::DevKind::Mos) {
                g[dv.pins[1] as usize] = true;
            }
            g
        });
        let box_port = box_port.get_or_insert_with(|| {
            let mut b = vec![false; f.net_names.len()];
            for &i in f.blackboxes.iter().map(|x| &x.1).chain(f.closed.iter()) {
                for &(_, p) in &f.instances[i].ports {
                    b[p as usize] = true;
                }
            }
            for &p in &f.top_ports {
                b[p as usize] = true;
            }
            b
        });
        let mos_chan = |n: u32| -> bool {
            let mut seen = vec![n];
            let mut st = vec![n];
            while let Some(x) = st.pop() {
                for &y in chan.get(&x).into_iter().flatten() {
                    if sup[y as usize] {
                        return true;
                    }
                    // only on through series-stack nodes, a few levels deep
                    if seen.len() < 16 && !gate_of[y as usize] && !box_port[y as usize] && !seen.contains(&y) {
                        seen.push(y);
                        st.push(y);
                    }
                }
            }
            false
        };
        for &(_, q) in ports {
            if !sup[q as usize] && !rep.clocks.contains_key(&q) && !mos_chan(q) && (f.sub_level || !f.top_ports.contains(&q)) {
                add.push((q, BBOX_ROOT));
            }
        }
    }
    add.sort_unstable();
    add.dedup_by_key(|x| x.0);
    let changed = !add.is_empty();
    for (n, kind) in add {
        // named after the net: the same in every round / pass of a level
        // ('/' kept out: a `--hier` root name is `<instance path>/<name>`)
        let r = root_index(&mut rep.roots, format!("{kind}_{}", f.name(n).replace('/', ".")));
        rep.clocks.insert(n, Clk::root(r, Some(false)));
        rep.pinned.insert(n);
    }
    changed
}

/// R5 source / drain: a clock of one root with a known phase on one channel
/// terminal (source / drain) of a MOS makes the net on the other terminal a
/// clock too, whatever the MOS gate is (a pass gate or TG with any enable, a
/// pass device into a node another gate also drives: a fight is X to the gate
/// evaluation). The gate evaluation already gives most such nets a clock
/// (with its phase); this adds the clock only to nets it gave none (and to
/// nets this rule added before), so a phase found there is never changed.
/// The added clock has the root and phase of the clock on the other terminal
/// (a channel does not invert; several: [`merge_clk`]) and the net itself as
/// `src` (the MOS gate enters there). Never into a supply (V* nets stay
/// power), a root, a loop net (a loop's own simulation decides its nets, the
/// latch stays the boundary), or back into the complete static gate output
/// a pass device is cut at (R3). Internal nodes of a series stack carry the
/// clock on the way but do not keep it. Returns whether a clock was added or
/// changed.
fn channel_clocks(ckt: &Circuit, rep: &mut Report) -> bool {
    let mut by_chan = std::mem::take(&mut rep.by_chan);
    let changed = channel_fill(ckt, rep, &mut by_chan);
    rep.by_chan = by_chan;
    changed
}

fn channel_fill(ckt: &Circuit, rep: &mut Report, by_chan: &mut HashSet<u32>) -> bool {
    let f = &ckt.flat;
    let sup = &f.is_supply;
    // a pass device cut at a complete static gate's output (R3) passes from
    // that output only: `t` is such a source of `x`'s CCC. Not when `x` is
    // driven from outside too (a port of the top cell / of the cell analyzed:
    // a flat build of the whole netlist need not cut there)
    let ports: HashSet<u32> = f.top_ports.iter().copied().collect();
    let into_src = |x: u32, t: u32| !ports.contains(&x) && ckt.ccc_of[x as usize].is_some_and(|c| ckt.cccs[c].sources.contains(&t));
    let pass = |d: usize| -> Option<(u32, u32)> {
        let dv = &f.devices[d];
        if dv.kind != crate::cdl::DevKind::Mos {
            return None;
        }
        let (a, b) = (dv.pins[0], dv.pins[2]);
        (a != b && !sup[a as usize] && !sup[b as usize]).then_some((a, b))
    };
    // only a clock of one root with a known phase passes a channel: one of
    // unknown phase or several roots came through logic nobody evaluated
    // (R8, `propagate`'s reachability), so its source is already unsure
    let known = |c: &Clk| c.root != MULTI && c.phase.is_some();
    let open = |rep: &Report, by_chan: &HashSet<u32>, t: u32| {
        !sup[t as usize]
            && rep.loop_of[t as usize].is_none()
            && !rep.pinned.contains(&t)
            && (by_chan.contains(&t) || !rep.clocks.contains_key(&t))
    };
    // the first sweep finds whether any MOS has a clock on one end and an
    // open net on the other; most analyses stop here, without an index
    let mut seeds: Vec<(u32, u32)> = vec![];
    for d in 0..f.devices.len() {
        let Some((a, b)) = pass(d) else { continue };
        for (x, t) in [(a, b), (b, a)] {
            if rep.clocks.get(&x).is_some_and(known) && open(rep, by_chan, t) && !into_src(x, t) {
                seeds.push((x, t));
            }
        }
    }
    if seeds.is_empty() {
        return false;
    }
    // channel neighbours of every net (CSR)
    let nn = f.net_names.len();
    let mut start = vec![0u32; nn + 1];
    for d in 0..f.devices.len() {
        if let Some((a, b)) = pass(d) {
            start[a as usize + 1] += 1;
            start[b as usize + 1] += 1;
        }
    }
    for i in 0..nn {
        start[i + 1] += start[i];
    }
    let mut fill = start.clone();
    let mut nb = vec![0u32; start[nn] as usize];
    for d in 0..f.devices.len() {
        if let Some((a, b)) = pass(d) {
            nb[fill[a as usize] as usize] = b;
            fill[a as usize] += 1;
            nb[fill[b as usize] as usize] = a;
            fill[b as usize] += 1;
        }
    }
    drop(fill);
    // nets something reads (CCC outputs, ports, nets in no CCC) keep the
    // clock; internal nodes of a series stack carry it only on the way
    let mut kept = vec![true; nn];
    for (n, k) in kept.iter_mut().enumerate() {
        if ckt.ccc_of[n].is_some() {
            *k = false;
        }
    }
    for cc in &ckt.cccs {
        for &o in &cc.outputs {
            kept[o as usize] = true;
        }
    }
    for &p in &f.top_ports {
        kept[p as usize] = true;
    }
    let mut inner: HashMap<u32, Clk> = HashMap::default();
    let mut changed = false;
    let mut work: VecDeque<u32> = VecDeque::new();
    let mut add = |rep: &mut Report, by_chan: &mut HashSet<u32>, inner: &mut HashMap<u32, Clk>, c: Clk, t: u32| -> bool {
        let nc = Clk { root: c.root, phase: if c.root == MULTI { None } else { c.phase }, src: t };
        let old = if kept[t as usize] { rep.clocks.get(&t) } else { inner.get(&t) }.copied();
        let merged = match old {
            None => nc,
            Some(old) => merge_clk(old, nc, t),
        };
        if old == Some(merged) {
            return false;
        }
        if kept[t as usize] {
            rep.clocks.insert(t, merged);
            by_chan.insert(t);
            changed = true;
        } else {
            inner.insert(t, merged);
        }
        true
    };
    for (x, t) in seeds {
        let c = rep.clocks[&x];
        if add(rep, by_chan, &mut inner, c, t) {
            work.push_back(t);
        }
    }
    while let Some(x) = work.pop_front() {
        let Some(c) = rep.clocks.get(&x).or_else(|| inner.get(&x)).copied().filter(known) else { continue };
        for &t in &nb[start[x as usize] as usize..start[x as usize + 1] as usize] {
            if open(rep, by_chan, t) && !into_src(x, t) && add(rep, by_chan, &mut inner, c, t) {
                work.push_back(t);
            }
        }
    }
    changed
}

/// Give every net of a loop the root, with phases from a BFS over unate edges.
fn seed_loop_root(ckt: &Circuit, nets: &[u32], root: usize, clocks: &mut HashMap<u32, Clk>) {
    let set: HashSet<u32> = nets.iter().copied().collect();
    let mut ph: HashMap<u32, Option<bool>> = HashMap::default();
    ph.insert(nets[0], Some(false));
    let mut q = VecDeque::from([nets[0]]);
    while let Some(x) = q.pop_front() {
        for &e in &ckt.out_adj[x as usize] {
            let ed = &ckt.edges[e];
            if set.contains(&ed.to) && !ph.contains_key(&ed.to) {
                ph.insert(ed.to, combine(ph[&x], ed.pol));
                q.push_back(ed.to);
            }
        }
    }
    for &n in nets {
        clocks.insert(n, Clk::root(root, ph.get(&n).copied().flatten()));
    }
}

fn propagate(ckt: &Circuit, rep: &mut Report, src_by: &mut SrcBy) {
    let nn = ckt.flat.net_names.len();
    // loop nets get clocks only from the loop's own simulation
    // (`loops_decide` / `loops_apply`)
    let blocked: Vec<bool> = (0..nn).map(|n| ckt.flat.is_supply[n] || rep.loop_of[n].is_some()).collect();
    // CCCs that take each net as an input
    let mut in_cccs: Vec<Vec<usize>> = vec![vec![]; nn];
    for (c, cc) in ckt.cccs.iter().enumerate() {
        if ckt.tables[c].is_some() {
            for &i in &cc.inputs {
                in_cccs[i as usize].push(c);
            }
        }
    }
    let mut memo = RespMemo::default();
    let mut work: VecDeque<u32> = rep.clocks.keys().copied().collect();
    while let Some(i) = work.pop_front() {
        let ci = rep.clocks[&i];
        // (net, polarity, src: None = the net itself, source key)
        let mut outs: Vec<(u32, Pol, Option<u32>, u64)> = vec![];
        let edge_key = i as u64;
        for &e in &ckt.out_adj[i as usize] {
            if ckt.influence_only[e] {
                continue;
            }
            let ed = &ckt.edges[e];
            // tabulated CCCs are handled below with all clock inputs moved together
            if ckt.ccc_of[ed.to as usize].is_some_and(|c| ckt.tables[c].is_some()) {
                continue;
            }
            // a CCC without a table (R8): what else gates it is not known
            outs.push((ed.to, ed.pol, None, edge_key));
        }
        // through closed children (`--hier`), by their port-to-port summaries
        let bs = |o: u32| {
            let v = rep.box_src.get(&o)?;
            v.iter().find_map(|b| if let BoxSrc::Fixed(s) = b { Some(*s) } else { None }).or_else(|| v.contains(&BoxSrc::From(i)).then_some(ci.src))
        };
        if let Some(s) = rep.box_edges.get(&i) {
            outs.extend(s.iter().map(|&(o, p)| (o, p, bs(o), edge_key)));
        }
        for &g in rep.group_of.get(&i).into_iter().flatten() {
            let e = &rep.box_groups[g as usize];
            outs.extend(e.outs.iter().map(|&o| (o, e.pol, bs(o), edge_key)));
        }
        if ci.root != MULTI && ci.phase.is_some() {
            for &c in &in_cccs[i as usize] {
                let (cr, src) = clocked_response(ckt, rep, c, ci.root, &mut memo);
                for (o, pol, dynamic) in cr {
                    // a pinned net (a root) keeps its value: nothing here floats it
                    if dynamic && !rep.pinned.contains(&o) {
                        rep.dynamic.insert(o);
                    }
                    // `pol` is relative to the root; make it relative to `i`
                    let pol = match (pol, ci.phase) {
                        (Pol::Pos, Some(true)) => Pol::Neg,
                        (Pol::Neg, Some(true)) => Pol::Pos,
                        (p, _) => p,
                    };
                    outs.push((o, pol, src, CCC_KEY | c as u64));
                }
            }
        } else {
            // unknown phase / several roots: plain reachability through the CCC
            for &c in in_cccs[i as usize].iter().filter(|&&c| !own_chan(ckt, &*rep, c, i)) {
                let one = ccc_src(ckt, rep, c, ci.root);
                for &o in &ckt.cccs[c].outputs {
                    if ckt.out_adj[i as usize].iter().any(|&e| ckt.edges[e].to == o) {
                        outs.push((o, Pol::Unk, one, CCC_KEY | c as u64));
                    }
                }
            }
        }
        for (o, pol, src, key) in outs {
            if blocked[o as usize] || rep.pinned.contains(&o) {
                continue;
            }
            // an edge that mixes in another input for good (no table, a box
            // pair without a source): gated at `o` whatever else drives it
            let fixed_self = src.is_none() && key < CCC_KEY;
            let src = src.unwrap_or(o);
            let nc = Clk { root: ci.root, phase: if ci.root == MULTI { None } else { combine(ci.phase, pol) }, src };
            let mut merged = match rep.clocks.get(&o) {
                None => nc,
                Some(old) => merge_clk(*old, nc, o),
            };
            // `src` from the latest value of each source, not merged with
            // earlier ones: a CCC evaluated before all of its clock inputs
            // arrived (one input gated, the other not yet a clock) would
            // otherwise keep "gated here" once the rest arrive, so the result
            // would depend on the order clocks are discovered in. A value the
            // net had before any source here (a seed: a closed child's output
            // in `--hier`) stays one of its sources.
            let had = rep.clocks.get(&o).map(|c| c.src);
            merged.src = if fixed_self { src_by.gate(o) } else { src_by.set(o, key, src, had) }.unwrap_or(o);
            if merged.root == MULTI && merged.src == UNGATED {
                merged.src = o;
            }
            if rep.clocks.get(&o) != Some(&merged) {
                rep.clocks.insert(o, merged);
                work.push_back(o);
            }
        }
    }
}

/// What `clocked_response` depends on, in the CCC's own index space: its table
/// (shared by every CCC of the same shape), the root's clock inputs and their
/// phases, inverter-tied input pairs, and inputs that are also outputs. Equal
/// keys give equal answers, so repeated cells on a level are computed once.
#[derive(PartialEq, Eq, Hash)]
struct RespKey {
    table: usize,
    mask: usize,
    on0: usize,
    /// The clock inputs in `mask` have one [`Clk::src`].
    one_src: bool,
    ties: Vec<(u8, u8)>,
    selfs: Vec<(u8, u8)>,
}

type RespMemo = HashMap<RespKey, std::rc::Rc<Vec<(usize, Pol, bool)>>>;

/// A net of CCC `c` whose clock came from a channel of `c` (R5 source /
/// drain): it is no clock input of `c` itself (a mirror's diode node, a
/// keeper's gate), whose gate evaluation already found no clock on it.
fn own_chan(ckt: &Circuit, rep: &Report, c: usize, i: u32) -> bool {
    ckt.ccc_of[i as usize] == Some(c) && rep.by_chan.contains(&i)
}

fn resp_key(ckt: &Circuit, rep: &Report, c: usize, root: usize) -> Option<RespKey> {
    let cc = &ckt.cccs[c];
    let t = ckt.tables[c].as_ref()?;
    let (mut mask, mut on0, mut src) = (0usize, 0usize, None);
    let mut one_src = true;
    for (ii, i) in cc.inputs.iter().enumerate() {
        if own_chan(ckt, rep, c, *i) {
            continue;
        }
        if let Some(Clk { root: r, phase: Some(inv), src: s }) = rep.clocks.get(i).copied() {
            if r == root {
                mask |= 1 << ii;
                one_src &= *src.get_or_insert(s) == s;
                if inv {
                    on0 |= 1 << ii;
                }
            }
        }
    }
    if mask == 0 {
        return None;
    }
    // input jj is the static inverse of input kk (EN / ENB from one inverter)
    let mut ties = vec![];
    for (jj, &j) in cc.inputs.iter().enumerate() {
        let Some(cj) = ckt.ccc_of[j as usize] else {
            continue;
        };
        let dc = &ckt.cccs[cj];
        if dc.inputs.len() != 1 || !ckt.is_static_inverter(cj, j) {
            continue;
        }
        if let Some(kk) = cc.inputs.iter().position(|&k| k == dc.inputs[0]) {
            ties.push((jj as u8, kk as u8));
        }
    }
    // `ext_inv` is sorted: look up the pairs of this CCC's inputs, not every
    // pair of the level (a level with many closed inverter cells has as many
    // pairs), and take them in that sorted order
    let mut ext: Vec<(u32, u32)> = vec![];
    for &a in &cc.inputs {
        let lo = ckt.ext_inv.partition_point(|x| x.0 < a);
        ext.extend(ckt.ext_inv[lo..].iter().take_while(|x| x.0 == a));
    }
    if ext.len() > 1 {
        ext.sort_unstable();
        ext.dedup();
    }
    for (a, b) in ext {
        if let (Some(jj), Some(kk)) = (cc.inputs.iter().position(|&x| x == a), cc.inputs.iter().position(|&x| x == b)) {
            if !ties.contains(&(jj as u8, kk as u8)) {
                ties.push((jj as u8, kk as u8));
            }
        }
    }
    let selfs = cc
        .inputs
        .iter()
        .enumerate()
        .filter_map(|(jj, i)| cc.outputs.iter().position(|o| o == i).map(|om| (jj as u8, om as u8)))
        .collect();
    Some(RespKey { table: std::sync::Arc::as_ptr(t) as usize, mask, on0, one_src, ties, selfs })
}

/// How each output of CCC `c` responds to clock root `root`, with every input that
/// is a known-phase clock of that root moved together (so CK and its complement
/// switch as a pair: a TG mux selected by CK/CKB is seen) and every other input
/// held at each possible value. An output is clock-like when, for some hold
/// assignment, it is driven to different values at root = 0 and root = 1: a clock
/// in gives a clock (or clock-like pulse) out, through any logic up to storage.
/// That covers gated clocks, clock-select muxes, tri-state clock drivers and
/// precharged (domino) nodes. The third value is true when the output can float
/// while this clock moves (dynamic / tri-state); such nets go to `Report::dynamic`.
/// Also the outputs' [`Clk::src`]: that of the inputs when every input of
/// the CCC is a clock of the root with one `src`, else None (the output net:
/// another input enters here).
fn clocked_response(ckt: &Circuit, rep: &Report, c: usize, root: usize, memo: &mut RespMemo) -> (Vec<(u32, Pol, bool)>, Option<u32>) {
    let Some(key) = resp_key(ckt, rep, c, root) else {
        return (vec![], None);
    };
    let outs = &ckt.cccs[c].outputs;
    let ni = ckt.cccs[c].inputs.len();
    let src = ccc_src(ckt, rep, c, root);
    if let Some(r) = memo.get(&key) {
        return (r.iter().map(|&(oi, p, d)| (outs[oi], p, d)).collect(), src);
    }
    let t = ckt.tables[c].as_ref().unwrap();
    let r = response_idx(t, ni, outs.len(), &key);
    let res = r.iter().map(|&(oi, p, d)| (outs[oi], p, d)).collect();
    memo.insert(key, std::rc::Rc::new(r));
    (res, src)
}

/// [`Clk::src`] of the outputs of CCC `c` for clocks of `root`: that of its
/// inputs when every input is a clock of the root (any phase) with one `src`,
/// else None (the output net itself: another input enters here). One answer
/// for both ways a CCC is evaluated (known phases moved together, or plain
/// reachability from an input of unknown phase), so the order the inputs
/// become clocks in does not matter.
/// An output of the CCC read back by it, or a storage net that feeds back
/// into it (a keeper's gate where the latch's input TG joins its storage node
/// to the data net), is not another input: its own `src` comes from the
/// CCC's (the loop's) other inputs.
fn ccc_src(ckt: &Circuit, rep: &Report, c: usize, root: usize) -> Option<u32> {
    let cc = &ckt.cccs[c];
    let mut src = None;
    for &i in &cc.inputs {
        // an output of the CCC read back by it (a mux select on its own
        // output net, a diode node) is not another input either
        if own_chan(ckt, rep, c, i) || cc.outputs.contains(&i) {
            continue;
        }
        if let Some(l) = rep.loop_of[i as usize] {
            if cc.outputs.iter().any(|&o| rep.loop_of[o as usize] == Some(l)) {
                continue;
            }
        }
        let k = rep.clocks.get(&i).filter(|k| k.root == root)?;
        if *src.get_or_insert(k.src) != k.src {
            return None;
        }
    }
    src
}

/// `clocked_response` on the table alone (output indices).
fn response_idx(t: &crate::circuit::Table, ni: usize, no: usize, key: &RespKey) -> Vec<(usize, Pol, bool)> {
    let mask = key.mask;
    // all clock inputs of the root together, and each one alone with the others
    // held: an input that arrives later (a delayed copy of the clock: delay-chop
    // pulse generator) still sees the first one move. The result does not depend
    // on the order clocks are discovered in (flat and per-cell runs agree).
    let mut moves = vec![mask];
    if mask.count_ones() > 1 {
        moves.extend((0..usize::BITS).map(|b| 1usize << b).filter(|b| mask & b != 0));
    }
    let mut acc: Vec<(usize, Pol, bool)> = vec![];
    for m in moves {
        for (o, pol, dynamic) in response_moving(t, ni, no, key, m) {
            match acc.iter_mut().find(|x| x.0 == o) {
                Some(x) => {
                    if x.1 != pol {
                        x.1 = Pol::Bin;
                    }
                    x.2 |= dynamic;
                }
                None => acc.push((o, pol, dynamic)),
            }
        }
    }
    acc
}

/// One move: only the clock inputs in `moving` switch (value at root=0 is the
/// `on0` bit, at root=1 its inverse); the root's other clock inputs are held.
fn response_moving(
    t: &crate::circuit::Table,
    ni: usize,
    no: usize,
    key: &RespKey,
    moving: usize,
) -> Vec<(usize, Pol, bool)> {
    let mask = moving;
    let on0 = key.on0 & mask;
    let on1 = !key.on0 & mask;
    // free inputs that are the inverse of another free input are tied, so
    // impossible combinations are not enumerated
    let ties: Vec<(usize, usize)> = key
        .ties
        .iter()
        .map(|&(j, k)| (j as usize, k as usize))
        .filter(|&(j, k)| mask >> j & 1 == 0 && mask >> k & 1 == 0)
        .collect();
    // inputs that are also outputs of this CCC (current-mirror gate, diode node)
    // are not free: they are relaxed to self-consistent values per row
    let selfs: Vec<(usize, usize)> =
        key.selfs.iter().map(|&(j, o)| (j as usize, o as usize)).filter(|&(j, _)| mask >> j & 1 == 0).collect();
    let smask = selfs.iter().fold(0usize, |a, &(jj, _)| a | 1 << jj);
    let subsets: Vec<usize> = (0..1usize << selfs.len())
        .map(|b| selfs.iter().enumerate().fold(0, |a, (x, &(jj, _))| if b >> x & 1 == 1 { a | 1 << jj } else { a }))
        .collect();
    let consistent = |r: usize| {
        selfs.iter().all(|&(jj, om)| match t.vals[r * no + om] {
            Val::Zero => r >> jj & 1 == 0,
            Val::One => r >> jj & 1 == 1,
            _ => true,
        })
    };
    // one pass over the rows for all outputs, no allocation per row
    let (mut p, mut n, mut dynamic) = (vec![false; no], vec![false; no], vec![false; no]);
    let (mut r0s, mut r1s): (Vec<usize>, Vec<usize>) = (vec![], vec![]);
    // only the rows with every moving / self input at 0 (subsets of `free`)
    let free = ((1usize << ni) - 1) & !(mask | smask);
    let mut next = Some(0usize);
    while let Some(row) = next {
        next = if row == free { None } else { Some(row.wrapping_sub(free) & free) };
        if ties.iter().any(|&(j, k)| (row >> j & 1) == (row >> k & 1)) {
            continue;
        }
        r0s.clear();
        r1s.clear();
        for &s in &subsets {
            let a = row | on0 | s;
            if consistent(a) {
                r0s.push(a);
            }
            let b = row | on1 | s;
            if consistent(b) {
                r1s.push(b);
            }
        }
        for oi in 0..no {
            for &a in &r0s {
                let v0 = t.vals[a * no + oi];
                for &b in &r1s {
                    match (v0, t.vals[b * no + oi]) {
                        (Val::Zero, Val::One) => p[oi] = true,
                        (Val::One, Val::Zero) => n[oi] = true,
                        (Val::Z, _) | (_, Val::Z) => dynamic[oi] = true,
                        _ => {}
                    }
                }
            }
        }
    }
    // R5: when the moving clocks are all the CCC's inputs (clocks of the root
    // with one `src`), an output passes the clock unless it is the same
    // constant in both phases (an X, a float: a fight or a dynamic node, still
    // moves with the clock)
    let clock_only = free == 0 && selfs.is_empty() && key.one_src;
    let mut fixed_const = vec![true; no];
    if clock_only {
        let (a, b) = (on0, on1);
        for (oi, fc) in fixed_const.iter_mut().enumerate() {
            let (va, vb) = (t.vals[a * no + oi], t.vals[b * no + oi]);
            *fc = va == vb && matches!(va, Val::Zero | Val::One);
        }
    }
    let mut res = vec![];
    for oi in 0..no {
        let pol = match (p[oi], n[oi]) {
            (false, false) if clock_only && !fixed_const[oi] => Pol::Bin,
            (false, false) => continue,
            (true, true) => Pol::Bin,
            (true, false) => Pol::Pos,
            _ => Pol::Neg,
        };
        res.push((oi, pol, dynamic[oi]));
    }
    res
}

/// Clock assignment for conditioning: pick the root with most known-phase
/// clock inputs and return the per-net value for root value `r`.
fn clock_condition(rep: &Report, clk_inputs: &[u32]) -> Option<(usize, Vec<(u32, bool)>)> {
    let mut cnt: HashMap<usize, usize> = HashMap::default();
    for i in clk_inputs {
        let c = rep.clocks[i];
        if c.root != MULTI && c.phase.is_some() {
            *cnt.entry(c.root).or_default() += 1;
        }
    }
    let (&root, _) = cnt.iter().max_by_key(|(r, c)| (**c, usize::MAX - **r))?;
    let list = clk_inputs
        .iter()
        .filter_map(|i| {
            let c = rep.clocks[i];
            (c.root == root).then_some(()).and(c.phase).map(|p| (*i, p))
        })
        .collect();
    Some((root, list))
}

/// [`clock_condition`] for every root of the clock inputs, most inputs first
/// (then root index).
fn clock_conditions(rep: &Report, clk_inputs: &[u32]) -> Vec<(usize, Vec<(u32, bool)>)> {
    let mut cnt: HashMap<usize, usize> = HashMap::default();
    for i in clk_inputs {
        let c = rep.clocks[i];
        if c.root != MULTI && c.phase.is_some() {
            *cnt.entry(c.root).or_default() += 1;
        }
    }
    let mut roots: Vec<(usize, usize)> = cnt.into_iter().collect();
    roots.sort_unstable_by_key(|&(r, c)| (usize::MAX - c, r));
    roots
        .into_iter()
        .map(|(root, _)| {
            let list = clk_inputs
                .iter()
                .filter_map(|i| {
                    let c = rep.clocks[i];
                    (c.root == root).then_some(()).and(c.phase).map(|p| (*i, p))
                })
                .collect();
            (root, list)
        })
        .collect()
}

fn assign(list: &[(u32, bool)], r: bool) -> Vec<(u32, bool)> {
    list.iter().map(|&(n, p)| (n, r ^ p)).collect()
}

/// Clock inputs grouped by the net they are inverted / buffered from: walk back
/// through one-input CCCs whose output is that input or its inverse (at most 16
/// steps, never into `part`). A group's members are held together, each at the
/// group value XOR its parity, so complementary clocks (CK and its inverse made
/// inside a flop) are never held at impossible values.
fn clock_groups(ckt: &Circuit, part: &HashSet<u32>, clk_in: &[u32]) -> Vec<Vec<(u32, bool)>> {
    let mut by_base: BTreeMap<u32, Vec<(u32, bool)>> = BTreeMap::new();
    for &n in clk_in {
        let (mut x, mut par) = (n, false);
        for _ in 0..16 {
            let Some(c) = ckt.ccc_of[x as usize] else { break };
            let cc = &ckt.cccs[c];
            let (Some(t), Some(oi)) = (&ckt.tables[c], cc.outputs.iter().position(|&o| o == x)) else { break };
            if cc.inputs.len() != 1 {
                break;
            }
            let i = cc.inputs[0];
            if part.contains(&i) || ckt.flat.is_supply[i as usize] {
                break;
            }
            let no = cc.outputs.len();
            match (t.vals[oi], t.vals[no + oi]) {
                (Val::Zero, Val::One) => {}
                (Val::One, Val::Zero) => par = !par,
                _ => break,
            }
            x = i;
        }
        by_base.entry(x).or_default().push((n, par));
    }
    by_base.into_values().collect()
}

/// Clock-like inputs of the CCCs of `nets` that are not among `nets`.
fn clock_inputs(ckt: &Circuit, rep: &Report, set: &HashSet<u32>, nets: &[u32]) -> Vec<u32> {
    let mut v: Vec<u32> = loop_cccs(ckt, nets)
        .iter()
        .flat_map(|&c| ckt.cccs[c].inputs.iter().copied())
        .filter(|i| rep.clocks.contains_key(i) && !set.contains(i))
        .collect();
    v.sort();
    v.dedup();
    v
}

/// Split a coarse storage SCC into latch cores by clock-phase conditioning: hold
/// the clocks entering it (one group at a time) at 0 and at 1; each loop left
/// in either phase is split again the same way by the clocks entering it (from
/// the rest of the SCC too: a ripple counter, a flop whose clock is made from a
/// loop). A loop no clock cuts is a core.
/// [`split_cores`] through [`Structure::cores`].
fn split_cores_memo(ckt: &Circuit, st: &Structure, rep: &Report, li: usize) -> Vec<Core> {
    let t0 = std::time::Instant::now();
    let mut memo = st.cores.borrow_mut();
    let e = memo.entry(li).or_insert_with(|| {
        let mut inputs: Vec<u32> = loop_cccs(ckt, &rep.loops[li].nets).iter().flat_map(|&c| ckt.cccs[c].inputs.iter().copied()).collect();
        inputs.sort_unstable();
        inputs.dedup();
        CoreMemo { inputs, key: vec![], cores: vec![] }
    });
    let key: Vec<Option<(usize, Option<bool>)>> = e.inputs.iter().map(|i| rep.clocks.get(i).map(|c| (c.root, c.phase))).collect();
    // `split_cores` gives one core at least: none = not split yet
    if e.cores.is_empty() || e.key != key {
        e.cores = split_cores(ckt, rep, li);
        e.key = key;
        bump(&CORE_MISSES, 1);
    } else {
        bump(&CORE_HITS, 1);
    }
    let r = e.cores.clone();
    bump(&CORE_USECS, t0.elapsed().as_micros() as u64);
    r
}

/// Core splitting so far (`--timing`): wall time in microseconds, loops
/// split, and loops whose cores came from [`Structure::cores`].
pub static CORE_USECS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
pub static CORE_MISSES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
pub static CORE_HITS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// `(seconds, loops split, from the memo)` of core splitting so far.
pub fn core_stats() -> (f64, u64, u64) {
    let g = |c: &std::sync::atomic::AtomicU64| c.load(std::sync::atomic::Ordering::Relaxed);
    (g(&CORE_USECS) as f64 / 1e6, g(&CORE_MISSES), g(&CORE_HITS))
}

fn split_cores(ckt: &Circuit, rep: &Report, li: usize) -> Vec<Core> {
    let l = &rep.loops[li];
    let mut sp = Splitter { ckt, rep, budget: 64 * l.nets.len() + 4096, cores: vec![] };
    sp.refine(l.nets.clone(), &mut vec![], None);
    let mut cores = sp.cores;
    if cores.is_empty() {
        cores.push((l.nets.clone(), None));
    }
    cores.into_iter().map(|(nets, by)| classify_core(ckt, rep, li, nets, by)).collect()
}

struct Splitter<'a> {
    ckt: &'a Circuit,
    rep: &'a Report,
    /// Nets left to visit in SCC searches (a fixed amount per loop): a part
    /// still unsplit when it runs out is a core as it is.
    budget: usize,
    /// Cores, with the clock group whose hold cut each out (none: the loop
    /// as it is).
    cores: Vec<(Vec<u32>, Option<Vec<(u32, bool)>>)>,
}

impl Splitter<'_> {
    /// The cycles (2 nets or more) among `part` with the inputs in `fixed` held.
    fn sccs(&mut self, part: &[u32], fixed: &[(u32, bool)]) -> Vec<Vec<u32>> {
        self.budget = self.budget.saturating_sub(part.len());
        let idx: HashMap<u32, usize> = part.iter().enumerate().map(|(i, &n)| (n, i)).collect();
        let mut off: Vec<usize> = Vec::with_capacity(part.len() + 1);
        let mut to: Vec<u32> = vec![];
        off.push(0);
        for &n in part {
            for &e in &self.ckt.out_adj[n as usize] {
                let ed = &self.ckt.edges[e];
                let Some(&j) = idx.get(&ed.to) else { continue };
                let c = self.ckt.ccc_of[ed.to as usize].unwrap();
                if fixed.is_empty() || self.ckt.sens(c, ed.to, ed.from, fixed) {
                    to.push(j as u32);
                }
            }
            off.push(to.len());
        }
        tarjan_with(part.len(), |v| &to[off[v]..off[v + 1]], 2)
            .into_iter()
            .map(|comp| {
                let mut v: Vec<u32> = comp.iter().map(|&i| part[i as usize]).collect();
                v.sort();
                v
            })
            .collect()
    }

    fn refine(&mut self, part: Vec<u32>, fixed: &mut Vec<(u32, bool)>, by: Option<&[(u32, bool)]>) {
        let set: HashSet<u32> = part.iter().copied().collect();
        let mut clk_in = clock_inputs(self.ckt, self.rep, &set, &part);
        clk_in.retain(|n| !fixed.iter().any(|x| x.0 == *n));
        // the clocks of the root with most known-phase inputs first, held
        // together in root phase; then the others by the net they are made from
        let mut groups: Vec<Vec<(u32, bool)>> = vec![];
        if let Some((_, list)) = clock_condition(self.rep, &clk_in) {
            clk_in.retain(|n| !list.iter().any(|x| x.0 == *n));
            groups.push(list);
        }
        groups.extend(clock_groups(self.ckt, &set, &clk_in));
        for grp in &groups {
            if self.budget == 0 {
                break;
            }
            let n0 = fixed.len();
            let mut phases = vec![];
            for v in [false, true] {
                fixed.extend(grp.iter().map(|&(n, p)| (n, v ^ p)));
                phases.push(self.sccs(&part, fixed));
                fixed.truncate(n0);
            }
            if phases.iter().all(|p| p.len() == 1 && p[0] == part) {
                continue;
            }
            for (v, parts) in phases.into_iter().enumerate() {
                fixed.extend(grp.iter().map(|&(n, p)| (n, (v == 1) ^ p)));
                for p in parts {
                    self.refine(p, fixed, Some(grp));
                }
                fixed.truncate(n0);
            }
            return;
        }
        // a part that stays odd: the clocks made inside it (one part's clock
        // entering another part of the same loop), each held alone at 0 and
        // at 1; the even loops left are its cores, smallest first
        if parity(self.ckt, &part) == Parity::Odd {
            let inner: Vec<u32> = part.iter().copied().filter(|n| self.rep.clocks.contains_key(n)).collect();
            let mut found: Vec<Vec<u32>> = vec![];
            for &n in &inner {
                if self.budget == 0 {
                    break;
                }
                let rest: Vec<u32> = part.iter().copied().filter(|&x| x != n).collect();
                for v in [false, true] {
                    fixed.push((n, v));
                    for p in self.sccs(&rest, fixed) {
                        if parity(self.ckt, &p) != Parity::Odd && !found.contains(&p) {
                            found.push(p);
                        }
                    }
                    fixed.pop();
                }
            }
            found.sort_by(|a, b| a.len().cmp(&b.len()).then_with(|| a.cmp(b)));
            let mut keep: Vec<Vec<u32>> = vec![];
            for p in found {
                if !keep.iter().any(|k| k.iter().all(|x| p.contains(x))) {
                    keep.push(p);
                }
            }
            if !keep.is_empty() {
                for p in keep {
                    if !self.cores.iter().any(|c| c.0 == p) {
                        self.cores.push((p, by.map(<[_]>::to_vec)));
                    }
                }
                return;
            }
        }
        if !self.cores.iter().any(|c| c.0 == part) {
            self.cores.push((part, by.map(<[_]>::to_vec)));
        }
    }
}

/// `split_by`: the clock group whose hold left this core (see [`split_cores`]);
/// its clocks are control even when they come from the rest of the loop.
fn classify_core(ckt: &Circuit, rep: &Report, li: usize, nets: Vec<u32>, split_by: Option<Vec<(u32, bool)>>) -> Core {
    let set: HashSet<u32> = nets.iter().copied().collect();
    let cccs = loop_cccs(ckt, &nets);
    let inputs: HashSet<u32> = cccs.iter().flat_map(|&c| ckt.cccs[c].inputs.iter().copied()).collect();
    let mut clk_in: Vec<u32> = inputs.iter().copied().filter(|i| rep.clocks.contains_key(i) && rep.loop_of[*i as usize] != Some(li)).collect();
    clk_in.sort();
    let cond = clock_condition(rep, &clk_in);
    let outside = clk_in.clone();
    // the group that cut the core out, its clocks that reach the core
    let split_by: Vec<(u32, bool)> = split_by.unwrap_or_default().into_iter().filter(|x| inputs.contains(&x.0)).collect();
    clk_in.extend(split_by.iter().map(|x| x.0));
    clk_in.sort();
    clk_in.dedup();
    if clk_in.is_empty() {
        return Core { nets, class: CoreClass::UnclockedBistable, clock_inputs: clk_in, samples_clock: false };
    }
    if cccs.iter().any(|&c| ckt.tables[c].is_none()) {
        return Core { nets, class: CoreClass::ClockedOther, clock_inputs: clk_in, samples_clock: false };
    }
    let (root, list) = match cond {
        Some((r, l)) => (r, l),
        None => {
            let n = outside.first().copied().unwrap_or(clk_in[0]);
            (rep.clocks[&n].root, vec![(n, false)])
        }
    };
    let mut samples_clock = false;
    let mut data_s = [false; 2];
    let mut loop_s = [false; 2];
    for r in 0..2 {
        let fixed = assign(&list, r == 1);
        for &c in &cccs {
            let cc = &ckt.cccs[c];
            for &o in cc.outputs.iter().filter(|o| set.contains(o)) {
                for &i in &cc.inputs {
                    // clocks of the conditioning root are control; a clock of another
                    // root arriving here is *data* (e.g. phase detector sampling a clock)
                    let ctl = (rep.clocks.get(&i).is_some_and(|c| c.root == root) && rep.loop_of[i as usize] != Some(li))
                        || split_by.iter().any(|x| x.0 == i);
                    if ckt.flat.is_supply[i as usize] || ctl {
                        continue;
                    }
                    if !set.contains(&i) && rep.loop_of[i as usize] != Some(li) && rep.clocks.contains_key(&i) && ckt.sens(c, o, i, &fixed) {
                        samples_clock = true;
                    }
                    if ckt.sens(c, o, i, &fixed) {
                        if set.contains(&i) {
                            loop_s[r] = true
                        } else {
                            data_s[r] = true
                        }
                    }
                }
            }
        }
    }
    // transparent in the phase where data reaches the loop, held by the loop
    // in the other; anything else (no conditioning root: every clock input
    // carries several roots; data in both phases: a fight) is a clocked core
    // whose transparent phase is not known
    let class = if root != MULTI && data_s[0] != data_s[1] && loop_s[usize::from(!data_s[1])] {
        CoreClass::TransparentLatch { root, transparent_when: data_s[1] }
    } else {
        CoreClass::ClockedOther
    };
    Core { nets, class, clock_inputs: clk_in, samples_clock }
}

// ------------------------------------------------------------------ report
impl Report {
    pub fn render(&self, ckt: &Circuit) -> String {
        use std::fmt::Write;
        let nm = |n: &u32| ckt.flat.name(*n).to_string();
        let mut s = String::new();
        let t = &ckt.typing;
        let _ = writeln!(
            s,
            "devices: {} MOS, typed {} by the model rules; standard-cell instances: {}",
            t.mos,
            t.typed,
            ckt.flat.std_cells.len()
        );
        let _ = writeln!(s, "CCCs: {} ({} opaque)", ckt.cccs.len(), ckt.tables.iter().filter(|t| t.is_none()).count());
        let _ = writeln!(s, "clock roots: {:?}", self.roots);
        let mut cl: Vec<_> = self.clocks.iter().collect();
        cl.sort_by_key(|(n, _)| nm(n));
        for (n, c) in cl {
            let root = if c.root == MULTI { "multi".to_string() } else { self.roots[c.root].clone() };
            let ph = match c.phase {
                Some(false) => "+",
                Some(true) => "-",
                None => "?",
            };
            let dy = if self.dynamic.contains(n) { " dynamic" } else { "" };
            let _ = writeln!(s, "  clock {:<24} root={root} phase={ph}{dy}", nm(n));
        }
        for (i, l) in self.loops.iter().enumerate() {
            let _ = writeln!(
                s,
                "loop#{i} {:?}{}{}{}{}{} nets={:?}",
                l.parity,
                if l.oscillator { " OSC" } else { "" },
                if l.osc_from_top { "(reached from a clock)" } else { "" },
                if l.divider { " DIVIDER" } else { "" },
                if l.pass { " PASS(clock is an input)" } else { "" },
                if l.undecided { " UNDECIDED(not simulated)" } else { "" },
                l.nets.iter().map(nm).collect::<Vec<_>>()
            );
            for c in &l.cores {
                let cls = match &c.class {
                    CoreClass::TransparentLatch { root, transparent_when } => {
                        format!("TransparentLatch(transparent when {}={})", self.roots.get(*root).map_or("multi", |s| s.as_str()), *transparent_when as u8)
                    }
                    other => format!("{other:?}"),
                };
                let _ = writeln!(
                    s,
                    "    core {cls}{} nets={:?} clocks={:?}",
                    if c.samples_clock { " SAMPLES-CLOCK" } else { "" },
                    c.nets.iter().map(nm).collect::<Vec<_>>(),
                    c.clock_inputs.iter().map(nm).collect::<Vec<_>>()
                );
            }
        }
        s
    }

    /// Find the core (or loop) containing the named net.
    pub fn core_of<'a>(&'a self, ckt: &Circuit, net: &str) -> Option<(&'a Loop, Option<&'a Core>)> {
        let n = ckt.flat.net(net)?;
        let l = &self.loops[self.loop_of[n as usize]?];
        Some((l, l.cores.iter().find(|c| c.nets.contains(&n))))
    }
}

/// Why a clock stops at a net (see [`clock_ends`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EndKind {
    /// The net goes into an instance of an undefined master (or a pin-count
    /// mismatch): nothing inside, so nothing is driven (index in `Flat::instances`).
    Unresolved(usize),
    /// The net goes into a black box (`blackbox` rule): reachability passes, the
    /// clock does not (index in `Flat::instances`).
    BlackBox(usize),
    /// Nothing reads the net (no gate, no channel toward another net).
    NoReader,
    /// Gates read it, but no output of theirs is clock-like (e.g. an analog
    /// stage, or logic whose other inputs are data). Index of one such CCC.
    NotPropagated(usize),
}

/// A clock-like net where propagation stops without reaching a latch.
#[derive(Debug, Clone)]
pub struct ClockEnd {
    pub net: u32,
    /// Root index (`MULTI` = several roots).
    pub root: usize,
    /// Clock-net steps from the root (`u32::MAX` when no path was found from a
    /// root net of this level, e.g. a clock that came from a closed child).
    pub depth: u32,
    pub kind: EndKind,
}

/// Clock-like nets where propagation stops: no clock-like net is driven from
/// them, they are not the clock input of a latch found here, and they do not
/// lead into storage, into a closed child (`--hier`: analyzed on its own) or
/// out of the cell through a port (when the clock was made here). For finding
/// a wrong root choice or a cell that cuts the clock tree (issue #61).
pub fn clock_ends(ckt: &Circuit, rep: &Report) -> Vec<ClockEnd> {
    let f = &ckt.flat;
    let nn = f.net_names.len();
    let mut in_cccs: Vec<Vec<usize>> = vec![vec![]; nn];
    for (c, cc) in ckt.cccs.iter().enumerate() {
        for &i in &cc.inputs {
            in_cccs[i as usize].push(c);
        }
    }
    // everything a net drives, as clock propagation sees it
    let fanout = |i: u32| -> Vec<u32> {
        let mut v: Vec<u32> = ckt.out_adj[i as usize].iter().filter(|&&e| !ckt.influence_only[e]).map(|&e| ckt.edges[e].to).collect();
        for &c in &in_cccs[i as usize] {
            v.extend(ckt.cccs[c].outputs.iter().copied().filter(|&o| o != i));
        }
        v.extend(rep.box_edges.get(&i).into_iter().flatten().map(|&(o, _)| o));
        for &g in rep.group_of.get(&i).into_iter().flatten() {
            v.extend(rep.box_groups[g as usize].outs.iter().copied());
        }
        v
    };
    let mut ctrl: HashSet<u32> = HashSet::default();
    for l in &rep.loops {
        for c in &l.cores {
            ctrl.extend(c.clock_inputs.iter().copied());
        }
    }
    for d in &rep.dyn_latches {
        ctrl.extend(d.ctrl.iter().copied());
        ctrl.insert(d.net);
    }
    for o in &rep.opaque_latches {
        ctrl.extend(o.ctrl.iter().copied());
    }
    let mut touch: HashMap<u32, Vec<(u8, usize)>> = HashMap::default();
    for &i in &f.unresolved {
        for &(_, n) in &f.instances[i].ports {
            touch.entry(n).or_default().push((0, i));
        }
    }
    // an undefined master is in both lists: reported once, as undefined
    let undefined: std::collections::HashSet<usize> = f.unresolved.iter().copied().collect();
    for &(_, i) in &f.blackboxes {
        if undefined.contains(&i) {
            continue;
        }
        for &(_, n) in &f.instances[i].ports {
            touch.entry(n).or_default().push((1, i));
        }
    }
    for &i in &f.closed {
        for &(_, n) in &f.instances[i].ports {
            touch.entry(n).or_default().push((2, i));
        }
    }
    let is_port: HashSet<u32> = f.top_ports.iter().copied().collect();
    // clocked here: some clock-like net drives it (not only seeded from outside)
    let mut driven: HashSet<u32> = HashSet::default();
    // steps from the root nets, over clock-like nets
    let mut depth: HashMap<u32, u32> = HashMap::default();
    let mut q: VecDeque<u32> = VecDeque::new();
    // root nets by name, in one pass over the nets (a level can have many roots)
    let root_names: HashSet<&str> = rep.roots.iter().map(|r| r.as_str()).collect();
    for (n, name) in f.net_names.iter().enumerate() {
        let n = n as u32;
        if root_names.contains(name.as_str()) && rep.clocks.contains_key(&n) && depth.insert(n, 0).is_none() {
            q.push_back(n);
        }
    }
    // A CCC or a box group drives all its outputs from each input: handled
    // once per CCC / group, not once per input net (a wide CCC with many
    // clock inputs would be quadratic).
    let is_clk = |n: u32| rep.clocks.contains_key(&n);
    // R5 source / drain: the other end of a MOS channel a clock is on
    let mut chan_nb: HashMap<u32, Vec<u32>> = HashMap::default();
    for dv in &f.devices {
        if dv.kind != crate::cdl::DevKind::Mos {
            continue;
        }
        let (a, b) = (dv.pins[0], dv.pins[2]);
        if a == b || f.is_supply[a as usize] || f.is_supply[b as usize] {
            continue;
        }
        for (x, t) in [(a, b), (b, a)] {
            if is_clk(x) {
                chan_nb.entry(x).or_default().push(t);
            }
        }
    }
    let direct = |i: u32| -> Vec<u32> {
        let mut v: Vec<u32> = ckt.out_adj[i as usize].iter().filter(|&&e| !ckt.influence_only[e]).map(|&e| ckt.edges[e].to).collect();
        v.extend(rep.box_edges.get(&i).into_iter().flatten().map(|&(o, _)| o));
        v.extend(chan_nb.get(&i).into_iter().flatten().copied());
        v
    };
    // (ins, outs) of every CCC and group that has a clock input
    let mut bundles: Vec<(&[u32], &[u32])> = vec![];
    for cc in &ckt.cccs {
        if cc.inputs.iter().any(|&i| is_clk(i)) {
            bundles.push((&cc.inputs, &cc.outputs));
        }
    }
    for g in &rep.box_groups {
        if g.ins.iter().any(|&i| is_clk(i)) {
            bundles.push((&g.ins, &g.outs));
        }
    }
    let mut bundles_of: HashMap<u32, Vec<u32>> = HashMap::default();
    for (b, &(ins, outs)) in bundles.iter().enumerate() {
        let clk_in: Vec<u32> = ins.iter().copied().filter(|&i| is_clk(i)).collect();
        for &o in outs {
            if is_clk(o) && clk_in.iter().any(|&i| i != o) {
                driven.insert(o);
            }
        }
        for i in clk_in {
            bundles_of.entry(i).or_default().push(b as u32);
        }
    }
    let mut nets: Vec<u32> = rep.clocks.keys().copied().collect();
    nets.sort_unstable();
    for &n in &nets {
        for o in direct(n) {
            if o != n && is_clk(o) {
                driven.insert(o);
            }
        }
    }
    let mut seen_bundle = vec![false; bundles.len()];
    while let Some(n) = q.pop_front() {
        let d = depth[&n] + 1;
        let mut next = direct(n);
        for &b in bundles_of.get(&n).into_iter().flatten() {
            if !std::mem::replace(&mut seen_bundle[b as usize], true) {
                next.extend(bundles[b as usize].1.iter().copied().filter(|&o| o != n));
            }
        }
        for o in next {
            if is_clk(o) && !depth.contains_key(&o) {
                depth.insert(o, d);
                q.push_back(o);
            }
        }
    }
    // a net leads on: clock-like or into storage
    let leads = |o: u32| is_clk(o) || rep.loop_of[o as usize].is_some_and(|l| rep.loops[l].storage());
    let bundle_leads: Vec<usize> = bundles.iter().map(|(_, outs)| outs.iter().filter(|&&o| leads(o)).count()).collect();
    // leads on through a gate, a box, or into a latch / oscillator
    let leads_on = |n: u32| -> bool {
        ctrl.contains(&n)
            || rep.loop_of[n as usize].is_some_and(|l| rep.loops[l].storage() || rep.loops[l].oscillator)
            || (is_port.contains(&n) && driven.contains(&n))
            || ckt.out_adj[n as usize].iter().filter(|&&e| !ckt.influence_only[e]).any(|&e| ckt.edges[e].to != n && leads(ckt.edges[e].to))
            || rep.box_edges.get(&n).into_iter().flatten().any(|&(o, _)| o != n && leads(o))
            || bundles_of.get(&n).into_iter().flatten().any(|&b| {
                let self_out = bundles[b as usize].1.contains(&n) && leads(n);
                bundle_leads[b as usize] > usize::from(self_out)
            })
    };
    // clock nets joined by MOS channels (R5 source / drain) lead on together:
    // the clock passes the channel either way
    let mut grp: HashMap<u32, u32> = HashMap::default();
    for &n in &nets {
        if grp.contains_key(&n) || !chan_nb.contains_key(&n) {
            continue;
        }
        grp.insert(n, n);
        let mut st = vec![n];
        while let Some(x) = st.pop() {
            for &t in chan_nb.get(&x).into_iter().flatten() {
                if is_clk(t) && !grp.contains_key(&t) {
                    grp.insert(t, n);
                    st.push(t);
                }
            }
        }
    }
    let mut grp_leads: HashSet<u32> = HashSet::default();
    for (&x, &g) in &grp {
        if !grp_leads.contains(&g) && leads_on(x) {
            grp_leads.insert(g);
        }
    }
    let is_out: HashSet<u32> = rep.by_chan.iter().copied().filter(|&n| ckt.ccc_of[n as usize].is_some_and(|c| ckt.cccs[c].outputs.contains(&n))).collect();
    let mut out = vec![];
    for &n in &nets {
        if f.is_supply[n as usize] || leads_on(n) || grp.get(&n).is_some_and(|g| grp_leads.contains(g)) {
            continue;
        }
        // an internal node a channel gave the clock (a stack node): its
        // group's other nets are listed
        if rep.by_chan.contains(&n) && !is_out.contains(&n) && !is_port.contains(&n) {
            continue;
        }
        let v = fanout(n);
        let t = touch.get(&n).map(|v| v.as_slice()).unwrap_or(&[]);
        if t.iter().any(|&(k, _)| k == 2) {
            continue;
        }
        let kind = if let Some(&(_, i)) = t.iter().find(|&&(k, _)| k == 0) {
            EndKind::Unresolved(i)
        } else if let Some(&(_, i)) = t.iter().find(|&&(k, _)| k == 1) {
            EndKind::BlackBox(i)
        } else if let Some(&c) = in_cccs[n as usize].first() {
            EndKind::NotPropagated(c)
        } else if v.is_empty() {
            EndKind::NoReader
        } else {
            // reads only through edges into nets that are not clock-like
            match v.iter().find_map(|&o| ckt.ccc_of[o as usize]) {
                Some(c) => EndKind::NotPropagated(c),
                None => EndKind::NoReader,
            }
        };
        out.push(ClockEnd { net: n, root: rep.clocks[&n].root, depth: depth.get(&n).copied().unwrap_or(u32::MAX), kind });
    }
    out.sort_by(|a, b| (a.root, a.depth, a.net).cmp(&(b.root, b.depth, b.net)));
    out
}

/// A [`ClockEnd`]'s reason with names as text (relative to the circuit; see
/// [`EndInfo::prefixed`] for a cell analyzed once and used at many places).
#[derive(Debug, Clone)]
pub enum EndInfo {
    Unresolved { inst: String, master: String },
    BlackBox { inst: String, master: String },
    NoReader,
    /// Gates in `inst` ("" = the circuit itself), one device, their outputs.
    NotPropagated { inst: String, dev: String, outs: Vec<String> },
}

impl EndInfo {
    pub fn of(ckt: &Circuit, e: &ClockEnd) -> EndInfo {
        let f = &ckt.flat;
        match &e.kind {
            EndKind::Unresolved(i) => EndInfo::Unresolved { inst: f.instances[*i].path.clone(), master: f.instances[*i].master.clone() },
            EndKind::BlackBox(i) => EndInfo::BlackBox { inst: f.instances[*i].path.clone(), master: f.instances[*i].master.clone() },
            EndKind::NoReader => EndInfo::NoReader,
            EndKind::NotPropagated(c) => {
                let cc = &ckt.cccs[*c];
                let dev = cc.devs.first().map(|&d| f.devices[d].name.clone()).unwrap_or_default();
                let inst = dev.rsplit_once('/').map(|(p, _)| p.to_string()).unwrap_or_default();
                EndInfo::NotPropagated { inst, dev, outs: cc.outputs.iter().take(3).map(|&o| f.name(o).to_string()).collect() }
            }
        }
    }

    /// Names under instance path `prefix` (ending in `/`, or "" for the top).
    pub fn prefixed(&self, prefix: &str) -> EndInfo {
        let p = |s: &String| format!("{prefix}{s}");
        match self {
            EndInfo::Unresolved { inst, master } => EndInfo::Unresolved { inst: p(inst), master: master.clone() },
            EndInfo::BlackBox { inst, master } => EndInfo::BlackBox { inst: p(inst), master: master.clone() },
            EndInfo::NoReader => EndInfo::NoReader,
            EndInfo::NotPropagated { inst, dev, outs } => EndInfo::NotPropagated {
                inst: if inst.is_empty() { prefix.trim_end_matches('/').to_string() } else { p(inst) },
                dev: p(dev),
                outs: outs.iter().map(p).collect(),
            },
        }
    }

    /// The first device of the gates that stop the clock, when that is the reason.
    pub fn gate(&self) -> Option<&str> {
        match self {
            EndInfo::NotPropagated { dev, .. } if !dev.is_empty() => Some(dev),
            _ => None,
        }
    }

    /// One line: `net (k steps from the root): reason`.
    pub fn line(&self, net: &str, depth: u32) -> String {
        let why = match self {
            EndInfo::Unresolved { inst, master } => format!("goes into {inst} ({master}), an undefined / unresolved cell (read as a black box: only its undriven outputs become BBOX roots)"),
            EndInfo::BlackBox { inst, master } => format!("goes into black box {inst} ({master}): clocks do not pass black boxes"),
            EndInfo::NoReader => "nothing reads it".to_string(),
            EndInfo::NotPropagated { inst, dev, outs } => {
                let inst = if inst.is_empty() { "(top)" } else { inst };
                if outs.is_empty() {
                    format!("read only by gates in {inst} (e.g. {dev}) that drive no net")
                } else {
                    format!("read by gates in {inst} (e.g. {dev}) whose outputs [{}] are not clock-like", outs.join(" "))
                }
            }
        };
        let d = if depth == u32::MAX { String::new() } else { format!(" ({depth} step(s) from the root)") };
        format!("{net}{d}: {why}")
    }
}

/// One-line description of a [`ClockEnd`] (net names relative to the circuit).
pub fn describe_end(ckt: &Circuit, e: &ClockEnd) -> String {
    EndInfo::of(ckt, e).line(ckt.flat.name(e.net), e.depth)
}
