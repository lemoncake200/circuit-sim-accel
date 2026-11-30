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
//! Instances matching `open = ...` config rules are always expanded (PLL/DLL:
//! their output clock is generated behind storage, which propagation does not
//! cross). Stops when nothing new opens. Logic that no clock reaches (data paths
//! between latches, arrays, unclocked blocks) is parsed but never flattened.

use crate::analysis::{analyze, tarjan, Report};
use crate::cache::CccCache;
use crate::cdl::{Library, Open};
use crate::circuit::Circuit;
use crate::config::Config;
use crate::fx::{FxHashMap, FxHashSet};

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
}

pub fn run(
    lib: &Library,
    top: Option<&str>,
    cfg: &Config,
    clocks: &[String],
    cache: &mut CccCache,
) -> Result<(Circuit, Report, ConeStats), String> {
    let mut open: FxHashSet<String> = FxHashSet::default();
    let chan_ports = lib.channel_ports();
    let gate_ports = lib.gate_ports();
    let sizes = lib.subtree_sizes();

    // names of clock-like / storage nets seen so far: a child on such a net is
    // opened during flattening, so a clock descends a hierarchy in one pass
    let mut hot_names: FxHashSet<String> = FxHashSet::default();
    let mut stats = ConeStats::default();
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
        let ckt = Circuit::build_cached(flat, cfg, cache);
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
        // loops through small closed cells (ring oscillator stages, the delay chain
        // of a self-reset one-shot): a loop becomes a clock root only once visible
        for i in loop_cells(&ckt, &chan_ports, &gate_ports, &sizes) {
            if open.insert(ckt.flat.instances[i].path.clone()) {
                new += 1;
            }
        }
        if new == 0 {
            stats.closed = ckt.flat.closed.len();
            stats.opened = ckt.flat.instances.len() - stats.closed;
            return Ok((ckt, rep, stats));
        }
    }
}

/// Closed instances with at most [`SMALL_SUBTREE`] devices that lie on a directed
/// cycle of the visible circuit: CCC inputs -> CCC nets, and through each such
/// cell from its gate ports (read) to its channel ports (driven). An unclocked
/// loop can be an oscillator or a self-reset one-shot, which is a clock root; it
/// is found only once the whole loop is flattened. Loops through larger closed
/// blocks are not followed (use an `open =` rule for those).
fn loop_cells(
    ckt: &Circuit,
    chan_ports: &FxHashMap<String, Vec<bool>>,
    gate_ports: &FxHashMap<String, Vec<bool>>,
    sizes: &FxHashMap<String, u64>,
) -> Vec<usize> {
    let f = &ckt.flat;
    let nn = f.net_names.len();
    let mut adj: Vec<Vec<u32>> = vec![vec![]; nn];
    for cc in &ckt.cccs {
        for &i in cc.inputs.iter().filter(|&&i| !f.is_supply[i as usize]) {
            adj[i as usize].extend(cc.nets.iter().copied().filter(|&o| o != i));
        }
    }
    let mut cells = vec![];
    for &i in &f.closed {
        let inst = &f.instances[i];
        if !sizes.get(&inst.master).is_some_and(|&n| n <= SMALL_SUBTREE) {
            continue;
        }
        let (Some(cp), Some(gp)) = (chan_ports.get(&inst.master), gate_ports.get(&inst.master)) else { continue };
        let ports = |m: &[bool]| -> Vec<u32> {
            inst.ports.iter().zip(m).filter(|(p, &y)| y && !f.is_supply[p.1 as usize]).map(|(p, _)| p.1).collect()
        };
        let (ins, outs) = (ports(gp), ports(cp));
        for &a in &ins {
            adj[a as usize].extend(outs.iter().copied().filter(|&b| b != a));
        }
        if !ins.is_empty() && !outs.is_empty() {
            cells.push((i, ins, outs));
        }
    }
    // component of every net on a nontrivial cycle
    let mut comp = vec![u32::MAX; nn];
    for (k, c) in tarjan(&adj).iter().enumerate().filter(|(_, c)| c.len() > 1) {
        for &n in c {
            comp[n as usize] = k as u32;
        }
    }
    cells
        .into_iter()
        .filter(|(_, ins, outs)| {
            ins.iter().any(|&a| comp[a as usize] != u32::MAX && outs.iter().any(|&b| comp[b as usize] == comp[a as usize]))
        })
        .map(|c| c.0)
        .collect()
}
