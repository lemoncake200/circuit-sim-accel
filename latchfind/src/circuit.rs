//! Structural model built from a flat netlist, without any name heuristics:
//!  1. device polarity (P/N) from the model-name rules only;
//!  2. supply rail value: high on a PMOS bulk, low on an NMOS bulk (on no
//!     bulk: high on PMOS sources only, low on NMOS sources only);
//!  3. channel-connected components (CCC);
//!  4. switch-level evaluation of a CCC: every MOS and resistor conducts
//!     equally (sizes are not used), a fight is X;
//!  5. per-CCC truth tables and a signed net->net dependency graph.

use crate::cdl::{DevKind, Flat};
use crate::cache::{CccCache, Shape};
use crate::config::Config;
use std::sync::Arc;
use crate::fx::{FxHashMap, FxHashSet};

pub const MAX_CCC_INPUTS: usize = 14;
/// An untabulated CCC with more input x output pairs than this gets its
/// influence edges through one added hub net (inputs -> hub -> outputs) instead
/// of one edge per pair: a sense-amp strip whose local IO switches join every
/// strip of a mat column through the main IO lines is one CCC of thousands of
/// inputs and outputs, and the pairs grew with the square of the subarray count.
pub const OPAQUE_HUB_PAIRS: usize = 1 << 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Val {
    Zero,
    One,
    Z,
    X,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Pol {
    Pos,
    Neg,
    Bin,
    /// From an opaque (too large / analog) CCC: influence only.
    Unk,
}

#[derive(Clone, Debug)]
pub struct Edge {
    pub from: u32,
    pub to: u32,
    pub pol: Pol,
    /// Only seen as "drives one value, otherwise floats" (keeper-like).
    pub weak: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Ccc {
    pub nets: Vec<u32>,
    pub local: FxHashMap<u32, usize>,
    pub devs: Vec<usize>,
    pub inputs: Vec<u32>,
    pub outputs: Vec<u32>,
    /// Static-driver nets feeding this CCC through a cut pass device; they act
    /// as ideal sources and are also listed in `inputs`.
    pub sources: Vec<u32>,
}

/// Truth table over `inputs` (bit i of the row index = inputs[i]).
#[derive(Clone, Debug)]
pub struct Table {
    pub vals: Vec<Val>, // [row * outputs.len() + out_idx]
}

/// What a hierarchy level built alone (`--hier`) knows from outside.
#[derive(Debug, Default, Clone)]
pub struct Hints {
    /// Supply nets with a known rail value (net -> high).
    pub rails: FxHashMap<u32, bool>,
    /// R2 usage bits of supply nets from the whole netlist
    /// ([`crate::cdl::Library::rail_masks`]); they decide over `rails`.
    pub rail_use: FxHashMap<u32, u8>,
    /// Nets a closed child drives through a channel port: like an undriven top
    /// port, a source for the pass devices here (the child's driver is inside it).
    pub driven: FxHashSet<u32>,
    /// `driven` nets on a port that is not a plain pass input of its child (a
    /// TG port is not a driver): a source even toward nets no gate reads.
    pub box_src: FxHashSet<u32>,
}

pub struct Circuit {
    pub flat: Flat,
    pub is_p: Vec<Option<bool>>,
    pub typing: TypingStats,
    pub rail: Vec<Option<bool>>,
    pub gate_used: Vec<bool>,
    pub cccs: Vec<Ccc>,
    pub ccc_of: Vec<Option<usize>>,
    pub tables: Vec<Option<Arc<Table>>>,
    pub can_be_z: Vec<bool>,
    /// Per CCC: it has a MOS read as X (see [`Circuit::has_x_device`]).
    pub x_ccc: Vec<bool>,
    pub edges: Vec<Edge>,
    /// Parallel to `edges`: true for black-box hub edges (reachability only,
    /// never loops, never clock propagation).
    pub influence_only: Vec<bool>,
    pub out_adj: Vec<Vec<usize>>,
    pub in_adj: Vec<Vec<usize>>,
    /// Nets with a gate tied to its own CCC output (diode-connected): analog hint.
    pub self_loops: FxHashSet<u32>,
    /// Output nets of complete static gates (see "static drivers" in
    /// `build_hinted`): a pass device leaving one is cut there.
    pub static_driver: Vec<bool>,
    /// Nets that are a CCC output only because a MOS channel to another
    /// signal net reads them (R5 source / drain, `analysis::channel_clocks`):
    /// their clocks come from the gate evaluation with known phases only, and
    /// no logic edge leads to them (they add no loop and no reachability).
    pub chan_read: Vec<bool>,
    /// Supply nets on a MOS (gate, source or drain) whose rail value (high /
    /// low) neither bulk nor source use decides (R2): those devices are
    /// evaluated as unknown.
    pub unknown_rail_gates: Vec<u32>,
    /// Nets of this level that a flat build puts in a CCC too large to
    /// tabulate, known from closed children's channel groups (see
    /// `summary::opaque_hint`) or from the parent (a port on such a net);
    /// empty when there are none. Loop structure is cut there, as at the
    /// analog nets of an opaque CCC of this level (see `Structure::new`).
    pub hint_analog: Vec<bool>,
    /// (a, b): net a is the static inverse of net b, made by an inverter this
    /// level does not see (`--hier`: one of the parent between two ports, or
    /// one inside a closed child: EN / ENB), so clock evaluation never holds
    /// them at the same value, as a flat build, which sees the inverter, does not.
    /// Sorted, without duplicates (looked up by binary search).
    pub ext_inv: Vec<(u32, u32)>,
}

#[derive(Debug, Default, Clone)]
pub struct TypingStats {
    pub mos: usize,
    /// Typed by the model rules (`nmos` / `pmos`); the rest are unknown.
    pub typed: usize,
}

impl Circuit {
    pub fn build(flat: Flat, cfg: &Config) -> Circuit {
        Circuit::build_cached(flat, cfg, &mut CccCache::default())
    }

    /// Like `build`, reusing (and filling) a CCC shape cache.
    pub fn build_cached(flat: Flat, cfg: &Config, cache: &mut CccCache) -> Circuit {
        Circuit::build_hinted(flat, cfg, cache, &Hints::default())
    }

    /// Like `build_cached`, with known rail values of some supply nets (net ->
    /// high). Used when a hierarchy level is built alone (`--hier`): a level with
    /// few devices of its own has no inverter to orient its polarity classes,
    /// so a MOS whose bulk or source sits on a known rail votes P (high) / N (low)
    /// for its class when nothing else decided it.
    pub fn build_hinted(flat: Flat, cfg: &Config, cache: &mut CccCache, hints: &Hints) -> Circuit {
        let rail_hint = &hints.rails;
        // Every net matching `supply =` (V*) is a supply, without exception
        // (user rule 2026-12-04): no structural demotion to a signal.
        let nn = flat.net_names.len();
        let sup = &flat.is_supply;
        let devs = &flat.devices;
        // ---------------- 1. polarity: the model-name rules only (`nmos` /
        // `pmos`); a MOS matching neither is unknown (a run stops on it before
        // the analysis unless `--allow-undefined`, see `cdl::undefined_models`)
        let mos: Vec<usize> = (0..devs.len()).filter(|&d| devs[d].kind == DevKind::Mos).collect();
        let mut stats = TypingStats { mos: mos.len(), ..Default::default() };
        let mut model_memo: FxHashMap<&str, Option<bool>> = FxHashMap::default();
        let mut is_p = vec![None; devs.len()];
        for &d in &mos {
            is_p[d] = *model_memo.entry(&*devs[d].model).or_insert_with(|| cfg.model_is_p(&devs[d].model));
            if is_p[d].is_some() {
                stats.typed += 1;
            }
        }

        // ---------------- 2. rail values: a supply on a PMOS bulk is high, on
        // an NMOS bulk low; on both, unknown. A supply on no bulk: on PMOS
        // sources / drains only high, on NMOS ones only low, else unknown. A
        // level built alone (`--hier`) takes the values found on the whole
        // netlist (`hints.rails`).
        use crate::cdl::{RAIL_BULK_N, RAIL_BULK_P, RAIL_CHAN_N, RAIL_CHAN_P};
        let mut used = vec![0u8; nn];
        for &d in &mos {
            if let Some(p) = is_p[d] {
                let b = devs[d].pins[3];
                if sup[b as usize] {
                    used[b as usize] |= if p { RAIL_BULK_P } else { RAIL_BULK_N };
                }
                // both channel ends on supplies (clamp, power switch): no vote
                let (a, c) = (devs[d].pins[0], devs[d].pins[2]);
                if !(sup[a as usize] && sup[c as usize] && a != c) {
                    for t in [a, c] {
                        if sup[t as usize] {
                            used[t as usize] |= if p { RAIL_CHAN_P } else { RAIL_CHAN_N };
                        }
                    }
                }
            }
        }
        // `rail_high` / `rail_low` on the net's original name (a flat net
        // keeps the name where it is made, below its instance path); a level
        // built alone gets them in `hints.rail_use`
        for n in 0..nn {
            if sup[n] && !hints.rail_use.contains_key(&(n as u32)) {
                let name = &flat.net_names[n];
                used[n] |= cfg.rail_bits(name.rsplit('/').next().unwrap_or(name));
            }
        }
        // a level built alone: what the rest of the netlist does with its nets
        for (&n, &bits) in &hints.rail_use {
            if let Some(u) = used.get_mut(n as usize) {
                *u |= bits;
            }
        }
        let rail: Vec<Option<bool>> = (0..nn)
            .map(|n| {
                if !sup[n] {
                    return None;
                }
                if hints.rail_use.contains_key(&(n as u32)) {
                    return crate::cdl::rail_of_mask(used[n]);
                }
                if let Some(&h) = rail_hint.get(&(n as u32)) {
                    return Some(h);
                }
                crate::cdl::rail_of_mask(used[n])
            })
            .collect();
        // supplies on a MOS whose level no bulk use decides: those devices stay
        // unknown (never guessed on or off); asked only where a result depends
        // on them (`crate::rails`)
        let mut unknown_rail_gates: Vec<u32> = mos
            .iter()
            .flat_map(|&d| devs[d].pins[..3].iter().copied())
            .filter(|&g| sup[g as usize] && rail[g as usize].is_none())
            .collect();
        unknown_rail_gates.sort_unstable();
        unknown_rail_gates.dedup();

        // ---------------- 3. CCCs
        let mut gate_used = vec![false; nn];
        for &d in &mos {
            gate_used[devs[d].pins[1] as usize] = true;
        }
        let chan = |d: usize| -> Option<(u32, u32)> {
            match devs[d].kind {
                DevKind::Mos => Some((devs[d].pins[0], devs[d].pins[2])),
                DevKind::Res => Some((devs[d].pins[0], devs[d].pins[1])),
                DevKind::Cap => None,
            }
        };
        // top ports, and ports of closed / black-box instances (read or driven
        // there): never an internal stack node
        let mut top: FxHashSet<u32> = flat.top_ports.iter().copied().collect();
        for inst in flat.blackboxes.iter().map(|b| b.1).chain(flat.closed.iter().copied()) {
            top.extend(flat.instances[inst].ports.iter().map(|p| p.1));
        }
        // channel adjacency
        let mut ch_adj: Vec<Vec<usize>> = vec![vec![]; nn];
        for d in 0..devs.len() {
            if let Some((a, b)) = chan(d) {
                ch_adj[a as usize].push(d);
                if b != a {
                    ch_adj[b as usize].push(d);
                }
            }
        }
        let stack = |n: u32| {
            let n = n as usize;
            !sup[n] && !gate_used[n] && !top.contains(&(n as u32)) && ch_adj[n].len() <= 2
        };
        // ---- static drivers (unidirectional assumption) ----
        // A net is a static driver when the devices on its rail paths (through
        // internal stack nodes only) always connect it to some rail: the output
        // of a complete static gate (INV, NAND, NOR, AOI...). A pass device from
        // a static driver into another net is cut: the driver becomes a *source*
        // of the far CCC. This keeps e.g. one driver feeding the TG inputs of
        // many latches from merging all those latches into one huge CCC.
        let other = |d: usize, x: u32| -> u32 {
            let (a, b) = chan(d).unwrap();
            if a == x { b } else { a }
        };
        // `y` is an internal node of a series stack from `x` to a rail (the
        // write stack of a jam latch: storage -[CK]- y -[D]- VSS): the devices
        // drive `x`, they do not pass a value on from it
        // (reaches a rail, search stopped at its limit of 16 nets)
        let stack_walk = |x: u32, y: u32| -> (bool, bool) {
            let mut seen: Vec<u32> = vec![x, y];
            let mut st = vec![y];
            let mut capped = false;
            while let Some(n) = st.pop() {
                if !stack(n) {
                    continue;
                }
                for &d in &ch_adj[n as usize] {
                    if devs[d].kind != DevKind::Mos {
                        continue;
                    }
                    let z = other(d, n);
                    if sup[z as usize] {
                        return (true, capped);
                    }
                    if !seen.contains(&z) {
                        if seen.len() < 16 {
                            seen.push(z);
                            st.push(z);
                        } else {
                            capped = true;
                        }
                    }
                }
            }
            (false, capped)
        };
        let stack_to_rail = |x: u32, y: u32| stack_walk(x, y).0;
        // `y` is a stub seen from `x`: a stack node from which no rail is
        // reached through stack nodes (a TG to a dangling net, or on to
        // another real net), searched to the end
        let stub = |x: u32, y: u32| stack_walk(x, y) == (false, false);
        let is_static_driver = |x: u32| -> bool {
            if sup[x as usize] || stack(x) {
                return false;
            }
            // collect rail-path devices: DFS from x through stack nodes
            let mut pdevs: Vec<usize> = vec![];
            let mut seen: Vec<u32> = vec![x];
            let mut st = vec![x];
            let mut reaches_rail = [false; 2];
            while let Some(n) = st.pop() {
                for &d in &ch_adj[n as usize] {
                    if devs[d].kind != DevKind::Mos || pdevs.contains(&d) {
                        continue;
                    }
                    let y = other(d, n);
                    if sup[y as usize] {
                        if let Some(v) = rail[y as usize] {
                            pdevs.push(d);
                            reaches_rail[v as usize] = true;
                        }
                    } else if n == x && !stack(y) {
                        continue; // a pass device to another real net: not part of the gate
                    } else if n == x && stub(x, y) {
                        // a pass device to a stub that reaches no rail (a TG to
                        // a dangling net, or on to another real net): not part
                        // of the gate either (many of them would pass the
                        // device limit and leave `x` no driver)
                        continue;
                    } else if stack(y) && !seen.contains(&y) {
                        seen.push(y);
                        pdevs.push(d);
                        st.push(y);
                    } else if seen.contains(&y) && n != x {
                        pdevs.push(d);
                    }
                    if pdevs.len() > 16 {
                        return false;
                    }
                }
            }
            if !(reaches_rail[0] && reaches_rail[1]) || pdevs.iter().any(|&d| is_p[d].is_none()) {
                return false;
            }
            let mut gates: Vec<u32> = pdevs.iter().map(|&d| devs[d].pins[1]).filter(|g| !sup[*g as usize]).collect();
            gates.sort();
            gates.dedup();
            if gates.len() > 8 || gates.contains(&x) {
                return false;
            }
            // x must reach a rail through ON devices for every gate assignment
            for row in 0..(1usize << gates.len()) {
                let on = |d: usize| -> bool {
                    let g = devs[d].pins[1];
                    let gv = if sup[g as usize] {
                        match rail[g as usize] {
                            Some(v) => v,
                            None => return false,
                        }
                    } else {
                        row >> gates.iter().position(|&q| q == g).unwrap() & 1 == 1
                    };
                    gv != is_p[d].unwrap()
                };
                let mut vis: Vec<u32> = vec![x];
                let mut st = vec![x];
                let mut ok = false;
                while let Some(n) = st.pop() {
                    for &d in pdevs.iter().filter(|&&d| on(d)) {
                        let (a, b) = chan(d).unwrap();
                        if a != n && b != n {
                            continue;
                        }
                        let y = if a == n { b } else { a };
                        if sup[y as usize] {
                            ok = true;
                        } else if !vis.contains(&y) {
                            vis.push(y);
                            st.push(y);
                        }
                    }
                }
                if !ok {
                    return false;
                }
            }
            true
        };
        let mut driver = vec![false; nn];
        for (x, dv) in driver.iter_mut().enumerate() {
            if !ch_adj[x].is_empty() {
                *dv = is_static_driver(x as u32);
            }
        }
        // An undriven TOP port (every channel device on it is a pass device or a
        // series resistor to a signal net) is driven from outside the netlist: it is a
        // source too. Otherwise a TOP clock or data input feeding a TG joins the
        // latch's CCC as a floating net, gets no out-edges, and the latch sees no
        // data (or a fake loop runs back through the port).
        // a black-box / closed-instance port reads its net too (the far side of a
        // pad resistor may lead straight into a cell that a cone run keeps closed)
        let mut read = gate_used.clone();
        for inst in flat.blackboxes.iter().map(|b| b.1).chain(flat.closed.iter().copied()) {
            for &(_, p) in &flat.instances[inst].ports {
                read[p as usize] = true;
            }
        }
        // `y` (no gate reads it) is an internal node of a pull network that
        // drives TOP port `x`: through nets no gate reads (not a static
        // driver, not a port) it reaches a rail, as an XOR / AOI / Schmitt
        // output port reaches its rails. A TG chain whose middle net no gate
        // reads, or a pass device to a dangling net, reaches no rail that
        // way: it passes `x` on, like a pass device to a net some gate reads,
        // and `x` stays a source (a TOP clock that did not would join the
        // CCC of the latches behind it, and their loop would run back
        // through the clock). Past 64 nets: assumed to be one.
        let pull_node = |x: u32, y: u32| -> bool {
            let mut seen: Vec<u32> = vec![x, y];
            let mut st = vec![y];
            while let Some(n) = st.pop() {
                if n != y && (read[n as usize] || driver[n as usize] || top.contains(&n)) {
                    continue;
                }
                for &d in &ch_adj[n as usize] {
                    if devs[d].kind == DevKind::Cap {
                        continue;
                    }
                    let z = other(d, n);
                    if sup[z as usize] {
                        return true;
                    }
                    if !seen.contains(&z) {
                        if seen.len() >= 64 {
                            return true;
                        }
                        seen.push(z);
                        st.push(z);
                    }
                }
            }
            false
        };
        let mut src_cand: Vec<u32> = flat.top_ports.iter().copied().chain(hints.driven.iter().copied()).collect();
        src_cand.sort();
        src_cand.dedup();
        let top_src: Vec<u32> = src_cand
            .into_iter()
            .filter(|&x| {
                !sup[x as usize]
                    && !driver[x as usize]
                    && !ch_adj[x as usize].is_empty()
                    && ch_adj[x as usize].iter().all(|&d| {
                        let y = other(d, x);
                        // the far net must be a real signal (drives some gate), not
                        // an internal pull-network node: an XOR / AOI output port
                        // reaches its rails through such nodes and is driven
                        // MOS pass device or series resistor (ESD resistor on a pad)
                        devs[d].kind != DevKind::Cap
                            && y != x
                            && !sup[y as usize]
                            // a closed child's port: driven inside it (a TG
                            // chain here may pass on without any gate reading it).
                            // A TOP port: also when the far net is no pull-network
                            // node (see `pull_node`)
                            && (read[y as usize]
                                || (hints.box_src.contains(&x)
                                    && !driver[y as usize]
                                    && !flat.top_ports.contains(&x)
                                    && !stack_to_rail(x, y))
                                || (flat.top_ports.contains(&x) && !driver[y as usize] && !pull_node(x, y)))
                    })
            })
            .collect();
        let mut is_top_src = vec![false; nn];
        for x in top_src {
            is_top_src[x as usize] = true;
        }
        // cut[d] = Some(source net) for a pass device leaving a static driver
        let mut cut: Vec<Option<u32>> = vec![None; devs.len()];
        for d in 0..devs.len() {
            if devs[d].kind == DevKind::Cap {
                continue;
            }
            let (a, b) = chan(d).unwrap();
            if sup[a as usize] || sup[b as usize] {
                continue;
            }
            // an undriven TOP port is the source even when the far side is a
            // static driver too (jam latch: the storage node is a weak inverter output)
            let (ta, tb) = (is_top_src[a as usize], is_top_src[b as usize]);
            if ta != tb {
                cut[d] = Some(if ta { a } else { b });
                continue;
            }
            if devs[d].kind != DevKind::Mos {
                continue; // a resistor is cut only behind a TOP input (pad series R)
            }
            let (da, db) = (driver[a as usize], driver[b as usize]);
            if da != db {
                let (src, far) = if da { (a, b) } else { (b, a) };
                // a stack node that reaches no rail (a stub: a TG to a
                // dangling net, or on to another real net) is no write stack
                // either: cut, so the TG's gates do not become the driver's inputs
                if !stack(far) || stub(src, far) {
                    cut[d] = Some(src);
                }
            }
        }
        let mut nuf: Vec<usize> = (0..nn).collect();
        fn root(u: &mut [usize], mut x: usize) -> usize {
            while u[x] != x {
                u[x] = u[u[x]];
                x = u[x];
            }
            x
        }
        for d in 0..devs.len() {
            if cut[d].is_some() {
                continue;
            }
            if let Some((a, b)) = chan(d) {
                if !sup[a as usize] && !sup[b as usize] {
                    let (ra, rb) = (root(&mut nuf, a as usize), root(&mut nuf, b as usize));
                    nuf[ra] = rb;
                }
            }
        }
        let mut ccc_id: FxHashMap<usize, usize> = FxHashMap::default();
        let mut cccs: Vec<Ccc> = vec![];
        let mut ccc_of = vec![None; nn];
        for d in 0..devs.len() {
            if let Some((a, b)) = chan(d) {
                let anchor = match cut[d] {
                    Some(src) => if a == src { b } else { a },
                    None if !sup[a as usize] => a,
                    None if !sup[b as usize] => b,
                    None => continue,
                };
                let r = root(&mut nuf, anchor as usize);
                let id = *ccc_id.entry(r).or_insert_with(|| {
                    cccs.push(Ccc::default());
                    cccs.len() - 1
                });
                cccs[id].devs.push(d);
                if let Some(src) = cut[d] {
                    if !cccs[id].sources.contains(&src) {
                        cccs[id].sources.push(src);
                    }
                }
                for t in [a, b] {
                    if !sup[t as usize] && Some(t) != cut[d] && ccc_of[t as usize].is_none() {
                        ccc_of[t as usize] = Some(id);
                        let ln = cccs[id].nets.len();
                        cccs[id].local.insert(t, ln);
                        cccs[id].nets.push(t);
                    }
                }
            }
        }
        let mut src_used = vec![false; nn];
        for s in cut.iter().flatten() {
            src_used[*s as usize] = true;
        }
        // R5 source / drain: a net on one end of a MOS whose other end is a
        // signal net is read through that channel (the clock on it passes to
        // the other end, `analysis::channel_clocks`), so it is an output too.
        // Not an internal node of a series stack (read by nothing else).
        let mut chan_read = vec![false; nn];
        for d in 0..devs.len() {
            if devs[d].kind != DevKind::Mos || cut[d].is_some() {
                continue;
            }
            let (a, b) = (devs[d].pins[0], devs[d].pins[2]);
            if a == b || sup[a as usize] || sup[b as usize] || stack(a) || stack(b) {
                continue;
            }
            for t in [a, b] {
                if !gate_used[t as usize] && !src_used[t as usize] && !top.contains(&t) {
                    chan_read[t as usize] = true;
                }
            }
        }
        for (n, &c) in chan_read.iter().enumerate() {
            if c {
                src_used[n] = true;
            }
        }
        // black-box ports are observed by the macro: treat them as used outputs
        // (closed instances of a cone run likewise)
        for inst in flat.blackboxes.iter().map(|b| b.1).chain(flat.closed.iter().copied()) {
            for &(_, p) in &flat.instances[inst].ports {
                src_used[p as usize] = true;
            }
        }
        for c in cccs.iter_mut() {
            // first-appearance order (gates, then driver sources): identical
            // instances get identical input order, which the CCC cache relies on
            let mut ins: Vec<u32> = vec![];
            for &d in &c.devs {
                if devs[d].kind == DevKind::Mos {
                    let g = devs[d].pins[1];
                    if !sup[g as usize] && !ins.contains(&g) {
                        ins.push(g);
                    }
                }
                if let Some(src) = cut[d] {
                    if !ins.contains(&src) {
                        ins.push(src);
                    }
                }
            }
            c.inputs = ins;
            c.outputs = c
                .nets
                .iter()
                .copied()
                .filter(|&n| gate_used[n as usize] || src_used[n as usize] || top.contains(&n))
                .collect();
        }

        let mut ckt = Circuit {
            flat,
            is_p,
            typing: stats,
            rail,
            gate_used,
            cccs,
            ccc_of,
            tables: vec![],
            can_be_z: vec![false; nn],
            edges: vec![],
            influence_only: vec![],
            out_adj: vec![vec![]; nn],
            in_adj: vec![vec![]; nn],
            self_loops: FxHashSet::default(),
            x_ccc: vec![],
            static_driver: driver,
            chan_read,
            unknown_rail_gates,
            hint_analog: vec![],
            ext_inv: vec![],
        };
        ckt.build_tables_and_edges(cache);
        ckt
    }

    /// Switch-level evaluation of one CCC with ratioed strengths.
    /// `gate(n)` gives the logic value of a non-supply gate net (None = unknown).
    pub fn eval(&self, c: usize, gate: &dyn Fn(u32) -> Option<bool>) -> Vec<Val> {
        let cc = &self.cccs[c];
        let devs = &self.flat.devices;
        let n = cc.nets.len();
        #[derive(Clone, Copy)]
        enum T {
            L(usize),
            R(bool),
            Float,
        }
        let term = |net: u32| -> T {
            if self.flat.is_supply[net as usize] {
                match self.rail[net as usize] {
                    Some(v) => T::R(v),
                    None => T::Float,
                }
            } else if let Some(&l) = cc.local.get(&net) {
                T::L(l)
            } else {
                // a static-driver source: behaves like a rail at its current value
                match gate(net) {
                    Some(v) => T::R(v),
                    None => T::Float,
                }
            }
        };
        let gval = |net: u32| -> Option<bool> {
            if self.flat.is_supply[net as usize] { self.rail[net as usize] } else { gate(net) }
        };
        // (a, b, strength, on?)
        let mut list: Vec<(T, T, f64, Option<bool>)> = Vec::with_capacity(cc.devs.len());
        for &d in &cc.devs {
            let dv = &devs[d];
            match dv.kind {
                DevKind::Mos => {
                    let on = match (self.is_p[d], gval(dv.pins[1])) {
                        (Some(p), Some(g)) => Some(g != p),
                        _ => None,
                    };
                    // every MOS is equally strong: sizes are not used
                    list.push((term(dv.pins[0]), term(dv.pins[2]), 1.0, on));
                }
                // a resistor (below 10T) conducts like an on MOS
                DevKind::Res => list.push((term(dv.pins[0]), term(dv.pins[1]), 1.0, Some(true))),
                DevKind::Cap => {}
            }
        }
        let run = |include_unknown: bool| -> Vec<Val> {
            let mut s = [vec![0.0f64; n], vec![0.0f64; n]];
            let on = |o: Option<bool>| o.unwrap_or(include_unknown);
            for &(a, b, g, o) in &list {
                if !on(o) {
                    continue;
                }
                match (a, b) {
                    (T::R(v), T::L(j)) | (T::L(j), T::R(v)) => {
                        let k = v as usize;
                        if g > s[k][j] {
                            s[k][j] = g
                        }
                    }
                    _ => {}
                }
            }
            for k in 0..2 {
                let mut changed = true;
                let mut guard = 0;
                while changed && guard <= n + 1 {
                    changed = false;
                    guard += 1;
                    for &(a, b, g, o) in &list {
                        if !on(o) {
                            continue;
                        }
                        if let (T::L(x), T::L(y)) = (a, b) {
                            let vx = s[k][y].min(g);
                            if vx > s[k][x] {
                                s[k][x] = vx;
                                changed = true;
                            }
                            let vy = s[k][x].min(g);
                            if vy > s[k][y] {
                                s[k][y] = vy;
                                changed = true;
                            }
                        }
                    }
                }
            }
            (0..n)
                .map(|j| {
                    let (s0, s1) = (s[0][j], s[1][j]);
                    match (s0 > 0.0, s1 > 0.0) {
                        (false, false) => Val::Z,
                        (true, false) => Val::Zero,
                        (false, true) => Val::One,
                        // a fight: who wins is not decided (no sizes)
                        _ => Val::X,
                    }
                })
                .collect()
        };
        let a = run(false);
        if list.iter().all(|t| t.3.is_some()) {
            return a;
        }
        let b = run(true);
        a.iter().zip(b).map(|(x, y)| if *x == y { y } else { Val::X }).collect()
    }

    /// Shape signature of a CCC: everything its table depends on, nothing else.
    pub fn signature(&self, c: usize) -> Vec<u8> {
        let cc = &self.cccs[c];
        let devs = &self.flat.devices;
        let sup = &self.flat.is_supply;
        let mut s: Vec<u8> = Vec::with_capacity(16 + cc.devs.len() * 24);
        let p32 = |s: &mut Vec<u8>, x: u32| s.extend_from_slice(&x.to_le_bytes());
        p32(&mut s, cc.nets.len() as u32);
        p32(&mut s, cc.inputs.len() as u32);
        p32(&mut s, cc.outputs.len() as u32);
        for o in &cc.outputs {
            p32(&mut s, cc.local[o] as u32);
        }
        // an input that is also a net of the CCC (a gate on its own output:
        // a diode MOS, a current-starved stage whose tail reads the output)
        // gives the same table as a separate input but not the same edges
        // (`self_outs`): two such CCCs must not share a shape
        for i in &cc.inputs {
            p32(&mut s, cc.local.get(i).map_or(u32::MAX, |&l| l as u32));
        }
        let inp = |n: u32| cc.inputs.iter().position(|&x| x == n).map(|i| i as u32);
        let term = |s: &mut Vec<u8>, n: u32| {
            if sup[n as usize] {
                s.push(1);
                s.push(self.rail[n as usize].map_or(2, |v| v as u8));
            } else if let Some(&l) = cc.local.get(&n) {
                s.push(0);
                s.extend_from_slice(&(l as u32).to_le_bytes());
            } else {
                s.push(3);
                s.extend_from_slice(&inp(n).unwrap_or(u32::MAX).to_le_bytes());
            }
        };
        for &d in &cc.devs {
            let dv = &devs[d];
            match dv.kind {
                DevKind::Mos => {
                    s.push(match self.is_p[d] {
                        Some(true) => 1,
                        Some(false) => 2,
                        None => 3,
                    });
                    term(&mut s, dv.pins[0]);
                    term(&mut s, dv.pins[2]);
                    let g = dv.pins[1];
                    if sup[g as usize] {
                        s.push(1);
                        s.push(self.rail[g as usize].map_or(2, |v| v as u8));
                    } else {
                        s.push(4);
                        s.extend_from_slice(&inp(g).unwrap_or(u32::MAX).to_le_bytes());
                    }
                }
                DevKind::Res => {
                    s.push(5);
                    term(&mut s, dv.pins[0]);
                    term(&mut s, dv.pins[1]);
                }
                DevKind::Cap => {}
            }
        }
        s
    }

    /// CCC `c` has a MOS whose gate is a supply of unknown level (R2: read as X).
    pub fn has_x_device(&self, c: usize) -> bool {
        self.cccs[c].devs.iter().any(|&d| {
            let dv = &self.flat.devices[d];
            let g = dv.pins[1] as usize;
            dv.kind == DevKind::Mos && self.flat.is_supply[g] && self.rail[g].is_none()
        })
    }

    /// Evaluate one CCC shape from scratch (the expensive part the cache saves).
    fn compute_shape(&self, c: usize) -> Shape {
        let cc = &self.cccs[c];
        let k = cc.inputs.len();
        if k > MAX_CCC_INPUTS {
            // influence edges are made in `build_tables_and_edges` (all pairs, or
            // through a hub net when there are many)
            return Shape { table: None, edges: vec![], z_outs: vec![], self_outs: vec![] };
        }
        let outs: Vec<usize> = cc.outputs.iter().map(|o| cc.local[o]).collect();
        let no = outs.len();
        let mut vals = Vec::with_capacity((1 << k) * no);
        let idx: FxHashMap<u32, usize> = cc.inputs.iter().enumerate().map(|(i, &n)| (n, i)).collect();
        for row in 0..(1usize << k) {
            let r = self.eval(c, &|net| idx.get(&net).map(|&i| row >> i & 1 == 1));
            for &o in &outs {
                vals.push(r[o]);
            }
        }
        let z_outs =
            (0..no).filter(|&oi| (0..1usize << k).any(|r| vals[r * no + oi] == Val::Z)).map(|oi| oi as u16).collect();
        // R8: a MOS whose gate is a supply of unknown level (R2) is X. In a CCC
        // with one, an input that moves an output between 0 / 1 and X still
        // influences it (as Z does), so a loop through that device is kept
        // (and its latch marked for review) instead of disappearing.
        let x_dev = self.has_x_device(c);
        let mut edges = vec![];
        let mut self_outs = vec![];
        for (ii, &i) in cc.inputs.iter().enumerate() {
            for (oi, &o) in cc.outputs.iter().enumerate() {
                let (mut p, mut n, mut wp, mut wn) = (false, false, false, false);
                for r in 0..(1usize << k) {
                    if r >> ii & 1 == 1 {
                        continue;
                    }
                    match (vals[r * no + oi], vals[(r | 1 << ii) * no + oi]) {
                        (Val::Zero, Val::One) => p = true,
                        (Val::One, Val::Zero) => n = true,
                        (Val::One, Val::Z) | (Val::Z, Val::Zero) => wn = true,
                        (Val::Zero, Val::Z) | (Val::Z, Val::One) => wp = true,
                        (Val::One, Val::X) | (Val::X, Val::Zero) if x_dev => wn = true,
                        (Val::Zero, Val::X) | (Val::X, Val::One) if x_dev => wp = true,
                        _ => {}
                    }
                }
                let (pp, nn_, weak) = if p || n { (p, n, false) } else { (wp, wn, true) };
                if !(pp || nn_) {
                    continue;
                }
                if i == o {
                    self_outs.push(oi as u16);
                    continue;
                }
                let pol = match (pp, nn_) {
                    (true, true) => Pol::Bin,
                    (true, false) => Pol::Pos,
                    _ => Pol::Neg,
                };
                edges.push((ii as u16, oi as u16, pol, weak));
            }
        }
        Shape { table: Some(Arc::new(Table { vals })), edges, z_outs, self_outs }
    }

    fn build_tables_and_edges(&mut self, cache: &mut CccCache) {
        let mut tables = Vec::with_capacity(self.cccs.len());
        let mut edges = vec![];
        let mut hubs: Vec<usize> = vec![];
        self.x_ccc = (0..self.cccs.len()).map(|c| self.has_x_device(c)).collect();
        for c in 0..self.cccs.len() {
            let sig = self.signature(c);
            let shape = match cache.get(&sig) {
                Some(s) => s,
                None => {
                    let s = Arc::new(self.compute_shape(c));
                    cache.insert(sig, s.clone());
                    s
                }
            };
            let cc = &self.cccs[c];
            for &oi in &shape.z_outs {
                self.can_be_z[cc.outputs[oi as usize] as usize] = true;
            }
            for &oi in &shape.self_outs {
                self.self_loops.insert(cc.outputs[oi as usize]);
            }
            if shape.table.is_none() {
                // untabulated: every input may influence every output
                if cc.inputs.len() * cc.outputs.len() > OPAQUE_HUB_PAIRS {
                    hubs.push(c);
                } else {
                    for &i in &cc.inputs {
                        for &o in cc.outputs.iter().filter(|&&o| !self.chan_read[o as usize]) {
                            edges.push(Edge { from: i, to: o, pol: Pol::Unk, weak: false });
                        }
                    }
                }
            } else {
                for &(ii, oi, pol, weak) in &shape.edges {
                    let to = cc.outputs[oi as usize];
                    if !self.chan_read[to as usize] {
                        edges.push(Edge { from: cc.inputs[ii as usize], to, pol, weak });
                    }
                }
            }
            tables.push(shape.table.clone());
        }
        // hub nets past the netlist's nets: analog members of their CCC (so no
        // loop closes through them), never supplies, no rail
        for &c in &hubs {
            let h = self.flat.net_names.len() as u32;
            let cc = &self.cccs[c];
            // named after its first output a gate reads (as before outputs
            // read only through a channel were added)
            let first = cc.outputs.iter().copied().find(|&o| !self.chan_read[o as usize]).unwrap_or(cc.outputs[0]);
            let name = format!("{}#opaque_hub", self.flat.net_names[first as usize]);
            self.flat.net_names.push(name);
            self.flat.is_supply.push(false);
            self.rail.push(None);
            self.gate_used.push(false);
            self.ccc_of.push(Some(c));
            self.can_be_z.push(false);
            self.static_driver.push(false);
            self.chan_read.push(false);
            self.out_adj.push(vec![]);
            self.in_adj.push(vec![]);
            for &i in &cc.inputs {
                edges.push(Edge { from: i, to: h, pol: Pol::Unk, weak: false });
            }
            for &o in cc.outputs.iter().filter(|&&o| !self.chan_read[o as usize]) {
                edges.push(Edge { from: h, to: o, pol: Pol::Unk, weak: false });
            }
        }
        let n_logic = edges.len();
        for &(hub, inst) in &self.flat.blackboxes {
            for &(_, p) in &self.flat.instances[inst].ports {
                if self.flat.is_supply[p as usize] {
                    continue;
                }
                edges.push(Edge { from: p, to: hub, pol: Pol::Unk, weak: false });
                edges.push(Edge { from: hub, to: p, pol: Pol::Unk, weak: false });
            }
        }
        self.influence_only = (0..edges.len()).map(|i| i >= n_logic).collect();
        for (e_i, e) in edges.iter().enumerate() {
            self.out_adj[e.from as usize].push(e_i);
            self.in_adj[e.to as usize].push(e_i);
        }
        self.tables = tables;
        self.edges = edges;
    }

    /// CCC `c` has one input and output `o` is its full-swing inverse.
    pub fn is_static_inverter(&self, c: usize, o: u32) -> bool {
        let cc = &self.cccs[c];
        let (Some(t), Some(oi)) = (&self.tables[c], cc.outputs.iter().position(|&x| x == o)) else {
            return false;
        };
        let no = cc.outputs.len();
        cc.inputs.len() == 1 && t.vals[oi] == Val::One && t.vals[no + oi] == Val::Zero
    }

    /// Does output `o` of CCC `c` change when input `i` flips, with some inputs fixed?
    pub fn sens(&self, c: usize, o: u32, i: u32, fixed: &[(u32, bool)]) -> bool {
        let cc = &self.cccs[c];
        let Some(t) = &self.tables[c] else {
            return true;
        };
        let Some(oi) = cc.outputs.iter().position(|&x| x == o) else {
            return false;
        };
        let Some(ii) = cc.inputs.iter().position(|&x| x == i) else {
            return false;
        };
        let (mut fm, mut fv) = (0usize, 0usize);
        for (n, v) in fixed {
            if let Some(p) = cc.inputs.iter().position(|x| x == n) {
                if fm >> p & 1 == 1 && (fv >> p & 1 == 1) != *v {
                    return false; // contradictory: no row qualifies
                }
                fm |= 1 << p;
                if *v {
                    fv |= 1 << p;
                }
            }
        }
        // input ii fixed at 1: no row has it at 0; fixed at 0: same as free
        if fv >> ii & 1 == 1 {
            return false;
        }
        fm &= !(1 << ii);
        let no = cc.outputs.len();
        // rows with input ii at 0 and the fixed inputs at their values only
        let free = ((1usize << cc.inputs.len()) - 1) & !fm & !(1 << ii);
        let mut sub = 0usize;
        loop {
            let r = sub | fv;
            let a = t.vals[r * no + oi];
            let b = t.vals[(r | 1 << ii) * no + oi];
            // as the edges (`compute_shape`): a move to / from X counts only
            // in a CCC with a MOS read as X, and Z <-> X never does
            if a != b && ((a != Val::X && b != Val::X) || (self.x_ccc[c] && a != Val::Z && b != Val::Z)) {
                return true;
            }
            if sub == free {
                break;
            }
            sub = sub.wrapping_sub(free) & free;
        }
        false
    }
}
