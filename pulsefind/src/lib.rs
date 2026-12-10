//! pulsefind: find pulse generators and every latch controlled by the clock tree or by
//! pulses, from a transistor-level CDL netlist, by topology only. Built on latchfind.
//!
//! Flow: latchfind pass 1 (clock map, loops) -> pulse detection -> pulse generator and
//! one-shot outputs become derived clock roots -> latchfind pass 2 with those roots ->
//! latch I/O extraction.

pub mod hier;
pub mod latches;
pub mod pulse;
pub mod sim;

/// `--timing` counters of the pulse search (all levels of a `--hier` run).
pub mod stats {
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
    /// Nanoseconds per [`Step`].
    static NS: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];
    /// Searches run, searches whose findings were reused, reconvergence
    /// points examined (clock stems, data stems).
    static N: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

    #[derive(Clone, Copy)]
    pub enum Step {
        /// Graph and detector set-up.
        Setup = 0,
        /// Open-loop search (stems, reconvergence points).
        OpenLoop = 1,
        /// Odd loops.
        Loops = 2,
        /// Review tags of ambiguous findings on latch controls.
        Review = 3,
    }

    pub fn time(k: Step, t: std::time::Instant) {
        NS[k as usize].fetch_add(t.elapsed().as_nanos() as u64, Relaxed);
    }

    pub fn search(reused: bool) {
        N[reused as usize].fetch_add(1, Relaxed);
    }

    pub fn reconv(data: bool) {
        N[2 + data as usize].fetch_add(1, Relaxed);
    }

    /// The `--timing` line; `simulated`: reconvergence regions simulated
    /// (the rest came from the memo, see `pulse::ReconvMemo`).
    pub fn print(simulated: usize) {
        let f = |k: Step| NS[k as usize].load(Relaxed) as f64 * 1e-9;
        let n = |k: usize| N[k].load(Relaxed);
        let rean = latchfind::hier::HOOK_REANALYZE_NS.load(Relaxed) as f64 * 1e-9;
        eprintln!(
            "[pulse] level hook: {} searches ({} reused), set-up {:.1} s, open-loop {:.1} s ({} reconvergence points from clock stems, {} from data stems, {} simulated, the rest by shape from earlier ones), odd loops {:.1} s, review tags {:.1} s, re-analysis without derived roots {:.1} s",
            n(0) + n(1),
            n(1),
            f(Step::Setup),
            f(Step::OpenLoop),
            n(2),
            n(3),
            simulated,
            f(Step::Loops),
            f(Step::Review),
            rean
        );
    }
}

use latchfind::analysis::{analyze, analyze_with, Derived, Report};
use latchfind::circuit::Circuit;
use pulse::{Detector, Finding, Kind, Options};
use sim::Graph;
use std::collections::{HashMap, HashSet};

/// A derived clock root and the finding that created it.
#[derive(Debug, Clone)]
pub struct DerivedRoot {
    pub name: String,
    pub finding: usize,
}

pub struct Output {
    pub findings: Vec<Finding>,
    pub derived: Vec<DerivedRoot>,
    pub report: Report,
    pub latches: Vec<latches::LatchIo>,
    /// Data stems skipped because `Options::data_budget` ran out (0 = none).
    pub data_skipped: usize,
}

pub fn run(ckt: &Circuit, clocks: &[String], opt: Options) -> Result<Output, String> {
    let rep1 = analyze(ckt, clocks)?;
    let g = Graph::new(ckt);
    let depth = opt.depth;
    let ctrl = if opt.latch_only { latchfind::summary::ctrl_reach(ckt, &Default::default(), &[]) } else { vec![] };
    let det = Detector::new(ckt, &g, &rep1, clocks, opt).with_ctrl(ctrl);
    let findings = det.run();
    let data_skipped = det.data_work().1;
    let mut derived = vec![];
    let mut seeds = vec![];
    for (i, name, clear_osc) in select_roots(&findings, &rep1) {
        seeds.push(Derived { net: findings[i].net, name: name.clone(), clear_osc });
        derived.push(DerivedRoot { name, finding: i });
    }
    let report = analyze_with(ckt, clocks, &seeds)?;
    let mut latches = latches::extract(ckt, &report);
    review(ckt, &g, &report, &findings, &derived, &mut latches, depth);
    Ok(Output { findings, derived, report, latches, data_skipped })
}

/// Name of a finding kind in the output.
pub fn kind_name(k: Kind) -> &'static str {
    match k {
        Kind::PulseGen => "pulse_generator",
        Kind::RedundantNoPulse => "redundant_reconvergence",
        Kind::BinateLogic => "binate_reconvergence",
        Kind::AsymmetricDelay => "asymmetric_delay",
        Kind::Oscillator => "oscillator",
        Kind::OneShot => "one_shot",
        Kind::OddLoopStable => "odd_loop_unclassified",
    }
}

