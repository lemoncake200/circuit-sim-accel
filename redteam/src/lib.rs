//! Red-team harness: synthetic CDL netlists of circuit structures from the
//! literature (DRAM interface / core, clocking, latches, sense amps) run through
//! latchfind, pulsefind and amsplan, with the result each case *should* give.
//!
//! Every case has a status: `Pass` (must pass, a regression test) or
//! `Known(reason)` (a documented weakness: the test asserts it still fails, so a
//! fix shows up as "now passes, flip it to Pass").
//!
//! Net names are only used here, to look up results.

pub mod cases;
pub mod split;

use latchfind::analysis::{Report, MULTI};
use latchfind::circuit::Circuit;
use latchfind::config::Config;
use latchfind::{cdl, latches};
use std::panic::{catch_unwind, AssertUnwindSafe};

pub const DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/netlists/");

/// Files loaded for every case (cells first). Each case picks its own top cell.
pub const FILES: &[&str] = &["lib.cdl", "clocking.cdl", "storage.cdl", "dram.cdl", "supply.cdl", "pulse.cdl", "tree.cdl", "cone.cdl", "clockpath.cdl"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Pass,
    /// Known weakness, with the reason (also shown in the report).
    Known(&'static str),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Area {
    Clock,
    Latch,
    Pulse,
    Supply,
    Ams,
}

pub struct Case {
    pub name: &'static str,
    pub area: Area,
    /// Where the structure comes from (paper / textbook / product practice).
    pub source: &'static str,
    pub top: &'static str,
    /// TOP clocks. `A:B` declares B as the complement of A (same root, inverted).
    pub clocks: &'static [&'static str],
    /// Rules text; None = netlists/rules.cfg.
    pub rules: Option<&'static str>,
    pub status: Status,
    pub check: fn(&Ctx) -> Vec<Result<(), String>>,
}

pub struct Ctx {
    pub ckt: Circuit,
    /// latchfind alone (TOP clocks only)
    pub lf: Report,
    pub lf_latches: Vec<latches::LatchRecord>,
    /// pulsefind (TOP clocks + pulse / one-shot / free oscillator roots): the end product
    pub pf: pulsefind::Output,
}

pub fn load(top: &str, clocks: &[&str], rules: Option<&str>) -> Result<Ctx, String> {
    let rules_text = match rules {
        Some(r) => r.to_string(),
        None => std::fs::read_to_string(format!("{DIR}rules.cfg")).map_err(|e| e.to_string())?,
    };
    let cfg = Config::parse(&rules_text)?;
    let texts: Vec<String> =
        FILES.iter().map(|f| std::fs::read_to_string(format!("{DIR}{f}")).map_err(|e| format!("{f}: {e}"))).collect::<Result<_, _>>()?;
    let flat = cdl::load(&texts, Some(top), &cfg)?;
    let ckt = Circuit::build(flat, &cfg);
    let clocks: Vec<String> = clocks.iter().map(|s| s.to_string()).collect();
    let lf = latchfind::analysis::analyze(&ckt, &clocks)?;
    let lf_latches = latches::latches(&ckt, &lf, false);
    let pf = pulsefind::run(&ckt, &clocks, pulsefind::pulse::Options::default())?;
    Ok(Ctx { ckt, lf, lf_latches, pf })
}

#[derive(Debug, Clone)]
pub enum Outcome {
    Pass,
    Fail(Vec<String>),
    Error(String),
}

pub fn run_case(c: &Case) -> Outcome {
    let r = catch_unwind(AssertUnwindSafe(|| -> Result<Vec<String>, String> {
        let ctx = load(c.top, c.clocks, c.rules)?;
        Ok((c.check)(&ctx).into_iter().filter_map(|r| r.err()).collect())
    }));
    match r {
        Ok(Ok(f)) if f.is_empty() => Outcome::Pass,
        Ok(Ok(f)) => Outcome::Fail(f),
        Ok(Err(e)) => Outcome::Error(e),
        Err(p) => {
            let msg = p
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| p.downcast_ref::<&str>().map(|s| s.to_string()))
                .unwrap_or_else(|| "panic".into());
            Outcome::Error(format!("panic: {msg}"))
        }
    }
}

// ------------------------------------------------------------------ checks
impl Ctx {
    pub fn net(&self, name: &str) -> Result<u32, String> {
        self.ckt.flat.net(name).ok_or(format!("no net {name}"))
    }
    pub fn name(&self, n: u32) -> String {
        self.ckt.flat.name(n).to_string()
    }
    fn root_name(&self, r: usize) -> String {
        if r == MULTI {
            "multi".into()
        } else {
            self.pf.report.roots[r].clone()
        }
    }

