//! Analog region and its boundary, from the user's choice of target cell and latches.
//!
//! Definitions (structural only, no names):
//!
//! * **Target**: one instance path `T`. All devices under `T` run analog.
//! * **Nearest latches** (the suggestion): walk the signed net graph of latchfind
//!   backward from `T`'s inputs and forward from `T`'s outputs; the first storage
//!   core met on each path is a nearest latch. Walks stop at clock-like nets
//!   (clocks always come from the digital side) and never re-enter `T`.
//! * **Region**: `T` plus every net on a signal path *from a chosen before-latch to
//!   `T`* and *from `T` to a chosen after-latch*. Computed as the intersection of a
//!   backward cone from `T` and a forward cone from the before-latches (and the
//!   mirror for the after side). Side logic that feeds the path from elsewhere is
//!   not pulled in: it stays digital and its nets become `to_analog` boundaries.
//!   Choosing a latch further away than the nearest one pulls the latches in
//!   between (and their logic) into the analog region.
//! * **Latch side**: with `LatchSide::Mls` (default) the chosen latches stay digital
//!   and the cut is at their storage nets; with `LatchSide::Analog` they run analog too.
//! * **Analog instances**: every device of the region is lifted to the cell that
//!   contains it (its parent instance), because AMS swaps whole instances between
//!   SPICE and Verilog. Instances below another analog instance are dropped.
//! * **Boundary nets**: non-supply nets touched by analog devices and by digital
//!   devices or a TOP port. Direction comes from where the net's drivers are: the
//!   devices of the net's channel-connected component that have a channel pin on
//!   a supply (pull-up / pull-down stacks), so a transmission gate inside the
//!   analog cell does not count as a driver of its input.

use std::collections::{BTreeMap, BTreeSet, HashSet, VecDeque};

use serde::{Deserialize, Serialize};

use crate::session::{parent, under, PinRole, Session};

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LatchSide {
    /// Chosen latches stay in the MLS (Verilog) part; the cut is at their storage nets.
    #[default]
    Mls,
    /// Chosen latches run analog together with the target.
    Analog,
}

