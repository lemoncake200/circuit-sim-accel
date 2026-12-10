//! Per-master loop summaries for `--cone`.
//!
//! An unclocked loop can still be a clock root: a ring oscillator (a
//! self-refresh timer), or the delay loop of a self-reset one-shot. Both are
//! *odd* loops (an odd number of inversions around the cycle). An even loop is
//! a bistable (SR latch, level shifter) and creates no clock, so the cone does
//! not need to open it.
//!
//! For every master, bottom-up:
//! - small masters (at most [`SMALL_SUBTREE`] devices) are flattened whole; their
//!   signed port-to-port paths (input port -> driven port, even / odd) are kept,
//!   so a parent can see loops that run through them without opening them;
//! - larger masters are built at their own level with children closed, small
//!   children standing in through their paths (loops through larger children are
//!   not followed).
//!
//! `osc` is set when the master's subtree contains an odd loop seen this way.
//! The cone opens every instance whose master has `osc`, so a free oscillator
//! deep in a closed block is reached without a clock leading to it.
//!
//! Summaries depend only on the master's subtree and the config, so they are
//! keyed by a subtree content hash and kept in the `--cache` file: an unchanged
//! master is not rebuilt on the next run.

use crate::analysis::tarjan;
use crate::cache::CccCache;
use crate::cdl::{Library, Open};
use crate::circuit::{Circuit, Pol};
use crate::config::Config;
use crate::cone::SMALL_SUBTREE;
use crate::fx::FxHashMap;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CellSummary {
    /// Some loop in the subtree can be odd (oscillator / self-reset one-shot).
    pub osc: bool,
    /// Small masters only: (input port, driven port, parity mask) where bit 0 =
    /// a non-inverting path exists, bit 1 = an inverting path exists.
    pub paths: Vec<(u16, u16, u8)>,
    /// Every master: (port a, port b) when some signal path leads from a to b
    /// inside (any polarity, through children by their own `reach`).
    pub reach: PortRel,
    /// Supply ports whose rail value is known from the devices inside (port,
    /// high): lets a level built alone orient its polarity classes.
    pub rails: Vec<(u16, bool)>,
    /// Small masters only: ports that are the output of a complete static gate
    /// inside (INV, NAND, AOI ...). A pass device outside on such a net is cut
    /// there (as in a flat build), so the cell need not be expanded for it.
    pub static_out: Vec<u16>,
    /// Small masters only: channel ports whose every device inside is a pass
    /// device to a real signal net (a TG / pass-gate input): cut at the port in
    /// a flat build when a static gate outside drives the net.
    pub pass_in: Vec<u16>,
    /// Every master: ports from which a latch control inside can be reached
    /// (see [`ctrl_reach`]): what a pulse search needs to look at.
    pub ctrl_in: Vec<u16>,
    /// Every master: `reach` pairs whose path passes no loop (storage): what a
    /// pulse search, which stops at storage, can follow (see [`comb_graph`]).
    pub comb_reach: PortRel,
    /// Supply nets of this master (its own, not a child's) used by a MOS whose
    /// rail value no bulk use decides (`Circuit::unknown_rail_gates`).
    pub unknown_gates: Vec<String>,
    /// Every master: channel groups that touch a port (see [`ChanGroup`]).
    pub chan_groups: Vec<ChanGroup>,
    /// Every master: ports that are the output of a complete static gate
    /// inside (a flat build cuts pass devices there).
    pub drv_ports: Vec<u16>,
    /// Every master: (port a, port b) when port a's net is the output of a
    /// static inverter whose input is port b's net (inside, or through a
    /// child's own `inv_ports`): a parent passing both on to another cell
    /// lets that cell hold them apart (EN / ENB), as a flat build does.
    pub inv_ports: Vec<(u16, u16)>,
}

/// Devices of a master joined through its own nets only: not through its
/// ports and not through outputs of complete static gates, where a flat build
/// may cut a channel-connected component (CCC). However the parent connects
/// the ports, the group's devices stay in one CCC of the flat build, so that
/// CCC has at least `internal` distinct gate inputs (plus those of `gates`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ChanGroup {
    /// Ports on a channel terminal of the group's devices.
    pub nodes: Vec<u16>,
    /// Ports on a MOS gate of the group's devices.
    pub gates: Vec<u16>,
    /// Distinct non-supply gate nets of the group that are not ports
    /// (saturating at `u16::MAX`).
    pub internal: u16,
}

/// Groups with the same ports as one: a parent joins them through those
/// ports or keeps all of them apart, so they act alike (512 cells on one bit
/// line are one group). Gate ports are dropped once the inside alone is more
/// than a CCC can tabulate.
fn merge_groups(v: Vec<ChanGroup>) -> Vec<ChanGroup> {
    let mut at: FxHashMap<Vec<u16>, usize> = FxHashMap::default();
    let mut out: Vec<ChanGroup> = vec![];
    for g in v {
        match at.get(&g.nodes) {
            Some(&i) => {
                let o = &mut out[i];
                o.internal = o.internal.saturating_add(g.internal);
                o.gates.extend(g.gates);
            }
            None => {
                at.insert(g.nodes.clone(), out.len());
                out.push(g);
            }
        }
    }
    for g in &mut out {
        g.gates.sort_unstable();
        g.gates.dedup();
        if g.internal as usize > crate::circuit::MAX_CCC_INPUTS {
            g.gates = vec![];
        }
    }
    out
}

/// A channel group of one level (see [`level_groups`]), in the level's nets.
pub struct LevelGroup {
    /// Non-supply nets on a channel terminal, except static gate outputs.
    pub nodes: Vec<u32>,
    /// Non-supply gate nets of the level's devices and of the children's groups.
    pub gates: Vec<u32>,
    /// Gate inputs counted inside closed children (their groups' `internal`).
    pub inside: u32,
    /// Holds a closed child's group.
    pub has_child: bool,
}

