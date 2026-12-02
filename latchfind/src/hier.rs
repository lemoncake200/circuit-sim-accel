//! Hierarchical analysis (`--hier`): every subckt is analyzed at its own level,
//! once per clock context, and the result is reused for every instance.
//!
//! A full-chip netlist repeats the same blocks many times (a mat, a sense-amp
//! row, a decoder slice). Flattening (even only the clock cone) materializes
//! every copy; here a master is built with its children closed, the clocks its
//! parent sees on its ports are seeded there, and each closed child that a
//! clock reaches is analyzed the same way, recursively, memoized by
//! `(master, context)`. The context is the clock value on each port (root slot
//! + phase, so `CK` / `CKB` of one root stay correlated), or "reached" (a
//! clock reaches the port through logic, for oscillator detection).
//!
//! The graph stays connected across ports:
//! - down: the parent's clocks on a child's ports are the child's seeds;
//! - up: the clocks the child drives on its ports (and the roots it derives:
//!   oscillators, dividers) are seeded back in the parent, which is analyzed
//!   again until nothing changes (a clock can leave a child, pass the parent's
//!   logic and enter another child, or the same one);
//! - across: where a structure the analysis must see whole crosses a port, the
//!   child is expanded into the parent instead of being a box, when its subtree
//!   is small (at most [`OPEN_LIMIT`] devices): a channel-connected component
//!   split across the boundary with a clock on it (a TG cell, a tri-state
//!   driver) or a loop through the child that a clock touches (a latch made of
//!   gate cells, a divider through a flop cell; summary paths of `summary.rs`).
//!   A larger child in that position stays a box and is listed as a boundary
//!   note (`boundary_ccc` / `boundary_loop`) for review.
//! - latch outputs: a storage net that is a port gets the readers on the
//!   parent side added to its `out` nets (one CCC level, or a box's reach pair).
//!
//! Children that no clock reaches (array mats, data paths) are never built.
//! Children with no clock on a port pass reachability through their summary
//! `reach` pairs; one holding an odd loop (`summary::CellSummary::osc`) is
//! analyzed when reached, so a free-running oscillator behind logic is found.
//!
//! Memory is bounded by the largest single level plus the per-master results,
//! not by the flattened size. Output (`--latches`) has the same fields and
//! flat net names as a flat run; it is written by walking the instance tree.

use crate::analysis::{analyze_seeded, Clk, Derived, Report, Seeds, MULTI};
use crate::cache::CccCache;
use crate::cdl::{DevKind, Library, Open};
use crate::circuit::Circuit;
use crate::config::Config;
use crate::fx::{FxHashMap, FxHashSet};
use crate::latches::{self, js};
use crate::summary::{self, CellSummary};
use std::io::Write;

/// A closed child whose subtree has at most this many devices is expanded into
/// its parent when a clocked structure crosses its boundary.
pub const OPEN_LIMIT: u64 = crate::cone::SMALL_SUBTREE;
/// A closed child on a loop that a clock drives (a burst ring or a one-shot
/// through a long delay cell) is expanded up to this size.
pub const LOOP_OPEN_LIMIT: u64 = 1 << 16;
/// Steps searched from a clocked net for [`OpenSmall::Reconvergent`].
pub const RECONV_DEPTH: usize = 48;
/// Rounds of the per-level fixpoint (child outputs seeded back).
const MAX_ROUNDS: usize = 16;

/// Value on one port of a child, seen from its parent.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum PortCtx {
    /// Clock of context root `slot`; phase relative to it (None = unknown);
    /// `dynamic`: the net can float (precharged node, tri-state driver).
    Clock { slot: u16, phase: Option<bool>, dynamic: bool },
    /// Clock of several roots.
    Multi,
    /// Reached from a clock through logic, not clock-like.
    Reached,
}

/// Sorted by port index.
pub type Ctx = Vec<(u16, PortCtx)>;

/// A clock root as seen inside a cell.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum RootRef {
    /// Root of the cell's context (resolved by the instance's parent).
    Ctx(u16),
    /// Root derived inside the cell (oscillator, divider, or one of a child's),
    /// named relative to the cell: the full name is instance path + `/` + this.
    Local(String),
}

/// Extension point for analyses built on `--hier` (pulsefind): each level can
/// expand its small clock-reached children and add clock roots of its own.
pub trait LevelHook {
    /// Which closed children of at most [`OPEN_LIMIT`] devices to expand into an
    /// analyzed level, so structures built from gate cells (a chop: delay cells +
    /// NAND) are whole.
    fn open_small(&self) -> OpenSmall {
        OpenSmall::No
    }
    /// Roots derived from a level's analysis (`master` None = top cell). Called
    /// every round; the roots are seeded (pinned) and the level analyzed again
    /// until they stop changing.
    fn derive(&self, master: Option<&str>, ckt: &Circuit, rep: &Report) -> LevelDerived;
}

/// See [`LevelHook::open_small`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpenSmall {
    /// Only what the analysis itself needs (boundary-crossing structures).
    No,
    /// Small children on a path between a clocked net and a net it reaches by two
    /// different branches (within [`RECONV_DEPTH`] steps of this level's logic and
    /// children's reach pairs): the cells a pulse generator or any other clock
    /// reconvergence is made of. Cells off such paths stay closed and are analyzed
    /// once per context like any child.
    Reconvergent,
    /// Every small child (also logic no clock reaches: pulses made from data).
    All,
}

/// What a [`LevelHook`] adds to one level.
#[derive(Clone, Debug, Default)]
pub struct LevelDerived {
    pub roots: Vec<DerivedRoot>,
    /// Review tags for latches of this level whose ctrl net is the given net.
    pub ctrl_review: Vec<(u32, String)>,
}

/// A derived root plus what to print about it.
#[derive(Clone, Debug)]
pub struct DerivedRoot {
    pub derived: Derived,
    /// Extra fields of its JSON record (`Field::Net` is written as a flat name).
    pub fields: Vec<(String, Field)>,
    /// Review tags added to every latch this root controls.
    pub review: Vec<String>,
}

#[derive(Clone, Debug)]
pub enum Field {
    Net(u32),
    /// A JSON string made of literal text and net names.
    Text(Vec<TextPart>),
    /// JSON value text, written as is.
    Raw(String),
}

#[derive(Clone, Debug)]
pub enum TextPart {
    Lit(String),
    Net(u32),
}

/// A field as kept in a cell result (nets by local name, mapped when written).
#[derive(Clone, Debug)]
enum HField {
    Net(String),
    Text(Vec<Result<String, String>>), // Ok = local net name, Err = literal
    Raw(String),
}

/// A derived root as kept in a cell result.
#[derive(Clone, Debug)]
struct HRoot {
    name: String,
    fields: Vec<(String, HField)>,
    review: Vec<String>,
}

#[derive(Clone, Debug)]
struct HCtrl {
    net: String,
    root: Option<RootRef>,
    inverted: Option<bool>,
}