/// Findings that become clock roots, with their names: (finding, name, clear_osc).
pub fn select_roots(findings: &[Finding], rep: &Report) -> Vec<(usize, String, bool)> {
    let (mut np, mut no, mut nf, mut nu, mut ng, mut ngl) = (0, 0, 0, 0, 0, 0);
    let mut out = vec![];
    for (i, f) in findings.iter().enumerate() {
        let (name, clear_osc) = match f.kind {
            // R7: every pulse is a root (from a clock or a data net, any width)
            // a pulse not confirmed (a limit decided it, `size_limited`): numbered
            // apart, so the confirmed pulses keep their names
            Kind::PulseGen if f.limited && f.pulses.is_empty() => {
                ng += 1;
                (format!("PULSEU{}", ng - 1), false)
            }
            Kind::PulseGen => {
                np += 1;
                (format!("PULSE{}", np - 1), false)
            }
            Kind::OneShot => {
                no += 1;
                (format!("ONESHOT{}", no - 1), true)
            }
            // free-running oscillators not reached from a TOP clock (latchfind only
            // roots oscillators the TOP clocks reach)
            Kind::Oscillator if !rep.loop_of[f.net as usize].is_some_and(|l| rep.loops[l].osc_from_top) => {
                nf += 1;
                (format!("FREEOSC{}", nf - 1), false)
            }
            // an odd loop a clock touches that was too large to simulate (one-shot
            // or ring with many enables): what it reaches is reported, flagged
            // `unclassified_odd_loop`, rather than dropped (not when the loop
            // already carries a clock: an oscillator latchfind rooted)
            // an odd loop a clock touches that is not confirmed as a pulse or an
            // oscillator (too large to simulate, or no pulse when one clock
            // input toggles): what it reaches is reported, flagged
            // `unclassified_odd_loop`, rather than dropped (not when the loop
            // already carries a clock: an oscillator latchfind rooted)
            Kind::OddLoopStable if !rep.clocks.contains_key(&f.net) => {
                nu += 1;
                (format!("ODDLOOP{}", nu - 1), false)
            }
            // a clock and its inverse meeting with equal delays: no pulse under
            // unit delays, but a glitch is possible; flagged `possible_glitch`
            Kind::RedundantNoPulse if !rep.clocks.contains_key(&f.net) => {
                ngl += 1;
                (format!("GLITCH{}", ngl - 1), false)
            }
            _ => continue,
        };
        out.push((i, name, clear_osc));
    }
    out
}

/// Review tags a derived root puts on every latch it controls. With `name`, the tags
/// name the root and nets (flat run); without, they are codes plus widths (`--hier`,
/// where the root record holds the details).
pub fn root_tags(f: &Finding, name: Option<&str>, nm: &dyn Fn(u32) -> String) -> Vec<String> {
    let mut t = vec![];
    let who = name.map(|n| format!(" {n}")).unwrap_or_default();
    // the side-input condition of a pulse (gated clock) and its width in stages
    // stay in the root record: they say when / how the pulse fires, not whether
    // the latch is pulse controlled, so they are not review codes
    if !f.from_clock && f.kind == Kind::PulseGen {
        if let Some(st) = f.stem {
            t.push(match name {
                Some(n) => format!("from_data_net: {n} made from {}", nm(st)),
                None => "from_data_net".into(),
            });
        }
    }
    if f.limited {
        t.push(match name {
            Some(n) => format!("size_limited: {n} ({})", f.detail),
            None => "size_limited".into(),
        });
    }
    if f.kind == Kind::Oscillator {
        t.push(format!("free_oscillator:{who} not reached from a TOP clock"));
    }
    if f.kind == Kind::OddLoopStable {
        t.push(match name {
            Some(n) => format!("unclassified_odd_loop: {n} pulse or oscillation not confirmed ({})", f.detail),
            None => "unclassified_odd_loop".into(),
        });
    }
    if f.kind == Kind::RedundantNoPulse {
        t.push(match name {
            Some(n) => format!("possible_glitch: {n} a clock and its inverse meet with equal delays ({})", f.detail),
            None => "possible_glitch".into(),
        });
    }
    t
}

/// Ambiguous unrooted findings, walked forward (not through storage, at most `depth`
/// stages): (net reached, tag) for every reached net `is_target` accepts. With
/// `stop`, the walk does not continue past a target.
#[allow(clippy::too_many_arguments)]
pub fn ambiguous_reach(
    ckt: &Circuit,
    g: &Graph,
    rep: &Report,
    findings: &[Finding],
    rooted: &HashSet<usize>,
    depth: usize,
    is_target: &dyn Fn(u32) -> bool,
    stop: bool,
) -> Vec<(u32, String)> {
    let nm = |n: u32| ckt.flat.name(n).to_string();
    let mut out = vec![];
    for (fi, f) in findings.iter().enumerate() {
        let Some(code) = ambiguous(f, rooted.contains(&fi)) else { continue };
        let mut seen: HashSet<u32> = HashSet::from([f.net]);
        let mut frontier = vec![f.net];
        let mut hit: Vec<u32> = vec![];
        for _ in 0..=depth {
            let mut next = vec![];
            for x in frontier.drain(..) {
                if is_target(x) {
                    hit.push(x);
                    if stop {
                        continue;
                    }
                }
                if x != f.net && rep.loop_of[x as usize].is_some_and(|li| rep.loops[li].storage()) {
                    continue;
                }
                for &c in &g.fanout[x as usize] {
                    for &o in &ckt.cccs[c].outputs {
                        if seen.insert(o) {
                            next.push(o);
                        }
                    }
                }
            }
            frontier = next;
            if frontier.is_empty() {
                break;
            }
        }
        if hit.is_empty() {
            continue;
        }
        let what = match (f.kind, f.stem) {
            (Kind::PulseGen, Some(st)) => {
                let w = f.pulses.iter().map(|p| p.width).min().unwrap_or(0);
                format!("from {}, width {w} stage(s)", nm(st))
            }
            (_, Some(st)) => format!("from {}, {}", nm(st), f.detail),
            _ => f.detail.clone(),
        };
        let tag = format!("{code}: net {} on the ctrl path ({what})", nm(f.net));
        for x in hit {
            out.push((x, tag.clone()));
        }
    }
    out
}