/// Channel groups of a level: its devices and its closed children's
/// [`ChanGroup`]s joined through nets that are neither supplies, static gate
/// outputs (of the level or of a child, `drv_ports`) nor `bound` nets. Also
/// returns which nets are static gate outputs.
pub fn level_groups(ckt: &Circuit, sums: &FxHashMap<String, CellSummary>, bound: &dyn Fn(u32) -> bool) -> (Vec<LevelGroup>, Vec<bool>) {
    use crate::cdl::DevKind;
    let f = &ckt.flat;
    let nn = f.net_names.len();
    let sup = |n: u32| f.is_supply.get(n as usize).copied().unwrap_or(false);
    let mut driver: Vec<bool> = (0..nn).map(|n| ckt.static_driver.get(n).copied().unwrap_or(false)).collect();
    for &i in &f.closed {
        let inst = &f.instances[i];
        if let Some(s) = sums.get(&inst.master) {
            for &k in &s.drv_ports {
                if let Some(&(_, p)) = inst.ports.get(k as usize) {
                    driver[p as usize] = true;
                }
            }
        }
    }
    // items: devices with a channel, then closed children's groups
    let nd = f.devices.len();
    let mut kids: Vec<(usize, &ChanGroup)> = vec![];
    for &i in &f.closed {
        if let Some(s) = sums.get(&f.instances[i].master) {
            kids.extend(s.chan_groups.iter().map(|g| (i, g)));
        }
    }
    let mut uf: Vec<u32> = (0..(nn + nd + kids.len()) as u32).collect();
    fn root(u: &mut [u32], mut x: u32) -> u32 {
        while u[x as usize] != x {
            u[x as usize] = u[u[x as usize] as usize];
            x = u[x as usize];
        }
        x
    }
    let join = |n: u32| !sup(n) && !driver[n as usize] && !bound(n);
    let chan = |d: &crate::cdl::Device| -> Option<[u32; 2]> {
        match d.kind {
            DevKind::Mos => Some([d.pins[0], d.pins[2]]),
            DevKind::Res => Some([d.pins[0], d.pins[1]]),
            DevKind::Cap => None,
        }
    };
    let port_net = |i: usize, k: u16| f.instances[i].ports.get(k as usize).map(|x| x.1);
    let union = |uf: &mut Vec<u32>, a: u32, b: u32| {
        let (ra, rb) = (root(uf, a), root(uf, b));
        uf[ra as usize] = rb;
    };
    for (di, d) in f.devices.iter().enumerate() {
        for t in chan(d).into_iter().flatten() {
            if join(t) {
                union(&mut uf, (nn + di) as u32, t);
            }
        }
    }
    for (ki, &(i, g)) in kids.iter().enumerate() {
        for &k in &g.nodes {
            if let Some(t) = port_net(i, k) {
                if join(t) {
                    union(&mut uf, (nn + nd + ki) as u32, t);
                }
            }
        }
    }
    let mut gid: FxHashMap<u32, usize> = FxHashMap::default();
    let mut out: Vec<LevelGroup> = vec![];
    let mut group = |uf: &mut Vec<u32>, item: usize, out: &mut Vec<LevelGroup>| -> usize {
        let r = root(uf, item as u32);
        *gid.entry(r).or_insert_with(|| {
            out.push(LevelGroup { nodes: vec![], gates: vec![], inside: 0, has_child: false });
            out.len() - 1
        })
    };
    for (di, d) in f.devices.iter().enumerate() {
        let Some(ts) = chan(d) else { continue };
        if ts.iter().all(|&t| sup(t)) {
            continue;
        }
        let g = group(&mut uf, nn + di, &mut out);
        for t in ts {
            if !sup(t) && !driver[t as usize] {
                out[g].nodes.push(t);
            }
        }
        if d.kind == DevKind::Mos && !sup(d.pins[1]) {
            out[g].gates.push(d.pins[1]);
        }
    }
    for (ki, &(i, cg)) in kids.iter().enumerate() {
        let g = group(&mut uf, nn + nd + ki, &mut out);
        let lg = &mut out[g];
        lg.has_child = true;
        lg.inside = lg.inside.saturating_add(cg.internal as u32);
        for &k in &cg.nodes {
            if let Some(t) = port_net(i, k) {
                if !sup(t) && !driver[t as usize] {
                    lg.nodes.push(t);
                }
            }
        }
        for &k in &cg.gates {
            if let Some(t) = port_net(i, k) {
                if !sup(t) {
                    lg.gates.push(t);
                }
            }
        }
    }
    for g in &mut out {
        g.nodes.sort_unstable();
        g.nodes.dedup();
        g.gates.sort_unstable();
        g.gates.dedup();
    }
    (out, driver)
}

/// Nets of a level that are surely in an opaque CCC of the flat build (more
/// than [`crate::circuit::MAX_CCC_INPUTS`] inputs): nodes of a channel group
/// that holds a closed child's group and has that many gate inputs that no
/// parent can merge (inside children, or nets of this level that are not
/// `bound`). `bound` nets themselves are not marked (the parent may cut the
/// CCC there). Empty when there are none.
pub fn opaque_hint(ckt: &Circuit, sums: &FxHashMap<String, CellSummary>, bound: &dyn Fn(u32) -> bool, gate_bound: &dyn Fn(u32) -> bool) -> Vec<bool> {
    if !ckt.flat.closed.iter().any(|&i| sums.get(&ckt.flat.instances[i].master).is_some_and(|s| !s.chan_groups.is_empty())) {
        return vec![];
    }
    let (groups, _) = level_groups(ckt, sums, bound);
    // only nets on a closed child's group: a net joined to the group by this
    // level's devices alone (the storage node behind a TG from the opaque
    // net) is analyzed here as a CCC of its own, as before
    let f = &ckt.flat;
    let mut kid = vec![false; f.net_names.len()];
    for &i in &f.closed {
        let inst = &f.instances[i];
        if let Some(s) = sums.get(&inst.master) {
            for g in &s.chan_groups {
                for &k in &g.nodes {
                    if let Some(&(_, p)) = inst.ports.get(k as usize) {
                        kid[p as usize] = true;
                    }
                }
            }
        }
    }
    let mut a: Vec<bool> = vec![];
    for g in groups.iter().filter(|g| g.has_child) {
        let n = g.inside as usize + g.gates.iter().filter(|&&x| !gate_bound(x)).count();
        if n > crate::circuit::MAX_CCC_INPUTS {
            if a.is_empty() {
                a = vec![false; ckt.flat.net_names.len()];
            }
            for &x in &g.nodes {
                if !bound(x) && kid[x as usize] {
                    a[x as usize] = true;
                }
            }
        }
    }
    a
}

/// A relation between the ports of a master (a -> b), kept as groups
/// (inputs, outputs): every input reaches every output. Output ports with the
/// same inputs share a group, so a block whose every input reaches every
/// output (a datapath with a parity tree, a decoder) is one group of
/// inputs + outputs ports, not inputs x outputs pairs. Each output port is in
/// at most one group; both lists sorted; groups sorted (canonical, so equal
/// relations compare equal).
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct PortRel {
    pub groups: Vec<(Vec<u16>, Vec<u16>)>,
}

