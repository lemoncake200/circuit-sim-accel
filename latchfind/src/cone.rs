//! Clock-cone flattening (`--cone`): only the part of the hierarchy the clock
//! tree touches is flattened.
//!
//! Start with the top cell expanded and every instance closed (ports connected,
//! contents absent). Then repeat: build + analyze what is open, and open every
//! closed instance that has a port on
//! - a clock-like net, or
//! - a net of a CCC that has a clock-like input, when that port reaches a
//!   device channel inside the instance (the CCC continues into it: a TG or
//!   clocked stack split across the boundary), or when the instance reads such
//!   a net and drives an input of a clocked CCC (a loop through the instance), or
//! - a storage net of a clocked latch (its readers give the latch `out` nets).
//!
//! Also opened, when a TOP clock reaches them (through closed cells by their
//! summaries): instances whose master contains an odd loop (oscillator,
//! self-reset one-shot; see `summary.rs`), and small closed cells on an odd loop
//! of the visible circuit (a ring split across cells). Even loops (SR latches,
//! level shifters) make no clock and stay closed; so do oscillators no clock
//! reaches (latchfind makes those no root either, the clock tree is traced from
//! the given clocks).
//!
//! Instances matching `open = ...` config rules are always expanded (PLL/DLL:
//! their output clock is generated behind storage, which propagation does not
//! cross). Stops when nothing new opens.
//!
//! Incremental: [`ConeState`] (kept beside the `--cache` file) holds the master
//! summaries by subtree hash, so only changed masters and their parents are
//! summarized again; the CCC cache skips truth tables of unchanged shapes. The
//! cone itself is rebuilt every run: clock propagation crosses cells, so one
//! edited cell can change clocks anywhere downstream. (Starting from the previous
//! run's cone was tried: the early rounds are small, so it saved nothing, and an
//! edit that opens one more instance cost a second full-size round.) Logic that no clock reaches (data paths
//! between latches, arrays, unclocked blocks) is parsed but never flattened.

use crate::analysis::{analyze, Report};
use crate::cache::CccCache;
use crate::cdl::{Library, Open};
use crate::circuit::Circuit;
use crate::config::Config;
use crate::fx::{FxHashMap, FxHashSet};
use crate::summary::{self, CellSummary, Signed};

/// Print one line per cone round on stderr (`--timing`), so a run that runs out
/// of memory still shows how far the cone grew.
pub static PROGRESS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// `--timing` progress lines requested.
pub fn progress() -> bool {
    PROGRESS.load(std::sync::atomic::Ordering::Relaxed)
}

/// `(current, peak)` resident set size in MB from /proc/self/status (Linux);
/// zeros elsewhere.
pub fn rss_mb() -> (u64, u64) {
    let s = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    let kb = |key: &str| {
        s.lines()
            .find(|l| l.starts_with(key))
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(0)
            / 1024
    };
    (kb("VmRSS:"), kb("VmHWM:"))
}

/// An opened instance whose whole subtree has at most this many devices is
/// expanded completely at once (a latch cell and its inverters), saving rounds.
pub const SMALL_SUBTREE: u64 = 256;

#[derive(Debug, Default, Clone)]
pub struct ConeStats {
    pub iterations: usize,
    /// Instances expanded at the end.
    pub opened: usize,
    /// Instances still closed at the end.
    pub closed: usize,
    /// Master summaries rebuilt (not reused from the state of an earlier run).
    pub summaries_built: usize,
}

/// Kept between runs (see module doc).
#[derive(Debug, Default, Clone)]
pub struct ConeState {
    pub summaries: FxHashMap<u64, CellSummary>,
}

pub fn run(
    lib: &Library,
    top: Option<&str>,
    cfg: &Config,
    clocks: &[String],
    cache: &mut CccCache,
) -> Result<(Circuit, Report, ConeStats), String> {
    run_with(lib, top, cfg, clocks, cache, &mut ConeState::default())
}

const STATE_MAGIC: &[u8; 4] = b"LFS1";
/// Bump when the summary rules change (old files are then ignored).
const STATE_VERSION: u32 = 12; // 10: unknown_gates, 11: chan_groups, drv_ports, 12: inv_ports