    /// pulsefind lists a clock/pulse-controlled latch with `net` in its storage,
    /// conditioned on a root whose name starts with `root` (if given), transparent
    /// at root value `tw` (if given).
    pub fn latch(&self, net: &str, root: Option<&str>, tw: Option<bool>) -> Result<(), String> {
        let n = self.net(net)?;
        let Some(l) = self.pf.latches.iter().find(|l| l.storage.contains(&n)) else {
            return Err(format!("{net}: no clock/pulse-controlled latch ({})", self.why_not(n)));
        };
        if let Some(r) = root {
            if !l.root.starts_with(r) {
                return Err(format!("{net}: latch root {} (want {r}*)", l.root));
            }
        }
        if tw.is_some() && l.transparent_when != tw {
            return Err(format!("{net}: {} transparent_when {:?} (want {tw:?})", l.class, l.transparent_when));
        }
        Ok(())
    }

    /// Short explanation of why a net is not in a latch (for failure messages).
    pub fn why_not(&self, n: u32) -> String {
        let rep = &self.pf.report;
        match rep.loop_of[n as usize] {
            None => {
                let ccc = self.ckt.ccc_of[n as usize];
                let opaque = ccc.is_some_and(|c| self.ckt.tables[c].is_none());
                format!(
                    "in no loop{}{}",
                    if opaque { ", CCC opaque" } else { "" },
                    if self.ckt.flat.is_supply[n as usize] { ", net is a supply" } else { "" }
                )
            }
            Some(li) => {
                let l = &rep.loops[li];
                let core = l.cores.iter().find(|c| c.nets.contains(&n));
                format!(
                    "loop {:?}{}{}{}, core {:?}",
                    l.parity,
                    if l.oscillator { " osc" } else { "" },
                    if l.pass { " pass" } else { "" },
                    if l.undecided { " undecided" } else { "" },
                    core.map(|c| format!("{:?} clocks={:?}", c.class, c.clock_inputs.iter().map(|&x| self.name(x)).collect::<Vec<_>>()))
                )
            }
        }
    }

    /// `net` (a clocked node held by a keeper: domino) is reported as a latch
    /// (R6: an even loop a clock enters, with data).
    pub fn keeper_candidate(&self, net: &str) -> Result<(), String> {
        let n = self.net(net)?;
        match self.pf.latches.iter().find(|l| l.storage.contains(&n)) {
            Some(_) => Ok(()),
            None => Err(format!("{net}: not reported (want a latch: clocked keeper loop)")),
        }
    }

    pub fn no_latch(&self, net: &str) -> Result<(), String> {
        let n = self.net(net)?;
        match self.pf.latches.iter().find(|l| l.storage.contains(&n)) {
            Some(l) => Err(format!("{net}: reported as {} latch (root {})", l.class, l.root)),
            None => Ok(()),
        }
    }

    /// `net` is clock-like with a root whose name starts with `root`.
    pub fn clock(&self, net: &str, root: &str) -> Result<(), String> {
        let n = self.net(net)?;
        match self.pf.report.clocks.get(&n) {
            None => Err(format!("{net}: not clock-like")),
            Some(c) if !self.root_name(c.root).starts_with(root) => {
                Err(format!("{net}: clock root {} (want {root}*)", self.root_name(c.root)))
            }
            Some(_) => Ok(()),
        }
    }

    /// `net` is clock-like with a known phase relative to its root.
    pub fn clock_phase(&self, net: &str, inverted: bool) -> Result<(), String> {
        let n = self.net(net)?;
        match self.pf.report.clocks.get(&n) {
            Some(c) if c.phase == Some(inverted) => Ok(()),
            other => Err(format!("{net}: clock {:?} (want phase inverted={inverted})", other)),
        }
    }

    pub fn not_clock(&self, net: &str) -> Result<(), String> {
        let n = self.net(net)?;
        match self.pf.report.clocks.get(&n) {
            Some(c) => Err(format!("{net}: clock-like (root {})", self.root_name(c.root))),
            None => Ok(()),
        }
    }

    pub fn root(&self, prefix: &str) -> Result<(), String> {
        if self.pf.report.roots.iter().any(|r| r.starts_with(prefix)) {
            Ok(())
        } else {
            Err(format!("no root {prefix}* (roots {:?})", self.pf.report.roots))
        }
    }