impl PortRel {
    pub fn from_pairs(pairs: &[(u16, u16)]) -> PortRel {
        PortRel { groups: rel_groups(pairs) }
    }

    /// Number of (a, b) pairs it stands for.
    pub fn pairs_len(&self) -> usize {
        self.groups.iter().map(|(i, o)| i.len() * o.len()).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.groups.is_empty()
    }

    /// Every (a, b) pair: inputs x outputs. Only for small relations.
    pub fn pairs(&self) -> impl Iterator<Item = (u16, u16)> + '_ {
        self.groups.iter().flat_map(|(i, o)| i.iter().flat_map(move |&a| o.iter().map(move |&b| (a, b))))
    }

    /// Ports that reach some port.
    pub fn inputs(&self) -> Vec<u16> {
        let mut v: Vec<u16> = self.groups.iter().flat_map(|g| g.0.iter().copied()).collect();
        v.sort_unstable();
        v.dedup();
        v
    }
}

/// Parity of an edge for loop classification. `Bin` (inverting or not depending
/// on a side input: XOR, the equalizer of a sense amp) and `Unk` (opaque /
/// analog CCC) give no parity: such an edge is left out. Treating it as both
/// would make every sense amp (BL -> BLB is `Bin` through the equalizer) look
/// like an oscillator and open it. Cost: a ring closed only through an XOR or an
/// opaque CCC is not seen.
pub fn pol_mask(p: Pol) -> u8 {
    match p {
        Pol::Pos => 1,
        Pol::Neg => 2,
        Pol::Bin | Pol::Unk => 0,
    }
}

/// Signed graph over nets: node 2n = net n at even parity, 2n+1 = odd parity.
pub struct Signed {
    pub adj: Vec<Vec<u32>>,
}

impl Signed {
    pub fn new(nets: usize) -> Signed {
        Signed { adj: vec![vec![]; 2 * nets] }
    }

    pub fn add(&mut self, a: u32, b: u32, mask: u8) {
        for p in 0..2u32 {
            if mask & 1 != 0 {
                self.adj[(2 * a + p) as usize].push(2 * b + p);
            }
            if mask & 2 != 0 {
                self.adj[(2 * a + p) as usize].push(2 * b + (1 - p));
            }
        }
    }

    /// Visible circuit: CCC edges (not black-box influence) plus the paths of
    /// closed small instances that have a summary.
    pub fn of_circuit(ckt: &Circuit, sums: &FxHashMap<String, CellSummary>) -> Signed {
        let f = &ckt.flat;
        let mut g = Signed::new(f.net_names.len());
        for (i, e) in ckt.edges.iter().enumerate() {
            if !ckt.influence_only[i] && pol_mask(e.pol) != 0 {
                g.add(e.from, e.to, pol_mask(e.pol));
            }
        }
        for &i in &f.closed {
            let inst = &f.instances[i];
            if let Some(cs) = sums.get(&inst.master) {
                for &(a, b, m) in &cs.paths {
                    let (Some(pa), Some(pb)) = (inst.ports.get(a as usize), inst.ports.get(b as usize)) else { continue };
                    if !f.is_supply[pa.1 as usize] && !f.is_supply[pb.1 as usize] {
                        g.add(pa.1, pb.1, m);
                    }
                }
            }
        }
        g
    }

    /// Component of every node, and whether each component is odd (holds both
    /// parities of some net, i.e. contains an odd cycle).
    pub fn odd_components(&self) -> (Vec<u32>, Vec<bool>) {
        let comps = tarjan(&self.adj);
        let mut comp = vec![u32::MAX; self.adj.len()];
        for (k, c) in comps.iter().enumerate() {
            for &x in c {
                comp[x as usize] = k as u32;
            }
        }
        let odd = comps
            .iter()
            .enumerate()
            .map(|(k, c)| c.len() > 1 && c.iter().any(|&x| comp[(x ^ 1) as usize] == k as u32))
            .collect();
        (comp, odd)
    }
}

/// FNV-1a over the master's own text, its children's hashes and a config tag.
pub fn subtree_hashes(lib: &Library, cfg_tag: u64) -> FxHashMap<String, u64> {
    fn visit(lib: &Library, name: &str, tag: u64, memo: &mut FxHashMap<String, u64>, depth: usize) -> u64 {
        if let Some(&h) = memo.get(name) {
            return h;
        }
        let mut h = fnv(tag, lib.own_text(name).as_bytes());
        if depth < 200 {
            for ch in lib.children(name) {
                let c = visit(lib, ch, tag, memo, depth + 1);
                h = fnv(h, &c.to_le_bytes());
            }
        }
        memo.insert(name.to_string(), h);
        h
    }
    let mut memo = FxHashMap::default();
    for n in lib.names() {
        visit(lib, n, cfg_tag, &mut memo, 0);
    }
    memo
}

/// Fold each master's R2 usage bits and supply ports
/// ([`crate::cdl::Library::rail_masks`]), which depend on where it is used, into its subtree hash (children first), so
/// a cached summary is reused only in the same surroundings.
pub fn mix_rail_masks(lib: &Library, hashes: &mut FxHashMap<String, u64>, masks: &crate::cdl::RailMasks) {
    let mut g: Vec<(&String, &u8)> = masks.global.iter().collect();
    g.sort();
    let mut gh = 0;
    for (n, b) in g {
        gh = fnv(fnv(gh, n.as_bytes()), &[*b]);
    }
    for name in post_order(lib) {
        let Some(&h0) = hashes.get(name) else { continue };
        let mut h = fnv(h0, &gh.to_le_bytes());
        if let Some(v) = masks.ports.get(name) {
            let b: Vec<u8> = v.iter().map(|&x| x as u8).collect();
            h = fnv(h, &b);
        }
        if let Some(t) = masks.nets.get(name) {
            let mut v: Vec<(&String, &u8)> = t.iter().collect();
            v.sort();
            for (n, b) in v {
                h = fnv(fnv(h, n.as_bytes()), &[*b]);
            }
        }
        for ch in lib.children(name) {
            if let Some(&c) = hashes.get(ch) {
                h = fnv(h, &c.to_le_bytes());
            }
        }
        hashes.insert(name.to_string(), h);
    }
}

