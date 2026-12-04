//! Structural model built from a flat netlist, without any name heuristics:
//!  1. device polarity (P/N) inferred from topology (bulk classes +
//!     complementary pairs), global orientation by W/L vote;
//!  2. supply rail value (high/low) from which device type uses it;
//!  3. channel-connected components (CCC);
//!  4. switch-level evaluation of a CCC with ratioed strengths (W/L);
//!  5. per-CCC truth tables and a signed net->net dependency graph.

use crate::cdl::{DevKind, Flat};
use crate::cache::{CccCache, Shape};
use crate::config::Config;
use std::sync::Arc;
use crate::fx::{FxHashMap, FxHashSet};

pub const MAX_CCC_INPUTS: usize = 14;
/// A path must be this many times stronger to win a fight (ratioed logic).
pub const RATIO: f64 = 2.0;
/// Strength of a resistor from a rail into a CCC: weaker than any MOS.
pub const RES_LOAD: f64 = 1e-3;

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
    /// Nets a closed child drives through a channel port: like an undriven top
    /// port, a source for the pass devices here (the child's driver is inside it).
    pub driven: FxHashSet<u32>,
    /// V*-named nets a closed child reads as a gate input (a signal there):
    /// evidence for demoting them to signals, like a MOS gate here.
    pub gate_read: FxHashSet<u32>,
    /// Nets that are a known rail inside some closed child (bulk / source of
    /// typed devices there): never demoted.
    pub rail_in_child: FxHashSet<u32>,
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
    pub edges: Vec<Edge>,
    /// Parallel to `edges`: true for black-box hub edges (reachability only,
    /// never loops, never clock propagation).
    pub influence_only: Vec<bool>,
    pub out_adj: Vec<Vec<usize>>,
    pub in_adj: Vec<Vec<usize>>,
    /// Nets with a gate tied to its own CCC output (diode-connected): analog hint.
    pub self_loops: FxHashSet<u32>,
    /// `V*` nets reclassified as analog signals (gate-driving, never a bulk).
    pub demoted_supplies: Vec<u32>,
    /// Output nets of complete static gates (see "static drivers" in
    /// `build_hinted`): a pass device leaving one is cut there.
    pub static_driver: Vec<bool>,
}

#[derive(Debug, Default, Clone)]
pub struct TypingStats {
    pub mos: usize,
    pub typed: usize,
    pub components: usize,
    pub conflicts: usize,
    pub votes_for: f64,
    pub votes_against: f64,
    /// Devices whose type came from a model-name pattern.
    pub model_typed: usize,
    /// Model-pattern type disagrees with the structural inference (check the patterns or netlist).
    pub model_mismatch: usize,
}

// ---------------------------------------------------------------- union-find with parity
struct ParUf {
    p: Vec<usize>,
    par: Vec<u8>,
}
impl ParUf {
    fn new(n: usize) -> Self {
        ParUf { p: (0..n).collect(), par: vec![0; n] }
    }
    fn find(&mut self, x: usize) -> (usize, u8) {
        let mut path = vec![];
        let mut cur = x;
        while self.p[cur] != cur {
            path.push(cur);
            cur = self.p[cur];
        }
        // compress
        let root = cur;
        let mut acc = 0u8;
        for &n in path.iter().rev() {
            acc ^= self.par[n];
            self.par[n] = acc;
            self.p[n] = root;
        }
        (root, if x == root { 0 } else { self.par[x] })
    }
    /// returns false on contradiction
    fn union(&mut self, a: usize, b: usize, rel: u8) -> bool {
        let (ra, pa) = self.find(a);
        let (rb, pb) = self.find(b);
        if ra == rb {
            return (pa ^ pb) == rel;
        }
        self.p[rb] = ra;
        self.par[rb] = pa ^ pb ^ rel;
        true
    }
}