impl ConeState {
    pub fn save(&self, path: &str) -> std::io::Result<()> {
        use std::io::Write;
        let mut w = std::io::BufWriter::new(std::fs::File::create(path)?);
        w.write_all(STATE_MAGIC)?;
        w.write_all(&STATE_VERSION.to_le_bytes())?;
        w.write_all(&(self.summaries.len() as u64).to_le_bytes())?;
        for (h, s) in &self.summaries {
            w.write_all(&h.to_le_bytes())?;
            w.write_all(&[s.osc as u8])?;
            w.write_all(&(s.paths.len() as u32).to_le_bytes())?;
            for &(a, b, m) in &s.paths {
                w.write_all(&a.to_le_bytes())?;
                w.write_all(&b.to_le_bytes())?;
                w.write_all(&[m])?;
            }
            for rel in [&s.reach, &s.comb_reach] {
                w.write_all(&(rel.groups.len() as u32).to_le_bytes())?;
                for (ins, outs) in &rel.groups {
                    for v in [ins, outs] {
                        w.write_all(&(v.len() as u32).to_le_bytes())?;
                        for &a in v {
                            w.write_all(&a.to_le_bytes())?;
                        }
                    }
                }
            }
            w.write_all(&(s.rails.len() as u32).to_le_bytes())?;
            for &(a, high) in &s.rails {
                w.write_all(&a.to_le_bytes())?;
                w.write_all(&[high as u8])?;
            }
            for v in [&s.static_out, &s.pass_in, &s.ctrl_in] {
                w.write_all(&(v.len() as u32).to_le_bytes())?;
                for &a in v {
                    w.write_all(&a.to_le_bytes())?;
                }
            }
            w.write_all(&(s.unknown_gates.len() as u32).to_le_bytes())?;
            for n in &s.unknown_gates {
                w.write_all(&(n.len() as u32).to_le_bytes())?;
                w.write_all(n.as_bytes())?;
            }
            w.write_all(&(s.chan_groups.len() as u32).to_le_bytes())?;
            for g in &s.chan_groups {
                for v in [&g.nodes, &g.gates] {
                    w.write_all(&(v.len() as u32).to_le_bytes())?;
                    for &a in v {
                        w.write_all(&a.to_le_bytes())?;
                    }
                }
                w.write_all(&g.internal.to_le_bytes())?;
            }
            w.write_all(&(s.drv_ports.len() as u32).to_le_bytes())?;
            for &a in &s.drv_ports {
                w.write_all(&a.to_le_bytes())?;
            }
            w.write_all(&(s.inv_ports.len() as u32).to_le_bytes())?;
            for &(a, b) in &s.inv_ports {
                w.write_all(&a.to_le_bytes())?;
                w.write_all(&b.to_le_bytes())?;
            }
        }
        w.flush()
    }

    /// Missing, stale or damaged file = empty state (everything is rebuilt).
    pub fn load(path: &str) -> std::io::Result<ConeState> {
        let buf = match std::fs::read(path) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(ConeState::default()),
            Err(e) => return Err(e),
        };
        let mut r = crate::cache::Reader { b: &buf, p: 0 };
        let parse = |r: &mut crate::cache::Reader| -> Result<ConeState, ()> {
            if r.take(4)? != &STATE_MAGIC[..] || r.u32()? != STATE_VERSION {
                return Err(());
            }
            let mut st = ConeState::default();
            for _ in 0..r.u64()? {
                let h = r.u64()?;
                let osc = r.take(1)?[0] != 0;
                let n = r.u32()?;
                let mut paths = Vec::with_capacity(n as usize);
                for _ in 0..n {
                    paths.push((r.u16()?, r.u16()?, r.take(1)?[0]));
                }
                let mut rels = [crate::summary::PortRel::default(), crate::summary::PortRel::default()];
                for rel in &mut rels {
                    for _ in 0..r.u32()? {
                        let mut g = [vec![], vec![]];
                        for v in &mut g {
                            for _ in 0..r.u32()? {
                                v.push(r.u16()?);
                            }
                        }
                        let [ins, outs] = g;
                        rel.groups.push((ins, outs));
                    }
                }
                let [reach, comb_reach] = rels;
                let n = r.u32()?;
                let mut rails = Vec::with_capacity(n as usize);
                for _ in 0..n {
                    rails.push((r.u16()?, r.take(1)?[0] != 0));
                }
                let mut lists = [vec![], vec![], vec![]];
                for l in &mut lists {
                    let n = r.u32()?;
                    for _ in 0..n {
                        l.push(r.u16()?);
                    }
                }
                let [static_out, pass_in, ctrl_in] = lists;
                let mut unknown_gates = vec![];
                for _ in 0..r.u32()? {
                    let len = r.u32()? as usize;
                    unknown_gates.push(String::from_utf8(r.take(len)?.to_vec()).map_err(|_| ())?);
                }
                let mut chan_groups = vec![];
                for _ in 0..r.u32()? {
                    let mut g = [vec![], vec![]];
                    for v in &mut g {
                        for _ in 0..r.u32()? {
                            v.push(r.u16()?);
                        }
                    }
                    let [nodes, gates] = g;
                    chan_groups.push(crate::summary::ChanGroup { nodes, gates, internal: r.u16()? });
                }
                let mut drv_ports = vec![];
                for _ in 0..r.u32()? {
                    drv_ports.push(r.u16()?);
                }
                let mut inv_ports = vec![];
                for _ in 0..r.u32()? {
                    inv_ports.push((r.u16()?, r.u16()?));
                }
                st.summaries.insert(
                    h,
                    CellSummary { osc, paths, reach, rails, static_out, pass_in, ctrl_in, comb_reach, unknown_gates, chan_groups, drv_ports, inv_ports },
                );
            }
            Ok(st)
        };
        Ok(parse(&mut r).unwrap_or_default())
    }
}