pub fn fnv(mut h: u64, bytes: &[u8]) -> u64 {
    if h == 0 {
        h = 0xcbf29ce484222325;
    }
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

/// Summaries of every master. `known` holds summaries from an earlier run keyed
/// by subtree hash; reused entries are not rebuilt. Returns the summaries by
/// master name and the number rebuilt.
/// Masters, children before parents (iterative post-order).
fn post_order(lib: &Library) -> Vec<&str> {
    let mut order: Vec<&str> = vec![];
    let mut seen: crate::fx::FxHashSet<&str> = Default::default();
    for root in lib.names() {
        let mut st: Vec<(&str, bool)> = vec![(root.as_str(), false)];
        while let Some((n, done)) = st.pop() {
            if done {
                order.push(n);
                continue;
            }
            if !seen.insert(n) {
                continue;
            }
            st.push((n, true));
            for ch in lib.children(n) {
                if !seen.contains(ch) {
                    st.push((ch, false));
                }
            }
        }
    }
    order
}

/// Spread port rail values through the hierarchy ([`Library::spread_rails`]) and
/// rebuild the summaries of masters that gained a rail (a gate cell that cannot
/// orient its devices alone: equal sizing, current-starved stage), then of their
/// parents while a child's summary changed. Returns the number rebuilt. The
/// result depends on where a cell is used, so it is not cached.
pub fn refine_with_rails(lib: &Library, cfg: &Config, cache: &mut CccCache, sums: &mut FxHashMap<String, CellSummary>, masks: &crate::cdl::RailMasks) -> usize {
    let mut rails: FxHashMap<String, Vec<(u16, bool)>> = sums.iter().map(|(n, s)| (n.clone(), s.rails.clone())).collect();
    lib.spread_rails(&mut rails, masks);
    let mut changed: crate::fx::FxHashSet<String> = Default::default();
    let mut gained: crate::fx::FxHashSet<String> = Default::default();
    for (n, r) in rails {
        if let Some(s) = sums.get_mut(&n) {
            if r.len() > s.rails.len() {
                gained.insert(n);
            }
            s.rails = r;
        }
    }
    if gained.is_empty() {
        return 0;
    }
    let sizes = lib.subtree_sizes();
    let gate_ports = lib.gate_ports();
    let chan_ports = lib.channel_ports();
    let mut rebuilt = 0;
    for name in post_order(lib) {
        if !lib.has(name) || cfg.is_blackbox(name) {
            continue;
        }
        if !gained.contains(name) && !lib.children(name).iter().any(|c| changed.contains(*c)) {
            continue;
        }
        let Some(old) = sums.get(name).cloned() else { continue };
        let mut s = summarize_one(lib, cfg, cache, name, &sizes, &gate_ports, &chan_ports, sums, Some(&old), masks);
        rebuilt += 1;
        for &r in &old.rails {
            if !s.rails.iter().any(|x| x.0 == r.0) {
                s.rails.push(r);
            }
        }
        if s.reach != old.reach || s.osc != old.osc || s.paths != old.paths {
            changed.insert(name.to_string());
        }
        sums.insert(name.to_string(), s);
    }
    rebuilt
}

pub fn summarize(
    lib: &Library,
    cfg: &Config,
    cache: &mut CccCache,
    hashes: &FxHashMap<String, u64>,
    known: &FxHashMap<u64, CellSummary>,
    masks: &crate::cdl::RailMasks,
) -> (FxHashMap<String, CellSummary>, usize) {
    let sizes = lib.subtree_sizes();
    let gate_ports = lib.gate_ports();
    let chan_ports = lib.channel_ports();
    let mut out: FxHashMap<String, CellSummary> = FxHashMap::default();
    let mut built = 0;
    let order = post_order(lib);
    let total = order.len();
    let t0 = std::time::Instant::now();
    let mut last = t0;
    for (done, name) in order.into_iter().enumerate() {
        if !lib.has(name) {
            continue;
        }
        if crate::cone::progress() && last.elapsed().as_secs() >= 10 {
            last = std::time::Instant::now();
            eprintln!(
                "[summary] {done}/{total} masters, {built} built, {:.0} s, now {name}, RSS {} MB",
                t0.elapsed().as_secs_f64(),
                crate::cone::rss_mb().0
            );
        }
        if let Some(s) = hashes.get(name).and_then(|h| known.get(h)) {
            out.insert(name.to_string(), s.clone());
            continue;
        }
        let s = if cfg.is_blackbox(name) {
            CellSummary::default()
        } else {
            built += 1;
            let t = std::time::Instant::now();
            let s = summarize_one(lib, cfg, cache, name, &sizes, &gate_ports, &chan_ports, &out, None, masks);
            if crate::cone::progress() && t.elapsed().as_secs_f64() >= 2.0 {
                eprintln!(
                    "[summary] slow master {name}: {:.1} s, {} ports, {} reach pairs, subtree {} devices",
                    t.elapsed().as_secs_f64(),
                    lib.ports_of(name),
                    s.reach.pairs_len(),
                    sizes.get(name).copied().unwrap_or(0)
                );
            }
            s
        };
        out.insert(name.to_string(), s);
    }
    (out, built)
}

#[allow(clippy::too_many_arguments)]
fn summarize_one(
    lib: &Library,
    cfg: &Config,
    cache: &mut CccCache,
    name: &str,
    sizes: &FxHashMap<String, u64>,
    gate_ports: &FxHashMap<String, Vec<bool>>,
    chan_ports: &FxHashMap<String, Vec<bool>>,
    sums: &FxHashMap<String, CellSummary>,
    own: Option<&CellSummary>,
    masks: &crate::cdl::RailMasks,
) -> CellSummary {
    let small = sizes.get(name).is_some_and(|&n| n <= SMALL_SUBTREE);
    let port_sup = masks.ports.get(name).map(Vec::as_slice);
    let flat = if small {
        lib.flatten_level(Some(name), cfg, &|_, _, _| Open::All, port_sup)
    } else {
        lib.flatten_level(Some(name), cfg, &|_, _, _| Open::No, port_sup)
    };
    let Ok(flat) = flat else { return CellSummary::default() };
    let hints = level_hints(&flat, sums, own, chan_ports, masks, Some(name));
    let ckt = Circuit::build_hinted(flat, cfg, cache, &hints);
    let unknown_gates: Vec<String> =
        ckt.unknown_rail_gates.iter().map(|&n| ckt.flat.name(n)).filter(|n| !n.contains('/')).map(str::to_string).collect();
    let g = Signed::of_circuit(&ckt, sums);
    let (_, odd) = g.odd_components();
    let f = &ckt.flat;
    let mut osc = odd.iter().any(|&o| o);
    for &i in &f.closed {
        osc |= sums.get(&f.instances[i].master).is_some_and(|s| s.osc);
    }
    let reach = port_reach_pairs(&ckt, sums);
    let comb_reach = port_pairs(&ckt, &comb_graph(&ckt, sums));
    let cr = ctrl_reach(&ckt, sums, &[]);
    let ctrl_in: Vec<u16> =
        f.top_ports.iter().enumerate().filter(|&(_, &n)| !f.is_supply[n as usize] && cr[n as usize]).map(|(k, _)| k as u16).collect();
    let mut rails: Vec<(u16, bool)> = vec![];
    for (k, &n) in ckt.flat.top_ports.iter().enumerate() {
        if let Some(h) = ckt.rail[n as usize].or_else(|| hints.rails.get(&n).copied()) {
            rails.push((k as u16, h));
        }
    }
    // channel groups touching a port, for the parents
    let is_port = {
        let mut v = vec![false; f.net_names.len()];
        for &n in &f.top_ports {
            v[n as usize] = true;
        }
        v
    };
    let (groups, driver) = level_groups(&ckt, sums, &|n| is_port[n as usize]);
    let mut port_idx: FxHashMap<u32, Vec<u16>> = FxHashMap::default();
    for (k, &n) in f.top_ports.iter().enumerate() {
        port_idx.entry(n).or_default().push(k as u16);
    }
    let ports_of = |n: u32| port_idx.get(&n).into_iter().flatten().copied();
    let mut chan_groups = vec![];
    // a gate net inside counts for one group only: groups the parent joins
    // later would count it twice (the select inverter of a mux read by both
    // of its TGs)
    let mut counted: crate::fx::FxHashSet<u32> = crate::fx::FxHashSet::default();
    for g in &groups {
        let mut nodes: Vec<u16> = g.nodes.iter().filter(|&&n| is_port[n as usize]).flat_map(|&n| ports_of(n)).collect();
        nodes.sort_unstable();
        if nodes.is_empty() {
            continue;
        }
        let gates: Vec<u16> = g.gates.iter().filter(|&&n| is_port[n as usize]).flat_map(|&n| ports_of(n)).collect();
        let own = g.gates.iter().filter(|&&n| !is_port[n as usize] && counted.insert(n)).count() as u32;
        let internal = g.inside.saturating_add(own).min(u16::MAX as u32) as u16;
        chan_groups.push(ChanGroup { nodes, gates, internal });
    }
    let chan_groups = merge_groups(chan_groups);
    let drv_ports: Vec<u16> =
        f.top_ports.iter().enumerate().filter(|&(_, &n)| !f.is_supply[n as usize] && driver[n as usize]).map(|(k, _)| k as u16).collect();
    let inv_ports = inverse_ports(&ckt, sums);
    let mut paths = vec![];
    if small {
        let (Some(gp), Some(cp)) = (gate_ports.get(name), chan_ports.get(name)) else { return CellSummary { osc, paths, reach, rails, ctrl_in, comb_reach, unknown_gates, chan_groups, drv_ports, inv_ports, ..Default::default() } };
        let port = |k: usize| f.top_ports.get(k).copied().filter(|&n| !f.is_supply[n as usize]);
        let mut seen = vec![false; g.adj.len()];
        for (a, _) in gp.iter().enumerate().filter(|(_, &y)| y) {
            let Some(na) = port(a) else { continue };
            seen.iter_mut().for_each(|x| *x = false);
            let mut st = vec![2 * na];
            seen[(2 * na) as usize] = true;
            while let Some(v) = st.pop() {
                for &w in &g.adj[v as usize] {
                    if !seen[w as usize] {
                        seen[w as usize] = true;
                        st.push(w);
                    }
                }
            }
            for (b, _) in cp.iter().enumerate().filter(|(_, &y)| y) {
                let Some(nb) = port(b) else { continue };
                if nb == na {
                    continue;
                }
                let m = seen[(2 * nb) as usize] as u8 | (seen[(2 * nb + 1) as usize] as u8) << 1;
                if m != 0 {
                    paths.push((a as u16, b as u16, m));
                }
            }
        }
    }
    let mut static_out = vec![];
    let mut pass_in = vec![];
    if small {
        let nn = f.net_names.len();
        let mut chan: Vec<Vec<u32>> = vec![vec![]; nn];
        for d in &f.devices {
            let (a, b) = match d.kind {
                crate::cdl::DevKind::Mos => (d.pins[0], d.pins[2]),
                crate::cdl::DevKind::Res => (d.pins[0], d.pins[1]),
                crate::cdl::DevKind::Cap => continue,
            };
            chan[a as usize].push(b);
            chan[b as usize].push(a);
        }
        let is_top = |n: u32| f.top_ports.contains(&n);
        let stack = |n: u32| !f.is_supply[n as usize] && !ckt.gate_used[n as usize] && !is_top(n) && chan[n as usize].len() <= 2;
        let drv = |n: u32| ckt.static_driver.get(n as usize).copied().unwrap_or(false);
        for (k, &n) in f.top_ports.iter().enumerate() {
            if f.is_supply[n as usize] {
                continue;
            }
            if drv(n) {
                static_out.push(k as u16);
            } else if !chan[n as usize].is_empty()
                && chan[n as usize].iter().all(|&y| y != n && !f.is_supply[y as usize] && !stack(y) && !drv(y) && !is_top(y))
            {
                pass_in.push(k as u16);
            }
        }
    }
    CellSummary { osc, paths, reach, rails, static_out, pass_in, ctrl_in, comb_reach, unknown_gates, chan_groups, drv_ports, inv_ports }
}

/// Net pairs (a, b) of a level where a is the static inverse of b: the output
/// of a one-input static inverter CCC whose input is b, a closed child's
/// `inv_ports` pair, or one given from outside (`Circuit::ext_inv`).
pub fn inverse_nets(ckt: &Circuit, sums: &FxHashMap<String, CellSummary>) -> Vec<(u32, u32)> {
    let mut out: Vec<(u32, u32)> = ckt.ext_inv.clone();
    for (c, cc) in ckt.cccs.iter().enumerate() {
        if cc.inputs.len() != 1 {
            continue;
        }
        for &o in &cc.outputs {
            if ckt.is_static_inverter(c, o) {
                out.push((o, cc.inputs[0]));
            }
        }
    }
    out.extend(child_inverse_nets(&ckt.flat, sums));
    out.sort_unstable();
    out.dedup();
    out
}

/// The closed children's `inv_ports` pairs of a level, as nets.
pub fn child_inverse_nets(f: &crate::cdl::Flat, sums: &FxHashMap<String, CellSummary>) -> Vec<(u32, u32)> {
    let mut out = vec![];
    for &i in &f.closed {
        let inst = &f.instances[i];
        let Some(s) = sums.get(&inst.master) else { continue };
        for &(a, b) in &s.inv_ports {
            if let (Some(&(_, na)), Some(&(_, nb))) = (inst.ports.get(a as usize), inst.ports.get(b as usize)) {
                if na != nb && !f.is_supply[na as usize] && !f.is_supply[nb as usize] {
                    out.push((na, nb));
                }
            }
        }
    }
    out
}

/// [`CellSummary::inv_ports`] of a level.
fn inverse_ports(ckt: &Circuit, sums: &FxHashMap<String, CellSummary>) -> Vec<(u16, u16)> {
    let f = &ckt.flat;
    let mut port_of: FxHashMap<u32, u16> = FxHashMap::default();
    for (k, &n) in f.top_ports.iter().enumerate().rev() {
        if !f.is_supply[n as usize] {
            port_of.insert(n, k as u16);
        }
    }
    let mut v: Vec<(u16, u16)> =
        inverse_nets(ckt, sums).into_iter().filter_map(|(a, b)| Some((*port_of.get(&a)?, *port_of.get(&b)?))).collect();
    v.sort_unstable();
    v.dedup();
    v
}

/// Nets of a level from which a latch control can be reached (forward along
/// signal edges and children's `reach` pairs). Controls are:
/// - gates of the devices of a CCC that holds a net of a loop, when the gate
///   is not on that loop (CK / CKB of a TG latch; not its D, a channel input);
/// - ports of a closed child on a loop that reach the loop inside the child,
///   are not on the loop and are not plain pass inputs (SR latch of NAND cells);
/// - ports of closed children in their `ctrl_in`;
/// - the ports `out` of the level (they reach a control outside).
///
/// Any loop counts (a level shifter or keeper too): a superset of the latches
/// that end up clocked. Only a pulse made on such a net can control a latch.
pub fn ctrl_reach(ckt: &Circuit, sums: &FxHashMap<String, CellSummary>, out: &[u16]) -> Vec<bool> {
    let f = &ckt.flat;
    let nn = f.net_names.len();
    let sup = &f.is_supply;
    let adj = reach_graph(ckt, sums);
    let mut comp = vec![u32::MAX; adj.len()];
    for (k, c) in crate::analysis::tarjan(&adj).iter().enumerate() {
        if c.len() > 1 {
            for &x in c {
                comp[x as usize] = k as u32;
            }
        }
    }
    let mut target = vec![false; nn];
    let mut seen_ccc = vec![false; ckt.cccs.len()];
    for n in 0..nn {
        let c = comp[n];
        if c == u32::MAX {
            continue;
        }
        let Some(k) = ckt.ccc_of[n] else { continue };
        if seen_ccc[k] {
            continue;
        }
        seen_ccc[k] = true;
        for &d in &ckt.cccs[k].devs {
            let dv = &f.devices[d];
            if dv.kind == crate::cdl::DevKind::Mos {
                let g = dv.pins[1] as usize;
                if !sup[g] && comp[g] != c {
                    target[g] = true;
                }
            }
        }
    }
    for &i in &f.closed {
        let inst = &f.instances[i];
        let Some(s) = sums.get(&inst.master) else { continue };
        for &k in &s.ctrl_in {
            if let Some(&(_, p)) = inst.ports.get(k as usize) {
                if !sup[p as usize] {
                    target[p as usize] = true;
                }
            }
        }
        // an input reaching a port on a loop of another component: the
        // distinct loop components of a group's outputs decide it (two or more:
        // every input is outside one of them)
        for (ins, outs) in &s.reach.groups {
            let (mut c1, mut many) = (u32::MAX, false);
            for &b in outs {
                let Some(&(_, pb)) = inst.ports.get(b as usize) else { continue };
                let cb = comp[pb as usize];
                if cb == u32::MAX || cb == c1 {
                    continue;
                }
                if c1 == u32::MAX {
                    c1 = cb;
                } else {
                    many = true;
                    break;
                }
            }
            if c1 == u32::MAX {
                continue;
            }
            for &a in ins {
                let Some(&(_, pa)) = inst.ports.get(a as usize) else { continue };
                if (many || comp[pa as usize] != c1) && !sup[pa as usize] && !s.pass_in.contains(&a) {
                    target[pa as usize] = true;
                }
            }
        }
    }
    for &k in out {
        if let Some(&p) = f.top_ports.get(k as usize) {
            if !sup[p as usize] {
                target[p as usize] = true;
            }
        }
    }
    // backward from the controls
    let mut radj: Vec<Vec<u32>> = vec![vec![]; adj.len()];
    for (a, v) in adj.iter().enumerate() {
        for &b in v {
            radj[b as usize].push(a as u32);
        }
    }
    let mut st: Vec<u32> = (0..nn as u32).filter(|&n| target[n as usize]).collect();
    let mut seen = target;
    seen.resize(adj.len(), false);
    while let Some(v) = st.pop() {
        for &w in &radj[v as usize] {
            if !seen[w as usize] {
                seen[w as usize] = true;
                st.push(w);
            }
        }
    }
    seen
}

/// Everything a level built alone knows from its closed children (and from its
/// own master's summary `own`, for its ports).
pub fn level_hints(
    flat: &crate::cdl::Flat,
    sums: &FxHashMap<String, CellSummary>,
    own: Option<&CellSummary>,
    chan_ports: &FxHashMap<String, Vec<bool>>,
    masks: &crate::cdl::RailMasks,
    master: Option<&str>,
) -> crate::circuit::Hints {
    let mut h = crate::circuit::Hints {
        rails: rail_hint(flat, sums, own),
        rail_use: rail_use_hint(flat, masks, master),
        driven: box_driven(flat, chan_ports),
        ..Default::default()
    };
    for &i in &flat.closed {
        let inst = &flat.instances[i];
        let (Some(cp), s) = (chan_ports.get(&inst.master), sums.get(&inst.master)) else { continue };
        for (k, &(_, p)) in inst.ports.iter().enumerate() {
            if cp.get(k).copied().unwrap_or(false) && !flat.is_supply[p as usize] && !s.is_some_and(|s| s.pass_in.contains(&(k as u16))) {
                h.box_src.insert(p);
            }
        }
    }
    h
}

/// R2 usage bits of a level's supply nets from the whole netlist (see
/// [`crate::cdl::Library::rail_masks`]); `master` is the level's
/// (`None` = outside any subckt).
pub fn rail_use_hint(flat: &crate::cdl::Flat, masks: &crate::cdl::RailMasks, master: Option<&str>) -> FxHashMap<u32, u8> {
    let mut out: FxHashMap<u32, u8> = FxHashMap::default();
    if masks.nets.is_empty() && masks.global.is_empty() {
        return out;
    }
    let inst: FxHashMap<&str, &str> = flat.instances.iter().map(|i| (i.path.as_str(), i.master.as_str())).collect();
    for (n, name) in flat.net_names.iter().enumerate() {
        if flat.is_supply[n] {
            if let Some(b) = masks.of(master, &inst, name) {
                out.insert(n as u32, b);
            }
        }
    }
    out
}

/// Nets on a channel port of a closed child (driven from inside it).
pub fn box_driven(flat: &crate::cdl::Flat, chan_ports: &FxHashMap<String, Vec<bool>>) -> crate::fx::FxHashSet<u32> {
    let mut v = crate::fx::FxHashSet::default();
    for &i in &flat.closed {
        let inst = &flat.instances[i];
        if let Some(cp) = chan_ports.get(&inst.master) {
            for (k, &(_, p)) in inst.ports.iter().enumerate() {
                if cp.get(k).copied().unwrap_or(false) && !flat.is_supply[p as usize] {
                    v.insert(p);
                }
            }
        }
    }
    v
}

/// Rail values of a level's supply nets from its closed children's summaries
/// (and from `own`, the summary of the level's master, for its ports).
pub fn rail_hint(flat: &crate::cdl::Flat, sums: &FxHashMap<String, CellSummary>, own: Option<&CellSummary>) -> FxHashMap<u32, bool> {
    let mut h: FxHashMap<u32, bool> = FxHashMap::default();
    for &i in &flat.closed {
        let inst = &flat.instances[i];
        if let Some(s) = sums.get(&inst.master) {
            for &(k, high) in &s.rails {
                if let Some(&(_, n)) = inst.ports.get(k as usize) {
                    if flat.is_supply[n as usize] {
                        h.insert(n, high);
                    }
                }
            }
        }
    }
    if let Some(s) = own {
        for &(k, high) in &s.rails {
            if let Some(&n) = flat.top_ports.get(k as usize) {
                h.insert(n, high);
            }
        }
    }
    h
}

/// Unsigned influence graph of the visible circuit: CCC edges of any polarity
/// (black-box influence included) and the `reach` pairs of closed instances.
pub fn reach_graph(ckt: &Circuit, sums: &FxHashMap<String, CellSummary>) -> Vec<Vec<u32>> {
    let f = &ckt.flat;
    let mut adj: Vec<Vec<u32>> = vec![vec![]; f.net_names.len()];
    for e in &ckt.edges {
        adj[e.from as usize].push(e.to);
    }
    // a CCC with a MOS of unknown polarity (a cell built alone whose classes
    // nothing orients: NAND2 with meaningless model names) evaluates to X and
    // gets no edges; which input reaches which output does not depend on the
    // polarity, so take every input to every output
    for cc in &ckt.cccs {
        if cc.devs.iter().any(|&d| f.devices[d].kind == crate::cdl::DevKind::Mos && ckt.is_p[d].is_none()) {
            for &i in &cc.inputs {
                for &o in &cc.outputs {
                    if i != o && !adj[i as usize].contains(&o) {
                        adj[i as usize].push(o);
                    }
                }
            }
        }
    }
    for &i in &f.closed {
        let inst = &f.instances[i];
        if let Some(cs) = sums.get(&inst.master) {
            if cs.reach.pairs_len() <= SMALL_REL {
                for (a, b) in cs.reach.pairs() {
                    let (Some(pa), Some(pb)) = (inst.ports.get(a as usize), inst.ports.get(b as usize)) else { continue };
                    if !f.is_supply[pa.1 as usize] && !f.is_supply[pb.1 as usize] {
                        adj[pa.1 as usize].push(pb.1);
                    }
                }
                continue;
            }
            add_rel(&mut adj, inst, &cs.reach.groups, |n| !f.is_supply[n as usize]);
        }
    }
    adj
}

/// A child relation of at most this many pairs goes into a graph as pairs.
const SMALL_REL: usize = 256;

/// A port relation (pairs) grouped: output ports with the same input ports
/// together, (inputs, outputs) meaning every input to every output.
pub fn rel_groups(pairs: &[(u16, u16)]) -> Vec<(Vec<u16>, Vec<u16>)> {
    let mut ins_of: FxHashMap<u16, Vec<u16>> = FxHashMap::default();
    for &(a, b) in pairs {
        ins_of.entry(b).or_default().push(a);
    }
    let mut by_ins: FxHashMap<Vec<u16>, Vec<u16>> = FxHashMap::default();
    for (b, mut ins) in ins_of {
        ins.sort_unstable();
        ins.dedup();
        by_ins.entry(ins).or_default().push(b);
    }
    let mut g: Vec<(Vec<u16>, Vec<u16>)> = by_ins
        .into_iter()
        .map(|(i, mut o)| {
            o.sort_unstable();
            (i, o)
        })
        .collect();
    g.sort();
    g
}

/// A closed instance's port relation into a net graph: as pairs, or for a
/// large group (a decoder or bus cell: every input to every output) through
/// one extra node appended to the graph, so the graph grows with the ports,
/// not with inputs x outputs. Nodes past the level's nets are such hubs.
fn add_rel(adj: &mut Vec<Vec<u32>>, inst: &crate::cdl::Instance, groups: &[(Vec<u16>, Vec<u16>)], ok: impl Fn(u32) -> bool) {
    let net = |k: u16| inst.ports.get(k as usize).map(|p| p.1).filter(|&n| ok(n));
    for (ins, outs) in groups {
        let mut i: Vec<u32> = ins.iter().filter_map(|&a| net(a)).collect();
        let mut o: Vec<u32> = outs.iter().filter_map(|&b| net(b)).collect();
        i.sort_unstable();
        i.dedup();
        o.sort_unstable();
        o.dedup();
        if i.is_empty() || o.is_empty() {
            continue;
        }
        // a net both an input and an output (two ports on one net) would reach
        // itself through a hub: pairs then
        if i.len() * o.len() <= 2 * (i.len() + o.len()) + 8 || i.iter().any(|x| o.binary_search(x).is_ok()) {
            for &a in &i {
                adj[a as usize].extend(o.iter().copied().filter(|&b| b != a));
            }
        } else {
            let h = adj.len() as u32;
            adj.push(vec![]);
            for &a in &i {
                adj[a as usize].push(h);
            }
            adj[h as usize] = o;
        }
    }
}

/// Nets reachable from `seeds` in `adj`.
pub fn reachable(adj: &[Vec<u32>], seeds: impl IntoIterator<Item = u32>) -> Vec<bool> {
    let mut seen = vec![false; adj.len()];
    let mut st: Vec<u32> = vec![];
    for s in seeds {
        if !seen[s as usize] {
            seen[s as usize] = true;
            st.push(s);
        }
    }
    while let Some(v) = st.pop() {
        for &w in &adj[v as usize] {
            if !seen[w as usize] {
                seen[w as usize] = true;
                st.push(w);
            }
        }
    }
    seen
}

fn port_reach_pairs(ckt: &Circuit, sums: &FxHashMap<String, CellSummary>) -> PortRel {
    port_pairs(ckt, &reach_graph(ckt, sums))
}

/// The signal graph of a level for a search that stops at storage, as a flat
/// pulse search does: level edges and children's `comb_reach` pairs, with
/// every net on a loop (of the full [`reach_graph`]) left out.
pub fn comb_graph(ckt: &Circuit, sums: &FxHashMap<String, CellSummary>) -> Vec<Vec<u32>> {
    let f = &ckt.flat;
    let nn = f.net_names.len();
    let full = reach_graph(ckt, sums);
    let mut on_loop = vec![false; full.len()];
    for c in crate::analysis::tarjan(&full) {
        if c.len() > 1 {
            for x in c {
                on_loop[x as usize] = true;
            }
        }
    }
    let mut adj: Vec<Vec<u32>> = vec![vec![]; nn];
    let mut add = |a: u32, b: u32| {
        if a != b && !on_loop[a as usize] && !on_loop[b as usize] {
            adj[a as usize].push(b);
        }
    };
    for e in &ckt.edges {
        add(e.from, e.to);
    }
    for cc in &ckt.cccs {
        if cc.devs.iter().any(|&d| f.devices[d].kind == crate::cdl::DevKind::Mos && ckt.is_p[d].is_none()) {
            for &i in &cc.inputs {
                for &o in &cc.outputs {
                    add(i, o);
                }
            }
        }
    }
    for &i in &f.closed {
        let inst = &f.instances[i];
        if let Some(cs) = sums.get(&inst.master) {
            if cs.comb_reach.pairs_len() <= SMALL_REL {
                for (a, b) in cs.comb_reach.pairs() {
                    let (Some(pa), Some(pb)) = (inst.ports.get(a as usize), inst.ports.get(b as usize)) else { continue };
                    let (x, y) = (pa.1, pb.1);
                    if x != y && !f.is_supply[x as usize] && !f.is_supply[y as usize] && !on_loop[x as usize] && !on_loop[y as usize] {
                        adj[x as usize].push(y);
                    }
                }
                continue;
            }
            add_rel(&mut adj, inst, &cs.comb_reach.groups, |n| !f.is_supply[n as usize] && !on_loop[n as usize]);
        }
    }
    for v in &mut adj {
        v.sort_unstable();
        v.dedup();
    }
    adj
}

/// (port a, port b) pairs with a path from a to b in `adj`.
///
/// Bit-parallel over the condensation (strongly connected components in
/// topological order): 64 source ports per sweep, so a master with thousands
/// of ports over a large level costs ports/64 passes over the graph, not one
/// search per port (which grew as ports x reachable nets).
fn port_pairs(ckt: &Circuit, adj: &[Vec<u32>]) -> PortRel {
    let f = &ckt.flat;
    let ports: Vec<(u16, u32)> =
        f.top_ports.iter().enumerate().filter(|(_, &n)| !f.is_supply[n as usize]).map(|(k, &n)| (k as u16, n)).collect();
    let srcs: Vec<(u16, u32)> = ports.iter().copied().filter(|&(_, n)| !adj[n as usize].is_empty()).collect();
    if srcs.is_empty() {
        return PortRel::default();
    }
    // components in reverse topological order (sinks first)
    let comps = crate::analysis::tarjan(adj);
    let nc = comps.len();
    let mut comp = vec![0u32; adj.len()];
    for (c, vs) in comps.iter().enumerate() {
        for &v in vs {
            comp[v as usize] = c as u32;
        }
    }
    // successor components, each listed once per component
    let mut succ: Vec<Vec<u32>> = vec![vec![]; nc];
    for (c, vs) in comps.iter().enumerate() {
        let s = &mut succ[c];
        for &v in vs {
            for &w in &adj[v as usize] {
                let d = comp[w as usize];
                if d as usize != c {
                    s.push(d);
                }
            }
        }
        s.sort_unstable();
        s.dedup();
    }
    drop(comps);
    // per target port: the source ports reaching it, as a bit set
    let words = srcs.len().div_ceil(64);
    let mut from: Vec<u64> = vec![0; ports.len() * words];
    let mut src_at: FxHashMap<u32, Vec<usize>> = FxHashMap::default();
    for (i, &(_, n)) in srcs.iter().enumerate() {
        src_at.entry(n).or_default().push(i);
    }
    let mut mask = vec![0u64; nc];
    for (w, chunk) in srcs.chunks(64).enumerate() {
        mask.iter_mut().for_each(|m| *m = 0);
        for (bit, &(_, n)) in chunk.iter().enumerate() {
            mask[comp[n as usize] as usize] |= 1u64 << bit;
        }
        // topological order: sources (high index) first
        for c in (0..nc).rev() {
            let m = mask[c];
            if m != 0 {
                for &d in &succ[c] {
                    mask[d as usize] |= m;
                }
            }
        }
        for (t, &(_, nb)) in ports.iter().enumerate() {
            let mut m = mask[comp[nb as usize] as usize];
            // a port does not reach the ports on its own net
            for &i in src_at.get(&nb).into_iter().flatten() {
                if i / 64 == w {
                    m &= !(1u64 << (i % 64));
                }
            }
            from[t * words + w] = m;
        }
    }
    // output ports with the same source set share a group
    let mut by_set: FxHashMap<&[u64], Vec<u16>> = FxHashMap::default();
    for (t, &(b, _)) in ports.iter().enumerate() {
        let set = &from[t * words..(t + 1) * words];
        if set.iter().any(|&x| x != 0) {
            by_set.entry(set).or_default().push(b);
        }
    }
    let mut groups: Vec<(Vec<u16>, Vec<u16>)> = by_set
        .into_iter()
        .map(|(set, mut outs)| {
            let mut ins = vec![];
            for (w, &x) in set.iter().enumerate() {
                let mut m = x;
                while m != 0 {
                    ins.push(srcs[w * 64 + m.trailing_zeros() as usize].0);
                    m &= m - 1;
                }
            }
            ins.sort_unstable();
            outs.sort_unstable();
            (ins, outs)
        })
        .collect();
    groups.sort();
    PortRel { groups }
}
