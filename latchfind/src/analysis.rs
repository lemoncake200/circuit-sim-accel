//! Loop / latch / clock analysis on top of `Circuit`.
//!
//! Pipeline:
//!  1. coarse SCCs of the net graph (Tarjan), inversion parity (signed balance)
//!  2. window check per SCC: switch-level relaxation over the SCC plus a small
//!     fan-in window, all input vectors x all initial loop states
//!       -> Comb (false loop / level shifter), Memory, Oscillates, Undetermined
//!  3. oscillators reachable from a TOP clock become generated clock roots (PLL)
//!  4. clock propagation (fixpoint, root + phase), blocked at storage nets
//!  5. coarse storage SCCs are split into latch cores by conditioning on clock
//!     phase (edges insensitive in that phase are dropped, SCC again)
//!  6. core classification (transparent latch / regenerative / keeper / ...)
//!  7. autonomous clocked SCCs (no external data input) = dividers -> new roots,
//!     repeat from 4.

use crate::circuit::{Circuit, Pol, Val};
use crate::fx::{FxHashMap as HashMap, FxHashSet as HashSet};
use std::collections::{BTreeSet, VecDeque};

pub const MAX_WINDOW_INPUTS: usize = 12;
/// Windows with more inputs (up to this) are checked by sampling: a found
/// memory / oscillation witness is a proof; finding none leaves the loop
/// Undetermined but marked `sampled` (treated as non-storage, clocks pass).
/// Samples: all-0 / all-1 and their 1- and 2-bit flips, plus pseudo-random.
pub const MAX_SAMPLED_INPUTS: usize = 24;
const SAMPLE_VECTORS: usize = 512;
pub const MAX_LOOP_STATE: usize = 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Parity {
    Even,
    Odd,
    Mixed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Comb,
    Memory,
    Oscillates,
    Undetermined,
}

#[derive(Debug, Clone, PartialEq)]
pub enum CoreClass {
    /// Data passes in one clock phase, loop holds in the other.
    TransparentLatch { root: usize, transparent_when: bool },
    /// Clock opens/closes the loop but data is not phase-gated (sense-amp-like).
    ClockedRegenerative,
    ClockedOther,
    /// Loop where one edge only ever drives one value (half latch / keeper).
    Keeper { clocked: bool },
    UnclockedBistable,
    Unknown,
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
    pub verdict: Verdict,
    pub window_inputs: Vec<u32>,
    /// window-level functional edges for Comb loops (input -> loop net)
    pub synth: Vec<(u32, u32, Pol)>,
    pub oscillator: bool,
    pub osc_from_top: bool,
    pub divider: bool,
    /// Odd SCC too large for the window check whose odd cycles all open in each
    /// phase of a clock from outside (counter, Johnson divider): clocked storage.
    pub counter: bool,
    pub cores: Vec<Core>,
    /// Window too large to enumerate; sampled without finding a memory or
    /// oscillation witness (likely a level shifter / false loop).
    pub sampled: bool,
    /// Holds state only for some values of a static input (one no clock reaches:
    /// a polarity / mode pin); for another value it never settles. An XOR in a
    /// self-reset loop: one-shot with POL=1, a dynamic latch with POL=0. Treated
    /// as an oscillator (a possible clock root), not as storage.
    pub config_osc: bool,
}

