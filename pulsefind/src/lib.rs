//! pulsefind: find pulse generators and every latch controlled by the clock tree or by
//! pulses, from a transistor-level CDL netlist, by topology only. Built on latchfind.
//!
//! Flow: latchfind pass 1 (clock map, loops) -> pulse detection -> pulse generator and
//! one-shot outputs become derived clock roots -> latchfind pass 2 with those roots ->
//! latch I/O extraction.

pub mod latches;
pub mod pulse;
pub mod sim;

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
}

pub fn run(ckt: &Circuit, clocks: &[String], opt: Options) -> Result<Output, String> {
    let rep1 = analyze(ckt, clocks)?;
    let g = Graph::new(ckt);
    let depth = opt.depth;
    let findings = Detector::new(ckt, &g, &rep1, clocks, opt).run();
    let mut derived = vec![];
    let mut seeds = vec![];
    let (mut np, mut no, mut nf) = (0, 0, 0);
    for (i, f) in findings.iter().enumerate() {
        let (name, clear_osc) = match f.kind {
            // a pulse made from a data net becomes a root only when it is clearly intentional
            Kind::PulseGen if f.from_clock || f.confidence == "high" => {
                np += 1;
                (format!("PULSE{}", np - 1), false)
            }
            Kind::OneShot => {
                no += 1;
                (format!("ONESHOT{}", no - 1), true)
            }
            // free-running oscillators not reached from a TOP clock (latchfind only
            // roots oscillators the TOP clocks reach)
            Kind::Oscillator if !rep1.loop_of[f.net as usize].is_some_and(|l| rep1.loops[l].osc_from_top) => {
                nf += 1;
                (format!("FREEOSC{}", nf - 1), false)
            }
            _ => continue,
        };
        seeds.push(Derived { net: f.net, name: name.clone(), clear_osc });
        derived.push(DerivedRoot { name, finding: i });
    }
    let report = analyze_with(ckt, clocks, &seeds)?;
    let mut latches = latches::extract(ckt, &report);
    review(ckt, &g, &report, &findings, &derived, &mut latches, depth);
    Ok(Output { findings, derived, report, latches })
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

/// Unrooted findings whose verdict is uncertain: a possible glitch or pulse that was not
/// made a clock root, an unclassified odd loop, or anything cut by a size limit.
fn ambiguous(f: &Finding, rooted: bool) -> Option<&'static str> {
    if rooted {
        return None;
    }
    match f.kind {
        Kind::PulseGen => Some("unconfirmed_pulse"),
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
        for c in &l.ctrl {
            if c.inverted.is_none() {
                t.push(format!("phase_unknown: ctrl {}", nm(c.net)));
            }
            if rep.dynamic.contains(&c.net) {
                t.push(format!("dynamic_ctrl: {}", nm(c.net)));
            }
        }
        if l.loop_idx.is_some_and(|li| rep.loops[li].sampled) {
            t.push("sampled_loop: latch loop too large to check exhaustively".into());
        }
        let roots: HashSet<&str> = std::iter::once(l.root.as_str()).chain(l.ctrl.iter().map(|c| c.root.as_str())).collect();
        for d in derived.iter().filter(|d| roots.contains(d.name.as_str())) {
            let f = &findings[d.finding];
            if let Some(c) = &f.condition {
                t.push(format!("mode_dependent: {} only when {c}", d.name));
            }
            if f.kind == Kind::PulseGen && f.confidence != "high" {
                let w = f.pulses.iter().map(|p| p.width).min().unwrap_or(0);
                t.push(format!("narrow_pulse: {} min width {w} stage(s)", d.name));
            }
            if !f.from_clock && f.stem.is_some() && f.kind == Kind::PulseGen {
                t.push(format!("from_data_net: {} made from {}", d.name, nm(f.stem.unwrap())));
            }
            if f.limited {
                t.push(format!("size_limited: {} ({})", d.name, f.detail));
            }
            if f.kind == Kind::Oscillator {
                t.push(format!("free_oscillator: {} not reached from a TOP clock", d.name));
            }
        }
    }
    // ambiguous unrooted findings: walk forward (not through storage) to latch ctrl nets
    let rooted: HashSet<usize> = derived.iter().map(|d| d.finding).collect();
    for (fi, f) in findings.iter().enumerate() {
        let Some(code) = ambiguous(f, rooted.contains(&fi)) else { continue };
        let mut seen: HashSet<u32> = HashSet::from([f.net]);
        let mut frontier = vec![f.net];
        let mut hit: Vec<usize> = vec![];
        for _ in 0..=depth {
            let mut next = vec![];
            for x in frontier.drain(..) {
                if let Some(ls) = by_ctrl.get(&x) {
                    hit.extend(ls);
                    continue;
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
        hit.sort_unstable();
        hit.dedup();
        let what = match (f.kind, f.stem) {
            (Kind::PulseGen, Some(st)) => {
                let w = f.pulses.iter().map(|p| p.width).min().unwrap_or(0);
                format!("from {}, width {w} stage(s)", nm(st))
            }
            (_, Some(st)) => format!("from {}, {}", nm(st), f.detail),
            _ => f.detail.clone(),
        };
        for i in hit {
            tags[i].push(format!("{code}: net {} on the ctrl path ({what})", nm(f.net)));
        }
    }
    for (l, mut t) in latches.iter_mut().zip(tags) {
        t.dedup();
        l.review = t;
    }
}
