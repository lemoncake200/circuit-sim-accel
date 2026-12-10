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

use crate::analysis::{analyze_structured, Clk, Derived, Report, Seeds, SimCache, Structure, MULTI};
use crate::cache::CccCache;
use crate::cdl::{DevKind, Library, Name, Open};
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
/// Expansions of one level for [`OpenSmall::Reconvergent`] before the small
/// children a clock reaches are opened at once (see `wanted_opens`).
pub const HOOK_WAVES: usize = 2;
/// Devices of a level up to which that is done (beyond, one wave at a time).
pub const REACHED_OPEN_LIMIT: u64 = 1_000_000;
/// Rounds of the per-level fixpoint (child outputs seeded back).
const MAX_ROUNDS: usize = 64;

/// Value on one port of a child, seen from its parent.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum PortCtx {
    /// Clock of context root `slot`; phase relative to it (None = unknown);
    /// `dynamic`: the net can float (precharged node, tri-state driver);
    /// `from_data`: the root is one a [`LevelHook`] derived from a data net
    /// (see [`DerivedRoot::from_data`]).
    /// `pre`: precharge value, see `Report::pre`.
    /// `src`: `Clk::src` as a class: None = ungated, Some(k) = the k-th
    /// distinct gated `src` among the context's ports (first-seen order).
    /// `pinned`: the parent's net is a root (a TOP clock or a derived root):
    /// nothing inside the cell overwrites it, as in a flat run.
    Clock { slot: u16, phase: Option<bool>, dynamic: bool, pre: Option<(bool, bool)>, from_data: bool, src: Option<u16>, pinned: bool },
    /// Clock of several roots; `src` class as for `Clock` (never ungated).
    Multi { src: u16 },
    /// Reached from a clock through logic, not clock-like.
    Reached,
}

/// Sorted by port index.
pub type Ctx = Vec<(u16, PortCtx)>;

/// A clock's `Clk::src` as seen on a cell's port.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum SrcRef {
    /// The root itself.
    Ungated,
    /// A gated `src` class of the cell's context (`PortCtx::Clock::src`).
    Ctx(u16),
    /// Gated inside the cell: the k-th distinct such `src` over its ports.
    Local(u16),
}

/// Seed `src` of context class `k` (above every net id).
fn ctx_src(k: u16) -> u32 {
    crate::analysis::UNGATED - 1 - k as u32
}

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
    /// until they stop changing. `search`: the level analyzed without the roots
    /// derived here (what a flat run searches); `rep`: with them (the latches'
    /// clocks). `from_data[r]`: root `search.roots[r]` is one this hook derived
    /// from a data net (in a child or in the context): what it clocks is data
    /// in a flat run, which searches once with the TOP clocks only.
    /// `ctrl[n]` (empty unless [`LevelHook::ctrl_only`]): net `n` can reach a
    /// latch control, here or through the ports outside (`summary::ctrl_reach`).
    #[allow(clippy::too_many_arguments)]
    fn derive(&self, master: Option<&str>, ckt: &Circuit, search: &Report, rep: &Report, from_data: &[bool], ctrl: &[bool]) -> LevelDerived;
    /// Compute `ctrl` for [`LevelHook::derive`]: the hook only needs what can
    /// control a latch. The ports of a child whose net reaches a control in
    /// the parent are part of its context.
    fn ctrl_only(&self) -> bool {
        false
    }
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
    /// Made from a data net (not clocked by a TOP clock in a flat run): the
    /// nets it clocks are passed to later [`LevelHook::derive`] calls as
    /// `from_data`, so one pulse root does not turn a block of logic into
    /// clock nets for the next search.
    pub from_data: bool,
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
    net: Name,
    root: Option<RootRef>,
    inverted: Option<bool>,
}

#[derive(Clone, Debug)]
struct HLatch {
    class: Name,
    root: Option<RootRef>,
    transparent_when: Option<bool>,
    ctrl: Vec<HCtrl>,
    data: Vec<Name>,
    storage: Vec<Name>,
    out: Vec<Name>,
    samples_clock: bool,
    divider: bool,
    review: Vec<String>,
    /// No data found here and a ctrl net is a port driven from outside: data
    /// is the non-clock inputs of the gate that drives it (pulse-gated SR set /
    /// reset made in the parent), resolved per instance.
    data_ctrl: Vec<Name>,
}

/// An analyzed child instance inside a cell.
#[derive(Clone, Debug)]
struct BoxUse {
    /// Instance path relative to the cell.
    path: String,
    /// Child port index -> net name in the cell.
    ports: Vec<(u16, Name)>,
    /// Child context slot -> root in the cell.
    roots: Vec<RootRef>,
    result: usize,
    /// Child storage ports: readers' output nets in the cell (latch `out`).
    port_out: Vec<(u16, Vec<Name>)>,
    /// Ctrl ports of a latch without data inside: non-clock inputs of the gate
    /// driving the port net here (empty when it is a port of this cell too).
    port_drv: Vec<(u16, Vec<Name>)>,
    /// Child ports whose net nothing reads here (no gate, no channel, no other
    /// child, not a port of this cell): not a latch `out` (as in a flat run).
    unread: Vec<u16>,
}

/// Value a cell drives (or sees) on its port.
#[derive(Clone, Debug, PartialEq, Eq)]
enum PortOut {
    Clock { root: RootRef, phase: Option<bool>, dynamic: bool, pre: Option<(bool, bool)>, src: SrcRef },
    Multi { src: SrcRef },
    Reached,
}

#[derive(Debug)]
struct CellResult {
    master: String,
    /// Local net name of each port (index = port order).
    port_names: Vec<Name>,
    latches: Vec<HLatch>,
    boxes: Vec<BoxUse>,
    outputs: Vec<(u16, PortOut)>,
    /// Ports that are storage nets of a latch inside (directly or below).
    storage_ports: Vec<u16>,
    /// Ports that are the ctrl of a latch inside whose data is the driving
    /// gate's inputs (directly or below).
    ctrl_ports: Vec<u16>,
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
    /// Local root names (as in [`RootRef::Local`]) that a hook derived here or below.
    data_roots: FxHashSet<String>,
    /// Where a clock stops here without reaching a latch ([`crate::analysis::clock_ends`]):
    /// (local net, root, steps from a root net of this level, reason).
    ends: Vec<(Name, Option<RootRef>, u32, crate::analysis::EndInfo)>,
    /// Supplies of unknown level a result here depends on ([`crate::rails::rail_needs`]):
    /// (supply, reason, at, by), local net names.
    rails: Vec<(Name, crate::rails::Need, Name, Name)>,
    /// `rails` here or below (instances without any are not walked).
    any_rail: bool,
    /// Anything the output walks print from this cell or below: a latch, a
    /// derived root, a rail, a clock end, a free oscillator, a boundary note.
    /// A child with none of these is dropped from `boxes` (a plain gate cell
    /// has nothing, and a big netlist has millions of those instances).
    any_note: bool,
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
    /// Levels that probed their larger children for path polarity (see `probe_edges`).
    pub probed: usize,
    pub summaries_built: usize,
    /// Slowest levels by own time (children excluded), longest first:
    /// (seconds, master, devices, nets, closed children, flattens, rounds).
    pub slowest: Vec<(f64, String, usize, usize, usize, usize, usize)>,
    /// Masters whose level fixpoint hit the round limit (first few).
    pub unconverged_cells: Vec<String>,
    /// `master/net` of supplies used by a MOS whose rail value a level could
    /// not decide (see `Circuit::unknown_rail_gates`).
    pub unknown_rail_gates: std::collections::BTreeSet<String>,
    /// What the kept cell results hold at the end of the run (see `Hier::results`):
    /// results, latch records, box uses, port outputs, clock ends.
    pub result_sizes: Option<(usize, usize, usize, usize, usize)>,
    /// Approximate heap bytes of the kept cell results (`--timing`): latch
    /// records, box uses, derived roots, the rest.
    pub result_bytes: Option<[usize; 4]>,
    /// Seconds in each step over all levels (own time, children excluded):
    /// flatten, build (hints + circuit), analyze, opens, children, finish,
    /// level hook (pulsefind's per-level pulse search).
    pub phase: [f64; 7],
    /// One record per analyzed level (see [`Hier::write_profile`]).
    pub levels: Vec<LevelRec>,
}

/// Keep a [`LevelRec`] per level (`--profile`), for runs started after it is set.
pub static PROFILE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Root indices a level's result could not name (neither a root of its
/// analysis nor one a child made): never expected, see [`warn_bad_roots`].
pub static BAD_ROOT_REFS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// stderr: a warning when some root index could not be named (written as
/// `?<index>`; the clocks and latches on it are kept, their root name is not).
pub fn warn_bad_roots() {
    let n = BAD_ROOT_REFS.load(std::sync::atomic::Ordering::Relaxed);
    if n > 0 {
        eprintln!("[warn] {n} clock root reference(s) could not be named (shown as \"?<index>\"): latches on them are kept, but their root is unknown; please report this");
    }
}

/// Sizes and cost of one analyzed level (one master in one clock context),
/// for `--profile`.
#[derive(Debug, Default, Clone)]
pub struct LevelRec {
    pub master: String,
    pub depth: usize,
    /// Context: ports seeded with a clock, ports only reached.
    pub ctx_clk: usize,
    pub ctx_reach: usize,
    pub flattens: usize,
    pub rounds: usize,
    pub unconverged: bool,
    /// The last build: devices, nets, closed children, expanded instance paths.
    pub devices: usize,
    pub nets: usize,
    pub closed: usize,
    pub opened: usize,
    /// Child edges of the last round: pairs, groups.
    pub edges: usize,
    pub groups: usize,
    pub latches: usize,
    /// Own seconds per step (as `HierStats::phase`) and total.
    pub phase: [f64; 7],
    pub own: f64,
    /// RSS after the level (MB) and the peak so far.
    pub rss: u64,
    pub peak: u64,
}

impl HierStats {
    /// `--timing` lines: time per step and the levels with the most own time.
    pub fn print_timing(&self) {
        let p = self.phase;
        let hook = if p[6] > 0.0 { format!(", level hook {:.1} s", p[6]) } else { String::new() };
        eprintln!(
            "[hier] steps: flatten {:.1} s, build {:.1} s, analyze {:.1} s, opens {:.1} s, children {:.1} s, finish {:.1} s{hook}",
            p[0], p[1], p[2], p[3], p[4], p[5]
        );
        print_sim_stats();
        if let Some((n, l, b, o, e)) = self.result_sizes {
            eprintln!("[hier] cell results kept: {n} results, {l} latch records, {b} box uses, {o} port outputs, {e} clock ends");
        }
        if let Some([l, b, d, r]) = self.result_bytes {
            let mb = |x: usize| x as f64 / 1048576.0;
            eprintln!("[hier] cell results size (approx.): latch records {:.0} MB, box uses {:.0} MB, derived roots {:.0} MB, rest {:.0} MB", mb(l), mb(b), mb(d), mb(r));
        }
        for (t, m, d, n, c, fl, r) in &self.slowest {
            eprintln!("[hier] own time {t:>7.3} s  {m}: {d} devices, {n} nets, {c} closed children, {fl} flattens, {r} rounds");
        }
    }
}

/// `--timing`: how much of the run went into loop simulation, and how much the
/// shared cache saved (see `analysis::SimCache`).
pub fn print_sim_stats() {
    let (secs, runs, hits, misses) = crate::analysis::sim_stats();
    if runs != 0 || hits != 0 {
        eprintln!("[sim] loop simulation {secs:.1} s, {runs} runs, {misses} simulated, {hits} from the cache");
    }
    let (secs, split, kept) = crate::analysis::core_stats();
    if split != 0 {
        eprintln!("[cores] latch core search {secs:.1} s, {split} loops split, {kept} reused from an earlier round");
    }
}

pub struct Hier<'a> {
    lib: &'a Library,
    cfg: &'a Config,
    cache: &'a mut CccCache,
    sums: FxHashMap<String, CellSummary>,
    /// R2 usage bits of supply nets over the whole netlist under the top.
    masks: crate::cdl::RailMasks,
    sizes: FxHashMap<String, u64>,
    chan_ports: FxHashMap<String, Vec<bool>>,
    gate_ports: FxHashMap<String, Vec<bool>>,
    /// Small masters with a channel path between two signal ports (TG, pass gate).
    pass: std::cell::RefCell<FxHashMap<String, Vec<(u16, u16)>>>,
    /// Masters with only resistors / capacitors, by name.
    passive: std::cell::RefCell<FxHashMap<String, bool>>,
    /// Summary edges per master (see `box_edges`).
    medges: std::cell::RefCell<FxHashMap<String, std::rc::Rc<MasterEdges>>>,
    /// (master, context, ports that reach a latch control outside, ports on
    /// an opaque CCC outside) -> result
    memo: FxHashMap<(String, Ctx, Vec<u16>, Vec<u16>, Vec<(u16, u16)>, Vec<(u16, u16)>), usize>,
    results: Vec<CellResult>,
    include_unclocked: bool,
    want_report: bool,
    top: usize,
    top_roots: Vec<String>,
    pub stats: HierStats,
    last_progress: std::time::Instant,
    depth: usize,
    hook: Option<&'a dyn LevelHook>,
    /// Wall time spent in `cell` calls so far (for own-time accounting).
    nested: f64,
    /// Loop simulations, kept for the whole run: the same loop shape in
    /// another round, another instance or another clock context is simulated
    /// once (see `analysis::SimCache`).
    sim: SimCache,
    /// Children expanded in an earlier context of the same master: a later
    /// context starts with them open (each expansion wave costs a flatten, a
    /// build and an analysis of the whole level; opening a small child is never
    /// less exact than keeping it closed).
    open_hint: FxHashMap<String, FxHashSet<String>>,
    /// Instances the top level opens from the start: every instance path on
    /// the way to a `--clock` net given by path (`XB/XC/CK`), so that net is
    /// a net of the top level.
    top_open: FxHashSet<String>,
    /// Keep a [`LevelRec`] per level (`--profile`).
    pub profile: bool,
}

/// Loop components (`comp`, `u32::MAX` = none) that hold both an input and an
/// output net of a closed instance's reach group: a path through the child
/// from that loop back to it. Supply nets are left out.
fn rel_loop_comps(inst: &crate::cdl::Instance, g: &(Vec<u16>, Vec<u16>), comp: &[u32], sup: &[bool]) -> Vec<u32> {
    let cs = |ps: &[u16]| -> Vec<u32> {
        let mut v: Vec<u32> = ps
            .iter()
            .filter_map(|&k| inst.ports.get(k as usize))
            .filter(|p| !sup[p.1 as usize])
            .map(|p| comp[p.1 as usize])
            .filter(|&c| c != u32::MAX)
            .collect();
        v.sort_unstable();
        v.dedup();
        v
    };
    let (a, b) = (cs(&g.0), cs(&g.1));
    a.into_iter().filter(|c| b.binary_search(c).is_ok()).collect()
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
        pulse: bool,
    },
    /// Each derived root: (full name, JSON record line (empty unless
    /// `lines`), review tags).
    Roots {
        out: &'x mut dyn FnMut(&str, &str, &[String]) -> std::io::Result<()>,
        lines: bool,
    },
    Rails {
        out: &'x mut crate::rails::Asks,
    },
}

/// A full name as two parts written one after the other (an instance prefix
/// and a local name, or a whole name and nothing), so a name is never built
/// as a string to be written.
#[derive(Clone, Copy, Debug)]
struct Nm<'a>(&'a str, &'a str);

impl Nm<'_> {
    fn bytes(&self) -> impl Iterator<Item = u8> + '_ {
        self.0.bytes().chain(self.1.bytes())
    }
    /// The order of the joined strings.
    fn cmp(&self, o: &Nm) -> std::cmp::Ordering {
        if self.0 == o.0 {
            return self.1.cmp(o.1);
        }
        self.bytes().cmp(o.bytes())
    }
    fn same(&self, o: &Nm) -> bool {
        self.0.len() + self.1.len() == o.0.len() + o.1.len() && self.cmp(o).is_eq()
    }
    fn string(&self) -> String {
        let mut s = String::with_capacity(self.0.len() + self.1.len());
        s.push_str(self.0);
        s.push_str(self.1);
        s
    }
}