impl Output {
    /// Derived roots that control at least one latch. Pulses only matter where they
    /// reach a latch, so the others are not reported by default.
    pub fn used_roots(&self) -> HashSet<&str> {
        self.latches
            .iter()
            .flat_map(|l| std::iter::once(l.root.as_str()).chain(l.ctrl.iter().map(|c| c.root.as_str())))
            .collect()
    }
}

/// Unrooted findings whose verdict is uncertain: a reconvergence that made no pulse
/// under unit delays (possible glitch), an unclassified odd loop, or anything cut by
/// a size limit.
fn ambiguous(f: &Finding, rooted: bool) -> Option<&'static str> {
    if rooted {
        return None;
    }
    match f.kind {
        Kind::RedundantNoPulse => Some("possible_glitch"),
        Kind::OddLoopStable => Some("unclassified_odd_loop"),
        _ if f.limited => Some("size_limited"),
        _ => None,
    }
}

/// Tag each latch with the reasons it needs review. Ambiguous pulse findings are not
/// reported on their own; they are attached to the latches whose control they reach.
fn review(ckt: &Circuit, g: &Graph, rep: &Report, findings: &[Finding], derived: &[DerivedRoot], latches: &mut [latches::LatchIo], depth: usize) {
    let nm = |n: u32| ckt.flat.name(n).to_string();
    // ctrl net -> latches it controls
    let mut by_ctrl: HashMap<u32, Vec<usize>> = HashMap::new();
    for (i, l) in latches.iter().enumerate() {
        for c in &l.ctrl {
            by_ctrl.entry(c.net).or_default().push(i);
        }
    }
    let mut tags: Vec<Vec<String>> = vec![vec![]; latches.len()];
    for (i, l) in latches.iter().enumerate() {
        let t = &mut tags[i];
        if l.loop_idx.is_some_and(|li| rep.loops[li].undecided) {
            t.push("undecided_loop: latch loop too wide to simulate (R8)".into());
        }
        if l.loop_idx.is_some_and(|li| rep.loops[li].self_timed) {
            t.push("self_timed_loop: in an odd loop a clock enters that settles (self reset): its nets keep the clock with unknown phase".into());
        }
        let made = |p: &str| std::iter::once(l.root.as_str()).chain(l.ctrl.iter().map(|c| c.root.as_str())).any(|n| n.rsplit('/').next().unwrap_or("").starts_with(p));
        if made(latchfind::analysis::BBOX_ROOT) {
            t.push("blackbox_clock: controlled by a black box output whose input is a clock (give the real clock with --clock)".into());
        }
        if let Some(li) = l.loop_idx {
            if !l.ctrl.is_empty() && l.ctrl.iter().all(|c| rep.loop_of[c.net as usize] == Some(li)) {
                t.push("ctrl_in_own_loop: every control net is made inside the latch's own loop (self-timed)".into());
            }
        }
        if l.loop_idx.is_none() && rep.opaque_latches.iter().any(|o| l.storage == o.nets) {
            t.push("opaque_ccc: cross-coupled pair with a clocked device in a CCC too wide to tabulate (structural, low confidence)".into());
        }
        let roots: HashSet<&str> = std::iter::once(l.root.as_str()).chain(l.ctrl.iter().map(|c| c.root.as_str())).collect();
        for d in derived.iter().filter(|d| roots.contains(d.name.as_str())) {
            t.extend(root_tags(&findings[d.finding], Some(&d.name), &nm));
        }
    }
    // ambiguous unrooted findings: walk forward (not through storage) to latch ctrl nets
    let rooted: HashSet<usize> = derived.iter().map(|d| d.finding).collect();
    for (x, tag) in ambiguous_reach(ckt, g, rep, findings, &rooted, depth, &|x| by_ctrl.contains_key(&x), true) {
        for &i in &by_ctrl[&x] {
            if !tags[i].contains(&tag) {
                tags[i].push(tag.clone());
            }
        }
    }
    for (l, mut t) in latches.iter_mut().zip(tags) {
        t.dedup();
        l.review = t;
    }
}