/// The user's partition choice.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Plan {
    /// Instance path of the target cell (runs analog).
    pub target: String,
    /// Latch ids (from `Summary::latches`) on the input side of the target.
    #[serde(default)]
    pub latches_before: Vec<String>,
    /// Latch ids on the output side of the target.
    #[serde(default)]
    pub latches_after: Vec<String>,
    #[serde(default)]
    pub latch_side: LatchSide,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Suggestion {
    pub target: String,
    /// Nearest storage cores upstream of the target inputs.
    pub before: Vec<String>,
    /// Nearest storage cores downstream of the target outputs.
    pub after: Vec<String>,
    /// Clock-like nets reached (they enter the region from the digital side).
    pub clocks: Vec<String>,
    /// TOP ports reached without meeting a latch (open paths).
    pub top_ports: Vec<String>,
    /// Black-box instances (not flattened) met on the way; walks stop at their
    /// ports, so a latch behind one is not suggested.
    pub black_boxes: Vec<String>,
    pub target_inputs: Vec<String>,
    pub target_outputs: Vec<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum Dir {
    /// Driven by the digital (MLS) side, read by analog: d2a.
    ToAnalog,
    /// Driven by analog, read by the digital side: a2d.
    FromAnalog,
    /// Drivers on both sides.
    Bidir,
    /// No driver found on either side.
    Undriven,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BoundaryNet {
    pub net: String,
    pub dir: Dir,
    /// Clock-like net (from latchfind's clock tree).
    pub clock: bool,
    /// Storage net of this latch.
    pub latch: Option<String>,
    pub top_port: bool,
    /// Analog instances that touch this net.
    pub insts: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SupplyNet {
    pub net: String,
    /// "high", "low", or "" when latchfind could not tell.
    pub rail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Partition {
    pub plan: Plan,
    /// Instance paths that run analog (SPICE), outermost only, sorted.
    pub analog_insts: Vec<String>,
    pub analog_devices: usize,
    pub boundary: Vec<BoundaryNet>,
    pub supplies: Vec<SupplyNet>,
    /// Latches that end up inside the analog region (between the chosen ones and the target).
    pub latches_inside: Vec<String>,
    pub warnings: Vec<String>,
}

impl Partition {
    pub fn count(&self, d: Dir) -> usize {
        self.boundary.iter().filter(|b| b.dir == d).count()
    }
}

/// Sides of one net relative to a device set S.
struct Sides {
    touch_in: bool,
    touch_out: bool,
    drv_in: bool,
    drv_out: bool,
}

fn sides(s: &Session, n: u32, in_s: &dyn Fn(u32) -> bool) -> Sides {
    let mut r = Sides {
        touch_in: false,
        touch_out: false,
        drv_in: false,
        drv_out: false,
    };
    for &(d, role) in &s.net_devs[n as usize] {
        if role == PinRole::Passive
            && s.ckt.flat.devices[d as usize].kind != latchfind::cdl::DevKind::Cap
        {
            continue; // bulk pins
        }
        if in_s(d) {
            r.touch_in = true;
        } else {
            r.touch_out = true;
        }
    }
    let top = s.is_top_port(n);
    if top {
        r.touch_out = true; // the testbench connects to TOP ports
    }
    let (din, dout) = nearest_drivers(s, n, top, in_s);
    r.drv_in = din;
    r.drv_out = dout;
    r
}

/// Which side drives net `n`: walk channel connections (MOS drain/source,
/// resistors) outward from `n` level by level and stop at the first level that
/// has a *driver*, i.e. a device with a channel pin on a supply. A pull-up /
/// pull-down directly on `n` is level 1; a driver behind a pass gate is level 2+.
/// A TOP port counts as an outside driver between level 1 and 2: a cell that
/// drives the port directly wins, a pass gate that only passes it on does not.
fn nearest_drivers(s: &Session, n: u32, top: bool, in_s: &dyn Fn(u32) -> bool) -> (bool, bool) {
    use latchfind::cdl::DevKind;
    let mut frontier = vec![n];
    let mut seen_nets: HashSet<u32> = HashSet::from([n]);
    let mut seen_devs: HashSet<u32> = HashSet::new();
    for level in 1..=64 {
        let (mut din, mut dout) = (false, false);
        let mut next = vec![];
        for &m in &frontier {
            for &(d, role) in &s.net_devs[m as usize] {
                if role != PinRole::Channel || !seen_devs.insert(d) {
                    continue;
                }
                let dev = &s.ckt.flat.devices[d as usize];
                let chan: &[u32] = match dev.kind {
                    DevKind::Mos => &[dev.pins[0], dev.pins[2]],
                    DevKind::Res => &dev.pins,
                    DevKind::Cap => &[],
                };
                if chan.iter().any(|&p| s.is_supply(p)) {
                    if in_s(d) {
                        din = true;
                    } else {
                        dout = true;
                    }
                } else {
                    for &p in chan {
                        if seen_nets.insert(p) {
                            next.push(p);
                        }
                    }
                }
            }
        }
        if din || dout {
            return (din, dout);
        }
        if level == 1 && top {
            // nothing drives the port directly: the testbench does
            return (false, true);
        }
        if next.is_empty() {
            break;
        }
        frontier = next;
    }
    (false, top)
}

fn dir_of(sd: &Sides) -> Dir {
    match (sd.drv_in, sd.drv_out) {
        (true, false) => Dir::FromAnalog,
        (false, true) => Dir::ToAnalog,
        (true, true) => Dir::Bidir,
        (false, false) => Dir::Undriven,
    }
}

fn check_target(s: &Session, target: &str) -> Result<(), String> {
    if target.trim().is_empty() {
        return Err("choose a target cell".into());
    }
    if s.summary
        .instances
        .binary_search_by(|i| i.as_str().cmp(target))
        .is_err()
    {
        return Err(format!(
            "target {target} is not an instance of the loaded netlist"
        ));
    }
    if let Some(b) = s.black_box_of(target) {
        return Err(format!(
            "target {target} is inside black box {b} (not flattened by the blackbox rule); remove its master from the rule to simulate it"
        ));
    }
    Ok(())
}

/// Nets touched by the devices under `target`, split into ports (also touched
/// outside or a TOP port) and internal nets.
struct TargetNets {
    touched: HashSet<u32>,
    inputs: Vec<u32>,
    outputs: Vec<u32>,
}

fn target_nets(s: &Session, target: &str) -> TargetNets {
    let in_t = |d: u32| under(&s.ckt.flat.devices[d as usize].name, target);
    let mut touched = HashSet::new();
    for (d, dev) in s.ckt.flat.devices.iter().enumerate() {
        if in_t(d as u32) {
            for &p in &dev.pins {
                if !s.is_supply(p) {
                    touched.insert(p);
                }
            }
        }
    }
    let mut inputs = vec![];
    let mut outputs = vec![];
    let mut sorted: Vec<u32> = touched.iter().copied().collect();
    sorted.sort_unstable();
    for n in sorted {
        let sd = sides(s, n, &in_t);
        if !(sd.touch_in && sd.touch_out) {
            continue;
        }
        match dir_of(&sd) {
            Dir::ToAnalog => inputs.push(n),
            Dir::FromAnalog => outputs.push(n),
            Dir::Bidir => {
                inputs.push(n);
                outputs.push(n);
            }
            Dir::Undriven => inputs.push(n),
        }
    }
    TargetNets {
        touched,
        inputs,
        outputs,
    }
}

/// BFS over latchfind's net graph. `stop(n)` = include `n` but do not expand it;
/// `skip(n)` = neither include nor expand. Black-box hub edges (influence only)
/// are never followed: the walk stops at a black box's ports.
fn cone(
    s: &Session,
    starts: &[u32],
    backward: bool,
    stop: &dyn Fn(u32) -> bool,
    skip: &dyn Fn(u32) -> bool,
) -> HashSet<u32> {
    let mut seen: HashSet<u32> = HashSet::new();
    let mut q = VecDeque::new();
    for &n in starts {
        if seen.insert(n) {
            q.push_back(n);
        }
    }
    while let Some(n) = q.pop_front() {
        if stop(n) && !starts.contains(&n) {
            continue;
        }
        let adj = if backward {
            &s.ckt.in_adj[n as usize]
        } else {
            &s.ckt.out_adj[n as usize]
        };
        for &e in adj {
            if s.influence_only(e) {
                continue;
            }
            let m = if backward {
                s.ckt.edges[e].from
            } else {
                s.ckt.edges[e].to
            };
            if skip(m) || s.is_supply(m) {
                continue;
            }
            if seen.insert(m) {
                q.push_back(m);
            }
        }
    }
    seen
}

fn names(s: &Session, nets: impl IntoIterator<Item = u32>) -> Vec<String> {
    let mut v: Vec<String> = nets
        .into_iter()
        .map(|n| s.net_name(n).to_string())
        .collect();
    v.sort();
    v.dedup();
    v
}

/// Nearest latches before and after the target.
pub fn suggest(s: &Session, target: &str) -> Result<Suggestion, String> {
    check_target(s, target)?;
    let t = target_nets(s, target);
    let latch_stop = |n: u32| s.latch_of_net.contains_key(&n) || s.is_clock(n);
    let internal = |n: u32| t.touched.contains(&n);
    let mut sug = Suggestion {
        target: target.to_string(),
        target_inputs: names(s, t.inputs.iter().copied()),
        target_outputs: names(s, t.outputs.iter().copied()),
        ..Default::default()
    };
    let mut before = BTreeSet::new();
    let mut after = BTreeSet::new();
    let mut clocks = vec![];
    let mut tops = vec![];
    let mut boxes = BTreeSet::new();
    for (starts, backward, out) in [
        (&t.inputs, true, &mut before),
        (&t.outputs, false, &mut after),
    ] {
        // Start from the port nets themselves, but do not walk back into the target.
        let reached = cone(s, starts, backward, &latch_stop, &|m| {
            internal(m) && !starts.contains(&m)
        });
        for n in reached {
            boxes.extend(s.black_boxes_at(n));
            if let Some(&li) = s.latch_of_net.get(&n) {
                out.insert(li);
            } else if s.is_clock(n) {
                clocks.push(n);
            } else if s.is_top_port(n) {
                tops.push(n);
            }
        }
    }
    let ids = |set: BTreeSet<usize>| -> Vec<String> {
        set.into_iter()
            .map(|i| s.summary.latches[i].id.clone())
            .collect()
    };
    sug.before = ids(before);
    sug.after = ids(after);
    sug.black_boxes = boxes.into_iter().collect();
    sug.clocks = names(s, clocks);
    sug.top_ports = names(s, tops);
    Ok(sug)
}

pub fn validate(plan: &Plan, s: &Session) -> Result<(), String> {
    check_target(s, &plan.target)?;
    for id in plan.latches_before.iter().chain(&plan.latches_after) {
        if s.latch(id).is_none() {
            return Err(format!("unknown latch id {id}"));
        }
    }
    if let Some(id) = plan
        .latches_before
        .iter()
        .find(|id| plan.latches_after.contains(id))
    {
        return Err(format!(
            "latch {id} is chosen both before and after the target"
        ));
    }
    Ok(())
}

/// Compute the analog region, its instances and boundary for a plan.
pub fn partition(plan: &Plan, s: &Session) -> Result<Partition, String> {
    validate(plan, s)?;
    let target = plan.target.as_str();
    let t = target_nets(s, target);
    let mut warnings = vec![];

    let latch_set = |ids: &[String]| -> HashSet<u32> {
        ids.iter()
            .filter_map(|id| s.latch_index(id))
            .flat_map(|i| s.latch_nets[i].iter().copied())
            .collect()
    };
    let b_nets = latch_set(&plan.latches_before);
    let a_nets = latch_set(&plan.latches_after);
    let in_t = |n: u32| t.touched.contains(&n);
    let clk = |n: u32| s.is_clock(n);

    // Nets on paths between chosen latches and the target.
    let mut region: HashSet<u32> = HashSet::new();
    let mut reached_b = HashSet::new();
    let mut reached_a = HashSet::new();
    if !b_nets.is_empty() {
        let back = cone(s, &t.inputs, true, &|n| b_nets.contains(&n), &|m| {
            clk(m) || (in_t(m) && !t.inputs.contains(&m))
        });
        let b_start: Vec<u32> = b_nets.iter().copied().collect();
        let fwd = cone(s, &b_start, false, &in_t, &|m| {
            clk(m) || a_nets.contains(&m)
        });
        for &n in back.intersection(&fwd) {
            if b_nets.contains(&n) {
                reached_b.insert(s.latch_of_net[&n]);
            }
            region.insert(n);
        }
    }
    if !a_nets.is_empty() {
        let fwd = cone(s, &t.outputs, false, &|n| a_nets.contains(&n), &|m| {
            clk(m) || (in_t(m) && !t.outputs.contains(&m))
        });
        let a_start: Vec<u32> = a_nets.iter().copied().collect();
        let back = cone(s, &a_start, true, &in_t, &|m| clk(m) || b_nets.contains(&m));
        for &n in fwd.intersection(&back) {
            if a_nets.contains(&n) {
                reached_a.insert(s.latch_of_net[&n]);
            }
            region.insert(n);
        }
    }
    for (ids, reached, side) in [
        (&plan.latches_before, &reached_b, "before"),
        (&plan.latches_after, &reached_a, "after"),
    ] {
        for id in ids {
            let i = s.latch_index(id).unwrap();
            if !reached.contains(&i) {
                warnings.push(format!(
                    "latch {id} ({side}) has no signal path to/from the target; ignored"
                ));
            }
        }
    }
    // Cut at the chosen latches unless they run analog. With the cut, the whole
    // cell holding a chosen latch stays digital (AMS swaps whole instances), so
    // nets driven from inside that cell (e.g. the latch's output buffer) are
    // dropped too and become the boundary instead.
    let mut protected: Vec<String> = vec![];
    match plan.latch_side {
        LatchSide::Mls => {
            for i in reached_b.iter().chain(&reached_a) {
                let inst = &s.summary.latches[*i].instance;
                if !inst.is_empty() && !under(target, inst) {
                    protected.push(inst.clone());
                }
            }
            let in_protected = |n: u32| -> bool {
                let prot = |d: u32| {
                    let name = &s.ckt.flat.devices[d as usize].name;
                    protected.iter().any(|p| under(name, p))
                };
                let (din, dout) = nearest_drivers(s, n, s.is_top_port(n), &prot);
                din && !dout
            };
            region.retain(|&n| !b_nets.contains(&n) && !a_nets.contains(&n) && !in_protected(n))
        }
        LatchSide::Analog => {
            // The chosen latches' cells are added as whole instances below. Their
            // storage nets are not region nets: their CCCs also hold the logic that
            // feeds the latch input from the digital side.
            region.retain(|&n| !b_nets.contains(&n) && !a_nets.contains(&n));
        }
    }
    let mut latch_cells: Vec<String> = vec![];
    if plan.latch_side == LatchSide::Analog {
        for i in reached_b.iter().chain(&reached_a) {
            let inst = &s.summary.latches[*i].instance;
            if inst.is_empty() {
                warnings.push(format!(
                    "latch {} sits directly in the top cell and cannot run analog per instance",
                    s.summary.latches[*i].id
                ));
            } else {
                latch_cells.push(inst.clone());
            }
        }
    }
    let mut latches_inside = BTreeSet::new();
    for n in &region {
        if let Some(&i) = s.latch_of_net.get(n) {
            if !b_nets.contains(n) && !a_nets.contains(n) {
                latches_inside.insert(i);
            }
        }
    }

    // Devices driving region nets -> their cells.
    let mut insts: BTreeSet<String> = BTreeSet::new();
    insts.insert(target.to_string());
    insts.extend(latch_cells);
    let mut top_level_devs = 0usize;
    let mut cccs: Vec<usize> = region
        .iter()
        .filter_map(|&n| s.ckt.ccc_of[n as usize])
        .collect();
    // latchfind's graph links CCC outputs only, so the logic in front of an
    // after-latch shares a CCC with the latch's input pass gate (e.g. an inverter
    // driving a TG). Take that CCC too; the latch cell's own devices are skipped
    // below when it is protected.
    for &n in &region {
        for &e in &s.ckt.out_adj[n as usize] {
            let m = s.ckt.edges[e].to;
            if !s.influence_only(e) && a_nets.contains(&m) {
                cccs.extend(s.ckt.ccc_of[m as usize]);
            }
        }
    }
    cccs.sort_unstable();
    cccs.dedup();
    for c in cccs {
        for &d in &s.ckt.cccs[c].devs {
            let name = &s.ckt.flat.devices[d].name;
            if protected.iter().any(|p| under(name, p)) {
                continue;
            }
            let p = parent(name);
            if p.is_empty() {
                top_level_devs += 1;
            } else {
                insts.insert(p.to_string());
            }
        }
    }
    let boxes: BTreeSet<String> = region.iter().flat_map(|&n| s.black_boxes_at(n)).collect();
    for b in boxes {
        warnings.push(format!(
            "black box {b} touches the region; paths through it are not followed and it is not placed (add it by hand if it belongs in SPICE)"
        ));
    }
    if top_level_devs > 0 {
        warnings.push(format!(
            "{top_level_devs} device(s) of the region sit directly in the top cell; they cannot be switched per instance and stay digital"
        ));
    }
    // Keep outermost instances only (sorted order puts a parent before its children).
    let mut analog_insts: Vec<String> = vec![];
    for i in insts {
        if !analog_insts.iter().any(|a| under(&i, a)) {
            analog_insts.push(i);
        }
    }
    let inst_set: HashSet<&str> = analog_insts.iter().map(String::as_str).collect();
    let analog_of = |path: &str| -> Option<String> {
        let mut p = parent(path);
        while !p.is_empty() {
            if inst_set.contains(p) {
                return Some(p.to_string());
            }
            p = parent(p);
        }
        None
    };
    let dev_inst: Vec<Option<String>> = s
        .ckt
        .flat
        .devices
        .iter()
        .map(|d| analog_of(&d.name))
        .collect();
    let in_s = |d: u32| dev_inst[d as usize].is_some();
    let analog_devices = dev_inst.iter().filter(|x| x.is_some()).count();

    // Boundary and supplies.
    let mut nets: BTreeSet<u32> = BTreeSet::new();
    for (d, dev) in s.ckt.flat.devices.iter().enumerate() {
        if in_s(d as u32) {
            nets.extend(dev.pins.iter().copied());
        }
    }
    let mut boundary = vec![];
    let mut supplies = vec![];
    for n in nets {
        if s.is_supply(n) {
            let rail = match s.ckt.rail[n as usize] {
                Some(true) => "high",
                Some(false) => "low",
                None => "",
            };
            supplies.push(SupplyNet {
                net: s.net_name(n).to_string(),
                rail: rail.into(),
            });
            continue;
        }
        let sd = sides(s, n, &in_s);
        if !(sd.touch_in && sd.touch_out) {
            continue;
        }
        let mut bi: BTreeSet<String> = BTreeSet::new();
        for &(d, _) in &s.net_devs[n as usize] {
            if let Some(i) = &dev_inst[d as usize] {
                bi.insert(i.clone());
            }
        }
        let dir = dir_of(&sd);
        if dir == Dir::Undriven {
            warnings.push(format!("boundary net {} has no driver", s.net_name(n)));
        }
        boundary.push(BoundaryNet {
            net: s.net_name(n).to_string(),
            dir,
            clock: s.is_clock(n),
            latch: s
                .latch_of_net
                .get(&n)
                .map(|&i| s.summary.latches[i].id.clone()),
            top_port: s.is_top_port(n),
            insts: bi.into_iter().collect(),
        });
    }
    boundary.sort_by(|a, b| (a.dir, &a.net).cmp(&(b.dir, &b.net)));
    supplies.sort_by(|a, b| a.net.cmp(&b.net));

    Ok(Partition {
        plan: plan.clone(),
        analog_insts,
        analog_devices,
        boundary,
        supplies,
        latches_inside: latches_inside
            .into_iter()
            .map(|i| s.summary.latches[i].id.clone())
            .collect(),
        warnings,
    })
}

/// Boundary nets grouped by direction, for templates and reports.
pub fn by_dir(p: &Partition) -> BTreeMap<Dir, Vec<&BoundaryNet>> {
    let mut m: BTreeMap<Dir, Vec<&BoundaryNet>> = BTreeMap::new();
    for b in &p.boundary {
        m.entry(b.dir).or_default().push(b);
    }
    m
}

/// Direction of net `n` as seen from instance `inst`: `ToAnalog` = input of the
/// instance, `FromAnalog` = output, `Bidir` = both, `Undriven` = no driver.
pub fn port_dir(s: &Session, n: u32, inst: &str) -> Dir {
    let in_i = |d: u32| under(&s.ckt.flat.devices[d as usize].name, inst);
    let (din, dout) = nearest_drivers(s, n, s.is_top_port(n), &in_i);
    dir_of(&Sides {
        touch_in: true,
        touch_out: true,
        drv_in: din,
        drv_out: dout,
    })
}