fn strength(w: f64, l: f64) -> f64 {
    if l > 0.0 { w / l } else { w }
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
    pub fn build_hinted(mut flat: Flat, cfg: &Config, cache: &mut CccCache, hints: &Hints) -> Circuit {
        let rail_hint = &hints.rails;
        // V* also matches analog nets (VREF, VCTRL, VBIAS) and, through port
        // names, signals (a cell output port called VOUT). Structural refinement:
        // a V* net that is the bulk of no MOS is demoted to a signal when
        //  - it drives some MOS gate (bias / reference / control nets), or
        //  - it is the output of a complementary pair: two MOS with the same gate,
        //    on different bulks, connecting it to two different other supplies
        //    (an inverter output),
        // unless it is the rail of some complementary gate (P on this net and N on
        // another supply, or the reverse, with the same gate and output): that is
        // what a rail does. Without that guard VSS was demoted as soon as NMOS
        // bulks sit on VBB (DRAM) and one gate is tied low. Virtual (gated) rails
        // are not gates, so they stay supplies.
        let mut demoted = vec![];
        {
            let n = flat.net_names.len();
            let (mut bulk, mut gate) = (vec![false; n], vec![0u32; n]);
            // (gate, output net) -> [(bulk, other channel terminal)]
            let mut pair: FxHashMap<(u32, u32), Vec<(u32, u32)>> = FxHashMap::default();
            // (gate, non-supply output) -> [(bulk, supply side)]
            let mut gate_out: FxHashMap<(u32, u32), Vec<(u32, u32)>> = FxHashMap::default();
            for &x in &hints.gate_read {
                gate[x as usize] += 1;
            }
            for &x in &hints.rail_in_child {
                bulk[x as usize] = true;
            }
            for d in flat.devices.iter().filter(|d| d.kind == DevKind::Mos) {
                let p = &d.pins;
                bulk[p[3] as usize] = true;
                gate[p[1] as usize] += 1;
                for (x, y) in [(p[0], p[2]), (p[2], p[0])] {
                    if flat.is_supply[x as usize] && flat.is_supply[y as usize] && x != y {
                        pair.entry((p[1], x)).or_default().push((p[3], y));
                    }
                    if flat.is_supply[x as usize] && !flat.is_supply[y as usize] {
                        gate_out.entry((p[1], y)).or_default().push((p[3], x));
                    }
                }
            }
            let mut comp_out = vec![false; n];
            for ((_, x), v) in &pair {
                if v.iter().any(|a| v.iter().any(|b| a.0 != b.0 && a.1 != b.1)) {
                    comp_out[*x as usize] = true;
                }
            }
            let mut rail_of_gate = vec![false; n];
            for v in gate_out.values() {
                for a in v {
                    if v.iter().any(|b| a.0 != b.0 && a.1 != b.1) {
                        rail_of_gate[a.1 as usize] = true;
                    }
                }
            }
            // A V*-named node inside a pass network (`ck1 -[TG]- VMID -[TG]- ck2`):
            // an internal net (no port of this level, not global) that no device
            // uses as a bulk or a gate rail, whose every channel device leads to
            // another signal net. A supply (a rail, or a generated / reference
            // level brought in through a port) has a channel to another supply
            // or is a port; read as a supply, this node cut the clock path.
            let mut pass_node = vec![true; n];
            let mut touched = vec![false; n];
            for d in &flat.devices {
                let (a, b) = match d.kind {
                    DevKind::Mos => (d.pins[0], d.pins[2]),
                    DevKind::Res => (d.pins[0], d.pins[1]),
                    DevKind::Cap => continue,
                };
                for (x, y) in [(a, b), (b, a)] {
                    touched[x as usize] = true;
                    if flat.is_supply[y as usize] || d.kind != DevKind::Mos {
                        pass_node[x as usize] = false;
                    }
                }
            }
            for &p in flat.top_ports.iter().chain(flat.globals.iter()) {
                pass_node[p as usize] = false;
            }
            for inst in flat.blackboxes.iter().map(|b| b.1).chain(flat.closed.iter().copied()).chain(flat.unresolved.iter().copied()) {
                for &(_, p) in &flat.instances[inst].ports {
                    pass_node[p as usize] = false;
                }
            }
            for i in 0..n {
                if flat.is_supply[i]
                    && !bulk[i]
                    && !rail_of_gate[i]
                    && (gate[i] > 0 || comp_out[i] || (touched[i] && pass_node[i]))
                {
                    flat.is_supply[i] = false;
                    demoted.push(i as u32);
                }
            }
        }
        let nn = flat.net_names.len();
        let sup = &flat.is_supply;
        let devs = &flat.devices;
        // ---------------- 1. polarity inference
        let mut uf = ParUf::new(devs.len());
        let mos: Vec<usize> = (0..devs.len()).filter(|&d| devs[d].kind == DevKind::Mos).collect();
        let mut stats = TypingStats { mos: mos.len(), ..Default::default() };
        let mut by_bulk: FxHashMap<u32, usize> = FxHashMap::default();
        for &d in &mos {
            let b = devs[d].pins[3];
            match by_bulk.get(&b) {
                Some(&f) => {
                    if !uf.union(f, d, 0) {
                        stats.conflicts += 1
                    }
                }
                None => {
                    by_bulk.insert(b, d);
                }
            }
        }
        // Complementary pairs. Constraint key: same gate net, other side on a
        // supply, non-supply side in the same channel-connected component, two
        // different supplies -> opposite polarity (covers inverters and stacks
        // like NAND/NOR). Exact pairs (same output net) also vote orientation.
        let mut cuf: Vec<usize> = (0..sup.len()).collect();
        fn croot(u: &mut [usize], mut x: usize) -> usize {
            while u[x] != x {
                u[x] = u[u[x]];
                x = u[x];
            }
            x
        }
        for d in 0..devs.len() {
            let (a, b) = match devs[d].kind {
                DevKind::Mos => (devs[d].pins[0], devs[d].pins[2]),
                DevKind::Res => (devs[d].pins[0], devs[d].pins[1]),
                DevKind::Cap => continue,
            };
            if !sup[a as usize] && !sup[b as usize] {
                let (ra, rb) = (croot(&mut cuf, a as usize), croot(&mut cuf, b as usize));
                cuf[ra] = rb;
            }
        }
        let mut by_go: FxHashMap<(u32, u32), Vec<(usize, u32)>> = FxHashMap::default();
        let mut by_gc: FxHashMap<(u32, usize), Vec<(usize, u32)>> = FxHashMap::default();
        for &d in &mos {
            let p = &devs[d].pins;
            for (x, y) in [(p[0], p[2]), (p[2], p[0])] {
                if sup[x as usize] && !sup[y as usize] {
                    by_go.entry((p[1], y)).or_default().push((d, x));
                    let r = croot(&mut cuf, y as usize);
                    by_gc.entry((p[1], r)).or_default().push((d, x));
                }
            }
        }
        let mk_pairs = |lists: Vec<&Vec<(usize, u32)>>| {
            let mut pairs = vec![];
            for list in lists {
                for i in 1..list.len() {
                    if let Some(j) = (0..i).find(|&j| list[j].1 != list[i].1) {
                        pairs.push((list[j].0, list[i].0));
                    }
                }
            }
            pairs
        };
        let pairs = mk_pairs(by_go.values().collect());
        let cc_pairs = mk_pairs(by_gc.values().collect());
        for &(a, b) in &cc_pairs {
            if !uf.union(a, b, 1) {
                stats.conflicts += 1
            }
        }
        // orientation vote: in a complementary pair the stronger device is P (sizing convention,
        // numeric parameter, not a name). Only decides absolute phase, never parity.
        // Exact (inverter-like) pairs vote first; stack pairs only for
        // polarity classes that got no exact vote (stack sizing is less reliable).
        let mut vote: FxHashMap<usize, f64> = FxHashMap::default();
        for (round, list) in [&pairs, &cc_pairs].into_iter().enumerate() {
            let mut add: FxHashMap<usize, f64> = FxHashMap::default();
            for &(a, b) in list {
                let (sa, sb) = (strength(devs[a].w, devs[a].l), strength(devs[b].w, devs[b].l));
                if (sa - sb).abs() < 1e-12 {
                    continue;
                }
                let wider = if sa > sb { a } else { b };
                let (r, par) = uf.find(wider);
                *add.entry(r).or_default() += if par == 0 { 1.0 } else { -1.0 };
            }
            for (r, v) in add {
                if round == 0 || vote.get(&r).copied().unwrap_or(0.0) == 0.0 {
                    vote.insert(r, v);
                }
            }
        }
        // Model-name patterns (user config) override the W/L vote for orientation:
        // one known device fixes its whole polarity class.
        let mut model_memo: FxHashMap<&str, Option<bool>> = FxHashMap::default();
        let known: Vec<Option<bool>> =
            devs.iter().map(|d| *model_memo.entry(&*d.model).or_insert_with(|| cfg.model_is_p(&d.model))).collect();
        let mut mvote: FxHashMap<usize, f64> = FxHashMap::default();
        for &d in &mos {
            if let Some(p) = known[d] {
                let (r, par) = uf.find(d);
                *mvote.entry(r).or_default() += if (par == 0) == p { 1.0 } else { -1.0 };
            }
        }
        for (r, v) in mvote {
            if v != 0.0 {
                vote.insert(r, v);
            }
        }
        if !rail_hint.is_empty() {
            let mut hvote: FxHashMap<usize, f64> = FxHashMap::default();
            for &d in &mos {
                let p = &devs[d].pins;
                let h = [p[3], p[0], p[2]].iter().find_map(|t| rail_hint.get(t).copied());
                if let Some(high) = h {
                    let (r, par) = uf.find(d);
                    *hvote.entry(r).or_default() += if (par == 0) == high { 1.0 } else { -1.0 };
                }
            }
            for (r, v) in hvote {
                if v != 0.0 && vote.get(&r).copied().unwrap_or(0.0) == 0.0 {
                    vote.insert(r, v);
                }
            }
        }
        let mut is_p = vec![None; devs.len()];
        let mut roots = FxHashSet::default();
        for &d in &mos {
            let (r, par) = uf.find(d);
            roots.insert(r);
            let v = vote.get(&r).copied().unwrap_or(0.0);
            stats.votes_for += v.abs();
            let structural = (v != 0.0).then(|| (par == 0) == (v > 0.0));
            if let Some(k) = known[d] {
                stats.model_typed += 1;
                if structural.is_some_and(|s| s != k) {
                    stats.model_mismatch += 1;
                }
            }
            is_p[d] = known[d].or(structural);
            if is_p[d].is_some() {
                stats.typed += 1;
            }
        }
        stats.votes_for /= mos.len().max(1) as f64; // avg |vote| per device, informational
        stats.components = roots.len();

        // ---------------- 2. rail values
        // A device with both channel terminals on supplies (power clamp, power
        // switch, dummy) says nothing about which supply is high: only its bulk
        // votes. Otherwise a level with a few big clamp NMOS from VDD to VSS and
        // one clock buffer read VDD as low (`--hier`), and the clock stopped.
        let mut pc = vec![0i64; nn];
        for &d in &mos {
            if let Some(p) = is_p[d] {
                let (a, b) = (devs[d].pins[0], devs[d].pins[2]);
                let bridge = sup[a as usize] && sup[b as usize] && a != b;
                let terms: &[u32] = if bridge { &devs[d].pins[3..4] } else { &[a, b, devs[d].pins[3]] };
                for &t in terms.iter() {
                    if sup[t as usize] {
                        pc[t as usize] += if p { 1 } else { -1 };
                    }
                }
            }
        }
        let rail: Vec<Option<bool>> =
            (0..nn).map(|n| if sup[n] && pc[n] != 0 { Some(pc[n] > 0) } else { None }).collect();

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
        // `y` is an internal node of a series stack from `x` to a rail (the
        // write stack of a jam latch: storage -[CK]- y -[D]- VSS): the devices
        // drive `x`, they do not pass a value on from it
        let stack_to_rail = |x: u32, y: u32| -> bool {
            let mut seen: Vec<u32> = vec![x, y];
            let mut st = vec![y];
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
                        return true;
                    }
                    if !seen.contains(&z) && seen.len() < 16 {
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
                            // chain here may pass on without any gate reading it)
                            && (read[y as usize]
                                || (hints.box_src.contains(&x)
                                    && !driver[y as usize]
                                    && !flat.top_ports.contains(&x)
                                    && !stack_to_rail(x, y)))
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
                if !stack(far) {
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
            demoted_supplies: demoted,
            static_driver: driver,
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
                    list.push((term(dv.pins[0]), term(dv.pins[2]), strength(dv.w, dv.l), on));
                }
                DevKind::Res => {
                    // between two signal nets: a short; from a rail: a load that
                    // loses to any MOS (CML / resistor-load stages, pull-ups)
                    let (a, b) = (term(dv.pins[0]), term(dv.pins[1]));
                    let g = if matches!((a, b), (T::R(_), _) | (_, T::R(_))) { RES_LOAD } else { 1e9 };
                    list.push((a, b, g, Some(true)))
                }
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
                        _ => {
                            if s1 >= RATIO * s0 {
                                Val::One
                            } else if s0 >= RATIO * s1 {
                                Val::Zero
                            } else {
                                Val::X
                            }
                        }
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
                    s.extend_from_slice(&strength(dv.w, dv.l).to_bits().to_le_bytes());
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

    /// Evaluate one CCC shape from scratch (the expensive part the cache saves).
    fn compute_shape(&self, c: usize) -> Shape {
        let cc = &self.cccs[c];
        let k = cc.inputs.len();
        if k > MAX_CCC_INPUTS {
            let mut edges = vec![];
            for ii in 0..k {
                for oi in 0..cc.outputs.len() {
                    edges.push((ii as u16, oi as u16, Pol::Unk, false));
                }
            }
            return Shape { table: None, edges, z_outs: vec![], self_outs: vec![] };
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
            for &(ii, oi, pol, weak) in &shape.edges {
                edges.push(Edge { from: cc.inputs[ii as usize], to: cc.outputs[oi as usize], pol, weak });
            }
            tables.push(shape.table.clone());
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

    /// Structural analog markers (no names): net carries a capacitor and can float
    /// (a restored logic net with a cap, e.g. a latch node, stays logic), or sits in a
    /// CCC that has a resistor, a diode-connected device, or is too large to tabulate.
    pub fn analog_nets(&self) -> Vec<bool> {
        let nn = self.flat.net_names.len();
        let mut a = vec![false; nn];
        let mut bad_ccc = vec![false; self.cccs.len()];
        for (c, cc) in self.cccs.iter().enumerate() {
            bad_ccc[c] = self.tables[c].is_none()
                // a series resistor (both ends signals: RC filter / delay node);
                // a load resistor from a rail (CML, resistive pull-up) is logic
                || cc.devs.iter().any(|&d| {
                    let dv = &self.flat.devices[d];
                    dv.kind == DevKind::Res && !self.flat.is_supply[dv.pins[0] as usize] && !self.flat.is_supply[dv.pins[1] as usize]
                })
                || cc.devs.iter().any(|&d| {
                    // a literally diode-connected MOS (gate on its own drain/source).
                    // A table-level self-dependence (`self_loops`) is not used: a
                    // cross-coupled pair sharing a non-rail source node (CML latch,
                    // BLSA on LA/LAB, StrongARM) has it too, and is logic storage.
                    let dv = &self.flat.devices[d];
                    dv.kind == DevKind::Mos && (dv.pins[1] == dv.pins[0] || dv.pins[1] == dv.pins[2])
                });
        }
        let mos_only_r = |p: u32| {
            self.ccc_of[p as usize].is_none_or(|c| !self.cccs[c].devs.iter().any(|&d| self.flat.devices[d].kind == DevKind::Mos))
        };
        for d in &self.flat.devices {
            if d.kind == DevKind::Cap {
                let coupled = d.pins.iter().all(|&p| !self.flat.is_supply[p as usize]);
                for &p in &d.pins {
                    // a node only resistors hold, coupled by the capacitor to a
                    // signal (RC differentiator): it follows edges, not its
                    // resistor's rail
                    a[p as usize] |= !self.flat.is_supply[p as usize] && (self.can_be_z[p as usize] || (coupled && mos_only_r(p)));
                }
            }
        }
        for n in 0..nn {
            if let Some(c) = self.ccc_of[n] {
                a[n] |= bad_ccc[c];
            }
        }
        a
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
            if a != b && a != Val::X && b != Val::X {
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