    pub fn supply(&self, net: &str, want: bool) -> Result<(), String> {
        let n = self.net(net)?;
        if self.ckt.flat.is_supply[n as usize] == want {
            Ok(())
        } else {
            Err(format!("{net}: is_supply={} (want {want})", !want))
        }
    }

    /// Every MOS typed by the model rules.
    pub fn typed(&self) -> Result<(), String> {
        let t = &self.ckt.typing;
        if t.typed == t.mos {
            Ok(())
        } else {
            Err(format!("typing: {}/{} typed by the model rules", t.typed, t.mos))
        }
    }

    /// No CCC is too large to tabulate.
    pub fn no_opaque(&self) -> Result<(), String> {
        let big: Vec<usize> = (0..self.ckt.cccs.len()).filter(|&c| self.ckt.tables[c].is_none()).collect();
        if big.is_empty() {
            Ok(())
        } else {
            let c = &self.ckt.cccs[big[0]];
            Err(format!("{} opaque CCC(s), e.g. {} nets / {} inputs", big.len(), c.nets.len(), c.inputs.len()))
        }
    }

    /// pulsefind made a pulse/one-shot root whose net is `net`.
    pub fn pulse_root(&self, net: &str) -> Result<(), String> {
        let n = self.net(net)?;
        if self.pf.derived.iter().any(|d| self.pf.findings[d.finding].net == n) {
            Ok(())
        } else {
            Err(format!(
                "{net}: no derived root (findings: {:?})",
                self.pf.findings.iter().map(|f| format!("{:?}@{}", f.kind, self.name(f.net))).collect::<Vec<_>>()
            ))
        }
    }

    /// Data inputs reported for the latch holding `net` include `input`.
    pub fn latch_input(&self, net: &str, input: &str) -> Result<(), String> {
        let n = self.net(net)?;
        let i = self.net(input)?;
        let Some(l) = self.pf.latches.iter().find(|l| l.storage.contains(&n)) else {
            return Err(format!("{net}: no latch"));
        };
        if l.data.contains(&i) {
            Ok(())
        } else {
            Err(format!("{net}: inputs {:?} (want {input})", l.data.iter().map(|&x| self.name(x)).collect::<Vec<_>>()))
        }
    }

    pub fn count_latches(&self, want: usize) -> Result<(), String> {
        let n = self.pf.latches.len();
        if n == want {
            Ok(())
        } else {
            Err(format!("{n} latches (want {want})"))
        }
    }
}

// ------------------------------------------------------------------ cone mode
/// Latches (by storage net names) that latchfind finds on the full flat netlist
/// but not with `--cone` (only the instances the clock reaches flattened).
/// R1: with `rules`, a run on `top` stops before the analysis because some
/// MOS model matches neither `nmos` nor `pmos` (the `--check` list names it).
pub fn stops_on_untyped_models(top: &str, rules: &str) -> Result<(), String> {
    let cfg = Config::parse(rules)?;
    let texts: Vec<String> =
        FILES.iter().map(|f| std::fs::read_to_string(format!("{DIR}{f}")).map_err(|e| format!("{f}: {e}"))).collect::<Result<_, _>>()?;
    let lib = cdl::parse_all(&texts, &cfg)?;
    let u = lib.undefined_masters(Some(top), &cfg)?;
    if u.iter().any(|x| x.model) {
        Ok(())
    } else {
        Err(format!("no untyped MOS model listed: {:?}", u.iter().map(|x| &x.master).collect::<Vec<_>>()))
    }
}

