//! stderr diagnostics shared by latchfind and pulsefind: where a clock stops
//! (`[clock-end]`), the differential-pair hint, oscillators no clock reaches,
//! and `--hier` levels that did not settle or were kept closed.
//!
//! Both tools print the same lines for the same netlist, so a user who learned
//! them on one reads them on the other.

use crate::analysis::{self, Report};
use crate::circuit::Circuit;
use crate::hier::Hier;

/// One clock end: (root name, one-line description, first device of the gate
/// that stops it when that is the reason).
pub type End = (String, String, Option<String>);

/// Clock ends of a flat run, and the number of clock-like nets per root
/// (`rep.roots` order, then "(several roots)").
pub fn flat_ends(ckt: &Circuit, rep: &Report) -> (Vec<End>, Vec<(String, usize)>) {
    let mut per: Vec<(String, usize)> = rep.roots.iter().map(|r| (r.clone(), 0)).collect();
    per.push(("(several roots)".to_string(), 0));
    let slot = |r: usize| if r == analysis::MULTI { rep.roots.len() } else { r };
    for c in rep.clocks.values() {
        per[slot(c.root)].1 += 1;
    }
    let mut out = vec![];
    for e in &analysis::clock_ends(ckt, rep) {
        let info = analysis::EndInfo::of(ckt, e);
        let root = per[slot(e.root)].0.clone();
        out.push((root, info.line(ckt.flat.name(e.net), e.depth), info.gate().map(str::to_string)));
    }
    (out, per)
}

/// Clock ends of a `--hier` run (see [`Hier::clock_ends_all`]).
pub fn hier_ends(h: &Hier) -> Vec<End> {
    h.clock_ends_all()
}

/// `[clock-end]` lines: per root, the first `max` ends; then the pair hint.
/// `keep(root)`: which roots to print (pulsefind: only the given clocks, not
/// every pulse root it derived). `nets`: clock-like nets per root, if known.
pub fn print_ends(ends: &[End], nets: &[(String, usize)], clocks: &[String], max: usize, keep: &dyn Fn(&str) -> bool) {
    if max == 0 {
        return;
    }
    let mut per: Vec<(String, Vec<&str>)> = vec![];
    let mut gates: Vec<(String, String)> = vec![];
    for (root, line, gate) in ends {
        if !keep(root) {
            continue;
        }
        if let Some(g) = gate {
            gates.push((root.clone(), g.clone()));
        }
        match per.iter_mut().find(|p| &p.0 == root) {
            Some(p) => p.1.push(line),
            None => per.push((root.clone(), vec![line])),
        }
    }
    // roots in the order the run knows them (flat: `rep.roots`)
    if !nets.is_empty() {
        per.sort_by_key(|p| nets.iter().position(|n| n.0 == p.0).unwrap_or(usize::MAX));
    }
    for (root, lines) in &per {
        let shown = lines.len().min(max);
        let n = nets.iter().find(|x| &x.0 == root).map(|x| x.1).unwrap_or(0);
        let nets = if n > 0 { format!("{n} clock-like net(s), ") } else { String::new() };
        eprintln!("[clock-end] {root}: {nets}stops at {} net(s) without reaching a latch (first {shown}):", lines.len());
        for e in lines.iter().take(max) {
            eprintln!("  {e}");
        }
    }
    pair_hint(clocks, &gates);
}

/// stderr: two clocks given as separate roots (`--clock A --clock B`) that
/// stop at the same gate: likely the two legs of one differential clock,
/// which only moves a receiver when given as one root `--clock A:B`.
pub fn pair_hint(clocks: &[String], gates: &[(String, String)]) {
    let single = |r: &str| clocks.iter().any(|c| c == r);
    let mut seen: Vec<(String, String)> = vec![];
    for (i, (ra, ga)) in gates.iter().enumerate() {
        if !single(ra) {
            continue;
        }
        for (rb, gb) in &gates[i + 1..] {
            if ga == gb && ra != rb && single(rb) && !seen.iter().any(|(a, b)| (a == ra && b == rb) || (a == rb && b == ra)) {
                seen.push((ra.clone(), rb.clone()));
                eprintln!(
                    "[clock] hint: {ra} and {rb} were given as two separate clocks and both stop at the same gate ({ga}): \
                     if they are the two legs of one differential clock, give them as one --clock {ra}:{rb} \
                     (separate roots move one at a time, which a differential receiver does not pass)"
                );
            }
        }
    }
}

/// Root names of the given `--clock` specs (`CK_T:CK_C` -> `CK_T`).
pub fn given_roots(clocks: &[String]) -> Vec<String> {
    clocks.iter().map(|c| c.split(':').next().unwrap_or(c).to_string()).collect()
}

/// stderr: oscillators no given clock reaches (candidates for an extra --clock).
pub fn warn_free_osc(list: Vec<Vec<String>>) {
    if list.is_empty() {
        return;
    }
    eprintln!(
        "[warn] {} oscillating loop(s) (never used as clock roots; if one is a clock source, add one of its nets as --clock):",
        list.len()
    );
    for l in list.iter().take(20) {
        let more = if l.len() > 6 { format!(" ... ({} nets)", l.len()) } else { String::new() };
        eprintln!("  {}{more}", l.iter().take(6).cloned().collect::<Vec<_>>().join(" "));
    }
    if list.len() > 20 {
        eprintln!("  ... {} more", list.len() - 20);
    }
}

/// stderr after a `--hier` run: levels that did not settle, and large cells a
/// clocked structure crosses into that were kept closed.
pub fn hier_warnings(unconverged: usize, unconverged_cells: &[String], notes: &[(String, String, &'static str)]) {
    if !unconverged_cells.is_empty() {
        eprintln!(
            "[hier] warning: clock propagation did not settle in {} level(s) (round limit); results there may miss clocks: {}",
            unconverged,
            unconverged_cells.join(" ")
        );
    }
    if !notes.is_empty() {
        eprintln!("[hier] {} boundary notes (large cells a clocked structure crosses into; kept closed):", notes.len());
        for (p, m, c) in notes.iter().take(20) {
            eprintln!("  {c} {p} ({m})");
        }
    }
}