#[derive(Clone, Debug)]
struct HLatch {
    class: String,
    root: Option<RootRef>,
    transparent_when: Option<bool>,
    ctrl: Vec<HCtrl>,
    data: Vec<String>,
    storage: Vec<String>,
    out: Vec<String>,
    samples_clock: bool,
    divider: bool,
    review: Vec<String>,
}

/// An analyzed child instance inside a cell.
#[derive(Clone, Debug)]
struct BoxUse {
    /// Instance path relative to the cell.
    path: String,
    /// Child port index -> net name in the cell.
    ports: Vec<(u16, String)>,
    /// Child context slot -> root in the cell.
    roots: Vec<RootRef>,
    result: usize,
    /// Child storage ports: readers' output nets in the cell (latch `out`).
    port_out: Vec<(u16, Vec<String>)>,
}

/// Value a cell drives (or sees) on its port.
#[derive(Clone, Debug, PartialEq, Eq)]
enum PortOut {
    Clock { root: RootRef, phase: Option<bool>, dynamic: bool },
    Multi,
    Reached,
}

#[derive(Debug)]
struct CellResult {
    master: String,
    /// Local net name of each port (index = port order).
    port_names: Vec<String>,
    latches: Vec<HLatch>,
    boxes: Vec<BoxUse>,
    outputs: Vec<(u16, PortOut)>,
    /// Ports that are storage nets of a latch inside (directly or below).
    storage_ports: Vec<u16>,
    /// Boundary notes: (instance path relative to the cell, code).
    boundary: Vec<(String, &'static str)>,
    report: Option<String>,
    /// Latches in this cell or below (instances without any are not walked).
    any_latch: bool,
    /// Roots a [`LevelHook`] derived here.
    derived: Vec<HRoot>,
    /// Derived roots in this cell or below.
    any_derived: bool,
    /// Oscillating loops here that no clock reaches (local net names).
    free_osc: Vec<Vec<String>>,
}

#[derive(Debug, Default, Clone)]
pub struct HierStats {
    /// (master, context) pairs analyzed.
    pub cells: usize,
    /// Largest single level built: devices, nets.
    pub max_devices: usize,
    pub max_nets: usize,
    /// Children expanded into their parent (boundary-crossing structures).
    pub opened: usize,
    /// Levels whose fixpoint hit `MAX_ROUNDS`.
    pub unconverged: usize,
    pub summaries_built: usize,
}

pub struct Hier<'a> {
    lib: &'a Library,
    cfg: &'a Config,
    cache: &'a mut CccCache,
    sums: FxHashMap<String, CellSummary>,
    sizes: FxHashMap<String, u64>,
    chan_ports: FxHashMap<String, Vec<bool>>,
    gate_ports: FxHashMap<String, Vec<bool>>,
    /// Small masters with a channel path between two signal ports (TG, pass gate).
    pass: std::cell::RefCell<FxHashMap<String, bool>>,
    memo: FxHashMap<(String, Ctx), usize>,
    results: Vec<CellResult>,
    include_unclocked: bool,
    want_report: bool,
    top: usize,
    top_roots: Vec<String>,
    pub stats: HierStats,
    last_progress: std::time::Instant,
    depth: usize,
    hook: Option<&'a dyn LevelHook>,
}

/// Nets on a path from a stem (`is_stem`, with two or more successors) to a net
/// the stem reaches through two different first steps, within `depth` steps.
fn reconvergent_paths(adj: &[Vec<u32>], nn: usize, is_stem: impl Fn(u32) -> bool, depth: usize) -> Vec<bool> {
    const MANY: u32 = u32::MAX;
    let mut rev: Vec<Vec<u32>> = vec![vec![]; nn];
    for (a, outs) in adj.iter().enumerate() {
        for &b in outs {
            rev[b as usize].push(a as u32);
        }
    }
    let mut on = vec![false; nn];
    // branch label per net for the current stem (MANY = reached by two branches)
    let mut label: FxHashMap<u32, u32> = FxHashMap::default();
    for s in 0..nn as u32 {
        let mut succ: Vec<u32> = adj[s as usize].iter().copied().filter(|&t| t != s).collect();
        succ.sort_unstable();
        succ.dedup();
        if succ.len() < 2 || !is_stem(s) {
            continue;
        }
        label.clear();
        label.insert(s, MANY - 1);
        let mut meet: Vec<u32> = vec![];
        let mut frontier: Vec<u32> = vec![];
        for (k, &t) in succ.iter().enumerate() {
            label.insert(t, k as u32);
            frontier.push(t);
        }
        for _ in 1..depth {
            let mut next = vec![];
            for x in frontier.drain(..) {
                let lx = label[&x];
                for &y in &adj[x as usize] {
                    match label.get(&y).copied() {
                        None => {
                            label.insert(y, lx);
                            next.push(y);
                        }
                        Some(ly) if ly != lx && ly != MANY && ly != MANY - 1 => {
                            label.insert(y, MANY);
                            meet.push(y);
                        }
                        _ => {}
                    }
                }
            }
            if next.is_empty() {
                break;
            }
            frontier = next;
        }
        // nets on a path stem -> meeting net: backward from the meeting nets inside
        // what the stem reached
        let mut seen: FxHashSet<u32> = FxHashSet::default();
        let mut st = meet;
        while let Some(x) = st.pop() {
            if !seen.insert(x) {
                continue;
            }
            on[x as usize] = true;
            if x == s {
                continue;
            }
            for &p in &rev[x as usize] {
                if label.contains_key(&p) {
                    st.push(p);
                }
            }
        }
    }
    on
}

/// Where `Hier::emit` writes.
enum Sink<'x> {
    Latches {
        w: &'x mut dyn Write,
        count: &'x mut usize,
        root_review: &'x FxHashMap<String, Vec<String>>,
        used: &'x mut FxHashSet<String>,
    },
    Roots {
        out: &'x mut Vec<(String, String, Vec<String>)>,
    },
}

/// Seeds of a level: context ports plus what children drive back.
struct LevelSeeds {
    seeds: Seeds,
    /// Number of leading roots that are context slots.
    nslots: usize,
}