/// Where an instance's local names lead in [`Hier::emit`]: its path prefix,
/// and the box use and scope of its parent (a port name is the parent's net).
/// The top has its context roots.
struct Scope<'a> {
    prefix: &'a str,
    roots: &'a [String],
    up: Option<(&'a BoxUse, &'a FxHashMap<&'a str, u16>, &'a Scope<'a>)>,
    lib: &'a Library,
}

impl<'a> Scope<'a> {
    /// The port `n` is, and the parent's net on it.
    fn port(&self, n: &str) -> Option<(u16, &'a Name, &'a BoxUse, &'a Scope<'a>)> {
        let (b, ix, up) = self.up?;
        let k = *ix.get(n)?;
        let e = match b.ports.get(k as usize) {
            Some(e) if e.0 == k => e,
            _ => b.ports.iter().rev().find(|e| e.0 == k)?,
        };
        Some((k, &e.1, b, up))
    }

    /// Full name of local net `n`.
    fn map(&self, n: &'a str) -> Nm<'a> {
        match self.port(n) {
            Some((_, net, _, up)) => up.map(net),
            None if self.lib.is_global(n) => Nm("", n),
            None => Nm(self.prefix, n),
        }
    }

    /// Full name of a root seen here.
    fn root(&self, x: &'a RootRef) -> Nm<'a> {
        match x {
            RootRef::Ctx(s) => match self.up {
                Some((b, _, up)) => match b.roots.get(*s as usize) {
                    Some(r) => up.root(r),
                    None => Nm("", ""),
                },
                None => Nm(self.roots.get(*s as usize).map_or("", |r| r.as_str()), ""),
            },
            RootRef::Local(name) => Nm(self.prefix, name),
        }
    }

    /// Readers' outputs of storage port `n` in the instances above.
    fn port_out(&self, n: &str, out: &mut Vec<Nm<'a>>) {
        if let Some((k, net, b, up)) = self.port(n) {
            if let Ok(x) = b.port_out.binary_search_by_key(&k, |e| e.0) {
                out.extend(b.port_out[x].1.iter().map(|x| up.map(x)));
            }
            up.port_out(net, out);
        }
    }

    /// Port `n`'s net is read by nothing in some instance above.
    fn unread(&self, n: &str) -> bool {
        match self.port(n) {
            Some((k, net, b, up)) => b.unread.binary_search(&k).is_ok() || up.unread(net),
            None => false,
        }
    }

    /// Non-clock inputs of the gate driving ctrl port `n` (the nearest
    /// instance above that has them).
    fn port_drv(&self, n: &str, out: &mut Vec<Nm<'a>>) {
        if let Some((k, net, b, up)) = self.port(n) {
            let len = out.len();
            if let Ok(x) = b.port_drv.binary_search_by_key(&k, |e| e.0) {
                out.extend(b.port_drv[x].1.iter().map(|x| up.map(x)));
            }
            if out.len() == len {
                up.port_drv(net, out);
            }
        }
    }
}

/// JSON string of `n` (as [`js`] of the joined name).
fn put_js(o: &mut Vec<u8>, n: Nm) {
    o.push(b'"');
    for part in [n.0, n.1] {
        let b = part.as_bytes();
        if !b.iter().any(|&c| c == b'"' || c == b'\\' || c < 0x20) {
            o.extend_from_slice(b);
            continue;
        }
        for &c in b {
            match c {
                b'"' => o.extend_from_slice(b"\\\""),
                b'\\' => o.extend_from_slice(b"\\\\"),
                c if c < 0x20 => {
                    let _ = write!(o, "\\u{:04x}", c);
                }
                c => o.push(c),
            }
        }
    }
    o.push(b'"');
}

fn put_list(o: &mut Vec<u8>, v: &[Nm]) {
    o.push(b'[');
    for (i, n) in v.iter().enumerate() {
        if i > 0 {
            o.push(b',');
        }
        put_js(o, *n);
    }
    o.push(b']');
}

/// Buffers [`Hier::emit`] reuses from record to record.
#[derive(Default)]
struct EmitBuf {
    line: Vec<u8>,
    name: String,
}

impl EmitBuf {
    /// One latch record line into `line`: as [`latches::to_jsonl`] writes it,
    /// or in pulsefind's form (`pulse`: `type` and `id` first, `data` named
    /// `input`, ctrl `inverted` 0/1 written as `phase` "+"/"-").
    fn write_latch<'s>(
        &mut self,
        sc: &'s Scope<'s>,
        l: &'s HLatch,
        root_review: &'s FxHashMap<String, Vec<String>>,
        used: &mut FxHashSet<String>,
        pulse: bool,
        id: usize,
    ) -> std::io::Result<()> {
        let o = &mut self.line;
        o.clear();
        let mut ctrl: Vec<(Nm, &HCtrl)> = l.ctrl.iter().map(|c| (sc.map(&c.net), c)).collect();
        ctrl.sort_by(|a, b| a.0.cmp(&b.0));
        let mut out: Vec<Nm> = l.out.iter().filter(|x| !sc.unread(x)).map(|x| sc.map(x)).collect();
        for s in &l.storage {
            sc.port_out(s, &mut out);
        }
        let mut storage: Vec<Nm> = l.storage.iter().map(|x| sc.map(x)).collect();
        storage.sort_by(|a, b| a.cmp(b));
        let mut data: Vec<Nm> = l.data.iter().map(|x| sc.map(x)).collect();
        if data.is_empty() {
            for c in &l.data_ctrl {
                sc.port_drv(c, &mut data);
            }
            data.dedup_by(|a, b| a.same(b));
        }
        data.sort_by(|a, b| a.cmp(b));
        out.retain(|x| !storage.iter().any(|s| s.same(x)));
        out.sort_by(|a, b| a.cmp(b));
        out.dedup_by(|a, b| a.same(b));
        let mut review: Vec<&str> = l.review.iter().map(|s| s.as_str()).collect();
        for x in l.root.iter().chain(l.ctrl.iter().filter_map(|c| c.root.as_ref())) {
            let rn = sc.root(x);
            self.name.clear();
            self.name.push_str(rn.0);
            self.name.push_str(rn.1);
            let name = self.name.as_str();
            for t in root_review.get(name).into_iter().flatten() {
                if !review.contains(&t.as_str()) {
                    review.push(t);
                }
            }
            // roots made for clocks no logic edge carries (a child sees
            // them as a context slot: named only here)
            let last = name.rsplit('/').next().unwrap_or("");
            for (p, code) in [(crate::analysis::BBOX_ROOT, "blackbox_clock")] {
                if last.starts_with(p) && !review.iter().any(|t| *t == code) {
                    review.push(code);
                }
            }
            if !used.contains(name) {
                used.insert(name.to_string());
            }
        }
        let opt = |o: &mut Vec<u8>, b: Option<bool>| {
            o.extend_from_slice(match b {
                Some(true) => b"1",
                Some(false) => b"0",
                None => b"null",
            })
        };
        let root = |o: &mut Vec<u8>, x: &Option<RootRef>| match x {
            Some(x) => put_js(o, sc.root(x)),
            None => o.extend_from_slice(b"null"),
        };
        if pulse {
            let _ = write!(o, "{{\"type\":\"latch\",\"id\":{id},\"class\":");
        } else {
            o.extend_from_slice(b"{\"class\":");
        }
        put_js(o, Nm(&l.class, ""));
        o.extend_from_slice(b",\"root\":");
        root(o, &l.root);
        o.extend_from_slice(b",\"transparent_when\":");
        opt(o, l.transparent_when);
        o.extend_from_slice(b",\"ctrl\":[");
        for (i, (n, c)) in ctrl.iter().enumerate() {
            if i > 0 {
                o.push(b',');
            }
            o.extend_from_slice(b"{\"net\":");
            put_js(o, *n);
            o.extend_from_slice(b",\"root\":");
            root(o, &c.root);
            if pulse {
                o.extend_from_slice(match c.inverted {
                    Some(false) => b",\"phase\":\"+\"}".as_slice(),
                    Some(true) => b",\"phase\":\"-\"}",
                    None => b",\"phase\":null}",
                });
            } else {
                o.extend_from_slice(b",\"inverted\":");
                opt(o, c.inverted);
                o.push(b'}');
            }
        }
        o.extend_from_slice(if pulse { b"],\"input\":".as_slice() } else { b"],\"data\":" });
        put_list(o, &data);
        o.extend_from_slice(b",\"storage\":");
        put_list(o, &storage);
        o.extend_from_slice(b",\"out\":");
        put_list(o, &out);
        let _ = write!(o, ",\"samples_clock\":{},\"divider\":{},\"review\":[", l.samples_clock, l.divider);
        for (i, t) in review.iter().enumerate() {
            if i > 0 {
                o.push(b',');
            }
            put_js(o, Nm(t, ""));
        }
        o.extend_from_slice(b"]}\n");
        Ok(())
    }
}

/// What closed children drove on a level's nets, kept by name across an
/// expansion (the level is flattened again, net ids change): the next pass
/// starts from it instead of finding it again one round at a time. Only values
/// whose drivers all stay closed are kept; the convergence check still decides.
#[derive(Default)]
struct Carry {
    roots: Vec<String>,
    /// (net, root index into `roots` or `MULTI`, phase, src (a net name, or
    /// a value that is not a net id), dynamic, driver paths)
    clocks: Vec<(String, usize, Option<bool>, Result<String, u32>, bool, Vec<String>)>,
    reach: Vec<(String, Vec<String>)>,
}

impl Carry {
    fn save(ckt: &Circuit, base: &Seeds, seeds: &Seeds, origin: &FxHashMap<u32, Vec<usize>>, open: &FxHashSet<String>) -> Carry {
        let f = &ckt.flat;
        let drivers = |n: u32| -> Option<Vec<String>> {
            let v = origin.get(&n)?;
            let p: Vec<String> = v.iter().map(|&i| f.instances[i].path.clone()).collect();
            (!p.is_empty() && p.iter().all(|x| !open.contains(x))).then_some(p)
        };
        let in_base: FxHashSet<(u32, usize, Option<bool>)> = base.clocks.iter().map(|&(n, c)| (n, c.root, c.phase)).collect();
        let base_reach: FxHashSet<u32> = base.reach.iter().copied().collect();
        let dynamic: FxHashSet<u32> = seeds.dynamic.iter().copied().collect();
        let mut c = Carry { roots: seeds.roots.clone(), ..Default::default() };
        for &(n, k) in &seeds.clocks {
            if in_base.contains(&(n, k.root, k.phase)) {
                continue;
            }
            if let Some(d) = drivers(n) {
                let src = if (k.src as usize) < f.net_names.len() { Ok(f.name(k.src).to_string()) } else { Err(k.src) };
                c.clocks.push((f.name(n).to_string(), k.root, k.phase, src, dynamic.contains(&n), d));
            }
        }
        for &n in &seeds.reach {
            if !base_reach.contains(&n) {
                if let Some(d) = drivers(n) {
                    c.reach.push((f.name(n).to_string(), d));
                }
            }
        }
        c
    }

    fn restore(&self, ckt: &Circuit, seeds: &mut Seeds, origin: &mut FxHashMap<u32, Vec<usize>>) {
        if self.clocks.is_empty() && self.reach.is_empty() {
            return;
        }
        let f = &ckt.flat;
        let want: FxHashSet<&str> = self
            .clocks
            .iter()
            .map(|x| x.0.as_str())
            .chain(self.clocks.iter().filter_map(|x| x.3.as_ref().ok().map(|s| s.as_str())))
            .chain(self.reach.iter().map(|x| x.0.as_str()))
            .collect();
        let mut id: FxHashMap<&str, u32> = FxHashMap::default();
        for (k, n) in f.net_names.iter().enumerate() {
            if want.contains(n.as_str()) {
                id.insert(n.as_str(), k as u32);
            }
        }
        let closed: FxHashMap<&str, usize> = f.closed.iter().map(|&i| (f.instances[i].path.as_str(), i)).collect();
        let drivers = |d: &[String]| -> Option<Vec<usize>> { d.iter().map(|p| closed.get(p.as_str()).copied()).collect() };
        for (net, r, phase, src, dynamic, d) in &self.clocks {
            let (Some(&n), Some(di)) = (id.get(net.as_str()), drivers(d)) else { continue };
            let root = if *r == MULTI {
                MULTI
            } else {
                match self.roots.get(*r) {
                    Some(name) => match seeds.roots.iter().position(|x| x == name) {
                        Some(x) => x,
                        None => {
                            seeds.roots.push(name.clone());
                            seeds.roots.len() - 1
                        }
                    },
                    None => {
                        BAD_ROOT_REFS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        MULTI
                    }
                }
            };
            let src = match src {
                Ok(name) => id.get(name.as_str()).copied().unwrap_or(n),
                Err(v) => *v,
            };
            seeds.clocks.push((n, Clk { root, phase: *phase, src }));
            if *dynamic {
                seeds.dynamic.push(n);
            }
            origin.entry(n).or_default().extend(di);
        }
        for (net, d) in &self.reach {
            let (Some(&n), Some(di)) = (id.get(net.as_str()), drivers(d)) else { continue };
            seeds.reach.push(n);
            origin.entry(n).or_default().extend(di);
        }
        seeds.clocks.sort_by_key(|&(n, c)| (n, c.root, c.phase, c.src));
        seeds.clocks.dedup();
        seeds.reach.sort();
        seeds.reach.dedup();
        seeds.dynamic.sort();
        seeds.dynamic.dedup();
        for v in origin.values_mut() {
            v.sort_unstable();
            v.dedup();
        }
    }
}

/// Seeds of a level: context ports plus what children drive back.
struct LevelSeeds {
    seeds: Seeds,
    /// Number of leading roots that are context slots.
    nslots: usize,
}

/// What `Hier::wanted_opens` reads of an analysis: the clocked nets and the
/// nets a TOP clock reaches (the loops it reads are the circuit's own).
fn opens_key(rep: &Report) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut c: Vec<u32> = rep.clocks.keys().copied().collect();
    c.sort_unstable();
    let mut h = std::collections::hash_map::DefaultHasher::new();
    c.hash(&mut h);
    rep.reach_top.hash(&mut h);
    h.finish()
}

/// Nanoseconds the level hook's searches spent re-analyzing a level without
/// its derived roots (part of the `level hook` step; `--timing`).
pub static HOOK_REANALYZE_NS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Run the level hook on an analysis: the search sees the level without its
/// own derived roots, as a flat run searches before seeding any.
#[allow(clippy::too_many_arguments)]
fn hook_derive(
    h: &dyn LevelHook,
    master: Option<&str>,
    ckt: &Circuit,
    st: &Structure,
    seeds: &Seeds,
    derived: &[Derived],
    rep: &Report,
    data_roots: &FxHashSet<String>,
    ctrl: &[bool],
    sim: &mut SimCache,
) -> LevelDerived {
    let rep0;
    let search = if derived.is_empty() {
        rep
    } else {
        let t = std::time::Instant::now();
        rep0 = analyze_structured(ckt, st, seeds, &[], sim);
        HOOK_REANALYZE_NS.fetch_add(t.elapsed().as_nanos() as u64, std::sync::atomic::Ordering::Relaxed);
        &rep0
    };
    let fd: Vec<bool> = search.roots.iter().map(|r| data_roots.contains(r)).collect();
    h.derive(master, ckt, search, rep, &fd, ctrl)
}