impl Loop {
    pub fn storage(&self) -> bool {
        self.verdict == Verdict::Memory
            || (self.verdict == Verdict::Undetermined && self.parity != Parity::Odd && !self.sampled && !self.config_osc)
            || self.counter
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Clk {
    pub root: usize, // usize::MAX = several roots
    pub phase: Option<bool>,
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
    /// Nets seeded as derived roots; propagation never overwrites them.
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
    let n = adj.len();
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
            if i < adj[v].len() {
                call.last_mut().unwrap().1 += 1;
                let w = adj[v][i] as usize;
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
                    let mut comp = vec![];
                    loop {
                        let w = st.pop().unwrap();
                        on[w] = false;
                        comp.push(w as u32);
                        if w == v {
                            break;
                        }
                    }
                    out.push(comp);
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
            s.clocks.push((n, Clk { root: r, phase: Some(false) }));
            for comp in parts {
                let m = ckt.flat.net(comp).ok_or(format!("clock net {comp} not found"))?;
                s.clocks.push((m, Clk { root: r, phase: Some(true) }));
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
/// What does not depend on the seeds: the loops (SCCs of the logic graph) and
/// each one's window check. A `--hier` level is analyzed again for each round
/// of its children's outputs; this is computed once per level.
pub struct Structure {
    loops: Vec<Loop>,
    loop_of: Vec<Option<usize>>,
    #[allow(clippy::type_complexity)]
    window: Vec<(Verdict, Vec<u32>, Vec<(u32, u32, Pol)>, bool, bool, Vec<u8>, Vec<u16>)>,
}

impl Structure {
    pub fn new(ckt: &Circuit) -> Structure {
        let nn = ckt.flat.net_names.len();
        // ------------------------------------------------ 1. coarse SCCs
        // Loop structure is computed on *logic* edges only: edges leaving an analog
        // node (RC / loop-filter node, opaque or diode-connected CCC) are cut. They
        // still count for clock-influence reachability (PLL detection).
        // (and at nets a flat build puts in an opaque CCC through closed
        // children or outside this cell: `Circuit::hint_analog`)
        let analog = ckt.analog_nets();
        let adj: Vec<Vec<u32>> = (0..nn)
            .map(|n| {
                if analog[n] || ckt.hint_analog.get(n).copied().unwrap_or(false) {
                    return vec![];
                }
                let mut v: Vec<u32> =
                    ckt.out_adj[n].iter().filter(|&&e| !ckt.influence_only[e]).map(|&e| ckt.edges[e].to).collect();
                v.sort();
                v.dedup();
                v
            })
            .collect();
        let mut loops = vec![];
        let mut loop_of = vec![None; nn];
        for comp in tarjan(&adj) {
            if comp.len() < 2 {
                continue; // self loops are handled as diode/analog hints
            }
            let mut nets = comp;
            nets.sort();
            for &n in &nets {
                loop_of[n as usize] = Some(loops.len());
            }
            loops.push(Loop {
                parity: parity(ckt, &nets),
                nets,
                verdict: Verdict::Undetermined,
                window_inputs: vec![],
                synth: vec![],
                oscillator: false,
                osc_from_top: false,
                divider: false,
                counter: false,
                cores: vec![],
                sampled: false,
                config_osc: false,
            });
        }
        // identical loops (same window shape) share one simulation
        let mut memo: crate::fx::FxHashMap<Vec<u8>, WindowResult> = Default::default();
        let window = (0..loops.len()).map(|li| window_check(ckt, &loops[li].nets, &loop_of, li, &analog, &mut memo)).collect();
        Structure { loops, loop_of, window }
    }
}

pub fn analyze_seeded(ckt: &Circuit, seeds: &Seeds, derived: &[Derived]) -> Report {
    analyze_structured(ckt, &Structure::new(ckt), seeds, derived)
}

/// `analyze_seeded` on a level whose `Structure` is already computed.
pub fn analyze_structured(ckt: &Circuit, st: &Structure, seeds: &Seeds, derived: &[Derived]) -> Report {
    let nn = ckt.flat.net_names.len();
    let mut loops = st.loops.clone();
    let loop_of = st.loop_of.clone();
    // ------------------------------------------------ 2. window check (seed-dependent part)
    let reach0 = clock_reach(ckt, seeds);
    for li in 0..loops.len() {
        let (mut v, ins, synth, sampled, also_osc, by_vec, _) = st.window[li].clone();
        let l = &mut loops[li];
        // memory under one setting of a static (unclocked) input, no settling under
        // another, on a loop that is not plainly even: a mode-dependent ring /
        // one-shot (XOR polarity select inside a self-reset loop)
        if v == Verdict::Memory && l.parity != Parity::Even && !by_vec.is_empty() {
            let stat: Vec<usize> = (0..ins.len()).filter(|&b| !reach0[ins[b] as usize]).collect();
            if config_odd(&by_vec, &stat) {
                v = Verdict::Undetermined;
                l.config_osc = true;
            }
        }
        // Memory and oscillation both seen: an even loop is storage whose odd mode
        // is an illegal control combination (offset-cancel + isolation switches,
        // equalize during sensing); an odd loop is a ring (a starved stage just
        // holds charge in some vectors).
        if also_osc && l.parity == Parity::Odd {
            v = Verdict::Oscillates;
        }
        // an odd loop whose sampled window happened to hit a holding vector
        // (a keeper or a stage holding charge): which vectors the sample
        // contains depends on net order, so the memory verdict is not trusted;
        // as when no memory is found, it is decided as a counter / ring
        // (`clocked_even`), the same for every net order
        let mut sampled = sampled;
        if v == Verdict::Memory && l.parity == Parity::Odd && by_vec.is_empty() && ins.len() > MAX_WINDOW_INPUTS {
            v = Verdict::Undetermined;
            sampled = true;
        }
        l.verdict = v;
        l.sampled = sampled;
        l.window_inputs = ins;
        l.synth = synth;
        l.oscillator = v == Verdict::Oscillates
            || (v == Verdict::Undetermined && l.parity == Parity::Odd)
            || l.config_osc;
    }
    for d in derived.iter().filter(|d| d.clear_osc) {
        if let Some(li) = loop_of[d.net as usize] {
            loops[li].oscillator = false;
        }
    }
    // ------------------------------------------------ 3. reachability & generated clocks
    let mut roots: Vec<String> = vec![];
    let mut clocks: HashMap<u32, Clk> = HashMap::default();
    let mut reach = vec![false; nn];
    let mut q = VecDeque::new();
    roots.extend(seeds.roots.iter().cloned());
    for &(n, c) in &seeds.clocks {
        let merged = match clocks.get(&n) {
            None => c,
            Some(old) if old.root != c.root => Clk { root: MULTI, phase: None },
            Some(old) if old.phase != c.phase => Clk { root: old.root, phase: None },
            Some(old) => *old,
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
    // Large odd SCCs (window check gave up) reached from a TOP clock may be
    // counters / dividers rather than rings: provisionally clocked storage,
    // decided after the first clock propagation (`clocked_even`).
    let mut pending: Vec<usize> = vec![];
    for li in 0..loops.len() {
        let l = &loops[li];
        if l.oscillator && l.verdict == Verdict::Undetermined && l.nets.iter().any(|&n| reach[n as usize]) {
            loops[li].oscillator = false;
            loops[li].counter = true;
            pending.push(li);
        }
    }
    for li in 0..loops.len() {
        if loops[li].oscillator && loops[li].nets.iter().any(|&n| reach[n as usize]) {
            loops[li].osc_from_top = true;
            let r = root_index(&mut roots, format!("OSC{li}"));
            seed_loop_root(ckt, &loops[li].nets, r, &mut clocks);
        }
    }
    let mut pinned = HashSet::default();
    for d in derived {
        let r = root_index(&mut roots, d.name.clone());
        // a root on a free oscillator: the whole ring carries it (propagation
        // does not cross oscillator nets, and the ring may be left from any of
        // them), phases relative to the finding's net
        if let Some(li) = loop_of[d.net as usize].filter(|&li| loops[li].oscillator || (loops[li].parity == Parity::Odd && !d.clear_osc && !loops[li].divider && !loops[li].counter)) {
            let mut nets = loops[li].nets.clone();
            if let Some(p) = nets.iter().position(|&x| x == d.net) {
                nets.swap(0, p);
            }
            seed_loop_root(ckt, &nets, r, &mut clocks);
            pinned.extend(nets);
            continue;
        }
        clocks.insert(d.net, Clk { root: r, phase: Some(false) });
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
    };
    let seed_nets: HashSet<u32> = seeds.clocks.iter().map(|x| x.0).collect();
    // closed-child sources of each net: box edges are fixed for this analysis
    let mut rev: Option<HashMap<u32, Vec<u32>>> = None;
    // ------------------------------------------------ 4-7. propagate / classify / dividers
    // one pass per generation of dividers (a ripple counter: one per stage)
    for _iter in 0..64 {
        propagate(ckt, &mut rep);
        // storage loops that hold no state once their clock inputs move together
        // (a level shifter / SR stage driven by in / inb of one clock) pass it on
        while clock_driven_loops(ckt, st, &seed_nets, &mut rep, &mut rev)
            || precharged_stage_outputs(ckt, st, &mut rep)
            || opaque_clock_sources(ckt, &mut rep)
        {
            propagate(ckt, &mut rep);
        }
        let mut reverted = false;
        for li in std::mem::take(&mut pending) {
            if !clocked_even(ckt, &rep, li) {
                let l = &mut rep.loops[li];
                l.counter = false;
                l.oscillator = true;
                l.osc_from_top = true;
                let r = root_index(&mut rep.roots, format!("OSC{li}"));
                let nets = rep.loops[li].nets.clone();
                seed_loop_root(ckt, &nets, r, &mut rep.clocks);
                reverted = true;
            }
        }
        if reverted {
            propagate(ckt, &mut rep);
        }
        for li in 0..rep.loops.len() {
            if rep.loops[li].storage() {
                rep.loops[li].cores = split_cores(ckt, &rep, li);
            }
        }
        let mut new_root = false;
        for li in 0..rep.loops.len() {
            let l = &rep.loops[li];
            if l.divider || !l.storage() {
                continue;
            }
            // an odd loop that holds state in both phases of a complementary clock
            // pair: a master-slave ring the clock toggles, whatever its cores look
            // like (CML stages keep both outputs in one CCC: one keeper-like core)
            if l.parity == Parity::Odd && clocked_odd_ring(ckt, st, &seed_nets, &rep, &mut rev, li) {
                rep.loops[li].divider = true;
                let r = root_index(&mut rep.roots, format!("DIV{li}"));
                let nets = rep.loops[li].nets.clone();
                seed_loop_root(ckt, &nets, r, &mut rep.clocks);
                new_root = true;
                continue;
            }
            if l.cores.iter().all(|c| c.clock_inputs.is_empty()) {
                continue;
            }
            // a divider/counter feeds its own state back: the coarse SCC is more
            // than one latch core (feedback path outside the cores)
            let in_core: usize = l.cores.iter().map(|c| c.nets.len()).sum();
            if l.cores.len() < 2 && in_core >= l.nets.len() {
                continue;
            }
            let set: HashSet<u32> = l.nets.iter().copied().collect();
            let external = loop_cccs(ckt, &l.nets).iter().any(|&c| {
                ckt.cccs[c].inputs.iter().any(|i| {
                    !set.contains(i) && !rep.clocks.contains_key(i) && !ckt.flat.is_supply[*i as usize]
                })
            });
            if !external || toggles_autonomously(ckt, &rep, li) {
                rep.loops[li].divider = true;
                let r = root_index(&mut rep.roots, format!("DIV{li}"));
                let nets = rep.loops[li].nets.clone();
                seed_loop_root(ckt, &nets, r, &mut rep.clocks);
                new_root = true;
            }
        }
        if !new_root {
            break;
        }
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
    /// Oscillating loops (rings, self-reset one-shots) that no given clock
    /// reaches: not used as clock roots. A clock source driven from another
    /// pin (internal oscillator, PLL on another reference) shows up here and
    /// can be passed as an extra `--clock`. Each as its sorted net list.
    pub fn free_oscillators(&self) -> Vec<&[u32]> {
        self.loops.iter().filter(|l| l.oscillator && !l.osc_from_top).map(|l| l.nets.as_slice()).collect()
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

/// A divider whose stages hold charge (TSPC divide-by-2): no static latch core,
/// its stages are dynamic latches.
fn dyn_divider(l: &Loop) -> bool {
    l.divider && l.cores.iter().all(|c| matches!(c.class, CoreClass::Keeper { .. }))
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
        let Some((root, list)) = clock_condition(rep, &clk) else {
            continue;
        };
        let ni = cc.inputs.len();
        let no = cc.outputs.len();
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
            if ckt.flat.is_supply[o as usize]
                || rep.loop_of[o as usize].is_some_and(|l| (rep.loops[l].storage() && !dyn_divider(&rep.loops[l])) || rep.loops[l].oscillator)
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
    out
}

/// For an odd SCC too large for the window check: condition on the clock root
/// that reaches it from outside; true when, in both clock phases, every cycle
/// left (edges still sensitive in that phase) has even inversion parity, i.e.
/// the odd cycles all pass through clock-opened latches (counter, Johnson
/// divider), not a free ring.
fn clocked_even(ckt: &Circuit, rep: &Report, li: usize) -> bool {
    let l = &rep.loops[li];
    let cccs = loop_cccs(ckt, &l.nets);
    let mut clk_in: Vec<u32> = cccs
        .iter()
        .flat_map(|&c| ckt.cccs[c].inputs.iter().copied())
        .filter(|i| rep.clocks.contains_key(i) && rep.loop_of[*i as usize] != Some(li))
        .collect();
    clk_in.sort();
    clk_in.dedup();
    let Some((_, list)) = clock_condition(rep, &clk_in) else {
        return false;
    };
    let set: HashSet<u32> = l.nets.iter().copied().collect();
    let idx: HashMap<u32, usize> = l.nets.iter().enumerate().map(|(i, &n)| (n, i)).collect();
    for r in [false, true] {
        let fixed = assign(&list, r);
        let mut adj = vec![vec![]; l.nets.len()];
        let mut sedges: Vec<(usize, usize, Pol)> = vec![];
        for &n in &l.nets {
            for &e in &ckt.out_adj[n as usize] {
                let ed = &ckt.edges[e];
                if !set.contains(&ed.to) || ckt.influence_only[e] {
                    continue;
                }
                let c = ckt.ccc_of[ed.to as usize].unwrap();
                if ckt.sens(c, ed.to, ed.from, &fixed) {
                    adj[idx[&n]].push(idx[&ed.to] as u32);
                    sedges.push((idx[&n], idx[&ed.to], ed.pol));
                }
            }
        }
        for comp in tarjan(&adj) {
            if comp.len() < 2 {
                continue;
            }
            let inc: HashSet<usize> = comp.iter().map(|&i| i as usize).collect();
            let mut nbr: HashMap<usize, Vec<(usize, u8)>> = HashMap::default();
            for &(a, b, p) in &sedges {
                if inc.contains(&a) && inc.contains(&b) {
                    let sg = match p {
                        Pol::Pos => 0,
                        Pol::Neg => 1,
                        _ => return false, // binate / opaque: cannot prove anything
                    };
                    nbr.entry(a).or_default().push((b, sg));
                    nbr.entry(b).or_default().push((a, sg));
                }
            }
            let mut col: HashMap<usize, u8> = HashMap::default();
            let s0 = comp[0] as usize;
            col.insert(s0, 0);
            let mut q = VecDeque::from([s0]);
            while let Some(x) = q.pop_front() {
                let cx = col[&x];
                for &(y, sg) in nbr.get(&x).map(|v| v.as_slice()).unwrap_or(&[]) {
                    match col.get(&y) {
                        None => {
                            col.insert(y, cx ^ sg);
                            q.push_back(y);
                        }
                        Some(&cy) if cy != cx ^ sg => return false,
                        _ => {}
                    }
                }
            }
        }
    }
    true
}

/// Clocked check for dividers / counters with reset or enable inputs: hold every
/// non-clock input of the loop constant (exhaustive up to 6 of them), run the
/// conditioning root 0 -> 1 for a few cycles with the asynchronous single-event
/// relaxation of the window check, and report whether the loop state still
/// changes from one cycle to the next (autonomous toggling) for some input value.
fn toggles_autonomously(ckt: &Circuit, rep: &Report, li: usize) -> bool {
    use crate::circuit::Val;
    let l = &rep.loops[li];
    let w = loop_cccs(ckt, &l.nets);
    if w.iter().any(|&c| ckt.tables[c].is_none()) {
        return false;
    }
    let inputs = window_inputs(ckt, &w);
    let clk: Vec<u32> =
        inputs.iter().copied().filter(|i| rep.clocks.contains_key(i) && rep.loop_of[*i as usize] != Some(li)).collect();
    let Some((_, list)) = clock_condition(rep, &clk) else {
        return false;
    };
    let ext: Vec<u32> = inputs.iter().copied().filter(|i| !list.iter().any(|(n, _)| n == i)).collect();
    if ext.len() > 6 {
        return false;
    }
    let mut slot: HashMap<u32, usize> = HashMap::default();
    for &i in ext.iter().chain(list.iter().map(|(n, _)| n)) {
        let k = slot.len();
        slot.insert(i, k);
    }
    let first_state = slot.len();
    for &c in &w {
        for &n in &ckt.cccs[c].nets {
            if !slot.contains_key(&n) {
                let k = slot.len();
                slot.insert(n, k);
            }
        }
    }
    let nslots = slot.len();
    let loop_slots: Vec<usize> = l.nets.iter().map(|n| slot[n]).collect();
    for v in 0..(1usize << ext.len()) {
        let mut val: Vec<Option<bool>> = vec![Some(false); nslots];
        for (b, _) in ext.iter().enumerate() {
            val[b] = Some(v >> b & 1 == 1);
        }
        let mut trace: Vec<Vec<Option<bool>>> = vec![];
        let mut ok = true;
        'cycles: for _cyc in 0..10 {
            for r in [false, true] {
                for (k, &(_, p)) in list.iter().enumerate() {
                    val[ext.len() + k] = Some(r ^ p);
                }
                let mut settled = false;
                let mut start = 0usize;
                let mut last: (usize, u32) = (usize::MAX, 0);
                for _ in 0..64 * (nslots - first_state + 1) {
                    let mut commit: Option<(usize, Option<bool>)> = None;
                    'scan: for k in 0..w.len() {
                        let wi = (start + k) % w.len();
                        let c = w[wi];
                        let cc = &ckt.cccs[c];
                        let get = |n: u32| -> Option<bool> {
                            if ckt.flat.is_supply[n as usize] {
                                ckt.rail[n as usize]
                            } else {
                                slot.get(&n).and_then(|&k| val[k])
                            }
                        };
                        let r = ckt.eval(c, &get);
                        for &o in &cc.outputs {
                            let nv = match r[cc.local[&o]] {
                                Val::One => Some(true),
                                Val::Zero => Some(false),
                                Val::Z => continue,
                                Val::X => None,
                            };
                            let k = slot[&o];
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
                        None => {
                            settled = true;
                            break;
                        }
                    }
                }
                if !settled {
                    ok = false;
                    break 'cycles;
                }
            }
            trace.push(loop_slots.iter().map(|&k| val[k]).collect());
        }
        if !ok || trace.iter().flatten().any(|x| x.is_none()) {
            continue;
        }
        let t = trace.len();
        if trace[t - 1] != trace[t - 2] && trace[t - 2] != trace[t - 3] {
            return true;
        }
    }
    false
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

/// Exact switch-level check of "does this loop hold state?" on a small window.
/// Nets reached from the TOP clocks over all edges (before any loop analysis).
fn clock_reach(ckt: &Circuit, seeds: &Seeds) -> Vec<bool> {
    let mut reach = vec![false; ckt.flat.net_names.len()];
    let mut q: Vec<u32> = seeds.clocks.iter().map(|x| x.0).chain(seeds.reach.iter().copied()).collect();
    for &n in &q {
        reach[n as usize] = true;
    }
    let mut extra: HashMap<u32, Vec<u32>> = HashMap::default();
    for &(a, b, _) in &seeds.edges {
        extra.entry(a).or_default().push(b);
    }
    let group_of = seeds.group_index();
    let mut fired = vec![false; seeds.groups.len()];
    while let Some(n) = q.pop() {
        let via_box = extra.get(&n).into_iter().flatten().copied();
        let mut via_grp: Vec<u32> = vec![];
        for &g in group_of.get(&n).into_iter().flatten() {
            if !std::mem::replace(&mut fired[g as usize], true) {
                via_grp.extend(seeds.groups[g as usize].outs.iter().copied());
            }
        }
        for t in ckt.out_adj[n as usize].iter().map(|&e| ckt.edges[e].to).chain(via_box).chain(via_grp) {
            if !reach[t as usize] {
                reach[t as usize] = true;
                q.push(t);
            }
        }
    }
    reach
}

/// Some assignment of the static window inputs `stat` (input indices) under which
/// no vector holds state and some vector never settles. Vectors are grouped by
/// their static bits in one pass, so any number of static inputs works.
fn config_odd(by_vec: &[u8], stat: &[usize]) -> bool {
    if stat.is_empty() {
        return false;
    }
    let mask: usize = stat.iter().fold(0, |m, &b| m | 1 << b);
    // per static assignment: bit 0 = some vector holds state, bit 1 = some never settles
    let mut seen: crate::fx::FxHashMap<usize, u8> = Default::default();
    for (v, &c) in by_vec.iter().enumerate() {
        let e = seen.entry(v & mask).or_default();
        match c {
            1 => *e |= 1,
            2 => *e |= 2,
            _ => {}
        }
    }
    seen.values().any(|&f| f == 2)
}

fn window_check(
    ckt: &Circuit,
    nets: &[u32],
    loop_of: &[Option<usize>],
    me: usize,
    analog: &[bool],
    memo: &mut crate::fx::FxHashMap<Vec<u8>, WindowResult>,
) -> (Verdict, Vec<u32>, Vec<(u32, u32, Pol)>, bool, bool, Vec<u8>, Vec<u16>) {
    let und = (Verdict::Undetermined, vec![], vec![], false, false, vec![], vec![]);
    if nets.len() > MAX_LOOP_STATE || nets.iter().any(|&n| ckt.ccc_of[n as usize].is_none()) {
        return und;
    }
    let mut w = loop_cccs(ckt, nets);
    if w.iter().any(|&c| ckt.tables[c].is_none()) {
        return und;
    }
    // expand fan-in up to 2 levels so correlated inputs (in / inb) are resolved
    for _ in 0..2 {
        let ins = window_inputs(ckt, &w);
        let mut cand = w.clone();
        for i in ins {
            if let Some(c) = ckt.ccc_of[i as usize] {
                let cc = &ckt.cccs[c];
                if cand.contains(&c)
                    || ckt.tables[c].is_none()
                    || cc.inputs.len() > 8
                    || cc.nets.iter().any(|&x| loop_of[x as usize].is_some_and(|l| l != me) || analog[x as usize])
                {
                    continue;
                }
                cand.insert(0, c);
            }
        }
        if cand.len() == w.len() || window_inputs(ckt, &cand).len() > MAX_WINDOW_INPUTS {
            break;
        }
        w = cand;
    }
    let inputs = window_inputs(ckt, &w);
    if inputs.len() > MAX_SAMPLED_INPUTS {
        return und;
    }
    // ---- index-space window: slots = window inputs, then produced state nets
    let produced: HashSet<u32> = w.iter().flat_map(|&c| ckt.cccs[c].nets.iter().copied()).collect();
    let mut slot: HashMap<u32, usize> = HashMap::default();
    for &i in &inputs {
        let n = slot.len();
        slot.insert(i, n);
    }
    let mut state_nets: Vec<u32> = vec![];
    for &c in &w {
        for &i in &ckt.cccs[c].inputs {
            if produced.contains(&i) && !slot.contains_key(&i) {
                slot.insert(i, slot.len());
                state_nets.push(i);
            }
        }
    }
    for &n in nets {
        if !slot.contains_key(&n) {
            slot.insert(n, slot.len());
            state_nets.push(n);
        }
    }
    // per window CCC: input slots (None = supply) and (output index, state slot)
    let mut wc: Vec<(usize, Vec<Option<usize>>, Vec<(usize, usize)>)> = vec![];
    let mut key: Vec<u8> = vec![];
    let push32 = |k: &mut Vec<u8>, x: u32| k.extend_from_slice(&x.to_le_bytes());
    push32(&mut key, inputs.len() as u32);
    for &c in &w {
        let cc = &ckt.cccs[c];
        let ins: Vec<Option<usize>> =
            cc.inputs.iter().map(|i| if ckt.flat.is_supply[*i as usize] { None } else { slot.get(i).copied() }).collect();
        let outs: Vec<(usize, usize)> = cc
            .outputs
            .iter()
            .enumerate()
            .filter_map(|(oi, o)| state_nets.contains(o).then(|| (oi, slot[o])))
            .collect();
        let sig = ckt.signature(c);
        push32(&mut key, sig.len() as u32);
        key.extend_from_slice(&sig);
        for x in &ins {
            push32(&mut key, x.map_or(u32::MAX, |v| v as u32));
        }
        for &(oi, sl) in &outs {
            push32(&mut key, oi as u32);
            push32(&mut key, sl as u32);
        }
        wc.push((c, ins, outs));
    }
    for n in nets {
        push32(&mut key, slot[n] as u32);
    }
    let loop_slots: Vec<usize> = nets.iter().map(|n| slot[n]).collect();
    let to_nets = |r: &WindowResult| -> (Verdict, Vec<u32>, Vec<(u32, u32, Pol)>, bool, bool, Vec<u8>, Vec<u16>) {
        let synth = r.synth.iter().map(|&(b, j, p)| (inputs[b], nets[j], p)).collect();
        (r.verdict, inputs.clone(), synth, r.sampled, r.also_osc, r.by_vec.clone(), r.fin.clone())
    };
    if let Some(r) = memo.get(&key) {
        return to_nets(r);
    }
    let r = simulate_window(ckt, &wc, inputs.len(), slot.len(), &loop_slots);
    let out = to_nets(&r);
    memo.insert(key, r);
    out
}

/// Window result in index space (input index, loop-net index), shareable
/// between all loops with the same window shape.
#[derive(Clone)]
pub struct WindowResult {
    verdict: Verdict,
    /// Memory verdict, but some input vector also oscillated.
    also_osc: bool,
    synth: Vec<(usize, usize, Pol)>,
    sampled: bool,
    /// Per input vector (exhaustive windows only): 0 = settles to one state,
    /// 1 = holds two or more states, 2 = never settles or ends unresolved.
    by_vec: Vec<u8>,
    /// Memory verdict, exhaustive window: per input vector the settled loop
    /// state (bit j = loop net j) when `by_vec` is 0, else `u16::MAX`.
    fin: Vec<u16>,
}

fn simulate_window(
    ckt: &Circuit,
    wc: &[(usize, Vec<Option<usize>>, Vec<(usize, usize)>)],
    k: usize,
    nslots: usize,
    loop_slots: &[usize],
) -> WindowResult {
    use crate::circuit::Val;
    let m = loop_slots.len();
    let nstate = nslots - k;
    let (mut osc, mut mem, mut xf) = (false, false, false);
    let sampled = k > MAX_WINDOW_INPUTS;
    // input vectors: all, or a deterministic sample (all-0, all-1, pseudo-random)
    let vectors: Vec<usize> = if sampled {
        let all = (1usize << k) - 1;
        let mut v = vec![0, all];
        // all-0 / all-1 with one or two bits flipped: reaches "every enable on,
        // one control off" corners that uniform sampling almost never hits
        for a in 0..k {
            for b in a..k {
                let f = 1 << a | 1 << b;
                v.push(f);
                v.push(all ^ f);
            }
        }
        let mut x: u64 = 0x9e37_79b9_7f4a_7c15;
        while v.len() < 2 * k * k + SAMPLE_VECTORS {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            v.push((x as usize) & ((1 << k) - 1));
        }
        v
    } else {
        (0..1usize << k).collect()
    };
    // initial loop states: all, or all-0 / all-1 / alternating when sampling
    let states: Vec<usize> = if sampled && m > 4 {
        let all = (1usize << m) - 1;
        let alt = (0..m).filter(|b| b % 2 == 0).fold(0, |a, b| a | 1 << b);
        vec![0, all, alt, all ^ alt]
    } else {
        (0..1usize << m).collect()
    };
    let mut finals: Vec<Option<Vec<bool>>> = vec![None; if sampled { 0 } else { 1 << k }];
    let mut val: Vec<Option<bool>> = vec![None; nslots];
    let mut by_vec: Vec<u8> = vec![0; if sampled { 0 } else { 1 << k }];
    for &v in &vectors {
        let mut outs: Vec<Vec<bool>> = vec![];
        let mut unsettled = false;
        for &s in &states {
            // Asynchronous single-event semantics: each step commits exactly one
            // changed state net (fan-in CCCs first). A cross-coupled pair then
            // settles instead of ping-ponging, while a real ring never settles.
            // X (unresolved fight) becomes "unknown" and may still resolve later.
            for (b, x) in val.iter_mut().enumerate() {
                *x = Some(if b < k { v >> b & 1 == 1 } else { false });
            }
            for (b, &sl) in loop_slots.iter().enumerate() {
                val[sl] = Some(s >> b & 1 == 1);
            }
            let mut converged = false;
            // round-robin start: a net that keeps flipping on an inconsistent
            // transient (e.g. both inputs of a differential stage high) must not
            // starve the CCC that would remove the inconsistency
            let mut start = 0usize;
            let mut last: (usize, u32) = (usize::MAX, 0);
            for _ in 0..64 * (nstate + 1) {
                let mut commit: Option<(usize, Option<bool>)> = None;
                'scan: for kk in 0..wc.len() {
                    let wi = (start + kk) % wc.len();
                    let (c, ins, outs) = &wc[wi];
                    let cc = &ckt.cccs[*c];
                    // fast path: table lookup when every input is known
                    let mut row = 0usize;
                    let mut known = true;
                    for (b, x) in ins.iter().enumerate() {
                        let bit = match x {
                            None => ckt.rail[cc.inputs[b] as usize],
                            Some(sl) => val[*sl],
                        };
                        match bit {
                            Some(true) => row |= 1 << b,
                            Some(false) => {}
                            None => known = false,
                        }
                    }
                    let no = cc.outputs.len();
                    let slow;
                    let get = |oi: usize| -> Val {
                        match (&ckt.tables[*c], known) {
                            (Some(t), true) => t.vals[row * no + oi],
                            _ => Val::X,
                        }
                    };
                    let vals: Vec<Val> = if known {
                        outs.iter().map(|&(oi, _)| get(oi)).collect()
                    } else {
                        slow = ckt.eval(*c, &|n| {
                            cc.inputs.iter().position(|&x| x == n).and_then(|b| ins[b].and_then(|sl| val[sl]))
                        });
                        outs.iter().map(|&(oi, _)| slow[cc.local[&cc.outputs[oi]]]).collect()
                    };
                    for (&(_, sl), nv) in outs.iter().zip(vals) {
                        let nv = match nv {
                            Val::One => Some(true),
                            Val::Zero => Some(false),
                            Val::Z => continue, // charge holds
                            Val::X => None,
                        };
                        if val[sl] != nv {
                            commit = Some((sl, nv));
                            // fan-in order first; rotate only when one net keeps flipping
                            last = if last.0 == sl { (sl, last.1 + 1) } else { (sl, 1) };
                            start = if last.1 >= 3 { wi + 1 } else { 0 };
                            break 'scan;
                        }
                    }
                }
                match commit {
                    Some((sl, nv)) => val[sl] = nv,
                    None => {
                        converged = true;
                        break;
                    }
                }
            }
            if !converged {
                osc = true;
                unsettled = true;
            } else if loop_slots.iter().any(|&sl| val[sl].is_none()) {
                xf = true;
                unsettled = true;
            } else {
                let f: Vec<bool> = loop_slots.iter().map(|&sl| val[sl].unwrap()).collect();
                if !outs.contains(&f) {
                    outs.push(f);
                }
            }
        }
        if !sampled {
            by_vec[v] = if outs.len() > 1 { 1 } else if unsettled { 2 } else { 0 };
        }
        if outs.len() > 1 {
            mem = true;
        } else if outs.len() == 1 && !sampled {
            finals[v] = outs.pop();
        }
    }
    // Memory wins over oscillation: a storage loop that only oscillates for some
    // input combination (offset-cancel + isolation switches both on, equalize
    // during sensing) holds state in its legal modes; a ring never holds two states.
    let verdict = if mem {
        Verdict::Memory
    } else if osc {
        Verdict::Oscillates
    } else if xf || sampled {
        Verdict::Undetermined
    } else {
        Verdict::Comb
    };
    let mut synth = vec![];
    if verdict == Verdict::Comb {
        for b in 0..k {
            for j in 0..m {
                let (mut p, mut n) = (false, false);
                for v in 0..(1usize << k) {
                    if v >> b & 1 == 1 {
                        continue;
                    }
                    if let (Some(a), Some(c)) = (&finals[v], &finals[v | 1 << b]) {
                        match (a[j], c[j]) {
                            (false, true) => p = true,
                            (true, false) => n = true,
                            _ => {}
                        }
                    }
                }
                let pol = match (p, n) {
                    (true, true) => Pol::Bin,
                    (true, false) => Pol::Pos,
                    (false, true) => Pol::Neg,
                    _ => continue,
                };
                synth.push((b, j, pol));
            }
        }
    }
    let fin = if verdict == Verdict::Memory && !sampled && m <= 15 {
        finals
            .iter()
            .map(|f| f.as_ref().map_or(u16::MAX, |f| f.iter().enumerate().fold(0u16, |a, (j, &b)| a | (b as u16) << j)))
            .collect()
    } else {
        vec![]
    };
    WindowResult { sampled: sampled && verdict == Verdict::Undetermined, also_osc: osc && mem, verdict, synth, by_vec, fin }
}

/// Root name prefixes of [`opaque_clock_sources`] (low confidence).
pub const BBOX_ROOT: &str = "BBOX";
pub const ACPULSE_ROOT: &str = "ACPULSE";

/// Clocks that no logic edge carries, made roots of their own (low-confidence
/// candidates, so that what they control is listed instead of lost):
/// - an output port of a black box with a clock on another port (PLL / DLL
///   macro): ports nothing at this level drives, root `BBOX_<net>`;
/// - a node that a capacitor couples to a clock and that only resistors and
///   capacitors drive (RC differentiator edge detector), root `ACPULSE_<net>`.
///
/// True if any was added.
fn opaque_clock_sources(ckt: &Circuit, rep: &mut Report) -> bool {
    let f = &ckt.flat;
    let sup = &f.is_supply;
    let clk = |rep: &Report, n: u32| rep.clocks.get(&n).is_some_and(|k| k.root != MULTI);
    // nets a MOS channel touches (driven at this level)
    let mos_chan = |n: u32| ckt.in_adj[n as usize].iter().any(|&e| !ckt.influence_only[e]) || ckt.ccc_of[n as usize].is_some();
    let mut add: Vec<(u32, &str)> = vec![];
    for &(_, inst) in &f.blackboxes {
        let ports = &f.instances[inst].ports;
        if !ports.iter().any(|&(_, p)| !sup[p as usize] && clk(rep, p)) {
            continue;
        }
        for &(_, q) in ports {
            if !sup[q as usize] && !rep.clocks.contains_key(&q) && !mos_chan(q) && !f.top_ports.contains(&q) {
                add.push((q, BBOX_ROOT));
            }
        }
    }
    if f.devices.iter().any(|d| d.kind == crate::cdl::DevKind::Cap) {
        // driven here: a MOS channel, a closed child's output (its summary
        // edges into the port), or a black box pin
        let mut mos_on = vec![false; f.net_names.len()];
        for d in f.devices.iter().filter(|d| d.kind == crate::cdl::DevKind::Mos) {
            mos_on[d.pins[0] as usize] = true;
            mos_on[d.pins[2] as usize] = true;
        }
        for outs in rep.box_edges.values() {
            for &(o, _) in outs {
                mos_on[o as usize] = true;
            }
        }
        for g in &rep.box_groups {
            for &o in &g.outs {
                mos_on[o as usize] = true;
            }
        }
        for &(_, i) in &f.blackboxes {
            for &(_, p) in &f.instances[i].ports {
                mos_on[p as usize] = true;
            }
        }
        for d in f.devices.iter().filter(|d| d.kind == crate::cdl::DevKind::Cap) {
            let [a, b] = [d.pins[0], d.pins[1]];
            for (x, n) in [(a, b), (b, a)] {
                // x clocked, or a net of a clocked CCC that no gate reads (only
                // the capacitor: no output column, no clock edge into it)
                let x_clk = clk(rep, x) || ckt.ccc_of[x as usize].is_some_and(|c| ckt.cccs[c].inputs.iter().any(|&i| clk(rep, i)));
                if x_clk && !sup[n as usize] && !mos_on[n as usize] && !rep.clocks.contains_key(&n) && !f.top_ports.contains(&n) {
                    add.push((n, ACPULSE_ROOT));
                }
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
        rep.clocks.insert(n, Clk { root: r, phase: Some(false) });
        rep.pinned.insert(n);
    }
    changed
}

/// Storage loops no clock reaches whose inputs are all outputs of clocked
/// storage stages that the clock precharges in one phase (the SR latch behind
/// a StrongARM sense amp): the precharge puts the loop in hold once per period
/// and the evaluate phase writes it, so those outputs carry the clock (as
/// data-dependent pulses). They get the root, flagged dynamic, phase from the
/// precharge value; the loop must hold for every vector of the precharge
/// phase (exhaustive window). True if any changed.
fn precharged_stage_outputs(ckt: &Circuit, st: &Structure, rep: &mut Report) -> bool {
    let sup = &ckt.flat.is_supply;
    let mut add: Vec<(u32, usize, bool, (bool, bool))> = vec![];
    for (mi, m) in rep.loops.iter().enumerate() {
        if !m.storage() || m.verdict != Verdict::Memory || m.window_inputs.iter().any(|i| rep.clocks.contains_key(i)) {
            continue;
        }
        let by_vec = &st.window[mi].5;
        let k = m.window_inputs.len();
        if k == 0 || by_vec.len() != 1 << k {
            continue;
        }
        let mut pre: Option<(usize, bool)> = None;
        let mut got = vec![];
        let (mut mask, mut val) = (0usize, 0usize);
        let ok = m.window_inputs.iter().enumerate().all(|(b, &i)| {
            if sup[i as usize] {
                return true;
            }
            // an output of another storage stage, with clocks on its CCC
            if !rep.loop_of[i as usize].is_some_and(|l| l != mi && rep.loops[l].storage()) {
                return false;
            }
            let Some(c) = ckt.ccc_of[i as usize] else { return false };
            let clk: Vec<u32> = ckt.cccs[c]
                .inputs
                .iter()
                .copied()
                .filter(|j| rep.clocks.get(j).is_some_and(|k| k.root != MULTI && k.phase.is_some()) && !rep.dynamic.contains(j))
                .collect();
            let Some((root, list)) = clock_condition(rep, &clk) else { return false };
            let Some((r, v)) = [false, true].into_iter().find_map(|r| const_under(ckt, i, usize::MAX, &assign(&list, r)).map(|v| (r, v))) else {
                return false;
            };
            if pre.is_some_and(|p| p != (root, r)) {
                return false;
            }
            pre = Some((root, r));
            mask |= 1 << b;
            if v {
                val |= 1 << b;
            }
            got.push((i, root, r ^ v, (r, v)));
            true
        });
        // the precharge values hold the loop
        if ok && !got.is_empty() && (0..1usize << k).all(|x| x & mask != val || by_vec[x] == 1) {
            add.extend(got);
        }
    }
    let changed = !add.is_empty();
    for (n, root, ph, p) in add {
        rep.clocks.insert(n, Clk { root, phase: Some(ph) });
        rep.dynamic.insert(n);
        rep.pre.insert(n, p);
    }
    changed
}

/// Memory loops (exhaustive window) whose clocked window inputs, taken with the
/// phases propagation gave them, leave no input vector that holds state: under
/// the clock the loop is a function of it (level shifter fed by a clock and its
/// complement, an SR stage set and reset by opposite clock phases). They are
/// re-marked Comb and their nets get the root, with the phase read off the
/// settled states for root 0 and 1. Any vector consistent with the clock that
/// holds state or does not settle keeps the loop as storage. True if any changed.
///
/// Only inputs that are the clock itself count (`pure_clock`): a seed, a loop
/// root, or reached from one through single-input stages. A gated clock can sit
/// at a constant instead of following the root, so tying it to the root would
/// drop real hold vectors (a latch whose enable is NAND(gated CK, CK)).
fn clock_driven_loops(
    ckt: &Circuit,
    st: &Structure,
    seed_nets: &HashSet<u32>,
    rep: &mut Report,
    rev: &mut Option<HashMap<u32, Vec<u32>>>,
) -> bool {
    let mut changed = false;
    // `rev`: closed-child sources, built on first use (see `box_sources`)
    for li in 0..rep.loops.len() {
        let l = &rep.loops[li];
        if l.verdict != Verdict::Memory || l.counter || l.divider || l.oscillator {
            continue;
        }
        let (by_vec, fin) = (&st.window[li].5, &st.window[li].6);
        if fin.is_empty() || by_vec.len() != fin.len() {
            continue;
        }
        let ins = &l.window_inputs;
        let k = ins.len();
        // candidate roots: two or more ungated window inputs with a known phase
        let mut clk: Vec<Option<Clk>> = ins.iter().map(|i| rep.clocks.get(i).copied()).collect();
        if clk.iter().flatten().filter(|c| c.root != MULTI && c.phase.is_some()).count() < 2 {
            continue;
        }
        let rev = rev.get_or_insert_with(|| box_sources(rep));
        for (b, c) in clk.iter_mut().enumerate() {
            if c.is_some() && !pure_clock(ckt, st, seed_nets, rep, rev, ins[b]) {
                *c = None;
            }
        }
        let l = &rep.loops[li];
        let mut roots: Vec<usize> = clk.iter().flatten().filter(|c| c.root != MULTI && c.phase.is_some()).map(|c| c.root).collect();
        roots.sort_unstable();
        roots.dedup();
        for r in roots {
            let (mut mask, mut inv) = (0usize, 0usize);
            for (b, c) in clk.iter().enumerate() {
                if let Some(Clk { root, phase: Some(p) }) = c {
                    if *root == r {
                        mask |= 1 << b;
                        if *p {
                            inv |= 1 << b;
                        }
                    }
                }
            }
            if mask.count_ones() < 2 {
                continue;
            }
            // every vector consistent with the clock must settle to one state
            let ok = (0..1usize << k).all(|v| {
                let c = v & mask;
                (c != inv & mask && c != !inv & mask) || by_vec[v] == 0
            });
            if !ok {
                continue;
            }
            let m = l.nets.len();
            let mut ph: Vec<Option<Option<bool>>> = vec![None; m];
            for v in 0..1usize << k {
                if v & mask != 0 {
                    continue;
                }
                let (f0, f1) = (fin[v | (inv & mask)], fin[v | (!inv & mask)]);
                for (j, p) in ph.iter_mut().enumerate() {
                    let (a, b) = (f0 >> j & 1 == 1, f1 >> j & 1 == 1);
                    if a != b {
                        // high while the root is low: inverted
                        *p = Some(match *p {
                            None => Some(a),
                            Some(x) if x == Some(a) => x,
                            _ => None,
                        });
                    }
                }
            }
            let nets = l.nets.clone();
            rep.loops[li].verdict = Verdict::Comb;
            for (j, p) in ph.into_iter().enumerate() {
                let (Some(phase), n) = (p, nets[j]) else { continue };
                if rep.pinned.contains(&n) {
                    continue;
                }
                let nc = Clk { root: r, phase };
                let merged = match rep.clocks.get(&n) {
                    None => nc,
                    Some(old) if old.root != nc.root => Clk { root: MULTI, phase: None },
                    Some(old) if old.phase != nc.phase => Clk { root: old.root, phase: None },
                    Some(old) => *old,
                };
                rep.clocks.insert(n, merged);
            }
            changed = true;
            break;
        }
    }
    changed
}

/// Memory loop (exhaustive window) with ungated clocks of one root among its
/// window inputs (`pure_clock`: one net, as in a TSPC flop, or a complementary
/// pair) that holds state for every input vector consistent with the clock:
/// in each phase one half holds, so an odd loop of this kind toggles once per
/// clock period.
fn clocked_odd_ring(
    ckt: &Circuit,
    st: &Structure,
    seed_nets: &HashSet<u32>,
    rep: &Report,
    rev: &mut Option<HashMap<u32, Vec<u32>>>,
    li: usize,
) -> bool {
    let l = &rep.loops[li];
    let by_vec = &st.window[li].5;
    let ins = &l.window_inputs;
    let k = ins.len();
    let known = |i: &u32| rep.clocks.get(i).is_some_and(|c| c.root != MULTI && c.phase.is_some());
    if l.verdict != Verdict::Memory || by_vec.len() != 1 << k || !ins.iter().any(known) {
        return false;
    }
    // every clocked input first (cheap): dropping the gated ones only adds
    // clock-consistent vectors, so a loop that fails here fails below too
    let all: Vec<Option<Clk>> = ins.iter().map(|i| rep.clocks.get(i).copied().filter(|c| c.root != MULTI && c.phase.is_some())).collect();
    if !holds_per_root(&all, by_vec, k) {
        return false;
    }
    // (built once per pass, only when a loop gets this far)
    let rev = rev.get_or_insert_with(|| box_sources(rep));
    let clk: Vec<Option<Clk>> = all
        .iter()
        .zip(ins)
        .map(|(c, &i)| c.filter(|_| pure_clock(ckt, st, seed_nets, rep, rev, i)))
        .collect();
    holds_per_root(&clk, by_vec, k)
}

/// Some root whose clocked inputs (`clk`, by window input) leave only holding
/// vectors among those consistent with the clock.
fn holds_per_root(clk: &[Option<Clk>], by_vec: &[u8], k: usize) -> bool {
    let mut roots: Vec<usize> = clk.iter().flatten().map(|c| c.root).collect();
    roots.sort_unstable();
    roots.dedup();
    roots.into_iter().any(|r| {
        let (mut mask, mut inv) = (0usize, 0usize);
        for (b, c) in clk.iter().enumerate() {
            if let Some(Clk { root, phase: Some(p) }) = c {
                if *root == r {
                    mask |= 1 << b;
                    if *p {
                        inv |= 1 << b;
                    }
                }
            }
        }
        // one clock net (TSPC: both halves on CK) or a complementary pair
        if mask == 0 {
            return false;
        }
        (0..1usize << k).all(|v| {
            let c = v & mask;
            (c != inv & mask && c != !inv & mask) || by_vec[v] == 1
        })
    })
}

/// Closed-child (`--hier`) sources of each net: the ports with an edge into it.
fn box_sources(rep: &Report) -> HashMap<u32, Vec<u32>> {
    let mut rev: HashMap<u32, Vec<u32>> = HashMap::default();
    for (&i, outs) in &rep.box_edges {
        for &(o, _) in outs {
            rev.entry(o).or_default().push(i);
        }
    }
    for g in &rep.box_groups {
        for &o in &g.outs {
            rev.entry(o).or_default().extend(g.ins.iter().copied());
        }
    }
    for v in rev.values_mut() {
        v.sort_unstable();
        v.dedup();
    }
    rev
}

/// Net `n` carries its root ungated: back through single-input stages (in this
/// level or closed children) it reaches a seed clock, an oscillator / divider
/// root loop, or a loop that `clock_driven_loops` already re-marked.
fn pure_clock(
    ckt: &Circuit,
    st: &Structure,
    seed_nets: &HashSet<u32>,
    rep: &Report,
    rev: &HashMap<u32, Vec<u32>>,
    mut n: u32,
) -> bool {
    for _ in 0..256 {
        if seed_nets.contains(&n) {
            return true;
        }
        if let Some(li) = rep.loop_of[n as usize] {
            let l = &rep.loops[li];
            return l.divider || l.osc_from_top || (l.verdict == Verdict::Comb && st.window[li].0 == Verdict::Memory);
        }
        let srcs: Vec<u32> = match ckt.ccc_of[n as usize] {
            Some(c) if ckt.cccs[c].outputs.contains(&n) => {
                ckt.cccs[c].inputs.iter().copied().filter(|&i| !ckt.flat.is_supply[i as usize]).collect()
            }
            _ => rev.get(&n).cloned().unwrap_or_default(),
        };
        match srcs[..] {
            [x] => n = x,
            _ => return false,
        }
    }
    false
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
        clocks.insert(n, Clk { root, phase: ph.get(&n).copied().flatten() });
    }
}

fn propagate(ckt: &Circuit, rep: &mut Report) {
    let nn = ckt.flat.net_names.len();
    let mut blocked = vec![false; nn];
    let mut comb_loop = vec![false; nn];
    for (n, b) in blocked.iter_mut().enumerate() {
        let lo = rep.loop_of[n].map(|l| &rep.loops[l]);
        *b = ckt.flat.is_supply[n] || lo.is_some_and(|l| l.storage() || l.oscillator);
        comb_loop[n] = lo.is_some_and(|l| l.verdict == Verdict::Comb);
    }
    // CCCs that take each net as an input
    let mut in_cccs: Vec<Vec<usize>> = vec![vec![]; nn];
    for (c, cc) in ckt.cccs.iter().enumerate() {
        if ckt.tables[c].is_some() {
            for &i in &cc.inputs {
                in_cccs[i as usize].push(c);
            }
        }
    }
    let mut synth: HashMap<u32, Vec<(u32, Pol)>> = HashMap::default();
    for l in &rep.loops {
        if l.verdict == Verdict::Comb {
            for &(i, o, p) in &l.synth {
                synth.entry(i).or_default().push((o, p));
            }
        }
    }
    let mut memo = RespMemo::default();
    let mut work: VecDeque<u32> = rep.clocks.keys().copied().collect();
    while let Some(i) = work.pop_front() {
        let ci = rep.clocks[&i];
        let mut outs: Vec<(u32, Pol)> = vec![];
        for &e in &ckt.out_adj[i as usize] {
            if ckt.influence_only[e] {
                continue;
            }
            let ed = &ckt.edges[e];
            // tabulated CCCs are handled below with all clock inputs moved together
            if ckt.ccc_of[ed.to as usize].is_some_and(|c| ckt.tables[c].is_some()) {
                continue;
            }
            // inside a false (combinational) loop use the window function instead
            if comb_loop[ed.to as usize] && rep.loop_of[ed.to as usize] == rep.loop_of[i as usize] {
                continue;
            }
            if comb_loop[ed.to as usize] && rep.loops[rep.loop_of[ed.to as usize].unwrap()].window_inputs.contains(&i) {
                continue;
            }
            outs.push((ed.to, ed.pol));
        }
        if let Some(s) = synth.get(&i) {
            outs.extend(s.iter().copied());
        }
        // through closed children (`--hier`), by their port-to-port summaries
        if let Some(s) = rep.box_edges.get(&i) {
            outs.extend(s.iter().copied());
        }
        for &g in rep.group_of.get(&i).into_iter().flatten() {
            let e = &rep.box_groups[g as usize];
            outs.extend(e.outs.iter().map(|&o| (o, e.pol)));
        }
        if ci.root != MULTI && ci.phase.is_some() {
            for &c in &in_cccs[i as usize] {
                let cr = clocked_response(ckt, rep, c, ci.root, &mut memo);
                for (o, pol, dynamic) in cr {
                    if dynamic {
                        rep.dynamic.insert(o);
                    }
                    let li = rep.loop_of[o as usize];
                    if comb_loop[o as usize]
                        && (li == rep.loop_of[i as usize] || rep.loops[li.unwrap()].window_inputs.contains(&i))
                    {
                        continue;
                    }
                    // `pol` is relative to the root; make it relative to `i`
                    let pol = match (pol, ci.phase) {
                        (Pol::Pos, Some(true)) => Pol::Neg,
                        (Pol::Neg, Some(true)) => Pol::Pos,
                        (p, _) => p,
                    };
                    outs.push((o, pol));
                }
            }
        } else {
            // unknown phase / several roots: plain reachability through the CCC
            for &c in &in_cccs[i as usize] {
                for &o in &ckt.cccs[c].outputs {
                    if ckt.out_adj[i as usize].iter().any(|&e| ckt.edges[e].to == o) {
                        outs.push((o, Pol::Unk));
                    }
                }
            }
        }
        for (o, pol) in outs {
            if blocked[o as usize] || rep.pinned.contains(&o) {
                continue;
            }
            let nc = Clk { root: ci.root, phase: if ci.root == MULTI { None } else { combine(ci.phase, pol) } };
            let merged = match rep.clocks.get(&o) {
                None => nc,
                Some(old) if old.root != nc.root => Clk { root: MULTI, phase: None },
                Some(old) if old.phase != nc.phase => Clk { root: old.root, phase: None },
                Some(old) => *old,
            };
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
    ties: Vec<(u8, u8)>,
    selfs: Vec<(u8, u8)>,
}

type RespMemo = HashMap<RespKey, std::rc::Rc<Vec<(usize, Pol, bool)>>>;

fn resp_key(ckt: &Circuit, rep: &Report, c: usize, root: usize) -> Option<RespKey> {
    let cc = &ckt.cccs[c];
    let t = ckt.tables[c].as_ref()?;
    let (mut mask, mut on0) = (0usize, 0usize);
    for (ii, i) in cc.inputs.iter().enumerate() {
        if let Some(Clk { root: r, phase: Some(inv) }) = rep.clocks.get(i).copied() {
            if r == root {
                mask |= 1 << ii;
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
    let selfs = cc
        .inputs
        .iter()
        .enumerate()
        .filter_map(|(jj, i)| cc.outputs.iter().position(|o| o == i).map(|om| (jj as u8, om as u8)))
        .collect();
    Some(RespKey { table: std::sync::Arc::as_ptr(t) as usize, mask, on0, ties, selfs })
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
fn clocked_response(ckt: &Circuit, rep: &Report, c: usize, root: usize, memo: &mut RespMemo) -> Vec<(u32, Pol, bool)> {
    let Some(key) = resp_key(ckt, rep, c, root) else {
        return vec![];
    };
    let outs = &ckt.cccs[c].outputs;
    if let Some(r) = memo.get(&key) {
        return r.iter().map(|&(oi, p, d)| (outs[oi], p, d)).collect();
    }
    let t = ckt.tables[c].as_ref().unwrap();
    let ni = ckt.cccs[c].inputs.len();
    let r = response_idx(t, ni, outs.len(), &key);
    let res = r.iter().map(|&(oi, p, d)| (outs[oi], p, d)).collect();
    memo.insert(key, std::rc::Rc::new(r));
    res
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
    let mut res = vec![];
    for oi in 0..no {
        let pol = match (p[oi], n[oi]) {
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

fn assign(list: &[(u32, bool)], r: bool) -> Vec<(u32, bool)> {
    list.iter().map(|&(n, p)| (n, r ^ p)).collect()
}

/// Split a coarse storage SCC into latch cores by clock-phase conditioning.
fn split_cores(ckt: &Circuit, rep: &Report, li: usize) -> Vec<Core> {
    let l = &rep.loops[li];
    let cccs = loop_cccs(ckt, &l.nets);
    let clk_in: Vec<u32> = {
        let mut v: Vec<u32> =
            cccs.iter().flat_map(|&c| ckt.cccs[c].inputs.iter().copied()).filter(|i| rep.clocks.contains_key(i) && rep.loop_of[*i as usize] != Some(li)).collect();
        v.sort();
        v.dedup();
        v
    };
    let mut cores: Vec<Vec<u32>> = vec![];
    let cond = clock_condition(rep, &clk_in);
    let phases: Vec<Vec<(u32, bool)>> = match &cond {
        Some((_, list)) => vec![assign(list, false), assign(list, true)],
        None if !clk_in.is_empty() => vec![vec![(clk_in[0], false)], vec![(clk_in[0], true)]],
        None => vec![vec![]],
    };
    let set: HashSet<u32> = l.nets.iter().copied().collect();
    let idx: HashMap<u32, usize> = l.nets.iter().enumerate().map(|(i, &n)| (n, i)).collect();
    for fixed in &phases {
        let mut adj = vec![vec![]; l.nets.len()];
        for &n in &l.nets {
            for &e in &ckt.out_adj[n as usize] {
                let ed = &ckt.edges[e];
                if !set.contains(&ed.to) {
                    continue;
                }
                let c = ckt.ccc_of[ed.to as usize].unwrap();
                if fixed.is_empty() || ckt.sens(c, ed.to, ed.from, fixed) {
                    adj[idx[&n]].push(idx[&ed.to] as u32);
                }
            }
        }
        for comp in tarjan(&adj) {
            if comp.len() < 2 {
                continue;
            }
            let mut nets: Vec<u32> = comp.iter().map(|&i| l.nets[i as usize]).collect();
            nets.sort();
            if !cores.contains(&nets) {
                cores.push(nets);
            }
        }
    }
    if cores.is_empty() {
        cores.push(l.nets.clone());
    }
    cores.into_iter().map(|nets| classify_core(ckt, rep, li, nets)).collect()
}

/// The nets form one strongly connected cycle over edges sensitive under `fixed`.
fn closes(ckt: &Circuit, nets: &[u32], fixed: &[(u32, bool)]) -> bool {
    let idx: HashMap<u32, usize> = nets.iter().enumerate().map(|(i, &n)| (n, i)).collect();
    let mut adj = vec![vec![]; nets.len()];
    for &n in nets {
        for &e in &ckt.out_adj[n as usize] {
            let ed = &ckt.edges[e];
            let Some(&j) = idx.get(&ed.to) else { continue };
            let c = ckt.ccc_of[ed.to as usize].unwrap();
            if ckt.sens(c, ed.to, ed.from, fixed) {
                adj[idx[&n]].push(j as u32);
            }
        }
    }
    tarjan(&adj).iter().any(|comp| comp.len() == nets.len())
}

fn classify_core(ckt: &Circuit, rep: &Report, li: usize, nets: Vec<u32>) -> Core {
    let set: HashSet<u32> = nets.iter().copied().collect();
    let cccs = loop_cccs(ckt, &nets);
    let mut clk_in: Vec<u32> =
        cccs.iter().flat_map(|&c| ckt.cccs[c].inputs.iter().copied()).filter(|i| rep.clocks.contains_key(i) && rep.loop_of[*i as usize] != Some(li)).collect();
    clk_in.sort();
    clk_in.dedup();
    let weak = nets.iter().any(|&n| {
        ckt.in_adj[n as usize].iter().any(|&e| set.contains(&ckt.edges[e].from) && ckt.edges[e].weak)
    });
    if cccs.iter().any(|&c| ckt.tables[c].is_none()) {
        return Core { nets, class: CoreClass::Unknown, clock_inputs: clk_in, samples_clock: false };
    }
    // a weak keeper loop is a dynamic-node keeper (domino), unless the conditioning
    // below shows a latch: data in one phase, held by the loop in the other
    // (pulsed half latch: TG + inverter + weak feedback PMOS)
    if weak && clk_in.is_empty() {
        return Core { nets, class: CoreClass::Keeper { clocked: false }, clock_inputs: clk_in, samples_clock: false };
    }
    if clk_in.is_empty() {
        return Core { nets, class: CoreClass::UnclockedBistable, clock_inputs: clk_in, samples_clock: false };
    }
    let (root, list) = match clock_condition(rep, &clk_in) {
        Some((r, l)) => (r, l),
        None => (rep.clocks[&clk_in[0]].root, vec![(clk_in[0], false)]),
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
                    let ctl = rep.clocks.get(&i).is_some_and(|c| c.root == root)
                        && rep.loop_of[i as usize] != Some(li);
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
    // without a conditioning root (every clock input carries several roots, e.g.
    // a mux of CK and WCK), the phases above are values of one ctrl net, not of a
    // root: the core is clocked, but not a latch of any one root
    let class = if root == MULTI {
        CoreClass::ClockedOther
    } else if data_s[0] != data_s[1] {
        let t = if data_s[1] { 1 } else { 0 };
        if loop_s[1 - t] {
            CoreClass::TransparentLatch { root, transparent_when: t == 1 }
        } else {
            CoreClass::ClockedOther
        }
    } else if loop_s[0] != loop_s[1] {
        CoreClass::ClockedRegenerative
    } else {
        CoreClass::ClockedOther
    };
    let class = match class {
        // keeper loop that still closes in the hold phase: a latch with weak feedback
        CoreClass::TransparentLatch { transparent_when, .. }
            if !weak || closes(ckt, &nets, &assign(&list, !transparent_when)) =>
        {
            class
        }
        _ if weak => CoreClass::Keeper { clocked: true },
        _ => class,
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
            "devices: {} MOS, typed {} ({} polarity classes, {} conflicts)",
            t.mos, t.typed, t.components, t.conflicts
        );
        let _ = writeln!(
            s,
            "model-name typed: {} (mismatch vs structure: {}); standard-cell instances: {}",
            t.model_typed,
            t.model_mismatch,
            ckt.flat.std_cells.len()
        );
        let _ = writeln!(s, "CCCs: {} ({} opaque)", ckt.cccs.len(), ckt.tables.iter().filter(|t| t.is_none()).count());
        let _ = writeln!(s, "diode-connected nets (analog hint): {}", ckt.self_loops.len());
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
                "loop#{i} {:?} {:?}{}{}{}{}{} nets={:?}",
                l.parity,
                l.verdict,
                if l.sampled { "(sampled: no memory found)" } else { "" },
                if l.oscillator { " OSC" } else { "" },
                if l.osc_from_top { "(from TOP clock)" } else { "" },
                if l.config_osc { "(mode: holds state only for some static input values)" } else { "" },
                if l.divider { " DIVIDER" } else { "" },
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
    let mut synth: HashMap<u32, Vec<u32>> = HashMap::default();
    for l in &rep.loops {
        for &(i, o, _) in &l.synth {
            synth.entry(i).or_default().push(o);
        }
    }
    // everything a net drives, as clock propagation sees it
    let fanout = |i: u32| -> Vec<u32> {
        let mut v: Vec<u32> = ckt.out_adj[i as usize].iter().filter(|&&e| !ckt.influence_only[e]).map(|&e| ckt.edges[e].to).collect();
        for &c in &in_cccs[i as usize] {
            v.extend(ckt.cccs[c].outputs.iter().copied().filter(|&o| o != i));
        }
        v.extend(synth.get(&i).into_iter().flatten().copied());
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
    let mut fan: HashMap<u32, Vec<u32>> = HashMap::default();
    let mut nets: Vec<u32> = rep.clocks.keys().copied().collect();
    nets.sort_unstable();
    for &n in &nets {
        let v = fanout(n);
        for &o in &v {
            if o != n && rep.clocks.contains_key(&o) {
                driven.insert(o);
            }
        }
        fan.insert(n, v);
    }
    while let Some(n) = q.pop_front() {
        let d = depth[&n] + 1;
        for &o in &fan[&n] {
            if rep.clocks.contains_key(&o) && !depth.contains_key(&o) {
                depth.insert(o, d);
                q.push_back(o);
            }
        }
    }
    let mut out = vec![];
    for &n in &nets {
        if f.is_supply[n as usize] || ctrl.contains(&n) {
            continue;
        }
        if rep.loop_of[n as usize].is_some_and(|l| rep.loops[l].storage() || rep.loops[l].oscillator) {
            continue;
        }
        if is_port.contains(&n) && driven.contains(&n) {
            continue;
        }
        let v = &fan[&n];
        if v.iter().any(|&o| o != n && (rep.clocks.contains_key(&o) || rep.loop_of[o as usize].is_some_and(|l| rep.loops[l].storage()))) {
            continue;
        }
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