impl<'a> Hier<'a> {
    /// Analyze from `top` with the `--clock` specs (nets of the top cell).
    /// `state` holds the master summaries between runs (see `cone::ConeState`).
    #[allow(clippy::too_many_arguments)]
    pub fn run(
        lib: &'a Library,
        top: Option<&str>,
        cfg: &'a Config,
        clocks: &[String],
        cache: &'a mut CccCache,
        state: &mut crate::cone::ConeState,
        include_unclocked: bool,
        want_report: bool,
    ) -> Result<Hier<'a>, String> {
        Self::run_hooked(lib, top, cfg, clocks, cache, state, include_unclocked, want_report, None)
    }

    /// [`Hier::run`] with a [`LevelHook`] (derived roots per level).
    #[allow(clippy::too_many_arguments)]
    pub fn run_hooked(
        lib: &'a Library,
        top: Option<&str>,
        cfg: &'a Config,
        clocks: &[String],
        cache: &'a mut CccCache,
        state: &mut crate::cone::ConeState,
        include_unclocked: bool,
        want_report: bool,
        hook: Option<&'a dyn LevelHook>,
    ) -> Result<Hier<'a>, String> {
        let hashes = summary::subtree_hashes(lib, summary::fnv(0, format!("{cfg:?}").as_bytes()));
        let ts = std::time::Instant::now();
        let (mut sums, built) = summary::summarize(lib, cfg, cache, &hashes, &state.summaries);
        if crate::cone::progress() {
            eprintln!(
                "[summary] {} masters, {built} built ({} reused), {:.1} s, RSS {} MB",
                sums.len(),
                sums.len().saturating_sub(built),
                ts.elapsed().as_secs_f64(),
                crate::cone::rss_mb().0
            );
        }
        state.summaries = hashes.iter().filter_map(|(n, &h)| sums.get(n).map(|s| (h, s.clone()))).collect();
        // rail values known in a parent orient gate cells that cannot do it alone
        // (applied after caching: they depend on where the cell is used)
        let refined = summary::refine_with_rails(lib, cfg, cache, &mut sums);
        if crate::cone::progress() && refined > 0 {
            eprintln!("[summary] {refined} masters rebuilt with rail values from their parents");
        }
        let mut h = Hier {
            lib,
            cfg,
            cache,
            sums,
            sizes: lib.subtree_sizes(),
            chan_ports: lib.channel_ports(),
            gate_ports: lib.gate_ports(),
            pass: Default::default(),
            memo: FxHashMap::default(),
            results: vec![],
            include_unclocked,
            want_report,
            top: 0,
            top_roots: vec![],
            stats: HierStats { summaries_built: built, ..Default::default() },
            last_progress: std::time::Instant::now(),
            depth: 0,
            hook,
        };
        h.top_roots = clocks.iter().map(|s| s.split(':').next().unwrap_or("").to_string()).collect();
        let specs = clocks.to_vec();
        h.top = h.cell(top, &|ckt: &Circuit| {
            Seeds::from_specs(ckt, &specs).map_err(|e| format!("{e} (with --hier, --clock names a net of the top cell)"))
        })?;
        Ok(h)
    }

    fn child(&mut self, master: &str, ctx: &Ctx) -> Result<usize, String> {
        if let Some(&r) = self.memo.get(&(master.to_string(), ctx.clone())) {
            return Ok(r);
        }
        let nslots = ctx.iter().filter_map(|(_, c)| if let PortCtx::Clock { slot, .. } = c { Some(*slot as usize + 1) } else { None }).max().unwrap_or(0);
        let ctx2 = ctx.clone();
        let r = self.cell(Some(master), &move |ckt: &Circuit| {
            let mut s = Seeds { roots: (0..nslots).map(|i| format!("@{i}")).collect(), ..Default::default() };
            for &(k, c) in &ctx2 {
                let Some(&n) = ckt.flat.top_ports.get(k as usize) else {
                    continue;
                };
                match c {
                    PortCtx::Clock { slot, phase, dynamic } => {
                        s.clocks.push((n, Clk { root: slot as usize, phase }));
                        if dynamic {
                            s.dynamic.push(n);
                        }
                    }
                    PortCtx::Multi => s.clocks.push((n, Clk { root: MULTI, phase: None })),
                    PortCtx::Reached => s.reach.push(n),
                }
            }
            Ok(s)
        })?;
        self.memo.insert((master.to_string(), ctx.clone()), r);
        Ok(r)
    }

    /// Analyze one cell (master, or the top-level elements when `None`) with
    /// the seeds `base` builds on its circuit; returns its result index.
    fn cell(&mut self, master: Option<&str>, base: &dyn Fn(&Circuit) -> Result<Seeds, String>) -> Result<usize, String> {
        self.stats.cells += 1;
        let t_cell = std::time::Instant::now();
        let name = master.unwrap_or("(top)");
        if crate::cone::progress() && self.last_progress.elapsed().as_secs() >= 10 {
            self.last_progress = std::time::Instant::now();
            eprintln!(
                "[hier] {} cells analyzed, now {name} (depth {}), RSS {} MB",
                self.stats.cells,
                self.depth,
                crate::cone::rss_mb().0
            );
        }
        self.depth += 1;
        let mut flattens = 0usize;
        let mut open: FxHashSet<String> = FxHashSet::default();
        loop {
            let sizes = &self.sizes;
            let flat = self.lib.flatten_with(master, self.cfg, &|path, m, _| {
                if !open.contains(path) {
                    Open::No
                } else if sizes.get(m).is_some_and(|&n| n <= OPEN_LIMIT) {
                    Open::All
                } else {
                    Open::Yes
                }
            })?;
            flattens += 1;
            self.stats.max_devices = self.stats.max_devices.max(flat.devices.len());
            self.stats.max_nets = self.stats.max_nets.max(flat.net_names.len());
            let hints = summary::level_hints(&flat, &self.sums, master.and_then(|m| self.sums.get(m)), &self.chan_ports, &self.gate_ports);
            let ckt = Circuit::build_hinted(flat, self.cfg, self.cache, &hints);
            // a big level can take a while inside one analysis: say which one
            if crate::cone::progress() && ckt.flat.devices.len() >= 200_000 {
                eprintln!(
                    "[hier] analyzing {name} (depth {}): {} devices, {} nets, {} closed children, RSS {} MB",
                    self.depth - 1,
                    ckt.flat.devices.len(),
                    ckt.flat.net_names.len(),
                    ckt.flat.closed.len(),
                    crate::cone::rss_mb().0
                );
            }
            let b = base(&ckt)?;
            let nslots = b.roots.len();
            let mut lv = LevelSeeds { seeds: b.clone(), nslots };
            let mut rounds = 0;
            // which closed instances seeded each net last round
            let mut origin: FxHashMap<u32, Vec<usize>> = FxHashMap::default();
            // roots the hook derived (seeded from the next analysis on)
            let mut lvd = LevelDerived::default();
            let mut derived: Vec<Derived> = vec![];
            // per closed instance (index into flat.closed): analyzed child result and its slot map
            let (rep, boxes) = loop {
                let rep = analyze_seeded(&ckt, &lv.seeds, &derived);
                let opens = self.wanted_opens(&ckt, &rep);
                if !opens.is_empty() {
                    let before = open.len();
                    for i in opens {
                        open.insert(ckt.flat.instances[i].path.clone());
                    }
                    if open.len() > before {
                        self.stats.opened += open.len() - before;
                        break (rep, None);
                    }
                }
                if let Some(h) = self.hook {
                    let d = h.derive(master, &ckt, &rep);
                    let same = d.roots.len() == derived.len()
                        && d.roots.iter().zip(&derived).all(|(a, b)| a.derived.net == b.net && a.derived.name == b.name);
                    lvd = d;
                    if !same && rounds < MAX_ROUNDS {
                        derived = lvd.roots.iter().map(|r| r.derived.clone()).collect();
                        rounds += 1;
                        continue;
                    }
                }
                let (next, boxes, org) = self.children(&ckt, &rep, &b, &origin)?;
                origin = org;
                if next == lv.seeds || rounds >= MAX_ROUNDS {
                    if rounds >= MAX_ROUNDS {
                        self.stats.unconverged += 1;
                    }
                    break (rep, Some(boxes));
                }
                lv.seeds = next;
                rounds += 1;
            };
            let Some(boxes) = boxes else { continue };
            let r = self.finish(master, &ckt, &rep, lv.nslots, boxes, &lvd);
            self.results.push(r);
            self.depth -= 1;
            // own time only would need bookkeeping; this includes children analyzed first
            if crate::cone::progress() && t_cell.elapsed().as_secs_f64() >= 5.0 {
                eprintln!(
                    "[hier] slow cell {name}: {:.1} s incl. children, {} devices, {} nets, {} closed children, {} flattens, {} rounds",
                    t_cell.elapsed().as_secs_f64(),
                    ckt.flat.devices.len(),
                    ckt.flat.net_names.len(),
                    ckt.flat.closed.len(),
                    flattens,
                    rounds
                );
            }
            return Ok(self.results.len() - 1);
        }
    }

    /// Closed children to expand into this level: small ones that a clocked
    /// channel-connected component or a clock-touched loop crosses into.
    fn wanted_opens(&self, ckt: &Circuit, rep: &Report) -> Vec<usize> {
        let f = &ckt.flat;
        let nn = f.net_names.len();
        let sup = &f.is_supply;
        let clocked = |n: u32| rep.clocks.contains_key(&n);
        // channel connections at this level: devices, plus closed children's channel ports
        let mut chan = vec![0u32; nn];
        for d in &f.devices {
            match d.kind {
                DevKind::Mos => {
                    chan[d.pins[0] as usize] += 1;
                    chan[d.pins[2] as usize] += 1;
                }
                DevKind::Res => {
                    chan[d.pins[0] as usize] += 1;
                    chan[d.pins[1] as usize] += 1;
                }
                DevKind::Cap => {}
            }
        }
        let box_clocked: Vec<bool> =
            f.closed.iter().map(|&i| f.instances[i].ports.iter().any(|&(_, p)| !sup[p as usize] && clocked(p))).collect();
        let cp = |i: usize, k: usize| self.chan_ports.get(&f.instances[i].master).and_then(|v| v.get(k).copied()).unwrap_or(false);
        // nets with a clock in their channel-connected component: a CCC with a clock
        // input here, or a closed child with a clock on a port and a channel port on it
        let mut warm = vec![false; nn];
        for cc in &ckt.cccs {
            if cc.inputs.iter().any(|&i| clocked(i)) {
                for &n in &cc.nets {
                    warm[n as usize] = true;
                }
            }
        }
        for (bi, &i) in f.closed.iter().enumerate() {
            if box_clocked[bi] {
                for (k, &(_, p)) in f.instances[i].ports.iter().enumerate() {
                    if cp(i, k) {
                        warm[p as usize] = true;
                    }
                }
            }
            for (k, &(_, p)) in f.instances[i].ports.iter().enumerate() {
                if cp(i, k) {
                    chan[p as usize] += 1;
                }
            }
        }
        let small = |i: usize| self.sizes.get(&f.instances[i].master).is_some_and(|&n| n <= OPEN_LIMIT);
        let mut out = vec![];
        let mut want = vec![false; f.closed.len()];
        for (bi, &i) in f.closed.iter().enumerate() {
            // a pass-through cell (TG, pass gate) with a clock: which side drives
            // depends on the parent, so the CCC is only whole once it is expanded
            if box_clocked[bi] && small(i) && self.pass_through(&f.instances[i].master) {
                want[bi] = true;
            }
            // two signal ports on one net (D tied to QB: a TSPC divider): the
            // child alone sees two nets, the loop is only whole here
            let inst = &f.instances[i];
            if small(i) && inst.ports.iter().any(|&(_, p)| !sup[p as usize] && (clocked(p) || rep.reach_top[p as usize])) {
                let mut seen = FxHashSet::default();
                if inst.ports.iter().any(|&(_, p)| !sup[p as usize] && !seen.insert(p)) {
                    want[bi] = true;
                }
            }
            // CCC split across the boundary (another channel on the net here) with a clock in it
            let split = f.instances[i].ports.iter().enumerate().any(|(k, &(_, p))| {
                !sup[p as usize] && cp(i, k) && chan[p as usize] >= 2 && (warm[p as usize] || box_clocked[bi])
            });
            if split && small(i) {
                want[bi] = true;
            }
        }
        // loops through closed children (their summary `reach` pairs, any polarity:
        // an XOR in a ring has no fixed parity) that a clock touches or reaches
        let adj = summary::reach_graph(ckt, &self.sums);
        let comps = crate::analysis::tarjan(&adj);
        let mut comp = vec![u32::MAX; nn];
        for (k, c) in comps.iter().enumerate() {
            if c.len() > 1 {
                for &x in c {
                    comp[x as usize] = k as u32;
                }
            }
        }
        let mut hot = vec![false; comps.len()];
        // driven by a clock (not only reached): larger children are expanded too
        let mut clock_hot = vec![false; comps.len()];
        for n in 0..nn {
            if comp[n] != u32::MAX && (clocked(n as u32) || rep.reach_top[n]) {
                hot[comp[n] as usize] = true;
            }
            if comp[n] != u32::MAX && clocked(n as u32) {
                clock_hot[comp[n] as usize] = true;
            }
        }
        let on_loop = |i: usize| -> Vec<u32> {
            let inst = &f.instances[i];
            let mut v = vec![];
            if let Some(s) = self.sums.get(&inst.master) {
                for &(a, b) in &s.reach {
                    let (Some(pa), Some(pb)) = (inst.ports.get(a as usize), inst.ports.get(b as usize)) else { continue };
                    let c = comp[pa.1 as usize];
                    if c != u32::MAX && comp[pb.1 as usize] == c && !sup[pa.1 as usize] && !sup[pb.1 as usize] {
                        v.push(c);
                    }
                }
            }
            v
        };
        for (bi, &i) in f.closed.iter().enumerate() {
            if box_clocked[bi] {
                for c in on_loop(i) {
                    hot[c as usize] = true;
                    clock_hot[c as usize] = true;
                }
            }
        }
        let loop_size_ok = |i: usize| self.sizes.get(&f.instances[i].master).is_some_and(|&n| n <= LOOP_OPEN_LIMIT);
        for (bi, &i) in f.closed.iter().enumerate() {
            let on = on_loop(i);
            if !want[bi]
                && ((small(i) && on.iter().any(|&c| hot[c as usize]))
                    || (loop_size_ok(i) && on.iter().any(|&c| clock_hot[c as usize])))
            {
                want[bi] = true;
            }
        }
        // drivers of the window inputs of a loop a clock touches or reaches: the
        // window check needs the logic in front of the loop (CK / CKB from one
        // inverter are not independent inputs of a level shifter)
        let mut win = vec![false; nn];
        for l in &rep.loops {
            let touched = l.nets.iter().chain(&l.window_inputs).any(|&n| clocked(n) || rep.reach_top[n as usize]);
            if touched {
                for &w in &l.window_inputs {
                    win[w as usize] = true;
                }
            }
        }
        for (bi, &i) in f.closed.iter().enumerate() {
            if !want[bi]
                && small(i)
                && f.instances[i].ports.iter().enumerate().any(|(k, &(_, p))| !sup[p as usize] && win[p as usize] && cp(i, k))
            {
                want[bi] = true;
            }
        }
        match self.hook.map(|h| h.open_small()).unwrap_or(OpenSmall::No) {
            OpenSmall::No => {}
            OpenSmall::Reconvergent => {
                let on = reconvergent_paths(&adj, nn, |n| !sup[n as usize] && clocked(n), RECONV_DEPTH);
                for (bi, &i) in f.closed.iter().enumerate() {
                    if !want[bi] && small(i) && f.instances[i].ports.iter().any(|&(_, p)| !sup[p as usize] && on[p as usize]) {
                        want[bi] = true;
                    }
                }
            }
            OpenSmall::All => {
                for (bi, &i) in f.closed.iter().enumerate() {
                    if small(i) {
                        want[bi] = true;
                    }
                }
            }
        }
        for (bi, &i) in f.closed.iter().enumerate() {
            if want[bi] {
                out.push(i);
            }
        }
        out
    }

    fn pass_through(&self, master: &str) -> bool {
        if let Some(&b) = self.pass.borrow().get(master) {
            return b;
        }
        let b = self.lib.flatten(Some(master), self.cfg).is_ok_and(|f| {
            let n = f.net_names.len();
            let mut uf: Vec<usize> = (0..n).collect();
            fn root(u: &mut [usize], mut x: usize) -> usize {
                while u[x] != x {
                    u[x] = u[u[x]];
                    x = u[x];
                }
                x
            }
            for d in &f.devices {
                let (a, b) = match d.kind {
                    DevKind::Mos => (d.pins[0], d.pins[2]),
                    DevKind::Res => (d.pins[0], d.pins[1]),
                    DevKind::Cap => continue,
                };
                if !f.is_supply[a as usize] && !f.is_supply[b as usize] {
                    let (ra, rb) = (root(&mut uf, a as usize), root(&mut uf, b as usize));
                    uf[ra] = rb;
                }
            }
            let mut seen = FxHashSet::default();
            let mut ports: Vec<u32> = f.top_ports.iter().copied().filter(|&p| !f.is_supply[p as usize]).collect();
            ports.sort();
            ports.dedup();
            ports.iter().any(|&p| !seen.insert(root(&mut uf, p as usize)))
        });
        self.pass.borrow_mut().insert(master.to_string(), b);
        b
    }

    /// Analyze the closed children a clock reaches; return the next seeds of
    /// this level (base + what the children drive) and the analyzed children.
    #[allow(clippy::type_complexity)]
    fn children(
        &mut self,
        ckt: &Circuit,
        rep: &Report,
        base: &Seeds,
        origin: &FxHashMap<u32, Vec<usize>>,
    ) -> Result<(Seeds, Vec<(usize, usize, Vec<usize>)>, FxHashMap<u32, Vec<usize>>), String> {
        let f = &ckt.flat;
        let sup = &f.is_supply;
        let mut next = base.clone();
        let mut boxes = vec![];
        let mut org: FxHashMap<u32, Vec<usize>> = FxHashMap::default();
        let mut reach_set: FxHashSet<u32> = next.reach.iter().copied().collect();
        let mut dyn_set: FxHashSet<u32> = next.dynamic.iter().copied().collect();
        let in_base: FxHashSet<u32> = base.clocks.iter().map(|x| x.0).chain(base.reach.iter().copied()).collect();
        for &i in &f.closed {
            let inst = &f.instances[i];
            // context: parent root -> slot in first-seen order
            let mut slot_of: Vec<usize> = vec![];
            let mut ctx: Ctx = vec![];
            let mut any_clock = false;
            let mut any_reach = false;
            for (k, &(_, p)) in inst.ports.iter().enumerate() {
                if sup[p as usize] {
                    continue;
                }
                // a value only this child put on the net (its own output) is not its context
                if !in_base.contains(&p)
                    && ckt.ccc_of[p as usize].is_none()
                    && origin.get(&p).is_some_and(|v| v.iter().all(|&j| j == i))
                {
                    continue;
                }
                if let Some(c) = rep.clocks.get(&p) {
                    any_clock = true;
                    let pc = if c.root == MULTI {
                        PortCtx::Multi
                    } else {
                        let s = slot_of.iter().position(|&r| r == c.root).unwrap_or_else(|| {
                            slot_of.push(c.root);
                            slot_of.len() - 1
                        });
                        PortCtx::Clock { slot: s as u16, phase: c.phase, dynamic: rep.dynamic.contains(&p) }
                    };
                    ctx.push((k as u16, pc));
                } else if rep.reach_top[p as usize] {
                    any_reach = true;
                    ctx.push((k as u16, PortCtx::Reached));
                }
            }
            let sum = self.sums.get(&inst.master);
            let osc = sum.is_some_and(|s| s.osc);
            if !(any_clock || (osc && any_reach)) {
                // reachability through the child's summary
                if any_reach || any_clock {
                    if let Some(s) = sum {
                        for &(a, b) in &s.reach {
                            let (Some(pa), Some(pb)) = (inst.ports.get(a as usize), inst.ports.get(b as usize)) else { continue };
                            if rep.reach_top[pa.1 as usize] && !sup[pb.1 as usize] {
                                if reach_set.insert(pb.1) {
                                    next.reach.push(pb.1);
                                }
                                org.entry(pb.1).or_default().push(i);
                            }
                        }
                    }
                }
                continue;
            }
            if !self.lib.has(&inst.master) || self.cfg.is_blackbox(&inst.master) {
                continue;
            }
            let master = inst.master.clone();
            let r = self.child(&master, &ctx)?;
            // the child's port values, in this level's roots
            for (k, po) in self.results[r].outputs.clone() {
                // a context port comes back as it went in
                if ctx.iter().any(|&(c, _)| c == k) {
                    continue;
                }
                let Some(&(_, p)) = inst.ports.get(k as usize) else {
                    continue;
                };
                if sup[p as usize] {
                    continue;
                }
                org.entry(p).or_default().push(i);
                match po {
                    PortOut::Clock { root, phase, dynamic } => {
                        if dynamic && dyn_set.insert(p) {
                            next.dynamic.push(p);
                        }
                        let ri = match root {
                            // any root beyond the context slots (a child's root seeded last
                            // round, an oscillator or derived root of this level): by name,
                            // since `next` starts again from the context slots
                            RootRef::Ctx(s) if slot_of[s as usize] >= base.roots.len() => {
                                let name = &rep.roots[slot_of[s as usize]];
                                match next.roots.iter().position(|x| x == name) {
                                    Some(x) => x,
                                    None => {
                                        next.roots.push(name.clone());
                                        next.roots.len() - 1
                                    }
                                }
                            }
                            RootRef::Ctx(s) => slot_of[s as usize],
                            RootRef::Local(name) => {
                                let full = format!("{}/{}", inst.path, name);
                                match next.roots.iter().position(|x| *x == full) {
                                    Some(x) => x,
                                    None => {
                                        next.roots.push(full);
                                        next.roots.len() - 1
                                    }
                                }
                            }
                        };
                        next.clocks.push((p, Clk { root: ri, phase }));
                    }
                    PortOut::Multi => next.clocks.push((p, Clk { root: MULTI, phase: None })),
                    PortOut::Reached => {
                        if reach_set.insert(p) {
                            next.reach.push(p);
                        }
                    }
                }
            }
            boxes.push((i, r, slot_of));
        }
        next.clocks.sort_by_key(|&(n, c)| (n, c.root, c.phase));
        next.clocks.dedup();
        next.reach.sort();
        next.dynamic.sort();
        Ok((next, boxes, org))
    }

    fn finish(
        &mut self,
        master: Option<&str>,
        ckt: &Circuit,
        rep: &Report,
        nslots: usize,
        boxes: Vec<(usize, usize, Vec<usize>)>,
        lvd: &LevelDerived,
    ) -> CellResult {
        let f = &ckt.flat;
        let nm = |n: u32| f.name(n).to_string();
        let rref = |r: usize| -> RootRef { if r < nslots { RootRef::Ctx(r as u16) } else { RootRef::Local(rep.roots[r].clone()) } };
        let port_of: FxHashMap<u32, u16> = f.top_ports.iter().enumerate().map(|(k, &n)| (n, k as u16)).collect();
        // readers of a net at this level: outputs of CCCs here, reach pairs of closed children
        // (a net nobody reads is no output, as in a flat run)
        let top_set: FxHashSet<u32> = f.top_ports.iter().copied().collect();
        let mut box_read = vec![0u32; f.net_names.len()];
        for &i in &f.closed {
            let inst = &f.instances[i];
            if let Some(g) = self.gate_ports.get(&inst.master) {
                for (k, &(_, p)) in inst.ports.iter().enumerate() {
                    if g.get(k).copied().unwrap_or(false) {
                        box_read[p as usize] += 1;
                    }
                }
            }
        }
        let read = |t: u32| ckt.gate_used[t as usize] || top_set.contains(&t) || box_read[t as usize] > 0;
        let mut box_reach: FxHashMap<u32, Vec<u32>> = FxHashMap::default();
        for &i in &f.closed {
            let inst = &f.instances[i];
            if let Some(s) = self.sums.get(&inst.master) {
                for &(a, b) in &s.reach {
                    let (Some(pa), Some(pb)) = (inst.ports.get(a as usize), inst.ports.get(b as usize)) else { continue };
                    if !f.is_supply[pb.1 as usize] && read(pb.1) {
                        box_reach.entry(pa.1).or_default().push(pb.1);
                    }
                }
            }
        }
        let recs = latches::latches(ckt, rep, self.include_unclocked);
        let mut ctrl_review: FxHashMap<u32, Vec<&String>> = FxHashMap::default();
        for (n, t) in &lvd.ctrl_review {
            ctrl_review.entry(*n).or_default().push(t);
        }
        let mut storage_ports: Vec<u16> = vec![];
        let latches: Vec<HLatch> = recs
            .iter()
            .map(|r| {
                storage_ports.extend(r.storage.iter().filter_map(|n| port_of.get(n).copied()));
                HLatch {
                    class: r.class.clone(),
                    root: r.root.map(rref),
                    transparent_when: r.transparent_when,
                    ctrl: r.ctrl.iter().map(|c| HCtrl { net: nm(c.net), root: c.root.map(rref), inverted: c.inverted }).collect(),
                    data: r.data.iter().map(|&n| nm(n)).collect(),
                    storage: r.storage.iter().map(|&n| nm(n)).collect(),
                    out: {
                        // readers inside closed children: their output ports
                        let mut o = r.out.clone();
                        for s in &r.storage {
                            o.extend(box_reach.get(s).into_iter().flatten().filter(|t| !r.storage.contains(t)));
                        }
                        o.sort();
                        o.dedup();
                        o.into_iter().map(nm).collect()
                    },
                    samples_clock: r.samples_clock,
                    divider: r.divider,
                    review: {
                        let mut v = r.review.clone();
                        for c in &r.ctrl {
                            for t in ctrl_review.get(&c.net).into_iter().flatten() {
                                if !v.contains(t) {
                                    v.push((*t).clone());
                                }
                            }
                        }
                        v
                    },
                }
            })
            .collect();
        let readers = |n: u32| -> Vec<String> {
            let mut v: Vec<u32> = ckt.out_adj[n as usize].iter().map(|&e| ckt.edges[e].to).filter(|&t| t != n).collect();
            v.extend(box_reach.get(&n).into_iter().flatten().copied());
            v.sort();
            v.dedup();
            v.into_iter().map(nm).collect()
        };
        let mut out_boxes = vec![];
        for (i, r, slot_of) in boxes {
            let inst = &f.instances[i];
            let child = &self.results[r];
            let mut port_out = vec![];
            for &k in &child.storage_ports {
                if let Some(&(_, p)) = inst.ports.get(k as usize) {
                    port_out.push((k, readers(p)));
                    if let Some(&pk) = port_of.get(&p) {
                        storage_ports.push(pk);
                    }
                }
            }
            out_boxes.push(BoxUse {
                path: inst.path.clone(),
                ports: inst.ports.iter().enumerate().map(|(k, &(_, p))| (k as u16, nm(p))).collect(),
                roots: slot_of.iter().map(|&x| rref(x)).collect(),
                result: r,
                port_out,
            });
        }
        storage_ports.sort();
        storage_ports.dedup();
        // what this cell drives / sees on its ports
        let mut outputs = vec![];
        for (k, &n) in f.top_ports.iter().enumerate() {
            if f.is_supply[n as usize] {
                continue;
            }
            let po = match rep.clocks.get(&n) {
                Some(c) if c.root == MULTI => PortOut::Multi,
                Some(c) => PortOut::Clock { root: rref(c.root), phase: c.phase, dynamic: rep.dynamic.contains(&n) },
                None if rep.reach_top[n as usize] => PortOut::Reached,
                None => continue,
            };
            outputs.push((k as u16, po));
        }
        // boundary notes: large closed children a clocked structure crosses into
        let mut boundary = vec![];
        let opens_big = self.boundary_notes(ckt, rep);
        for (i, code) in opens_big {
            boundary.push((f.instances[i].path.clone(), code));
        }
        let any_latch = !latches.is_empty() || out_boxes.iter().any(|b| self.results[b.result].any_latch);
        let derived: Vec<HRoot> = lvd
            .roots
            .iter()
            .map(|d| HRoot {
                name: d.derived.name.clone(),
                fields: d
                    .fields
                    .iter()
                    .map(|(k, v)| {
                        (
                            k.clone(),
                            match v {
                                Field::Net(n) => HField::Net(nm(*n)),
                                Field::Text(parts) => HField::Text(
                                    parts
                                        .iter()
                                        .map(|p| match p {
                                            TextPart::Lit(t) => Err(t.clone()),
                                            TextPart::Net(n) => Ok(nm(*n)),
                                        })
                                        .collect(),
                                ),
                                Field::Raw(r) => HField::Raw(r.clone()),
                            },
                        )
                    })
                    .collect(),
                review: d.review.clone(),
            })
            .collect();
        // oscillating loops no clock reaches: the level's own, and odd loops
        // through closed children (a ring of gate cells, kept closed because
        // nothing hot touches it)
        let mut free_osc: Vec<Vec<String>> = rep.free_oscillators().iter().map(|l| l.iter().map(|&n| nm(n)).collect()).collect();
        if !f.closed.is_empty() {
            let (comp, odd) = summary::Signed::of_circuit(ckt, &self.sums).odd_components();
            let mut groups: FxHashMap<u32, Vec<u32>> = FxHashMap::default();
            for n in 0..f.net_names.len() {
                let c = comp[2 * n];
                if c != u32::MAX && odd[c as usize] && !f.is_supply[n] {
                    groups.entry(c).or_default().push(n as u32);
                }
            }
            let mut gs: Vec<Vec<u32>> = groups.into_values().collect();
            gs.sort();
            for g in gs {
                let hot = g.iter().any(|&n| rep.clocks.contains_key(&n) || rep.reach_top[n as usize]);
                let local = g.iter().any(|&n| rep.loop_of[n as usize].is_some());
                if !hot && !local {
                    free_osc.push(g.iter().map(|&n| nm(n)).collect());
                }
            }
        }
        let any_derived = !derived.is_empty() || out_boxes.iter().any(|b| self.results[b.result].any_derived);
        let report = self.want_report.then(|| {
            let closed: Vec<String> = f.closed.iter().map(|&i| format!("{}({})", f.instances[i].path, f.instances[i].master)).collect();
            format!("closed children: {}\n{}", closed.join(" "), rep.render(ckt))
        });
        CellResult {
            master: master.unwrap_or("").to_string(),
            port_names: f.top_ports.iter().map(|&n| nm(n)).collect(),
            latches,
            boxes: out_boxes,
            outputs,
            storage_ports,
            boundary,
            report,
            any_latch,
            derived,
            any_derived,
            free_osc,
        }
    }

    /// Large closed children (above `OPEN_LIMIT`) that a clocked CCC or a
    /// clock-touched loop crosses into: kept as boxes, noted for review.
    fn boundary_notes(&self, ckt: &Circuit, rep: &Report) -> Vec<(usize, &'static str)> {
        let f = &ckt.flat;
        let sup = &f.is_supply;
        let mut warm = vec![false; f.net_names.len()];
        let mut chan = vec![0u32; f.net_names.len()];
        for cc in &ckt.cccs {
            if cc.inputs.iter().any(|i| rep.clocks.contains_key(i)) {
                for &n in &cc.nets {
                    warm[n as usize] = true;
                }
            }
        }
        for d in &f.devices {
            if d.kind == DevKind::Mos {
                chan[d.pins[0] as usize] += 1;
                chan[d.pins[2] as usize] += 1;
            }
        }
        let mut v = vec![];
        for &i in &f.closed {
            let inst = &f.instances[i];
            if self.sizes.get(&inst.master).is_some_and(|&n| n <= OPEN_LIMIT) {
                continue;
            }
            let cp = self.chan_ports.get(&inst.master);
            let hit = inst.ports.iter().enumerate().any(|(k, &(_, p))| {
                !sup[p as usize] && warm[p as usize] && chan[p as usize] > 0 && cp.and_then(|c| c.get(k).copied()).unwrap_or(false)
            });
            if hit {
                v.push((i, "boundary_ccc"));
            }
        }
        // loops a clock drives through children too large to expand
        let adj = summary::reach_graph(ckt, &self.sums);
        let comps = crate::analysis::tarjan(&adj);
        let mut comp = vec![u32::MAX; f.net_names.len()];
        let mut hot = vec![false; comps.len()];
        for (k, c) in comps.iter().enumerate() {
            if c.len() > 1 {
                for &x in c {
                    comp[x as usize] = k as u32;
                    hot[k] |= rep.clocks.contains_key(&x);
                }
            }
        }
        for &i in &f.closed {
            let inst = &f.instances[i];
            if self.sizes.get(&inst.master).is_some_and(|&n| n <= LOOP_OPEN_LIMIT) {
                continue;
            }
            let Some(s) = self.sums.get(&inst.master) else {
                continue;
            };
            let on = s.reach.iter().any(|&(a, b)| {
                let (Some(pa), Some(pb)) = (inst.ports.get(a as usize), inst.ports.get(b as usize)) else { return false };
                let c = comp[pa.1 as usize];
                !sup[pa.1 as usize] && c != u32::MAX && comp[pb.1 as usize] == c && hot[c as usize]
            });
            if on {
                v.push((i, "boundary_loop"));
            }
        }
        v
    }

    /// Write `--latches` JSON lines for the whole instance tree. Returns the count.
    pub fn write_latches(&self, w: &mut dyn Write) -> std::io::Result<usize> {
        let mut used = FxHashSet::default();
        self.write_latches_ext(w, &FxHashMap::default(), &mut used)
    }

    /// [`Hier::write_latches`], adding `root_review[root]` to the review of every
    /// latch whose root or a ctrl root is `root` (full names), and collecting in
    /// `used` the full names of the roots the written latches refer to.
    pub fn write_latches_ext(
        &self,
        w: &mut dyn Write,
        root_review: &FxHashMap<String, Vec<String>>,
        used: &mut FxHashSet<String>,
    ) -> std::io::Result<usize> {
        let ports: FxHashMap<String, (String, Vec<String>)> = FxHashMap::default();
        let mut n = 0;
        let mut sink = Sink::Latches { w, count: &mut n, root_review, used };
        self.emit(self.top, "", &ports, &self.top_roots, &mut sink)?;
        Ok(n)
    }

    /// Every root a [`LevelHook`] derived, per instance: (full root name, JSON
    /// record line, review tags). Net names are flat, as in the latch records.
    pub fn derived_roots(&self) -> Vec<(String, String, Vec<String>)> {
        let ports: FxHashMap<String, (String, Vec<String>)> = FxHashMap::default();
        let mut out = vec![];
        let mut sink = Sink::Roots { out: &mut out };
        let _ = self.emit(self.top, "", &ports, &self.top_roots, &mut sink);
        out
    }

    fn emit(
        &self,
        rid: usize,
        prefix: &str,
        ports: &FxHashMap<String, (String, Vec<String>)>,
        roots: &[String],
        sink: &mut Sink,
    ) -> std::io::Result<()> {
        let r = &self.results[rid];
        let map = |n: &str| -> String {
            if let Some((g, _)) = ports.get(n) {
                g.clone()
            } else if self.lib.is_global(n) {
                n.to_string()
            } else {
                format!("{prefix}{n}")
            }
        };
        let root = |x: &RootRef| -> String {
            match x {
                RootRef::Ctx(s) => roots.get(*s as usize).cloned().unwrap_or_default(),
                RootRef::Local(name) => format!("{prefix}{name}"),
            }
        };
        let jroot = |x: &Option<RootRef>| x.as_ref().map(|x| js(&root(x))).unwrap_or_else(|| "null".into());
        let opt = |b: Option<bool>| b.map(|b| (b as u8).to_string()).unwrap_or_else(|| "null".into());
        let list = |v: &[String]| format!("[{}]", v.iter().map(|x| js(x)).collect::<Vec<_>>().join(","));
        if let Sink::Roots { out } = sink {
            for d in &r.derived {
                let full = format!("{prefix}{}", d.name);
                let mut line = format!("{{\"type\":\"root\",\"name\":{}", js(&full));
                for (k, v) in &d.fields {
                    let v = match v {
                        HField::Net(net) => js(&map(net)),
                        HField::Text(parts) => js(&parts
                            .iter()
                            .map(|p| match p {
                                Ok(net) => map(net),
                                Err(t) => t.clone(),
                            })
                            .collect::<String>()),
                        HField::Raw(raw) => raw.clone(),
                    };
                    line.push_str(&format!(",{}:{v}", js(k)));
                }
                line.push_str(&format!(",\"review\":{}}}", list(&d.review)));
                out.push((full, line, d.review.clone()));
            }
        }
        let latches: &[HLatch] = if matches!(sink, Sink::Latches { .. }) { &r.latches } else { &[] };
        for l in latches {
            let Sink::Latches { w, count, root_review, used } = sink else { unreachable!() };
            let mut ctrl: Vec<(String, &HCtrl)> = l.ctrl.iter().map(|c| (map(&c.net), c)).collect();
            ctrl.sort_by(|a, b| a.0.cmp(&b.0));
            let ctrl = ctrl
                .iter()
                .map(|(n, c)| format!("{{\"net\":{},\"root\":{},\"inverted\":{}}}", js(n), jroot(&c.root), opt(c.inverted)))
                .collect::<Vec<_>>()
                .join(",");
            let mut out: Vec<String> = l.out.iter().map(|x| map(x)).collect();
            for s in &l.storage {
                if let Some((_, extra)) = ports.get(s) {
                    out.extend(extra.iter().cloned());
                }
            }
            let mut storage: Vec<String> = l.storage.iter().map(|x| map(x)).collect();
            storage.sort();
            let mut data: Vec<String> = l.data.iter().map(|x| map(x)).collect();
            data.sort();
            out.retain(|x| !storage.contains(x));
            out.sort();
            out.dedup();
            let mut review = l.review.clone();
            for x in l.root.iter().chain(l.ctrl.iter().filter_map(|c| c.root.as_ref())) {
                let name = root(x);
                for t in root_review.get(&name).into_iter().flatten() {
                    if !review.contains(t) {
                        review.push(t.clone());
                    }
                }
                used.insert(name);
            }
            writeln!(
                w,
                "{{\"class\":{},\"root\":{},\"transparent_when\":{},\"ctrl\":[{}],\"data\":{},\"storage\":{},\"out\":{},\"samples_clock\":{},\"divider\":{},\"review\":[{}]}}",
                js(&l.class),
                jroot(&l.root),
                opt(l.transparent_when),
                ctrl,
                list(&data),
                list(&storage),
                list(&out),
                l.samples_clock,
                l.divider,
                review.iter().map(|x| js(x)).collect::<Vec<_>>().join(",")
            )?;
            **count += 1;
        }
        for b in &r.boxes {
            let child = &self.results[b.result];
            let walk = match sink {
                Sink::Latches { .. } => child.any_latch,
                Sink::Roots { .. } => child.any_derived,
            };
            if !walk {
                continue;
            }
            let cprefix = format!("{prefix}{}/", b.path);
            let mut cports: FxHashMap<String, (String, Vec<String>)> = FxHashMap::default();
            for (k, net) in &b.ports {
                let Some(local) = child.port_names.get(*k as usize) else {
                    continue;
                };
                let mut extra: Vec<String> = vec![];
                if let Some((_, v)) = b.port_out.iter().find(|(pk, _)| pk == k) {
                    extra.extend(v.iter().map(|x| map(x)));
                }
                if let Some((_, up)) = ports.get(net) {
                    extra.extend(up.iter().cloned());
                }
                cports.insert(local.clone(), (map(net), extra));
            }
            let croots: Vec<String> = b.roots.iter().map(root).collect();
            self.emit(b.result, &cprefix, &cports, &croots, sink)?;
        }
        Ok(())
    }

    /// Boundary notes over the instance tree: (full instance path, master, code).
    /// Oscillating loops that no clock reaches, in every analyzed cell (paths
    /// relative to the first instance found). Cells no clock reaches at all are
    /// not analyzed, so their oscillators are not listed.
    pub fn free_oscillators_all(&self) -> Vec<(String, Vec<String>)> {
        let mut out = vec![];
        let mut seen: FxHashSet<usize> = FxHashSet::default();
        let mut st = vec![(self.top, String::new())];
        while let Some((rid, prefix)) = st.pop() {
            if !seen.insert(rid) {
                continue;
            }
            let r = &self.results[rid];
            for l in &r.free_osc {
                out.push((r.master.clone(), l.iter().map(|n| format!("{prefix}{n}")).collect()));
            }
            for b in &r.boxes {
                st.push((b.result, format!("{prefix}{}/", b.path)));
            }
        }
        out
    }

    pub fn boundary_notes_all(&self) -> Vec<(String, String, &'static str)> {
        let mut out = vec![];
        let mut seen: FxHashSet<usize> = FxHashSet::default();
        // per result once (paths relative to the first instance found)
        let mut st = vec![(self.top, String::new())];
        while let Some((rid, prefix)) = st.pop() {
            if !seen.insert(rid) {
                continue;
            }
            let r = &self.results[rid];
            for (p, code) in &r.boundary {
                out.push((format!("{prefix}{p}"), r.master.clone(), *code));
            }
            for b in &r.boxes {
                st.push((b.result, format!("{prefix}{}/", b.path)));
            }
        }
        out
    }

    /// `--report`: the loop/clock report of every analyzed (master, context).
    pub fn render(&self) -> String {
        let mut s = String::new();
        for (k, r) in self.results.iter().enumerate() {
            let name = if r.master.is_empty() { "(top)" } else { &r.master };
            s.push_str(&format!("==== cell {name} [#{k}]\n"));
            if let Some(t) = &r.report {
                s.push_str(t);
            }
        }
        s
    }
}