/// The hook derived the same roots (net and name) as those seeded.
fn same_roots(d: &LevelDerived, derived: &[Derived]) -> bool {
    d.roots.len() == derived.len() && d.roots.iter().zip(derived).all(|(a, b)| a.derived.net == b.net && a.derived.name == b.name)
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
        let masks = lib.rail_masks(cfg, top);
        let mut hashes = summary::subtree_hashes(lib, summary::fnv(0, format!("{cfg:?}").as_bytes()));
        summary::mix_rail_masks(lib, &mut hashes, &masks);
        let ts = std::time::Instant::now();
        let (mut sums, built) = summary::summarize(lib, cfg, cache, &hashes, &state.summaries, &masks);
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
        let refined = summary::refine_with_rails(lib, cfg, cache, &mut sums, &masks);
        if crate::cone::progress() && refined > 0 {
            eprintln!("[summary] {refined} masters rebuilt with rail values from their parents");
        }
        let mut h = Hier {
            lib,
            cfg,
            cache,
            sums,
            masks,
            sizes: lib.subtree_sizes(),
            chan_ports: lib.channel_ports(),
            gate_ports: lib.gate_ports(),
            pass: Default::default(),
            passive: Default::default(),
            medges: Default::default(),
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
            nested: 0.0,
            sim: SimCache::default(),
            open_hint: FxHashMap::default(),
            top_open: FxHashSet::default(),
            profile: PROFILE.load(std::sync::atomic::Ordering::Relaxed),
        };
        h.top_roots = clocks.iter().map(|s| s.split(':').next().unwrap_or("").to_string()).collect();
        // a clock net inside a cell, given by its instance path (`XB/XC/CK`):
        // the instances on the way are opened in the top level
        for name in clocks.iter().flat_map(|s| s.split(':')) {
            let parts: Vec<&str> = name.split('/').collect();
            for k in 1..parts.len() {
                h.top_open.insert(parts[..k].join("/"));
            }
        }
        // masters under the top only
        if let Ok(Some(t)) = lib.top_choice(top) {
            let mut seen: FxHashSet<String> = FxHashSet::default();
            let mut st = vec![t];
            while let Some(m) = st.pop() {
                if !seen.insert(m.clone()) {
                    continue;
                }
                if let Some(s) = h.sums.get(&m) {
                    for n in &s.unknown_gates {
                        h.stats.unknown_rail_gates.insert(format!("{m}/{n}"));
                    }
                }
                st.extend(lib.children(&m).into_iter().map(str::to_string));
            }
        }
        let specs = clocks.to_vec();
        h.top = h.cell(top, FxHashSet::default(), vec![], vec![], &[], &[], &|ckt: &Circuit| {
            Seeds::from_specs(ckt, &specs).map_err(|e| format!("{e} (with --hier, --clock names a net of the top cell, or a net inside a cell by its instance path: XB/XC/CK)"))
        })?;
        h.stats.result_sizes = Some((
            h.results.len(),
            h.results.iter().map(|r| r.latches.len()).sum(),
            h.results.iter().map(|r| r.boxes.len()).sum(),
            h.results.iter().map(|r| r.outputs.len()).sum(),
            h.results.iter().map(|r| r.ends.len()).sum(),
        ));
        if crate::cone::progress() {
            h.stats.result_bytes = Some(h.result_bytes());
        }
        Ok(h)
    }

    /// Approximate heap bytes of the kept results: [latch records, box uses,
    /// derived roots, the rest]. Shared names count once per use (an upper
    /// bound on what they hold).
    fn result_bytes(&self) -> [usize; 4] {
        use std::mem::size_of;
        let nm = |n: &Name| 16 + n.len();
        let r1 = |r: &RootRef| match r {
            RootRef::Local(s) => s.capacity(),
            _ => 0,
        };
        let rr = |r: &Option<RootRef>| r.as_ref().map_or(0, r1);
        let names = |v: &[Name]| v.len() * size_of::<Name>() + v.iter().map(nm).sum::<usize>();
        let strs = |v: &[String]| v.len() * size_of::<String>() + v.iter().map(|s| s.capacity()).sum::<usize>();
        let mut t = [0usize; 4];
        for r in &self.results {
            for l in &r.latches {
                t[0] += size_of::<HLatch>() + nm(&l.class) + rr(&l.root);
                t[0] += l.ctrl.len() * size_of::<HCtrl>() + l.ctrl.iter().map(|c| nm(&c.net) + rr(&c.root)).sum::<usize>();
                t[0] += names(&l.data) + names(&l.storage) + names(&l.out) + names(&l.data_ctrl) + strs(&l.review);
            }
            for b in &r.boxes {
                t[1] += size_of::<BoxUse>() + b.path.capacity();
                t[1] += b.ports.len() * size_of::<(u16, Name)>() + b.ports.iter().map(|p| nm(&p.1)).sum::<usize>();
                t[1] += b.roots.len() * size_of::<RootRef>() + b.roots.iter().map(r1).sum::<usize>();
                for (_, v) in b.port_out.iter().chain(&b.port_drv) {
                    t[1] += size_of::<(u16, Vec<Name>)>() + names(v);
                }
                t[1] += b.unread.len() * 2;
            }
            for d in &r.derived {
                t[2] += size_of::<HRoot>() + d.name.capacity() + strs(&d.review);
                for (k, f) in &d.fields {
                    t[2] += size_of::<(String, HField)>() + k.capacity();
                    t[2] += match f {
                        HField::Net(s) | HField::Raw(s) => s.capacity(),
                        HField::Text(v) => v.iter().map(|x| 32 + x.as_ref().map_or_else(|e| e.capacity(), |o| o.capacity())).sum(),
                    };
                }
            }
            t[2] += r.data_roots.iter().map(|s| 32 + s.capacity()).sum::<usize>();
            t[3] += size_of::<CellResult>() + r.master.capacity() + names(&r.port_names);
            t[3] += r.outputs.len() * size_of::<(u16, PortOut)>() + r.ends.len() * 96 + r.rails.len() * 64;
            t[3] += r.report.as_ref().map_or(0, |s| s.capacity());
        }
        t
    }

    /// `opaque_in`: ports on a net that a flat build puts in an opaque CCC
    /// outside (see `Circuit::hint_analog`).
    fn child(
        &mut self,
        master: &str,
        ctx: &Ctx,
        ctrl_out: Vec<u16>,
        opaque_in: Vec<u16>,
        join: Vec<(u16, u16)>,
        inv: Vec<(u16, u16)>,
    ) -> Result<usize, String> {
        let key = (master.to_string(), ctx.clone(), ctrl_out, opaque_in, join, inv);
        if let Some(&r) = self.memo.get(&key) {
            return Ok(r);
        }
        let nslots = ctx.iter().filter_map(|(_, c)| if let PortCtx::Clock { slot, .. } = c { Some(*slot as usize + 1) } else { None }).max().unwrap_or(0);
        let data0: FxHashSet<String> =
            ctx.iter().filter_map(|(_, c)| if let PortCtx::Clock { slot, from_data: true, .. } = c { Some(format!("@{slot}")) } else { None }).collect();
        let ctx2 = ctx.clone();
        let r = self.cell(Some(master), data0, key.2.clone(), key.3.clone(), &key.4.clone(), &key.5.clone(), &move |ckt: &Circuit| {
            let mut s = Seeds { roots: (0..nslots).map(|i| format!("@{i}")).collect(), ..Default::default() };
            for &(k, c) in &ctx2 {
                let Some(&n) = ckt.flat.top_ports.get(k as usize) else {
                    continue;
                };
                match c {
                    PortCtx::Clock { slot, phase, dynamic, pre, src, pinned, .. } => {
                        let src = src.map_or(crate::analysis::UNGATED, ctx_src);
                        s.clocks.push((n, Clk { root: slot as usize, phase, src }));
                        if pinned {
                            s.pinned.push((n, Clk { root: slot as usize, phase, src }));
                        }
                        if dynamic {
                            s.dynamic.push(n);
                        }
                        if let Some(p) = pre {
                            s.pre.push((n, p));
                        }
                    }
                    PortCtx::Multi { src } => s.clocks.push((n, Clk { root: MULTI, phase: None, src: ctx_src(src) })),
                    PortCtx::Reached => s.reach.push(n),
                }
            }
            Ok(s)
        })?;
        self.memo.insert(key, r);
        Ok(r)
    }

    /// Analyze one cell (master, or the top-level elements when `None`) with
    /// the seeds `base` builds on its circuit; returns its result index.
    fn cell(
        &mut self,
        master: Option<&str>,
        // root names of the context and of children made from data (see
        // `DerivedRoot::from_data`)
        mut data_roots: FxHashSet<String>,
        // ports whose net reaches a latch control outside (see `LevelHook::ctrl_only`)
        ctrl_out: Vec<u16>,
        // ports on a net of an opaque CCC outside (see `child`)
        opaque_in: Vec<u16>,
        // ports the parent ties to one net: (port, earlier port on that net)
        join: &[(u16, u16)],
        // (port a, port b): the parent makes a's net as the static inverse of b's
        inv: &[(u16, u16)],
        base: &dyn Fn(&Circuit) -> Result<Seeds, String>,
    ) -> Result<usize, String> {
        self.stats.cells += 1;
        let t_cell = std::time::Instant::now();
        let nested0 = self.nested;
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
        let mut open: FxHashSet<String> = master.and_then(|m| self.open_hint.get(m).cloned()).unwrap_or_default();
        if self.depth == 1 {
            open.extend(self.top_open.iter().cloned());
        }
        // what closed children drove before the last expansion, by name (see `Carry`)
        let mut carry = Carry::default();
        // per-step time of this level (children's own steps are counted in theirs)
        let mut ph = [0f64; 7];
        let mut tp = std::time::Instant::now();
        let lap = |ph: &mut [f64; 7], k: usize, tp: &mut std::time::Instant| {
            ph[k] += tp.elapsed().as_secs_f64();
            *tp = std::time::Instant::now();
        };
        loop {
            let sizes = &self.sizes;
            let port_sup = master.and_then(|m| self.masks.ports.get(m)).map(Vec::as_slice);
            let flat = self.lib.flatten_level(master, self.cfg, &|path, m, _| {
                if !open.contains(path) {
                    Open::No
                } else if sizes.get(m).is_some_and(|&n| n <= OPEN_LIMIT) {
                    Open::All
                } else {
                    Open::Yes
                }
            }, port_sup)?;
            let mut flat = flat;
            flat.sub_level = self.depth > 1;
            // one net outside is one net here (a TG latch whose D and CKB the
            // parent ties to one clock writes against its own keeper there)
            flat.join_ports(join);
            flattens += 1;
            lap(&mut ph, 0, &mut tp);
            self.stats.max_devices = self.stats.max_devices.max(flat.devices.len());
            self.stats.max_nets = self.stats.max_nets.max(flat.net_names.len());
            let hints = summary::level_hints(&flat, &self.sums, master.and_then(|m| self.sums.get(m)), &self.chan_ports, &self.masks, master);
            let mut ckt = Circuit::build_hinted(flat, self.cfg, self.cache, &hints);
            ckt.ext_inv = inv
                .iter()
                .filter_map(|&(a, b)| Some((*ckt.flat.top_ports.get(a as usize)?, *ckt.flat.top_ports.get(b as usize)?)))
                .filter(|&(a, b)| a != b)
                .collect();
            // and the inverters inside closed children of this level
            let kids = summary::child_inverse_nets(&ckt.flat, &self.sums);
            ckt.ext_inv.extend(kids);
            ckt.ext_inv.sort_unstable();
            ckt.ext_inv.dedup();
            // nets a flat build puts in a CCC too large to tabulate through
            // closed children (sense amps on a shared drive node): analog here
            // too, and no reason to expand those children (see `wanted_opens`)
            {
                let mut port = vec![false; ckt.flat.net_names.len()];
                for &n in &ckt.flat.top_ports {
                    port[n as usize] = true;
                }
                let top = master.is_none();
                ckt.hint_analog = summary::opaque_hint(&ckt, &self.sums, &|n| port[n as usize], &|n| !top && port[n as usize]);
                for &k in &opaque_in {
                    if let Some(&n) = ckt.flat.top_ports.get(k as usize) {
                        if ckt.hint_analog.is_empty() {
                            ckt.hint_analog = vec![false; ckt.flat.net_names.len()];
                        }
                        ckt.hint_analog[n as usize] = true;
                    }
                }
            }
            for &g in &ckt.unknown_rail_gates {
                self.stats.unknown_rail_gates.insert(format!("{name}/{}", ckt.flat.name(g)));
            }
            lap(&mut ph, 1, &mut tp);
            // a big level can take a while inside one analysis: say which one
            if crate::cone::progress() && (ckt.flat.devices.len() >= 200_000 || ckt.flat.closed.len() + open.len() >= 20_000) {
                eprintln!(
                    "[hier] analyzing {name} (depth {}, pass {flattens}, {} expanded): {} devices, {} nets, {} closed children, RSS {} MB",
                    self.depth - 1,
                    open.len(),
                    ckt.flat.devices.len(),
                    ckt.flat.net_names.len(),
                    ckt.flat.closed.len(),
                    crate::cone::rss_mb().0
                );
            }
            let b = base(&ckt)?;
            // loops and their window checks: the same for every round
            let st = Structure::new(&ckt);
            // which closed instances put a value on each net through their box edges
            let (sedges, box_org) = self.box_edges(&ckt);
            let nslots = b.roots.len();
            // nets from which a latch control can be reached, here or outside
            let ctrl: Vec<bool> =
                if self.hook.is_some_and(|h| h.ctrl_only()) { summary::ctrl_reach(&ckt, &self.sums, &ctrl_out) } else { vec![] };
            // Clocks cross the closed children as signal edges in the same
            // traversal as the level's devices, so every child gets its clock
            // context at once, however often a clock path alternates between
            // devices here and child cells. First analysis: edges from the
            // summaries (over-approximate: a path that passes no storage loop).
            // Later ones: a child analyzed in a clock context passes on exactly
            // what its result says (its clock outputs as edges from the context
            // ports, with their polarity), and the summary edges only from its
            // ports that had no clock yet (see `children`).
            let mut lv = LevelSeeds { seeds: b.clone(), nslots };
            {
                let mut acc = EdgeAcc::default();
                for (bi, me) in sedges.iter().enumerate() {
                    if let Some(me) = me {
                        acc.add(&ckt, f_inst(&ckt, bi), me, |_| true);
                    }
                }
                (lv.seeds.edges, lv.seeds.groups) = acc.finish();
            }
            let mut rounds = 0;
            // which closed instances seeded each net last round
            let mut origin: FxHashMap<u32, Vec<usize>> = FxHashMap::default();
            carry.restore(&ckt, &mut lv.seeds, &mut origin);
            // roots the hook derived (seeded from the next analysis on)
            let mut lvd = LevelDerived::default();
            let mut derived: Vec<Derived> = vec![];
            let mut own_data: FxHashSet<String> = FxHashSet::default();
            let mut root_names: Vec<String> = vec![];
            // per closed instance (index into flat.closed): analyzed child result and its slot map
            let mut last_opens: Option<u64> = None;
            // hashes of the seeds of each round: a state seen before (not the
            // last one) is a cycle, which more rounds only repeat
            let mut seen_states: Vec<u64> = vec![];
            let mut unconv = false;
            let defer_hook = self.hook.is_some_and(|h| h.open_small() == OpenSmall::Reconvergent);
            // the hook's expansions were checked on this round's analysis
            let mut hook_checked;
            // the closed children have passed their outputs on in this flatten
            let mut children_ran = false;
            let (rep, boxes) = loop {
                let rep = analyze_structured(&ckt, &st, &lv.seeds, &derived, &mut self.sim);
                lap(&mut ph, 2, &mut tp);
                // the expansions wanted depend only on which nets are clocked or
                // reached (not on phases or roots): a round that changed neither
                // wants what the last one did, which opened nothing new
                let ok = opens_key(&rep);
                // The hook's expansions (small cells on reconvergent clock
                // paths) are decided once the closed children have passed
                // their outputs on (after the first `children` call of this
                // flatten, or when the level settles): a clock leaves a closed flop cell
                // only through its result, so deciding on the first analysis
                // opens a pipeline of such cells one stage per flatten (a full
                // re-flatten and analysis of the level each).
                // Past [`HOOK_WAVES`] the analysis' own expansions wait too
                // (a flop cell whose input a clocked cell just opened drives
                // is wanted by them, one stage per flatten as well), and the
                // expansions are wide (see `wanted_opens`).
                let defer = defer_hook && !children_ran;
                let opens = if defer && flattens > HOOK_WAVES {
                    vec![]
                } else if defer {
                    self.wanted_opens(&ckt, &rep, &ctrl, false, flattens)
                } else if last_opens == Some(ok) {
                    vec![]
                } else {
                    self.wanted_opens(&ckt, &rep, &ctrl, true, flattens)
                };
                if !defer {
                    last_opens = Some(ok);
                }
                hook_checked = !defer;
                lap(&mut ph, 3, &mut tp);
                if !opens.is_empty() {
                    let before = open.len();
                    for i in opens {
                        open.insert(ckt.flat.instances[i].path.clone());
                    }
                    if open.len() > before {
                        self.stats.opened += open.len() - before;
                        carry = Carry::save(&ckt, &b, &lv.seeds, &origin, &open);
                        break (rep, None);
                    }
                }
                // The hook searches on the first analysis (so the children get
                // the derived roots in their first context) and again only once
                // the children's outputs have settled, not on every round in
                // between: a search per round re-runs on a level whose clock
                // contexts are still moving and finds what the settled one does.
                let mut hooked = false;
                if let (Some(h), 0) = (self.hook, rounds) {
                    let d = hook_derive(h, master, &ckt, &st, &lv.seeds, &derived, &rep, &data_roots, &ctrl, &mut self.sim);
                    lap(&mut ph, 6, &mut tp);
                    hooked = true;
                    if !same_roots(&d, &derived) {
                        lvd = d;
                        derived = lvd.roots.iter().map(|r| r.derived.clone()).collect();
                        own_data = lvd.roots.iter().filter(|r| r.from_data).map(|r| r.derived.name.clone()).collect();
                        rounds += 1;
                        continue;
                    }
                    lvd = d;
                }
                let nested = self.nested;
                // a value a child put on its own port through a box edge is its
                // output, not its context (as for values from its last results)
                let mut og = origin.clone();
                for (n, v) in &box_org {
                    let e = og.entry(*n).or_default();
                    for &i in v {
                        if !e.contains(&i) {
                            e.push(i);
                        }
                    }
                }
                let (next, boxes, org, names) = self.children(&ckt, &rep, &b, &og, &sedges, &mut data_roots, &own_data, &ctrl)?;
                children_ran = true;
                // own time only: the children's levels add theirs themselves
                ph[4] += tp.elapsed().as_secs_f64() - (self.nested - nested);
                tp = std::time::Instant::now();
                origin = org;
                root_names = names;
                let h = {
                    use std::hash::{Hash, Hasher};
                    let mut x = crate::fx::FxHasher::default();
                    next.hash(&mut x);
                    x.finish()
                };
                let cycle = next != lv.seeds && seen_states.contains(&h);
                seen_states.push(h);
                if cycle && crate::cone::progress() {
                    eprintln!("[hier] {name}: round {} repeats an earlier state (a cycle), stopping there", rounds + 1);
                    round_diag(name, rounds + 1, &ckt, &lv.seeds, &next);
                }
                if next == lv.seeds || rounds >= MAX_ROUNDS || cycle {
                    if !hook_checked {
                        // settled in the first round: the deferred expansions
                        let opens = self.wanted_opens(&ckt, &rep, &ctrl, true, flattens);
                        last_opens = Some(ok);
                        let before = open.len();
                        for i in opens {
                            open.insert(ckt.flat.instances[i].path.clone());
                        }
                        if open.len() > before {
                            self.stats.opened += open.len() - before;
                            carry = Carry::save(&ckt, &b, &lv.seeds, &origin, &open);
                            break (rep, None);
                        }
                    }
                    if let (Some(h), false) = (self.hook, hooked) {
                        let d = hook_derive(h, master, &ckt, &st, &lv.seeds, &derived, &rep, &data_roots, &ctrl, &mut self.sim);
                        lap(&mut ph, 6, &mut tp);
                        let same = same_roots(&d, &derived);
                        lvd = d;
                        if !same && rounds < MAX_ROUNDS {
                            // new derived roots: one more pass with them seeded
                            derived = lvd.roots.iter().map(|r| r.derived.clone()).collect();
                            own_data = lvd.roots.iter().filter(|r| r.from_data).map(|r| r.derived.name.clone()).collect();
                            lv.seeds = next;
                            rounds += 1;
                            continue;
                        }
                    }
                    if rounds >= MAX_ROUNDS || cycle {
                        unconv = true;
                        self.stats.unconverged += 1;
                        if self.stats.unconverged_cells.len() < 20 {
                            self.stats.unconverged_cells.push(name.to_string());
                        }
                    }
                    break (rep, Some(boxes));
                }
                if crate::cone::progress() && (rounds + 1) % 8 == 0 {
                    round_diag(name, rounds + 1, &ckt, &lv.seeds, &next);
                }
                lv.seeds = next;
                rounds += 1;
            };
            let Some(boxes) = boxes else { continue };
            let r = self.finish(master, &ckt, &rep, lv.nslots, boxes, &lvd, &root_names, &data_roots);
            if let Some(m) = master {
                if !open.is_empty() {
                    self.open_hint.entry(m.to_string()).or_default().extend(open.iter().cloned());
                }
            }
            lap(&mut ph, 5, &mut tp);
            for k in 0..7 {
                self.stats.phase[k] += ph[k];
            }
            let nlatch = r.latches.len();
            self.results.push(r);
            self.depth -= 1;
            let total = t_cell.elapsed().as_secs_f64();
            let own = total - (self.nested - nested0);
            self.nested = nested0 + total;
            if self.profile {
                let (rss, peak) = crate::cone::rss_mb();
                self.stats.levels.push(LevelRec {
                    master: name.to_string(),
                    depth: self.depth,
                    ctx_clk: b.clocks.len(),
                    ctx_reach: b.reach.len(),
                    flattens,
                    rounds,
                    unconverged: unconv,
                    devices: ckt.flat.devices.len(),
                    nets: ckt.flat.net_names.len(),
                    closed: ckt.flat.closed.len(),
                    opened: open.len(),
                    edges: lv.seeds.edges.len(),
                    groups: lv.seeds.groups.len(),
                    latches: nlatch,
                    phase: ph,
                    own,
                    rss,
                    peak,
                });
            }
            const KEEP: usize = 12;
            let sl = &mut self.stats.slowest;
            if sl.len() < KEEP || sl.last().is_some_and(|x| x.0 < own) {
                sl.push((own, name.to_string(), ckt.flat.devices.len(), ckt.flat.net_names.len(), ckt.flat.closed.len(), flattens, rounds));
                sl.sort_by(|a, b| b.0.total_cmp(&a.0));
                sl.truncate(KEEP);
            }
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

    /// Signal edges through each closed child of a level (index into
    /// `flat.closed`), from its summary: port pairs joined by a path that
    /// passes no storage loop (`comb_reach`), with the path polarity where the
    /// summary has it (small cells), unknown otherwise. Clock propagation
    /// follows them in the same traversal as the level's own devices, so a
    /// clock path that alternates between devices here and child cells needs no
    /// fixpoint round per step; once a child is analyzed in a clock context its
    /// exact outputs replace them (see `children`). Also: which closed
    /// instances put a value on each net through them.
    #[allow(clippy::type_complexity)]
    fn box_edges(&self, ckt: &Circuit) -> (Vec<Option<std::rc::Rc<MasterEdges>>>, FxHashMap<u32, Vec<usize>>) {
        let f = &ckt.flat;
        let mut out = vec![None; f.closed.len()];
        let mut org: FxHashMap<u32, Vec<usize>> = FxHashMap::default();
        for (bi, &i) in f.closed.iter().enumerate() {
            let inst = &f.instances[i];
            if !self.lib.has(&inst.master) || self.cfg.is_blackbox(&inst.master) {
                continue;
            }
            let Some(me) = self.master_edges(&inst.master) else { continue };
            for b in me.out_ports() {
                let Some(&(_, nb)) = inst.ports.get(b as usize) else { continue };
                if !f.is_supply[nb as usize] {
                    let v = org.entry(nb).or_default();
                    if !v.contains(&i) {
                        v.push(i);
                    }
                }
            }
            out[bi] = Some(me);
        }
        (out, org)
    }

    /// A master's summary edges: port pairs joined by a path that passes no
    /// storage loop (`comb_reach`; for a small pass-through cell also its
    /// channel-connected ports, so a TG on a clock path is expanded with the
    /// rest of the path), with the path polarity where the summary has it
    /// (small cells). The pairs of unknown polarity are kept grouped by output
    /// ports with the same inputs: a decoder or bus cell (every input reaches
    /// every output) is one group, not inputs x outputs pairs.
    fn master_edges(&self, master: &str) -> Option<std::rc::Rc<MasterEdges>> {
        use crate::circuit::Pol;
        if let Some(m) = self.medges.borrow().get(master) {
            return Some(m.clone());
        }
        let s = self.sums.get(master)?;
        let pass = if self.sizes.get(master).is_some_and(|&n| n <= OPEN_LIMIT) { self.pass_pairs(master) } else { vec![] };
        let paths: FxHashMap<(u16, u16), u8> = s.paths.iter().map(|p| ((p.0, p.1), p.2)).collect();
        let mut signed = vec![];
        let mut ins_of: FxHashMap<u16, Vec<u16>> = FxHashMap::default();
        // without path polarities (larger masters) and pass pairs, the
        // summary groups are the unknown-polarity groups as they are
        if paths.is_empty() && pass.is_empty() {
            let groups = s.comb_reach.groups.clone();
            let mut group_of_out = FxHashMap::default();
            for (g, (_, outs)) in groups.iter().enumerate() {
                for &b in outs {
                    group_of_out.insert(b, g as u32);
                }
            }
            let m = std::rc::Rc::new(MasterEdges { signed, groups, group_of_out });
            self.medges.borrow_mut().insert(master.to_string(), m.clone());
            return Some(m);
        }
        for (a, b) in s.comb_reach.pairs().chain(pass.iter().copied()) {
            if a == b {
                continue;
            }
            match paths.get(&(a, b)) {
                Some(1) => signed.push((a, b, Pol::Pos)),
                Some(2) => signed.push((a, b, Pol::Neg)),
                Some(3) => signed.push((a, b, Pol::Bin)),
                _ => ins_of.entry(b).or_default().push(a),
            }
        }
        signed.sort_unstable_by_key(|e| (e.0, e.1));
        signed.dedup_by_key(|e| (e.0, e.1));
        let mut by_ins: FxHashMap<Vec<u16>, Vec<u16>> = FxHashMap::default();
        for (b, mut ins) in ins_of {
            ins.sort_unstable();
            ins.dedup();
            by_ins.entry(ins).or_default().push(b);
        }
        let mut groups: Vec<(Vec<u16>, Vec<u16>)> = by_ins
            .into_iter()
            .map(|(i, mut o)| {
                o.sort_unstable();
                (i, o)
            })
            .collect();
        groups.sort();
        let mut group_of_out = FxHashMap::default();
        for (g, (_, outs)) in groups.iter().enumerate() {
            for &b in outs {
                group_of_out.insert(b, g as u32);
            }
        }
        let m = std::rc::Rc::new(MasterEdges { signed, groups, group_of_out });
        self.medges.borrow_mut().insert(master.to_string(), m.clone());
        Some(m)
    }

    /// Polarity from port `a` to port `b` of a child: its own analysis with a
    /// clock (phase +) on `a` alone; `Unk` if the clock does not come out at
    /// `b` that way, or without a phase.
    fn probe_pol(&mut self, master: &str, co: Vec<u16>, a: u16, b: u16) -> Result<crate::circuit::Pol, String> {
        use crate::circuit::Pol;
        let ctx: Ctx = vec![(a, PortCtx::Clock { slot: 0, phase: Some(true), dynamic: false, pre: None, from_data: false, src: None, pinned: false })];
        let r = self.child(master, &ctx, co, vec![], vec![], vec![])?;
        self.stats.probed += 1;
        Ok(match self.results[r].outputs.iter().find(|o| o.0 == b).map(|o| &o.1) {
            Some(PortOut::Clock { root: RootRef::Ctx(0), phase: Some(true), .. }) => Pol::Pos,
            Some(PortOut::Clock { root: RootRef::Ctx(0), phase: Some(false), .. }) => Pol::Neg,
            _ => Pol::Unk,
        })
    }

    /// Closed children to expand into this level: small ones that a clocked
    /// channel-connected component or a clock-touched loop crosses into.
    fn wanted_opens(&self, ckt: &Circuit, rep: &Report, ctrl: &[bool], hook_part: bool, wave: usize) -> Vec<usize> {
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
        let opaque = |n: u32| ckt.hint_analog.get(n as usize).copied().unwrap_or(false);
        // nets with exactly one complete static gate output on them (a closed
        // child's port, or a gate of this level) and no other device to a rail:
        // every pass device leaving such a net is cut there in a flat build too,
        // so no CCC continues across it (a gate cell driving the TG input of a
        // flop cell: neither needs expanding)
        let mut st_out = vec![0u8; nn];
        for &i in &f.closed {
            let inst = &f.instances[i];
            if let Some(s) = self.sums.get(&inst.master) {
                for &k in &s.static_out {
                    if let Some(&(_, p)) = inst.ports.get(k as usize) {
                        st_out[p as usize] = st_out[p as usize].saturating_add(1);
                    }
                }
            }
        }
        // channel devices of this level on each net
        let mut level_chan = vec![0u32; nn];
        for d in &f.devices {
            match d.kind {
                DevKind::Mos => {
                    level_chan[d.pins[0] as usize] += 1;
                    level_chan[d.pins[2] as usize] += 1;
                }
                DevKind::Res => {
                    level_chan[d.pins[0] as usize] += 1;
                    level_chan[d.pins[1] as usize] += 1;
                }
                DevKind::Cap => {}
            }
        }
        // closed children's channel ports on each net that are not plain pass inputs
        let mut other_chan = vec![0u32; nn];
        for &i in &f.closed {
            let inst = &f.instances[i];
            let s = self.sums.get(&inst.master);
            for (k, &(_, p)) in inst.ports.iter().enumerate() {
                let k16 = k as u16;
                if cp(i, k) && !s.is_some_and(|s| s.static_out.contains(&k16) || s.pass_in.contains(&k16)) {
                    other_chan[p as usize] += 1;
                }
            }
        }
        let cut_net = |p: u32| {
            let p = p as usize;
            st_out[p] == 1 && other_chan[p] == 0 && level_chan[p] == 0
        };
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
            // a resistor / capacitor cell on a signal net: expanded, so an RC node
            // (AC-coupled clock, see `opaque_clock_sources`) is whole here
            if small(i) && inst.ports.iter().any(|&(_, p)| !sup[p as usize]) && self.passive(&inst.master) {
                want[bi] = true;
            }
            // CCC split across the boundary (another channel on the net here) with a clock in it
            let split = f.instances[i].ports.iter().enumerate().any(|(k, &(_, p))| {
                !sup[p as usize] && cp(i, k) && chan[p as usize] >= 2 && (warm[p as usize] || box_clocked[bi]) && !cut_net(p)
            });
            if split && small(i) {
                want[bi] = true;
            }
        }
        // loops through closed children (their summary `reach` pairs, any polarity:
        // an XOR in a ring has no fixed parity) that a clock touches or reaches
        let adj = summary::reach_graph(ckt, &self.sums);
        // loops are cut at nets of an opaque CCC (as loop structure is, see
        // `Structure::new`): a ring through one is not made whole by
        // expanding, the CCC stays opaque
        let comps = if ckt.hint_analog.is_empty() {
            crate::analysis::tarjan(&adj)
        } else {
            let mut cut = adj.clone();
            for (n, v) in cut.iter_mut().enumerate().take(nn) {
                if opaque(n as u32) {
                    v.clear();
                }
            }
            crate::analysis::tarjan(&cut)
        };
        // (past the nets: hub nodes of large children, see `summary::reach_graph`)
        let mut comp = vec![u32::MAX; adj.len()];
        for (k, c) in comps.iter().enumerate() {
            if c.len() > 1 {
                for &x in c {
                    comp[x as usize] = k as u32;
                }
            }
        }
        // reached from a clock also through storage inside closed children
        // (their summary `reach`, as a flat build reaches through the flops'
        // devices): a loop through a divider cell whose clock comes from the
        // previous stage of a counter is opened with the first stage, not one
        // expansion of the whole level per stage
        let wide = summary::reachable(&adj, (0..nn as u32).filter(|&n| clocked(n) || rep.reach_top[n as usize]));
        let mut hot = vec![false; comps.len()];
        // driven by a clock (not only reached): larger children are expanded too
        let mut clock_hot = vec![false; comps.len()];
        for n in 0..nn {
            // `warm`: a clock gates a device of the net's channel-connected
            // component here (a clocked write stack or TG into a storage node of
            // child cells: the write path gives the node no clock edge when the
            // keeper fights it, but the loop is clock controlled)
            if comp[n] != u32::MAX && (clocked(n as u32) || wide[n] || warm[n]) {
                hot[comp[n] as usize] = true;
            }
            // driven by a clock, or a clock gates a device on the net (the
            // loop's value there may be X: a fight, so no clock edge)
            if comp[n] != u32::MAX && (clocked(n as u32) || warm[n]) {
                clock_hot[comp[n] as usize] = true;
            }
        }
        let on_loop = |i: usize| -> Vec<u32> {
            let inst = &f.instances[i];
            let mut v = vec![];
            if let Some(s) = self.sums.get(&inst.master) {
                for g in &s.reach.groups {
                    v.extend(rel_loop_comps(inst, g, &comp, sup));
                }
            }
            v.sort_unstable();
            v.dedup();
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
        // drivers of the window inputs of a loop a clock touches or reaches, when
        // two of those inputs may be correlated through them: the window check
        // takes its inputs as independent, but CK / CKB made by one inverter cell
        // (or two cells fed from one net) are not (a level shifter would look
        // like it can hold a forbidden state). Window inputs whose drivers share
        // no net with another window input are independent as seen from here,
        // and their drivers stay closed (a flop's D from a gate cell).
        let mut drivers_of: FxHashMap<u32, Vec<usize>> = FxHashMap::default();
        for (bi, &i) in f.closed.iter().enumerate() {
            if !small(i) {
                continue;
            }
            for (k, &(_, p)) in f.instances[i].ports.iter().enumerate() {
                if !sup[p as usize] && cp(i, k) {
                    drivers_of.entry(p).or_default().push(bi);
                }
            }
        }
        for l in &rep.loops {
            let touched = l.nets.iter().chain(&l.window_inputs).any(|&n| clocked(n) || rep.reach_top[n as usize]);
            if !touched || l.window_inputs.len() < 2 {
                continue;
            }
            // source nets of each window input: itself + its closed drivers' nets
            let srcs: Vec<(u32, Vec<u32>)> = l
                .window_inputs
                .iter()
                .filter(|&&w| !sup[w as usize])
                .map(|&w| {
                    let mut v = vec![w];
                    for &bi in drivers_of.get(&w).into_iter().flatten() {
                        v.extend(f.instances[f.closed[bi]].ports.iter().map(|x| x.1).filter(|&q| !sup[q as usize]));
                    }
                    v.sort_unstable();
                    v.dedup();
                    (w, v)
                })
                .collect();
            for (x, (w, sw)) in srcs.iter().enumerate() {
                let Some(ds) = drivers_of.get(w) else { continue };
                let correlated = srcs.iter().enumerate().any(|(y, (_, so))| y != x && so.iter().any(|q| sw.binary_search(q).is_ok()));
                if correlated {
                    for &bi in ds {
                        want[bi] = true;
                    }
                }
            }
        }
        let to_ctrl = |n: u32| ctrl.get(n as usize).copied().unwrap_or(true);
        let open_small = if hook_part { self.hook.map(|h| h.open_small()).unwrap_or(OpenSmall::No) } else { OpenSmall::No };
        // loops through closed children that no clock touches, on a net from
        // which a latch control is reached: a free-running ring (timer, pump
        // oscillator) is a clock source only the hook's search sees, once the
        // ring is whole at this level
        if open_small != OpenSmall::No {
            let mut free = vec![false; comps.len()];
            for n in 0..nn {
                if comp[n] != u32::MAX && !hot[comp[n] as usize] && !sup[n] && to_ctrl(n as u32) {
                    free[comp[n] as usize] = true;
                }
            }
            if free.iter().any(|&x| x) {
                for (bi, &i) in f.closed.iter().enumerate() {
                    if !want[bi] && small(i) && on_loop(i).iter().any(|&c| free[c as usize]) {
                        want[bi] = true;
                    }
                }
            }
        }
        match open_small {
            OpenSmall::No => {}
            // a level that keeps asking for more after [`HOOK_WAVES`]
            // expansions: each one exposed new clocks (a pulse or a flop
            // output in a cell just opened) that reach further cells, one
            // stage per re-flatten of the whole level. Open the small
            // children a clock reaches at once instead, while the level stays
            // under [`REACHED_OPEN_LIMIT`] devices (a flat run has them all).
            OpenSmall::Reconvergent if wave > HOOK_WAVES && {
                let add: u64 = f
                    .closed
                    .iter()
                    .filter(|&&i| small(i) && f.instances[i].ports.iter().any(|&(_, p)| !sup[p as usize] && (clocked(p) || rep.reach_top[p as usize]) && to_ctrl(p)))
                    .map(|&i| self.sizes.get(&f.instances[i].master).copied().unwrap_or(0))
                    .sum();
                f.devices.len() as u64 + add <= REACHED_OPEN_LIMIT
            } =>
            {
                for (bi, &i) in f.closed.iter().enumerate() {
                    if !want[bi] && small(i) && f.instances[i].ports.iter().any(|&(_, p)| !sup[p as usize] && (clocked(p) || rep.reach_top[p as usize]) && to_ctrl(p)) {
                        want[bi] = true;
                    }
                }
            }
            // with `ctrl` (the hook looks only at what can control a latch): only
            // children on nets that reach a latch control
            OpenSmall::Reconvergent => {
                // paths that stop at storage, as the pulse search's (a clock
                // reaching a flop's CK and, through a flop before it, its D is
                // not a pulse generator)
                let comb = summary::comb_graph(ckt, &self.sums);
                let on = reconvergent_paths(&comb, comb.len(), |n| (n as usize) < nn && !sup[n as usize] && clocked(n) && to_ctrl(n), RECONV_DEPTH);
                for (bi, &i) in f.closed.iter().enumerate() {
                    if !want[bi] && small(i) && f.instances[i].ports.iter().any(|&(_, p)| !sup[p as usize] && on[p as usize] && to_ctrl(p)) {
                        want[bi] = true;
                    }
                }
            }
            OpenSmall::All => {
                for (bi, &i) in f.closed.iter().enumerate() {
                    if small(i) && f.instances[i].ports.iter().any(|&(_, p)| !sup[p as usize] && to_ctrl(p)) {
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

    /// Only resistors and capacitors inside (a coupling-cap or load-resistor
    /// cell): tiny, and an RC node between such cells is only seen whole.
    fn passive(&self, master: &str) -> bool {
        if let Some(&v) = self.passive.borrow().get(master) {
            return v;
        }
        let v = self
            .lib
            .flatten_level(Some(master), self.cfg, &|_, _, _| Open::All, self.masks.ports.get(master).map(Vec::as_slice))
            .map(|f| !f.devices.is_empty() && f.devices.iter().all(|d| d.kind != DevKind::Mos) && f.closed.is_empty())
            .unwrap_or(false);
        self.passive.borrow_mut().insert(master.to_string(), v);
        v
    }

    fn pass_through(&self, master: &str) -> bool {
        !self.pass_pairs(master).is_empty()
    }

    /// Signal port pairs of a master joined by a channel path inside (a TG,
    /// a pass gate): both directions.
    fn pass_pairs(&self, master: &str) -> Vec<(u16, u16)> {
        if let Some(v) = self.pass.borrow().get(master) {
            return v.clone();
        }
        let v = self
            .lib
            .flatten_level(Some(master), self.cfg, &|_, _, _| Open::All, self.masks.ports.get(master).map(Vec::as_slice))
            .map(|f| {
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
                let ports: Vec<(u16, u32)> =
                    f.top_ports.iter().enumerate().filter(|&(_, &p)| !f.is_supply[p as usize]).map(|(k, &p)| (k as u16, p)).collect();
                let mut v = vec![];
                for &(a, pa) in &ports {
                    for &(b, pb) in &ports {
                        if a != b && pa != pb && root(&mut uf, pa as usize) == root(&mut uf, pb as usize) {
                            v.push((a, b));
                        }
                    }
                }
                v
            })
            .unwrap_or_default();
        self.pass.borrow_mut().insert(master.to_string(), v.clone());
        v
    }

    /// Analyze the closed children a clock reaches; return the next seeds of
    /// this level (base + what the children drive), the analyzed children, the
    /// child that put each value on a net, and the level's roots (`rep.roots`,
    /// then roots first seen from children this round; box slot maps index it).
    ///
    /// Within one call, what a child drives is passed straight to the children on
    /// the same net (a worklist), so a clock through a chain of closed cells (the
    /// buffer cells of a clock tree, all at one level) goes down the whole chain
    /// in one round. Only logic of the level itself between two children needs
    /// another analysis round.
    #[allow(clippy::type_complexity)]
    fn children(
        &mut self,
        ckt: &Circuit,
        rep: &Report,
        base: &Seeds,
        origin: &FxHashMap<u32, Vec<usize>>,
        sedges: &[Option<std::rc::Rc<MasterEdges>>],
        data_roots: &mut FxHashSet<String>,
        own_data: &FxHashSet<String>,
        ctrl: &[bool],
    ) -> Result<(Seeds, Vec<(usize, usize, Vec<usize>)>, FxHashMap<u32, Vec<usize>>, Vec<String>), String> {
        #[derive(Clone, Copy, PartialEq)]
        enum Out {
            /// root, phase, dynamic, precharge, src
            Clock(usize, Option<bool>, bool, Option<(bool, bool)>, u32),
            /// src
            Multi(u32),
            Reached,
        }
        let f = &ckt.flat;
        let sup = &f.is_supply;
        let nb = f.closed.len();
        let in_base: FxHashSet<u32> = base.clocks.iter().map(|x| x.0).chain(base.reach.iter().copied()).collect();
        // roots in one index space: the analysis' roots, then new ones from children
        let mut names: Vec<String> = rep.roots.clone();
        let mut name_idx: FxHashMap<String, usize> = FxHashMap::default();
        for (x, n) in names.iter().enumerate() {
            name_idx.entry(n.clone()).or_insert(x);
        }
        // values children drove this call on nets the analysis has no clock on
        let mut over: FxHashMap<u32, (Clk, bool, Option<(bool, bool)>)> = FxHashMap::default();
        let mut over_reach: FxHashSet<u32> = FxHashSet::default();
        let mut over_org: FxHashMap<u32, Vec<usize>> = FxHashMap::default();
        let mut on_net: FxHashMap<u32, Vec<usize>> = FxHashMap::default();
        // A clock a child passes on keeps the `src` of the input it came from
        // (`SrcRef::Ctx`). Taking that input's `src` as the analysis has it
        // would be one round behind, so a chain of cells would need one round
        // per stage to agree on a `src` (an 8-stage delay cell: 8 rounds).
        // Instead the output net points at that input net here, and the chain
        // is followed once all the children are done (`resolve_src`).
        let mut src_ref: FxHashMap<u32, u32> = FxHashMap::default();
        for (bi, &i) in f.closed.iter().enumerate() {
            for &(_, p) in &f.instances[i].ports {
                if !sup[p as usize] {
                    let v = on_net.entry(p).or_default();
                    if v.last() != Some(&bi) {
                        v.push(bi);
                    }
                }
            }
        }
        let mut last_ctx: Vec<Option<(Ctx, Vec<usize>, Vec<u32>, bool)>> = vec![None; nb];
        let mut result: Vec<Option<(usize, Vec<usize>)>> = vec![None; nb];
        let mut outs: Vec<Vec<(u32, Out)>> = vec![vec![]; nb];
        let mut queue: std::collections::VecDeque<usize> = (0..nb).collect();
        // (a, b): a is b's static inverse here (see `summary::inverse_nets`)
        // by net a: the nets b (a child looks up its own port nets, not every pair)
        let mut inv_nets: Option<FxHashMap<u32, Vec<u32>>> = None;
        let mut queued = vec![true; nb];
        // values only grow (none -> reached -> clock -> multi), so this ends; the
        // cap is a guard against a bug, not a limit expected to be hit
        let mut budget = nb.saturating_mul(8).max(1024);
        while let Some(bi) = queue.pop_front() {
            queued[bi] = false;
            if budget == 0 {
                break;
            }
            budget -= 1;
            let i = f.closed[bi];
            let inst = &f.instances[i];
            // context: parent root -> slot in first-seen order
            let mut slot_of: Vec<usize> = vec![];
            let mut slot_idx: FxHashMap<usize, u16> = FxHashMap::default();
            // gated `src` classes of the context, first-seen order
            let mut src_of: Vec<u32> = vec![];
            // the context port's net each class came from (see `src_ref`)
            let mut src_net_of: Vec<u32> = vec![];
            let mut src_idx: FxHashMap<u32, u16> = FxHashMap::default();
            let mut ctx: Ctx = vec![];
            let mut any_clock = false;
            let mut any_reach = false;
            for (k, &(_, p)) in inst.ports.iter().enumerate() {
                if sup[p as usize] {
                    continue;
                }
                let rc = rep.clocks.get(&p).copied();
                // a value only this child put on the net (its own output) is not its context
                if rc.is_some() || rep.reach_top[p as usize] {
                    if !in_base.contains(&p)
                        && origin.get(&p).is_some_and(|v| v.iter().all(|&j| j == i))
                    {
                        continue;
                    }
                } else if over_org.get(&p).is_some_and(|v| v.iter().all(|&j| j == bi)) {
                    continue;
                }
                let (c, dynamic, pre) = match rc {
                    Some(c) => (Some(c), rep.dynamic.contains(&p), rep.pre.get(&p).copied()),
                    None => match over.get(&p) {
                        Some(&(c, d, pr)) => (Some(c), d, pr),
                        None => (None, false, None),
                    },
                };
                if let Some(c) = c {
                    any_clock = true;
                    let mut class = |x: u32| {
                        *src_idx.entry(x).or_insert_with(|| {
                            src_of.push(x);
                            src_net_of.push(p);
                            (src_of.len() - 1) as u16
                        })
                    };
                    let pc = if c.root == MULTI {
                        PortCtx::Multi { src: class(c.src) }
                    } else {
                        let s = *slot_idx.entry(c.root).or_insert_with(|| {
                            slot_of.push(c.root);
                            (slot_of.len() - 1) as u16
                        });
                        let fd = names.get(c.root).is_some_and(|r| data_roots.contains(r) || own_data.contains(r));
                        let src = (c.src != crate::analysis::UNGATED).then(|| class(c.src));
                        PortCtx::Clock { slot: s, phase: c.phase, dynamic, pre, from_data: fd, src, pinned: rep.pinned.contains(&p) }
                    };
                    ctx.push((k as u16, pc));
                } else if rep.reach_top[p as usize] || over_reach.contains(&p) {
                    any_reach = true;
                    ctx.push((k as u16, PortCtx::Reached));
                }
            }
            // slot maps are part of the key: the same shape on other roots is
            // another use of the same result, but its outputs name other roots
            let key = (ctx.clone(), slot_of.clone(), src_of.clone(), any_clock || any_reach);
            if last_ctx[bi].as_ref() == Some(&key) {
                continue;
            }
            last_ctx[bi] = Some(key);
            let sum = self.sums.get(&inst.master);
            let osc = sum.is_some_and(|s| s.osc);
            let mut new_outs: Vec<(u32, Out)> = vec![];
            if !(any_clock || (osc && any_reach)) {
                result[bi] = None;
                // reachability through the child's summary
                if any_reach || any_clock {
                    if let Some(s) = sum {
                        for (ins, outs) in &s.reach.groups {
                            let ra = ins.iter().any(|&a| {
                                inst.ports.get(a as usize).is_some_and(|pa| {
                                    rep.reach_top[pa.1 as usize] || over_reach.contains(&pa.1) || over.contains_key(&pa.1)
                                })
                            });
                            if ra {
                                for &b in outs {
                                    if let Some(pb) = inst.ports.get(b as usize) {
                                        if !sup[pb.1 as usize] {
                                            new_outs.push((pb.1, Out::Reached));
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            } else {
                if !self.lib.has(&inst.master) || self.cfg.is_blackbox(&inst.master) {
                    continue;
                }
                let master = inst.master.clone();
                let co: Vec<u16> = if ctrl.is_empty() {
                    vec![]
                } else {
                    inst.ports.iter().enumerate().filter(|&(_, &(_, p))| !sup[p as usize] && ctrl[p as usize]).map(|(k, _)| k as u16).collect()
                };
                // ports on a net of an opaque CCC here, except plain pass
                // inputs (a flop's D through a TG): the storage behind one is
                // analyzed as driven from that net, not as part of its CCC
                let op: Vec<u16> = if ckt.hint_analog.is_empty() {
                    vec![]
                } else {
                    let pass = self.sums.get(&master).map(|s| s.pass_in.as_slice()).unwrap_or(&[]);
                    inst.ports
                        .iter()
                        .enumerate()
                        .filter(|&(k, &(_, p))| ckt.hint_analog[p as usize] && !pass.contains(&(k as u16)))
                        .map(|(k, _)| k as u16)
                        .collect()
                };
                // ports tied to one net here: one net in the child too
                let mut first: FxHashMap<u32, u16> = FxHashMap::default();
                let join: Vec<(u16, u16)> = inst
                    .ports
                    .iter()
                    .enumerate()
                    .filter(|&(_, &(_, p))| !sup[p as usize])
                    .filter_map(|(k, &(_, p))| {
                        let j = *first.entry(p).or_insert(k as u16);
                        (j != k as u16).then_some((k as u16, j))
                    })
                    .collect();
                // ports whose nets are a static inverter's output and input here
                // (EN / ENB): the child holds them apart as a flat build does
                let port_of: FxHashMap<u32, u16> = inst
                    .ports
                    .iter()
                    .enumerate()
                    .filter(|&(_, &(_, p))| !sup[p as usize])
                    .rev()
                    .map(|(k, &(_, p))| (p, k as u16))
                    .collect();
                let inv_nets = inv_nets.get_or_insert_with(|| {
                    let mut m: FxHashMap<u32, Vec<u32>> = FxHashMap::default();
                    for (a, b) in crate::summary::inverse_nets(ckt, &self.sums) {
                        m.entry(a).or_default().push(b);
                    }
                    m
                });
                let mut inv: Vec<(u16, u16)> = vec![];
                for (&a, &ka) in &port_of {
                    for b in inv_nets.get(&a).into_iter().flatten() {
                        if let Some(&kb) = port_of.get(b) {
                            inv.push((ka, kb));
                        }
                    }
                }
                inv.sort_unstable();
                inv.dedup();
                let r = self.child(&master, &ctx, co, op, join, inv)?;
                // the child's port values, in this level's roots; a `src`
                // gated inside the child is named by its first output net here
                let mut local_src: FxHashMap<u16, u32> = FxHashMap::default();
                // a context `src` class of the child's output, as a net here (a
                // class index the context does not have: the output net itself)
                let ctx_src_of = |x: u16, p: u32, src_ref: &mut FxHashMap<u32, u32>| -> u32 {
                    match (src_net_of.get(x as usize), src_of.get(x as usize)) {
                        (Some(&q), Some(&s)) => {
                            if q != p {
                                src_ref.insert(p, q);
                            }
                            s
                        }
                        _ => {
                            BAD_ROOT_REFS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            p
                        }
                    }
                };
                for (k, po) in self.results[r].outputs.clone() {
                    let Some(&(_, p)) = inst.ports.get(k as usize) else {
                        continue;
                    };
                    // a context port comes back as it went in, unless this
                    // child drove it last round: then it is still its output
                    // (dropped, the value would come and go every round)
                    if in_ctx(&ctx, k) && !origin.get(&p).is_some_and(|v| v.contains(&i)) {
                        continue;
                    }
                    if sup[p as usize] {
                        continue;
                    }
                    new_outs.push((
                        p,
                        match po {
                            PortOut::Clock { root, phase, dynamic, pre, src } => {
                                let src = match src {
                                    SrcRef::Ungated => crate::analysis::UNGATED,
                                    SrcRef::Ctx(x) => ctx_src_of(x, p, &mut src_ref),
                                    SrcRef::Local(x) => *local_src.entry(x).or_insert(p),
                                };
                                let ri = match root {
                                    // a slot the context does not have (a bug): the
                                    // clock is kept, with several (unknown) roots
                                    RootRef::Ctx(s) => match slot_of.get(s as usize) {
                                        Some(&x) => x,
                                        None => {
                                            BAD_ROOT_REFS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                                            MULTI
                                        }
                                    },
                                    RootRef::Local(name) => {
                                        let full = format!("{}/{}", inst.path, name);
                                        if self.results[r].data_roots.contains(&name) {
                                            data_roots.insert(full.clone());
                                        }
                                        match name_idx.get(&full) {
                                            Some(&x) => x,
                                            None => {
                                                name_idx.insert(full.clone(), names.len());
                                                names.push(full);
                                                names.len() - 1
                                            }
                                        }
                                    }
                                };
                                if ri == MULTI {
                                    Out::Multi(if src == crate::analysis::UNGATED { p } else { src })
                                } else {
                                    Out::Clock(ri, phase, dynamic, pre, src)
                                }
                            }
                            PortOut::Multi { src } => Out::Multi(match src {
                                SrcRef::Ungated => p,
                                SrcRef::Ctx(x) => ctx_src_of(x, p, &mut src_ref),
                                SrcRef::Local(x) => *local_src.entry(x).or_insert(p),
                            }),
                            PortOut::Reached => Out::Reached,
                        },
                    ));
                }
                result[bi] = Some((r, slot_of));
            }
            // pass new values on to the other children on those nets
            for &(p, o) in &new_outs {
                let mut changed = false;
                match o {
                    Out::Reached => {
                        if !rep.reach_top[p as usize] && !rep.clocks.contains_key(&p) && over_reach.insert(p) {
                            changed = true;
                        }
                    }
                    Out::Clock(..) | Out::Multi(_) if rep.clocks.contains_key(&p) => {}
                    _ => {
                        let c = match o {
                            Out::Clock(ri, phase, _, _, src) => Clk { root: ri, phase, src },
                            Out::Multi(src) => Clk { root: MULTI, phase: None, src },
                            Out::Reached => unreachable!(),
                        };
                        let d = matches!(o, Out::Clock(_, _, true, _, _));
                        let pr = if let Out::Clock(_, _, _, pr, _) = o { pr } else { None };
                        match over.get_mut(&p) {
                            None => {
                                over.insert(p, (c, d, pr));
                                changed = true;
                            }
                            Some(x) => {
                                // two drivers, two clocks: several roots
                                let merged = crate::analysis::merge_clk(x.0, c, p);
                                let mp = if x.2 == pr && merged.root == c.root { pr } else { None };
                                if merged != x.0 || (d && !x.1) || mp != x.2 {
                                    *x = (merged, x.1 || d, mp);
                                    changed = true;
                                }
                            }
                        }
                    }
                }
                let og = over_org.entry(p).or_default();
                if !og.contains(&bi) {
                    og.push(bi);
                    changed = true;
                }
                if changed {
                    for &bj in on_net.get(&p).into_iter().flatten() {
                        if bj != bi && !queued[bj] {
                            queued[bj] = true;
                            queue.push_back(bj);
                        }
                    }
                }
            }
            outs[bi] = new_outs;
        }
        // a child analyzed in a clock context: its clock outputs of a context
        // root as edges from the context ports of that root (so a later
        // analysis carries the phase the inputs have then, not the one they had
        // when the child was analyzed); summary edges from its other ports and
        // for children not analyzed
        use crate::circuit::Pol;
        let mut acc = EdgeAcc::default();
        let mut conv: Vec<FxHashSet<u32>> = vec![FxHashSet::default(); nb];
        use crate::analysis::BoxSrc;
        let mut box_src: Vec<(u32, BoxSrc)> = vec![];
        for bi in 0..nb {
            let Some(me) = sedges[bi].clone() else { continue };
            let inst = &f.instances[f.closed[bi]];
            let (Some((r, _)), Some((ctx, _, _, _))) = (&result[bi], &last_ctx[bi]) else {
                acc.add(ckt, inst, &me, |_| true);
                continue;
            };
            let r = *r;
            let ctx = ctx.clone();
            let cin: Vec<(u16, u16, Option<bool>)> = ctx
                .iter()
                .filter_map(|&(k, c)| if let PortCtx::Clock { slot, phase, .. } = c { Some((k, slot, phase)) } else { None })
                .collect();
            let outs_r: Vec<(u16, u16, Option<bool>, SrcRef)> = self.results[r]
                .outputs
                .iter()
                .filter_map(|(k, po)| match po {
                    PortOut::Clock { root: RootRef::Ctx(s), phase, src, .. } if !in_ctx(&ctx, *k) => Some((*k, *s, *phase, *src)),
                    _ => None,
                })
                .collect();
            let master = inst.master.clone();
            let ports = inst.ports.clone();
            // `src` of the outputs: the context port(s) of the class it
            // passes on, or fixed (named by its first output net here)
            let mut local_src: FxHashMap<u16, u32> = FxHashMap::default();
            for &(k, _, _, src) in &outs_r {
                let nk = ports[k as usize].1;
                match src {
                    SrcRef::Ungated => box_src.push((nk, BoxSrc::Fixed(crate::analysis::UNGATED))),
                    SrcRef::Local(x) => box_src.push((nk, BoxSrc::Fixed(*local_src.entry(x).or_insert(nk)))),
                    SrcRef::Ctx(x) => {
                        for &(j, c) in &ctx {
                            if matches!(c, PortCtx::Clock { src: Some(y), .. } if y == x) {
                                box_src.push((nk, BoxSrc::From(ports[j as usize].1)));
                            }
                        }
                    }
                }
            }
            // outputs with the same (input, polarity) list go as one group
            let mut by_key: FxHashMap<Vec<(u32, Pol)>, Vec<u32>> = FxHashMap::default();
            for (k, s, pk, _) in outs_r {
                let nk = ports[k as usize].1;
                let mut key: Vec<(u32, Pol)> = vec![];
                for &(j, sj, pj) in &cin {
                    if sj != s {
                        continue;
                    }
                    let Some(sp) = me.pol(j, k) else { continue };
                    let nj = ports[j as usize].1;
                    if nj == nk || sup[nj as usize] {
                        continue;
                    }
                    let pol = match (pj, pk) {
                        (Some(a), Some(b)) => {
                            if a == b {
                                Pol::Pos
                            } else {
                                Pol::Neg
                            }
                        }
                        (Some(_), None) => Pol::Unk,
                        (None, _) if sp != Pol::Unk => sp,
                        (None, _) => {
                            let co: Vec<u16> = if ctrl.is_empty() {
                                vec![]
                            } else {
                                ports.iter().enumerate().filter(|&(_, &(_, p))| !sup[p as usize] && ctrl[p as usize]).map(|(x, _)| x as u16).collect()
                            };
                            self.probe_pol(&master, co, j, k)?
                        }
                    };
                    key.push((nj, pol));
                }
                if !key.is_empty() {
                    key.sort_unstable_by_key(|x| (x.0, x.1 as u8));
                    key.dedup();
                    by_key.entry(key).or_default().push(nk);
                    conv[bi].insert(nk);
                }
            }
            let mut keyed: Vec<(Vec<(u32, Pol)>, Vec<u32>)> = by_key.into_iter().collect();
            keyed.sort_unstable_by(|a, b| a.1.cmp(&b.1));
            for (key, outs) in keyed {
                acc.add_keyed(&key, &outs);
            }
            let inst = &f.instances[f.closed[bi]];
            acc.add(ckt, inst, &me, |a| {
                ctx.binary_search_by_key(&a, |c| c.0).map_or(true, |x| matches!(ctx[x].1, PortCtx::Reached))
            });
        }
        // next seeds from each child's final outputs, in instance order
        let mut next = base.clone();
        (next.edges, next.groups) = acc.finish();
        // a net two children drive with two `src`: the net itself
        box_src.sort_unstable();
        box_src.dedup();
        next.box_src = box_src
            .chunk_by(|a, b| a.0 == b.0)
            .flat_map(|g| {
                let fixed: Vec<_> = g.iter().filter(|x| matches!(x.1, BoxSrc::Fixed(_))).collect();
                if fixed.len() > 1 {
                    vec![(g[0].0, BoxSrc::Fixed(g[0].0))]
                } else {
                    g.to_vec()
                }
            })
            .collect();
        // Follow `src_ref` to the net the `src` really comes from: the chain
        // ends at a net no child passed a clock on to (a port of this level, a
        // net driven here), whose `src` the analysis already has. A chain that
        // closes on itself (a ring of cells) stops at the net it returns to.
        let resolve_src = |p: u32, src: u32| -> u32 {
            let mut cur = p;
            let mut seen = 0usize;
            while let Some(&q) = src_ref.get(&cur) {
                cur = q;
                seen += 1;
                if cur == p || seen > src_ref.len() {
                    return src;
                }
            }
            if cur == p {
                return src;
            }
            match rep.clocks.get(&cur).copied().or_else(|| over.get(&cur).map(|x| x.0)) {
                Some(c) => c.src,
                None => src,
            }
        };
        let mut org: FxHashMap<u32, Vec<usize>> = FxHashMap::default();
        let mut reach_set: FxHashSet<u32> = next.reach.iter().copied().collect();
        let mut dyn_set: FxHashSet<u32> = next.dynamic.iter().copied().collect();
        let mut boxes = vec![];
        for bi in 0..nb {
            let i = f.closed[bi];
            for &(p, o) in &outs[bi] {
                org.entry(p).or_default().push(i);
                match o {
                    Out::Clock(ri, phase, dynamic, pre, src) => {
                        if dynamic && dyn_set.insert(p) {
                            next.dynamic.push(p);
                        }
                        if let Some(pr) = pre {
                            next.pre.push((p, pr));
                        }
                        // any root beyond the base slots (a child's root seeded last
                        // round, an oscillator or derived root of this level, a new
                        // child root): by name, since `next` starts from the base
                        let ri = if ri < base.roots.len() {
                            ri
                        } else if let Some(name) = names.get(ri) {
                            match next.roots.iter().position(|x| x == name) {
                                Some(x) => x,
                                None => {
                                    next.roots.push(name.clone());
                                    next.roots.len() - 1
                                }
                            }
                        } else {
                            // not a root of this level (a bug): kept as a clock
                            // of several (unknown) roots
                            BAD_ROOT_REFS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            MULTI
                        };
                        if !conv[bi].contains(&p) {
                            next.clocks.push((p, Clk { root: ri, phase, src: resolve_src(p, src) }));
                        }
                    }
                    Out::Multi(src) => next.clocks.push((p, Clk { root: MULTI, phase: None, src: resolve_src(p, src) })),
                    Out::Reached => {
                        if reach_set.insert(p) {
                            next.reach.push(p);
                        }
                    }
                }
            }
            if let Some((r, slot_of)) = result[bi].take() {
                boxes.push((i, r, slot_of));
            }
        }
        next.clocks.sort_by_key(|&(n, c)| (n, c.root, c.phase, c.src));
        next.clocks.dedup();
        next.reach.sort();
        next.dynamic.sort();
        // a net with two different precharge values from two drivers has none
        next.pre.sort();
        next.pre.dedup();
        let pre = std::mem::take(&mut next.pre);
        next.pre = pre.chunk_by(|a, b| a.0 == b.0).filter(|g| g.len() == 1).map(|g| g[0]).collect();
        Ok((next, boxes, org, names))
    }

    fn finish(
        &mut self,
        master: Option<&str>,
        ckt: &Circuit,
        rep: &Report,
        nslots: usize,
        boxes: Vec<(usize, usize, Vec<usize>)>,
        lvd: &LevelDerived,
        names: &[String],
        data_roots: &FxHashSet<String>,
    ) -> CellResult {
        let f = &ckt.flat;
        // one shared string per net of this level (a net is named by many
        // latches and child ports; results stay in memory for the whole run)
        let pool: std::cell::RefCell<FxHashMap<u32, Name>> = Default::default();
        let nm = |n: u32| -> Name { pool.borrow_mut().entry(n).or_insert_with(|| Name::from(f.name(n))).clone() };
        let nm_s = |n: u32| f.name(n).to_string();
        let pool_class: std::cell::RefCell<FxHashMap<String, Name>> = Default::default();
        // `names` is the analysis' roots followed by the roots children made
        // this round (see `children`), so a child's own root (a pulse it
        // derived, `X3/GLITCH0`) has an index past `rep.roots`. A root index in
        // neither (a bug) must not stop the run: it is named `?<index>` and
        // counted, and the clock it carries is kept (a candidate, not a miss).
        let rref = |r: usize| -> RootRef {
            if r < nslots {
                RootRef::Ctx(r as u16)
            } else {
                match names.get(r).or_else(|| rep.roots.get(r)) {
                    Some(n) => RootRef::Local(n.clone()),
                    None => {
                        BAD_ROOT_REFS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        RootRef::Local(format!("?{r}"))
                    }
                }
            }
        };
        // a root index as recorded on a latch: MULTI (several roots) is no root
        let rref_opt = |r: Option<usize>| r.filter(|&r| r != MULTI).map(rref);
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
        // closed children's reach groups by input net, expanded only for the
        // nets asked (latch storage nets and their readers)
        let mut box_in: FxHashMap<u32, Vec<(usize, u32)>> = FxHashMap::default();
        for &i in &f.closed {
            let inst = &f.instances[i];
            if let Some(s) = self.sums.get(&inst.master) {
                for (g, (ins, _)) in s.reach.groups.iter().enumerate() {
                    for &a in ins {
                        if let Some(pa) = inst.ports.get(a as usize) {
                            box_in.entry(pa.1).or_default().push((i, g as u32));
                        }
                    }
                }
            }
        }
        let box_reach = |n: u32| -> Vec<u32> {
            let mut v = vec![];
            for &(i, g) in box_in.get(&n).into_iter().flatten() {
                let inst = &f.instances[i];
                let Some(s) = self.sums.get(&inst.master) else { continue };
                for &b in &s.reach.groups[g as usize].1 {
                    if let Some(pb) = inst.ports.get(b as usize) {
                        if !f.is_supply[pb.1 as usize] && read(pb.1) {
                            v.push(pb.1);
                        }
                    }
                }
            }
            v
        };
        let recs = latches::latches(ckt, rep, self.include_unclocked);
        let mut ctrl_review: FxHashMap<u32, Vec<&String>> = FxHashMap::default();
        for (n, t) in &lvd.ctrl_review {
            ctrl_review.entry(*n).or_default().push(t);
        }
        let mut storage_ports: Vec<u16> = vec![];
        let mut ctrl_ports: Vec<u16> = vec![];
        let latches: Vec<HLatch> = recs
            .iter()
            .map(|r| {
                storage_ports.extend(r.storage.iter().filter_map(|n| port_of.get(n).copied()));
                let data_ctrl: Vec<u32> = if r.data.is_empty() {
                    r.ctrl.iter().map(|c| c.net).filter(|n| port_of.contains_key(n) && ckt.ccc_of[*n as usize].is_none()).collect()
                } else {
                    vec![]
                };
                ctrl_ports.extend(data_ctrl.iter().filter_map(|n| port_of.get(n).copied()));
                HLatch {
                    class: { let c: &str = &r.class; pool_class.borrow_mut().entry(c.to_string()).or_insert_with(|| Name::from(c)).clone() },
                    root: rref_opt(r.root),
                    transparent_when: r.transparent_when,
                    ctrl: r.ctrl.iter().map(|c| HCtrl { net: nm(c.net), root: rref_opt(c.root), inverted: c.inverted }).collect(),
                    data: r.data.iter().map(|&n| nm(n)).collect(),
                    storage: r.storage.iter().map(|&n| nm(n)).collect(),
                    out: {
                        // readers inside closed children: their output ports
                        let mut o = r.out.clone();
                        for s in &r.storage {
                            o.extend(box_reach(*s).into_iter().filter(|t| !r.storage.contains(t)));
                        }
                        o.sort();
                        o.dedup();
                        o.into_iter().map(nm).collect()
                    },
                    samples_clock: r.samples_clock,
                    divider: r.divider,
                    data_ctrl: data_ctrl.iter().map(|&n| nm(n)).collect(),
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
        let readers = |n: u32| -> Vec<Name> {
            let mut v: Vec<u32> = ckt.out_adj[n as usize].iter().map(|&e| ckt.edges[e].to).filter(|&t| t != n).collect();
            v.extend(box_reach(n));
            v.sort();
            v.dedup();
            v.into_iter().map(nm).collect()
        };
        // channel connections here: devices, and closed children's channel ports
        let mut chan_here = vec![0u32; f.net_names.len()];
        for d in &f.devices {
            match d.kind {
                DevKind::Mos => {
                    chan_here[d.pins[0] as usize] += 1;
                    chan_here[d.pins[2] as usize] += 1;
                }
                DevKind::Res => {
                    chan_here[d.pins[0] as usize] += 1;
                    chan_here[d.pins[1] as usize] += 1;
                }
                DevKind::Cap => {}
            }
        }
        // closed children that pass a signal on from a net (a reach pair from that
        // port: a TG cell's input, a gate input inside)
        let mut box_pass = vec![false; f.net_names.len()];
        for &i in &f.closed {
            let inst = &f.instances[i];
            if let Some(sm) = self.sums.get(&inst.master) {
                for (ins, _) in &sm.reach.groups {
                    for &a in ins {
                        if let Some(&(_, p)) = inst.ports.get(a as usize) {
                            box_pass[p as usize] = true;
                        }
                    }
                }
            }
        }
        let unread_net = |p: u32| !read(p) && chan_here[p as usize] == 0 && !box_pass[p as usize];
        let mut out_boxes: Vec<BoxUse> = vec![];
        for (i, r, slot_of) in boxes {
            let inst = &f.instances[i];
            let child = &self.results[r];
            let mut port_drv = vec![];
            for &k in &child.ctrl_ports {
                if let Some(&(_, p)) = inst.ports.get(k as usize) {
                    let ins: Vec<Name> = match ckt.ccc_of[p as usize] {
                        Some(c) => ckt.cccs[c]
                            .inputs
                            .iter()
                            .filter(|&&i| !f.is_supply[i as usize] && !rep.clocks.contains_key(&i))
                            .map(|&i| nm(i))
                            .collect(),
                        None => {
                            if let Some(&pk) = port_of.get(&p) {
                                ctrl_ports.push(pk);
                            }
                            vec![]
                        }
                    };
                    port_drv.push((k, ins));
                }
            }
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
                port_drv,
                unread: inst.ports.iter().enumerate().filter(|&(_, &(_, p))| !f.is_supply[p as usize] && unread_net(p)).map(|(k, _)| k as u16).collect(),
            });
        }
        storage_ports.sort();
        storage_ports.dedup();
        ctrl_ports.sort();
        ctrl_ports.dedup();
        // what this cell drives / sees on its ports
        let mut outputs = vec![];
        let mut local: Vec<u32> = vec![];
        for (k, &n) in f.top_ports.iter().enumerate() {
            if f.is_supply[n as usize] {
                continue;
            }
            let mut sref = |src: u32| {
                if src == crate::analysis::UNGATED {
                    SrcRef::Ungated
                } else if src as usize >= f.net_names.len() {
                    SrcRef::Ctx((crate::analysis::UNGATED - 1 - src) as u16)
                } else {
                    let x = local.iter().position(|&y| y == src).unwrap_or_else(|| {
                        local.push(src);
                        local.len() - 1
                    });
                    SrcRef::Local(x as u16)
                }
            };
            let po = match rep.clocks.get(&n) {
                Some(c) if c.root == MULTI => PortOut::Multi { src: sref(c.src) },
                Some(c) => PortOut::Clock {
                    root: rref(c.root),
                    phase: c.phase,
                    dynamic: rep.dynamic.contains(&n),
                    pre: rep.pre.get(&n).copied(),
                    src: sref(c.src),
                },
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
                                Field::Net(n) => HField::Net(nm_s(*n)),
                                Field::Text(parts) => HField::Text(
                                    parts
                                        .iter()
                                        .map(|p| match p {
                                            TextPart::Lit(t) => Err(t.clone()),
                                            TextPart::Net(n) => Ok(nm_s(*n)),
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
        let mut free_osc: Vec<Vec<String>> = rep.free_oscillators().iter().map(|l| l.iter().map(|&n| nm(n).to_string()).collect()).collect();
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
                // an odd loop through closed children that no clock reaches is
                // an oscillator (R4), reached from a clock through logic or not
                let hot = g.iter().any(|&n| rep.clocks.contains_key(&n));
                let local = g.iter().any(|&n| rep.loop_of[n as usize].is_some());
                if !hot && !local {
                    free_osc.push(g.iter().map(|&n| nm(n).to_string()).collect());
                }
            }
        }
        let any_derived = !derived.is_empty() || out_boxes.iter().any(|b| self.results[b.result].any_derived);
        let report = self.want_report.then(|| {
            let closed: Vec<String> = f.closed.iter().map(|&i| format!("{}({})", f.instances[i].path, f.instances[i].master)).collect();
            format!("closed children: {}\n{}", closed.join(" "), rep.render(ckt))
        });
        let rails: Vec<(Name, crate::rails::Need, Name, Name)> =
            crate::rails::rail_needs(ckt, rep, &recs).into_iter().map(|r| (nm(r.rail), r.need, nm(r.at), nm(r.by))).collect();
        let any_rail = !rails.is_empty() || out_boxes.iter().any(|b| self.results[b.result].any_rail);
        let ends: Vec<(Name, Option<RootRef>, u32, crate::analysis::EndInfo)> = crate::analysis::clock_ends(ckt, rep)
            .into_iter()
            .map(|e| (nm(e.net), rref_opt(Some(e.root)), e.depth, crate::analysis::EndInfo::of(ckt, &e)))
            .collect();
        let any_note = any_latch
            || any_derived
            || any_rail
            || !ends.is_empty()
            || !free_osc.is_empty()
            || !boundary.is_empty()
            || report.is_some()
            || out_boxes.iter().any(|b| self.results[b.result].any_note);
        // the instance tree is walked only to print those notes, so a child
        // with none in its subtree is not kept
        out_boxes.retain(|b| self.results[b.result].any_note);
        out_boxes.shrink_to_fit();
        let mut outputs = outputs;
        outputs.shrink_to_fit();
        CellResult {
            any_note,
            ends,
            rails,
            any_rail,
            master: master.unwrap_or("").to_string(),
            port_names: f.top_ports.iter().map(|&n| nm(n)).collect(),
            latches,
            boxes: out_boxes,
            outputs,
            storage_ports,
            ctrl_ports,
            boundary,
            report,
            any_latch,
            derived,
            any_derived,
            free_osc,
            data_roots: data_roots
                .iter()
                .filter(|r| !r.starts_with('@'))
                .cloned()
                .chain(lvd.roots.iter().filter(|d| d.from_data).map(|d| d.derived.name.clone()))
                .collect(),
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
        let mut comp = vec![u32::MAX; adj.len()];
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
            let on = s.reach.groups.iter().any(|g| rel_loop_comps(inst, g, &comp, sup).iter().any(|&c| hot[c as usize]));
            if on {
                v.push((i, "boundary_loop"));
            }
        }
        v
    }

    /// `--profile`: JSON lines of sizes and cost with no names (masters are
    /// numbered in definition order), so that a run's shape can be sent back
    /// and mirrored by a synthetic netlist. One `master` line per subckt
    /// (ports, own devices, child masters with instance counts, subtree size,
    /// summary sizes, contexts analyzed), one `level` line per analyzed level
    /// (as [`LevelRec`]), and a `run` line.
    pub fn write_profile(&self, w: &mut dyn Write) -> std::io::Result<()> {
        let lib = self.lib;
        let id: FxHashMap<&str, usize> = lib.names().iter().enumerate().map(|(i, n)| (n.as_str(), i)).collect();
        let mut ctxs: FxHashMap<&str, (usize, f64)> = FxHashMap::default();
        for l in &self.stats.levels {
            let e = ctxs.entry(l.master.as_str()).or_default();
            e.0 += 1;
            e.1 += l.own;
        }
        for (i, n) in lib.names().iter().enumerate() {
            let mut kids: FxHashMap<usize, usize> = FxHashMap::default();
            for c in lib.children(n) {
                if let Some(&k) = id.get(c) {
                    *kids.entry(k).or_default() += 1;
                }
            }
            let mut kids: Vec<_> = kids.into_iter().collect();
            kids.sort_unstable();
            let kids: Vec<String> = kids.iter().map(|(k, c)| format!("[{k},{c}]")).collect();
            let (reach, comb, paths, ctrl, osc) =
                self.sums.get(n).map_or((0, 0, 0, 0, false), |s| (s.reach.pairs_len(), s.comb_reach.pairs_len(), s.paths.len(), s.ctrl_in.len(), s.osc));
            let (nctx, own) = ctxs.get(n.as_str()).copied().unwrap_or_default();
            writeln!(
                w,
                "{{\"k\":\"master\",\"id\":{i},\"ports\":{},\"devices\":{},\"subtree\":{},\"kids\":[{}],\"reach\":{reach},\"comb_reach\":{comb},\"paths\":{paths},\"ctrl_in\":{ctrl},\"osc\":{osc},\"contexts\":{nctx},\"own_s\":{own:.3}}}",
                lib.ports_of(n),
                lib.own_devices(n),
                self.sizes.get(n).copied().unwrap_or(0),
                kids.join(",")
            )?;
        }
        for l in &self.stats.levels {
            let m = id.get(l.master.as_str()).map_or(-1, |&i| i as i64);
            let ph: Vec<String> = l.phase.iter().map(|x| format!("{x:.3}")).collect();
            writeln!(
                w,
                "{{\"k\":\"level\",\"id\":{m},\"depth\":{},\"ctx_clk\":{},\"ctx_reach\":{},\"flattens\":{},\"rounds\":{},\"unconverged\":{},\"devices\":{},\"nets\":{},\"closed\":{},\"opened\":{},\"edges\":{},\"groups\":{},\"latches\":{},\"own_s\":{:.3},\"phase_s\":[{}],\"rss_mb\":{},\"peak_mb\":{}}}",
                l.depth, l.ctx_clk, l.ctx_reach, l.flattens, l.rounds, l.unconverged, l.devices, l.nets, l.closed, l.opened, l.edges, l.groups, l.latches, l.own, ph.join(","), l.rss, l.peak
            )?;
        }
        let st = &self.stats;
        let ph: Vec<String> = st.phase.iter().map(|x| format!("{x:.3}")).collect();
        let (rss, peak) = crate::cone::rss_mb();
        writeln!(
            w,
            "{{\"k\":\"run\",\"masters\":{},\"levels\":{},\"max_devices\":{},\"max_nets\":{},\"opened\":{},\"unconverged\":{},\"probed\":{},\"phase_s\":[{}],\"rss_mb\":{rss},\"peak_mb\":{peak}}}",
            lib.names().len(), st.cells, st.max_devices, st.max_nets, st.opened, st.unconverged, st.probed, ph.join(",")
        )
    }

    /// Write `--latches` JSON lines for the whole instance tree. Returns the count.
    pub fn write_latches(&self, w: &mut dyn Write) -> std::io::Result<usize> {
        let mut used = FxHashSet::default();
        self.write_latches_ext(w, &FxHashMap::default(), &mut used, false)
    }

    /// [`Hier::write_latches`], adding `root_review[root]` to the review of every
    /// latch whose root or a ctrl root is `root` (full names), and collecting in
    /// `used` the full names of the roots the written latches refer to. `pulse`:
    /// pulsefind's record form (`type` and `id` first, `input` for `data`, ctrl
    /// `phase` "+" / "-" for `inverted` 0 / 1).
    pub fn write_latches_ext(
        &self,
        w: &mut dyn Write,
        root_review: &FxHashMap<String, Vec<String>>,
        used: &mut FxHashSet<String>,
        pulse: bool,
    ) -> std::io::Result<usize> {
        let mut n = 0;
        let mut sink = Sink::Latches { w, count: &mut n, root_review, used, pulse };
        self.emit(&mut sink)?;
        Ok(n)
    }

    /// Every root a [`LevelHook`] derived, per instance: (full root name, JSON
    /// record line, review tags). Net names are flat, as in the latch records.
    pub fn derived_roots(&self) -> Vec<(String, String, Vec<String>)> {
        let mut out = vec![];
        let _ = self.for_each_derived_root(true, &mut |n, l, r| {
            out.push((n.to_string(), l.to_string(), r.to_vec()));
            Ok(())
        });
        out
    }

    /// [`Hier::derived_roots`] one at a time, without keeping them: `f(full
    /// name, JSON record line (empty unless `lines`), review tags)`, in the
    /// same order.
    pub fn for_each_derived_root(&self, lines: bool, f: &mut dyn FnMut(&str, &str, &[String]) -> std::io::Result<()>) -> std::io::Result<()> {
        let mut sink = Sink::Roots { out: f, lines };
        self.emit(&mut sink)
    }

    /// Supplies of unknown level that a clock / pulse / latch result depends
    /// on, over the instance tree (full net names, as in a flat run).
    pub fn rail_asks(&self) -> crate::rails::Asks {
        let mut out = crate::rails::Asks::default();
        let mut sink = Sink::Rails { out: &mut out };
        let _ = self.emit(&mut sink);
        out
    }

    /// Child port name -> port index, for every result the walk of `sink`
    /// enters (see [`Hier::emit`]).
    fn port_index(&self, flag: fn(&CellResult) -> bool) -> Vec<Option<FxHashMap<&str, u16>>> {
        let mut idx: Vec<Option<FxHashMap<&str, u16>>> = (0..self.results.len()).map(|_| None).collect();
        let mut st = vec![self.top];
        while let Some(rid) = st.pop() {
            for b in &self.results[rid].boxes {
                let child = &self.results[b.result];
                if !flag(child) || idx[b.result].is_some() {
                    continue;
                }
                idx[b.result] = Some(child.port_names.iter().enumerate().map(|(k, n)| (&**n, k as u16)).collect());
                st.push(b.result);
            }
        }
        idx
    }

    /// Walks the instance tree from the top for `sink`. Names are resolved
    /// through the instance chain when needed ([`Scope`]) instead of building
    /// a name map per instance: a big netlist has millions of instances and
    /// latch records.
    fn emit(&self, sink: &mut Sink) -> std::io::Result<()> {
        let flag: fn(&CellResult) -> bool = match sink {
            Sink::Latches { .. } => |r| r.any_latch,
            Sink::Roots { .. } => |r| r.any_derived,
            Sink::Rails { .. } => |r| r.any_rail,
        };
        let idx = self.port_index(flag);
        let top = Scope { prefix: "", roots: &self.top_roots, up: None, lib: self.lib };
        let mut buf = EmitBuf::default();
        self.emit_in(self.top, &top, &idx, flag, sink, &mut buf)
    }

    fn emit_in<'s>(
        &'s self,
        rid: usize,
        sc: &Scope<'s>,
        idx: &'s [Option<FxHashMap<&'s str, u16>>],
        flag: fn(&CellResult) -> bool,
        sink: &mut Sink,
        buf: &mut EmitBuf,
    ) -> std::io::Result<()> {
        let r = &self.results[rid];
        let list = |v: &[String]| format!("[{}]", v.iter().map(|x| js(x)).collect::<Vec<_>>().join(","));
        if let Sink::Roots { out, lines } = sink {
            for d in &r.derived {
                let full = format!("{}{}", sc.prefix, d.name);
                let mut line = String::new();
                if *lines {
                    line = format!("{{\"type\":\"root\",\"name\":{}", js(&full));
                    for (k, v) in &d.fields {
                        let v = match v {
                            HField::Net(net) => js(&sc.map(net).string()),
                            HField::Text(parts) => js(&parts
                                .iter()
                                .map(|p| match p {
                                    Ok(net) => sc.map(net).string(),
                                    Err(t) => t.clone(),
                                })
                                .collect::<String>()),
                            HField::Raw(raw) => raw.clone(),
                        };
                        line.push_str(&format!(",{}:{v}", js(k)));
                    }
                    line.push_str(&format!(",\"review\":{}}}", list(&d.review)));
                }
                out(&full, &line, &d.review)?;
            }
        }
        if let Sink::Rails { out } = sink {
            for (rail, need, at, by) in &r.rails {
                out.add(sc.map(rail).string(), *need, sc.map(at).string(), sc.map(by).string());
            }
        }
        if let Sink::Latches { w, count, root_review, used, pulse } = sink {
            for l in &r.latches {
                buf.write_latch(sc, l, root_review, used, *pulse, **count)?;
                w.write_all(&buf.line)?;
                **count += 1;
            }
        }
        for b in &r.boxes {
            if !flag(&self.results[b.result]) {
                continue;
            }
            let cprefix = format!("{}{}/", sc.prefix, b.path);
            let Some(ix) = idx[b.result].as_ref() else { continue };
            let child = Scope { prefix: &cprefix, roots: &[], up: Some((b, ix, sc)), lib: self.lib };
            self.emit_in(b.result, &child, idx, flag, sink, buf)?;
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

    /// Where clocks stop without reaching a latch, over the instance tree, once
    /// per analyzed (master, context) at the first instance found: (root name,
    /// one-line description with full names). See [`crate::analysis::clock_ends`].
    /// (root, line, gate device: the first device of the gates that stop it,
    /// when that is the reason).
    pub fn clock_ends_all(&self) -> Vec<(String, String, Option<String>)> {
        let mut out = vec![];
        let mut seen: FxHashSet<usize> = FxHashSet::default();
        let mut st = vec![(self.top, String::new(), self.top_roots.clone())];
        while let Some((rid, prefix, roots)) = st.pop() {
            if !seen.insert(rid) {
                continue;
            }
            let r = &self.results[rid];
            let root = |x: &RootRef| -> String {
                match x {
                    RootRef::Ctx(s) => roots.get(*s as usize).cloned().unwrap_or_default(),
                    RootRef::Local(name) => format!("{prefix}{name}"),
                }
            };
            for (net, rr, depth, info) in &r.ends {
                let rn = rr.as_ref().map(root).unwrap_or_else(|| "(several roots)".to_string());
                let full = if self.lib.is_global(net) { net.to_string() } else { format!("{prefix}{net}") };
                let at = if r.master.is_empty() { String::new() } else { format!(" [in {}]", r.master) };
                let info = info.prefixed(&prefix);
                out.push((rn, format!("{}{at}", info.line(&full, *depth)), info.gate().map(str::to_string)));
            }
            for b in r.boxes.iter().rev() {
                let croots: Vec<String> = b.roots.iter().map(root).collect();
                st.push((b.result, format!("{prefix}{}/", b.path), croots));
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

/// Edges of several children on the same pair of nets: one, with the
/// polarity they agree on (unknown if not).
/// `ctx` is in port order (built by one pass over the ports)
fn in_ctx(ctx: &Ctx, k: u16) -> bool {
    ctx.binary_search_by_key(&k, |c| c.0).is_ok()
}

fn merge_edges(mut e: Vec<(u32, u32, crate::circuit::Pol)>) -> Vec<(u32, u32, crate::circuit::Pol)> {
    use crate::circuit::Pol;
    e.sort_unstable_by_key(|x| (x.0, x.1));
    let mut out: Vec<(u32, u32, Pol)> = Vec::with_capacity(e.len());
    for x in e {
        match out.last_mut() {
            Some(l) if l.0 == x.0 && l.1 == x.1 => {
                if l.2 != x.2 {
                    l.2 = Pol::Unk;
                }
            }
            _ => out.push(x),
        }
    }
    out
}

/// See `Hier::master_edges`.
pub(crate) struct MasterEdges {
    /// (from port, to port, polarity), sorted
    signed: Vec<(u16, u16, crate::circuit::Pol)>,
    /// (input ports, output ports), unknown polarity: every input to every output
    groups: Vec<(Vec<u16>, Vec<u16>)>,
    group_of_out: FxHashMap<u16, u32>,
}

impl MasterEdges {
    /// The polarity from port `a` to port `b`, if they are joined.
    fn pol(&self, a: u16, b: u16) -> Option<crate::circuit::Pol> {
        if let Ok(i) = self.signed.binary_search_by_key(&(a, b), |e| (e.0, e.1)) {
            return Some(self.signed[i].2);
        }
        let g = self.group_of_out.get(&b)?;
        self.groups[*g as usize].0.binary_search(&a).ok().map(|_| crate::circuit::Pol::Unk)
    }

    fn out_ports(&self) -> impl Iterator<Item = u16> + '_ {
        self.signed.iter().map(|e| e.1).chain(self.groups.iter().flat_map(|g| g.1.iter().copied()))
    }
}

fn f_inst(ckt: &Circuit, bi: usize) -> &crate::cdl::Instance {
    &ckt.flat.instances[ckt.flat.closed[bi]]
}

/// Edges of a level on nets: single ones, and groups (every input to every
/// output, one polarity).
#[derive(Default)]
struct EdgeAcc {
    edges: Vec<(u32, u32, crate::circuit::Pol)>,
    groups: Vec<crate::analysis::EdgeGroup>,
}

impl EdgeAcc {
    /// A child's summary edges from the ports `keep_in` selects.
    fn add(&mut self, ckt: &Circuit, inst: &crate::cdl::Instance, me: &MasterEdges, keep_in: impl Fn(u16) -> bool) {
        use crate::circuit::Pol;
        let sup = &ckt.flat.is_supply;
        let net = |k: u16| inst.ports.get(k as usize).map(|p| p.1).filter(|&n| !sup[n as usize]);
        for &(a, b, p) in &me.signed {
            if !keep_in(a) {
                continue;
            }
            if let (Some(na), Some(nb)) = (net(a), net(b)) {
                if na != nb {
                    self.edges.push((na, nb, p));
                }
            }
        }
        for (ins, outs) in &me.groups {
            let mut i: Vec<u32> = ins.iter().filter(|&&a| keep_in(a)).filter_map(|&a| net(a)).collect();
            i.sort_unstable();
            i.dedup();
            if i.is_empty() {
                continue;
            }
            let mut o: Vec<u32> = vec![];
            for n in outs.iter().filter_map(|&b| net(b)) {
                if i.binary_search(&n).is_ok() {
                    // an output on one of its own inputs' nets: no edge onto itself
                    self.edges.extend(i.iter().filter(|&&x| x != n).map(|&x| (x, n, Pol::Unk)));
                } else {
                    o.push(n);
                }
            }
            if !o.is_empty() {
                self.groups.push(crate::analysis::EdgeGroup { ins: i, outs: o, pol: Pol::Unk });
            }
        }
    }

    /// Outputs `outs` that each have the inputs and polarities of `key`.
    fn add_keyed(&mut self, key: &[(u32, crate::circuit::Pol)], outs: &[u32]) {
        if key.len() * outs.len() <= 16 {
            for &o in outs {
                self.edges.extend(key.iter().map(|&(i, p)| (i, o, p)));
            }
            return;
        }
        let mut pols: Vec<crate::circuit::Pol> = key.iter().map(|x| x.1).collect();
        pols.sort_unstable_by_key(|p| *p as u8);
        pols.dedup();
        for p in pols {
            let ins: Vec<u32> = key.iter().filter(|x| x.1 == p).map(|x| x.0).collect();
            self.groups.push(crate::analysis::EdgeGroup { ins, outs: outs.to_vec(), pol: p });
        }
    }

    fn finish(self) -> (Vec<(u32, u32, crate::circuit::Pol)>, Vec<crate::analysis::EdgeGroup>) {
        (merge_edges(self.edges), self.groups)
    }
}

/// `--timing`: what still changes in a level that has not settled after
/// `round` rounds (paste-able for a report).
fn round_diag(name: &str, round: usize, ckt: &Circuit, old: &Seeds, new: &Seeds) {
    let nm = |n: u32| ckt.flat.net_names[n as usize].to_string();
    let fmt = |s: &Seeds, c: &Clk| {
        let r = if c.root == MULTI { "MULTI".to_string() } else { s.roots.get(c.root).cloned().unwrap_or_default() };
        format!("{r}{}", match c.phase { Some(true) => "+", Some(false) => "-", None => "?" })
    };
    let oc: FxHashMap<u32, Vec<String>> = old.clocks.iter().fold(FxHashMap::default(), |mut m, (n, c)| {
        m.entry(*n).or_insert_with(Vec::new).push(fmt(old, c));
        m
    });
    let nc: FxHashMap<u32, Vec<String>> = new.clocks.iter().fold(FxHashMap::default(), |mut m, (n, c)| {
        m.entry(*n).or_insert_with(Vec::new).push(fmt(new, c));
        m
    });
    let mut ch: Vec<String> = vec![];
    let mut nets: Vec<u32> = oc.keys().chain(nc.keys()).copied().collect();
    nets.sort_unstable();
    nets.dedup();
    let mut n_ch = 0;
    for n in nets {
        let (a, b) = (oc.get(&n), nc.get(&n));
        if a != b {
            n_ch += 1;
            if ch.len() < 8 {
                ch.push(format!("{} {:?}->{:?}", nm(n), a.cloned().unwrap_or_default(), b.cloned().unwrap_or_default()));
            }
        }
    }
    let ed: Vec<String> = new
        .edges
        .iter()
        .filter(|e| !old.edges.contains(e))
        .take(6)
        .map(|e| format!("{}->{} {:?}", nm(e.0), nm(e.1), e.2))
        .collect();
    let n_ed = new.edges.iter().filter(|e| !old.edges.contains(e)).count()
        + old.edges.iter().filter(|e| !new.edges.contains(e)).count()
        + new.groups.iter().filter(|g| !old.groups.contains(g)).count()
        + old.groups.iter().filter(|g| !new.groups.contains(g)).count();
    let rd: usize = new.reach.iter().filter(|n| !old.reach.contains(n)).count() + old.reach.iter().filter(|n| !new.reach.contains(n)).count();
    let dd: usize = new.dynamic.iter().filter(|n| !old.dynamic.contains(n)).count() + old.dynamic.iter().filter(|n| !new.dynamic.contains(n)).count();
    // which fields of the seeds differ at all (a net whose clock differs only
    // in its `src` shows up here, not in the counts above)
    let mut fields: Vec<&str> = vec![];
    for (f, same) in [
        ("roots", old.roots == new.roots),
        ("clocks", old.clocks == new.clocks),
        ("reach", old.reach == new.reach),
        ("dynamic", old.dynamic == new.dynamic),
        ("pre", old.pre == new.pre),
        ("edges", old.edges == new.edges),
        ("groups", old.groups == new.groups),
        ("box_src", old.box_src == new.box_src),
        ("pinned", old.pinned == new.pinned),
    ] {
        if !same {
            fields.push(f);
        }
    }
    // which fields of the seeds differ at all (a net whose clock differs only
    // in its `src` shows up here, not in the counts above)
    let mut fields: Vec<&str> = vec![];
    for (f, same) in [
        ("roots", old.roots == new.roots),
        ("clocks", old.clocks == new.clocks),
        ("reach", old.reach == new.reach),
        ("dynamic", old.dynamic == new.dynamic),
        ("pre", old.pre == new.pre),
        ("edges", old.edges == new.edges),
        ("groups", old.groups == new.groups),
        ("box_src", old.box_src == new.box_src),
        ("pinned", old.pinned == new.pinned),
    ] {
        if !same {
            fields.push(f);
        }
    }
    eprintln!(
        "[hier] {name} round {round} not settled: {n_ch} clock nets, {n_ed} child edges, {rd} reached, {dd} dynamic changed; fields [{}]; e.g. {} | edges {}",
        fields.join(" "),
        ch.join(", "),
        ed.join(", ")
    );
}
