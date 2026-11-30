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

use crate::analysis::{analyze, Report};
use crate::cache::CccCache;
use crate::cdl::{Library, Open};
use crate::circuit::Circuit;
use crate::config::Config;
use crate::fx::FxHashSet;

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
        if new == 0 {
            stats.closed = ckt.flat.closed.len();
            stats.opened = ckt.flat.instances.len() - stats.closed;
            return Ok((ckt, rep, stats));
        }
    }
}