/// A non-empty result means the cone dropped a latch: a false negative.
pub fn cone_misses(top: &str, clocks: &[&str], rules: Option<&str>) -> Result<Vec<String>, String> {
    let rules_text = match rules {
        Some(r) => r.to_string(),
        None => std::fs::read_to_string(format!("{DIR}rules.cfg")).map_err(|e| e.to_string())?,
    };
    let cfg = Config::parse(&rules_text)?;
    let texts: Vec<String> =
        FILES.iter().map(|f| std::fs::read_to_string(format!("{DIR}{f}")).map_err(|e| format!("{f}: {e}"))).collect::<Result<_, _>>()?;
    let clocks: Vec<String> = clocks.iter().map(|s| s.to_string()).collect();
    let lib = cdl::parse_all(&texts, &cfg)?;
    let names = |ckt: &Circuit, recs: &[latches::LatchRecord]| -> Vec<Vec<String>> {
        recs.iter()
            .map(|r| {
                let mut v: Vec<String> = r.storage.iter().map(|&n| ckt.flat.name(n).to_string()).collect();
                v.sort();
                v
            })
            .collect()
    };
    let full_ckt = Circuit::build(lib.flatten(Some(top), &cfg)?, &cfg);
    let full_rep = latchfind::analysis::analyze(&full_ckt, &clocks)?;
    let full = names(&full_ckt, &latches::latches(&full_ckt, &full_rep, false));
    let mut cache = latchfind::cache::CccCache::default();
    let (cone_ckt, cone_rep, _) = latchfind::cone::run(&lib, Some(top), &cfg, &clocks, &mut cache)?;
    let cone = names(&cone_ckt, &latches::latches(&cone_ckt, &cone_rep, false));
    // a latch is kept when some cone latch shares a storage net name with it
    Ok(full
        .into_iter()
        .filter(|f| !cone.iter().any(|c| c.iter().any(|n| f.contains(n))))
        .map(|f| f.join("+"))
        .collect())
}

/// Instances `--cone` expands / leaves closed for a top cell.
pub fn cone_stats(top: &str, clocks: &[&str]) -> Result<(usize, usize), String> {
    let cfg = Config::parse(&std::fs::read_to_string(format!("{DIR}rules.cfg")).map_err(|e| e.to_string())?)?;
    let texts: Vec<String> =
        FILES.iter().map(|f| std::fs::read_to_string(format!("{DIR}{f}")).map_err(|e| format!("{f}: {e}"))).collect::<Result<_, _>>()?;
    let clocks: Vec<String> = clocks.iter().map(|s| s.to_string()).collect();
    let lib = cdl::parse_all(&texts, &cfg)?;
    let mut cache = latchfind::cache::CccCache::default();
    let (_, _, st) = latchfind::cone::run(&lib, Some(top), &cfg, &clocks, &mut cache)?;
    Ok((st.opened, st.closed))
}

/// Latch lines of a full flatten and of `--hier` that differ (missing from
/// `--hier`, extra in `--hier`). Derived root names (OSC/DIV) are compared
/// without their number and instance path: `--hier` numbers them per level.
pub fn hier_diff(top: &str, clocks: &[&str], rules: Option<&str>) -> Result<(Vec<String>, Vec<String>), String> {
    let rules_text = match rules {
        Some(r) => r.to_string(),
        None => std::fs::read_to_string(format!("{DIR}rules.cfg")).map_err(|e| e.to_string())?,
    };
    let cfg = Config::parse(&rules_text)?;
    let texts: Vec<String> =
        FILES.iter().map(|f| std::fs::read_to_string(format!("{DIR}{f}")).map_err(|e| format!("{f}: {e}"))).collect::<Result<_, _>>()?;
    let clocks: Vec<String> = clocks.iter().map(|s| s.to_string()).collect();
    let lib = cdl::parse_all(&texts, &cfg)?;
    let full_ckt = Circuit::build(lib.flatten(Some(top), &cfg)?, &cfg);
    let full_rep = latchfind::analysis::analyze(&full_ckt, &clocks)?;
    let recs = latches::latches(&full_ckt, &full_rep, false);
    let full: Vec<String> = latches::to_jsonl(&full_ckt, &full_rep, &recs).lines().map(norm_roots).collect();
    let mut cache = latchfind::cache::CccCache::default();
    let h = latchfind::hier::Hier::run(&lib, Some(top), &cfg, &clocks, &mut cache, &mut Default::default(), false, false)?;
    let mut buf = vec![];
    h.write_latches(&mut buf).map_err(|e| e.to_string())?;
    let hl: Vec<String> = String::from_utf8_lossy(&buf).lines().map(norm_roots).collect();
    let missing = full.iter().filter(|l| !hl.contains(l)).cloned().collect();
    let extra = hl.iter().filter(|l| !full.contains(l)).cloned().collect();
    Ok((missing, extra))
}

fn norm_roots(l: &str) -> String {
    let mut o = String::new();
    for (k, part) in l.split('"').enumerate() {
        if k > 0 {
            o.push('"');
        }
        let last = part.rsplit('/').next().unwrap_or(part);
        if last.len() > 3 && (last.starts_with("OSC") || last.starts_with("DIV")) && last[3..].chars().all(|c| c.is_ascii_digit()) {
            o.push_str(&last[..3]);
        } else {
            o.push_str(part);
        }
    }
    o
}