/// [`run`], starting from and updating `state`.
pub fn run_with(
    lib: &Library,
    top: Option<&str>,
    cfg: &Config,
    clocks: &[String],
    cache: &mut CccCache,
    state: &mut ConeState,
) -> Result<(Circuit, Report, ConeStats), String> {
    let chan_ports = lib.channel_ports();
    let sizes = lib.subtree_sizes();
    let masks = lib.rail_masks(cfg, top);
    let mut hashes = summary::subtree_hashes(lib, summary::fnv(0, format!("{cfg:?}").as_bytes()));
    summary::mix_rail_masks(lib, &mut hashes, &masks);
    let (sums, built) = summary::summarize(lib, cfg, cache, &hashes, &state.summaries, &masks);
    let mut open: FxHashSet<String> = FxHashSet::default();

    // names of clock-like / storage nets seen so far: a child on such a net is
    // opened during flattening, so a clock descends a hierarchy in one pass
    let mut hot_names: FxHashSet<String> = FxHashSet::default();
    let mut stats = ConeStats { summaries_built: built, ..Default::default() };
    loop {
        stats.iterations += 1;
        let flat = lib.flatten_with(top, cfg, &|path, master, ports| {
            if !(open.contains(path) || ports.iter().any(|p| hot_names.contains(*p))) {
                Open::No
            } else if sizes.get(master).is_some_and(|&n| n <= SMALL_SUBTREE) {
                Open::All
            } else {
                Open::Yes
            }
        })?;
        if PROGRESS.load(std::sync::atomic::Ordering::Relaxed) {
            eprintln!(
                "[cone] round {}: {} instances expanded, {} left closed, {} devices, {} nets, RSS {} MB",
                stats.iterations,
                flat.instances.len() - flat.closed.len(),
                flat.closed.len(),
                flat.devices.len(),
                flat.net_names.len(),
                rss_mb().0
            );
        }
        // closed children's supply use counts too (R2 over the whole netlist)
        let master = lib.top_choice(top)?;
        let hints = crate::circuit::Hints { rail_use: summary::rail_use_hint(&flat, &masks, master.as_deref()), ..Default::default() };
        let ckt = Circuit::build_hinted(flat, cfg, cache, &hints);
        let rep = analyze(&ckt, clocks)?;
        // hot: clock-like nets and storage nets of clocked latches (open any reader);
        // warm: nets of a CCC with a clock-like input (open only instances whose
        // port reaches a channel inside: the CCC continues into them)
        let mut hot = vec![false; ckt.flat.net_names.len()];
        let mut warm = vec![false; ckt.flat.net_names.len()];
        // inputs of clocked CCCs: an instance that reads a warm net and drives one
        // of these may close a loop through the boundary (latch split across cells)
        let mut warm_in = vec![false; ckt.flat.net_names.len()];
        for &n in rep.clocks.keys() {
            hot[n as usize] = true;
        }
        for cc in &ckt.cccs {
            if cc.inputs.iter().any(|i| rep.clocks.contains_key(i)) {
                for &n in &cc.nets {
                    warm[n as usize] = true;
                }
                for &n in &cc.inputs {
                    warm_in[n as usize] = true;
                }
            }
        }
        // storage nets of clocked latches: their readers give the latch outputs
        for l in rep.loops.iter().filter(|l| l.storage()) {
            for core in l.cores.iter().filter(|c| !c.clock_inputs.is_empty()) {
                for &n in &core.nets {
                    hot[n as usize] = true;
                }
            }
        }
        let mut new = 0;
        for (n, &h) in hot.iter().enumerate() {
            if h && !ckt.flat.is_supply[n] {
                hot_names.insert(ckt.flat.net_names[n].clone());
            }
        }
        for &i in &ckt.flat.closed {
            let inst = &ckt.flat.instances[i];
            let cp = chan_ports.get(&inst.master);
            let sig = |p: u32| !ckt.flat.is_supply[p as usize] && !rep.clocks.contains_key(&p);
            let wants = inst.ports.iter().enumerate().any(|(k, &(_, p))| {
                !ckt.flat.is_supply[p as usize]
                    && (hot[p as usize] || (warm[p as usize] && cp.is_none_or(|v| v.get(k).copied().unwrap_or(true))))
            }) || (inst.ports.iter().any(|&(_, p)| sig(p) && warm[p as usize])
                && inst.ports.iter().any(|&(_, q)| sig(q) && warm_in[q as usize] && !warm[q as usize]));
            if wants && open.insert(inst.path.clone()) {
                new += 1;
            }
        }
        // odd loops through small closed cells (ring oscillator stages, the delay
        // chain of a self-reset one-shot): a loop becomes a clock root only once visible
        // nets a TOP clock reaches, through closed cells by their summaries
        // (latchfind makes an oscillator a clock root only when reached: the
        // clock tree is traced from the given clocks)
        let reach = summary::reachable(&summary::reach_graph(&ckt, &sums), rep.clocks.keys().copied());
        let reached = |i: usize| ckt.flat.instances[i].ports.iter().any(|&(_, p)| !ckt.flat.is_supply[p as usize] && reach[p as usize]);
        // closed cells that hold an odd loop (oscillator, one-shot) and are reached
        for &i in &ckt.flat.closed {
            if sums.get(&ckt.flat.instances[i].master).is_some_and(|s| s.osc) && reached(i) && open.insert(ckt.flat.instances[i].path.clone()) {
                new += 1;
            }
        }
        for i in loop_cells(&ckt, &sums, &reach) {
            if open.insert(ckt.flat.instances[i].path.clone()) {
                new += 1;
            }
        }
        if new == 0 {
            stats.closed = ckt.flat.closed.len();
            stats.opened = ckt.flat.instances.len() - stats.closed;
            state.summaries = hashes.iter().filter_map(|(n, &h)| sums.get(n).map(|s| (h, s.clone()))).collect();
            return Ok((ckt, rep, stats));
        }
    }
}

/// Closed small instances (those with port paths in their summary) on an odd
/// cycle of the visible circuit that a TOP clock reaches: some path a -> b
/// through the cell lies in a reached odd strongly connected component of the
/// signed graph.
fn loop_cells(ckt: &Circuit, sums: &FxHashMap<String, CellSummary>, reach: &[bool]) -> Vec<usize> {
    let f = &ckt.flat;
    let g = Signed::of_circuit(ckt, sums);
    let (comp, mut odd) = g.odd_components();
    // only loops a TOP clock reaches
    let mut hit = vec![false; odd.len()];
    // `reach` also has nodes past the nets (hubs of `reach_graph`): not in `g`
    for (n, &r) in reach.iter().enumerate().take(comp.len() / 2) {
        if r && comp[2 * n] != u32::MAX {
            hit[comp[2 * n] as usize] = true;
        }
    }
    odd.iter_mut().zip(&hit).for_each(|(o, &h)| *o &= h);
    f.closed
        .iter()
        .copied()
        .filter(|&i| {
            let inst = &f.instances[i];
            sums.get(&inst.master).is_some_and(|s| {
                s.paths.iter().any(|&(a, b, _)| {
                    let (Some(pa), Some(pb)) = (inst.ports.get(a as usize), inst.ports.get(b as usize)) else { return false };
                    let c = comp[2 * pa.1 as usize];
                    odd[c as usize] && (comp[2 * pb.1 as usize] == c || comp[2 * pb.1 as usize + 1] == c)
                })
            })
        })
        .collect()
}
