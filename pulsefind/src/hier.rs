//! `--hier`: pulse detection on latchfind's hierarchical analysis.
//!
//! latchfind's `Hier` analyzes every subckt once per clock context and reuses the
//! result for every instance, so memory follows the largest level, not the
//! flattened chip. [`PulseHook`] runs the pulse detector on each analyzed level
//! (with its small clock-reached children expanded, so a chop made of gate cells
//! is whole) and hands the pulse / one-shot / free-oscillator outputs back as
//! derived roots; latchfind seeds them and propagates them like any clock.
//! A pulse generator is found once per (cell, clock context), not per instance.

use crate::pulse::{Detector, Finding, Options, ValExt};
use crate::sim::Graph;
use crate::{ambiguous_reach, root_tags, select_roots};
use latchfind::analysis::{Derived, Report};
use latchfind::cache::CccCache;
use latchfind::cdl::Library;
use latchfind::circuit::Circuit;
use latchfind::config::Config;
use latchfind::cone::ConeState;
use latchfind::fx::{FxHashMap, FxHashSet};
use latchfind::hier::{DerivedRoot, Field, Hier, HierStats, LevelDerived, LevelHook, OpenSmall, TextPart};
use std::collections::HashSet;
use std::io::Write;

/// Findings [`PulseHook::last`] holds at most (a few hundred bytes each).
const LAST_FINDINGS: usize = 100_000;

pub struct PulseHook {
    pub opt: Options,
    /// Expand every small child, not only the clock-reached ones (pulses made from
    /// data nets, e.g. address-transition detectors, in a cell a clock reaches).
    pub open_all: bool,
    /// Data-stem work over all levels: (reconvergence points examined, levels
    /// where `Options::data_budget` ran out: (master, data stems skipped)).
    pub data_work: std::cell::RefCell<(usize, Vec<(String, usize)>)>,
    /// Findings of recent searches, by a fingerprint of the circuit and report
    /// (the same level in another context or round often searches the same).
    pub last: std::cell::RefCell<FxHashMap<u64, std::rc::Rc<Vec<Finding>>>>,
    /// Odd-loop toggle results (see [`crate::pulse::LoopCore`]): a level searched
    /// again in another context or round usually has the same loops.
    pub loops: crate::pulse::LoopMemo,
    /// Reconvergence region simulations (see [`crate::pulse::ReconvMemo`]):
    /// the same pulse generator shape on many branches, levels and contexts.
    pub reconv: std::cell::RefCell<crate::pulse::ReconvMemo>,
}

fn kind_str(f: &Finding) -> &'static str {
    crate::kind_name(f.kind)
}

impl LevelHook for PulseHook {
    fn open_small(&self) -> OpenSmall {
        if self.open_all {
            OpenSmall::All
        } else {
            OpenSmall::Reconvergent
        }
    }

    fn ctrl_only(&self) -> bool {
        self.opt.latch_only
    }

    fn derive(&self, master: Option<&str>, ckt: &Circuit, search: &Report, rep: &Report, from_data: &[bool], ctrl: &[bool]) -> LevelDerived {
        let t0 = std::time::Instant::now();
        let g = Graph::new(ckt);
        crate::stats::time(crate::stats::Step::Setup, t0);
        // the search depends only on the circuit and `search`: a later round
        // whose seeds did not change, or another context that clocks the same
        // nets, gets the findings found before
        // the circuit: master and what is flattened
        let ckt_key = {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            master.hash(&mut h);
            let f = &ckt.flat;
            (f.net_names.len(), f.devices.len(), f.closed.len()).hash(&mut h);
            for &i in &f.closed {
                f.instances[i].path.hash(&mut h);
            }
            h.finish()
        };
        let key = {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            ckt_key.hash(&mut h);
            let mut c: Vec<(u32, usize, Option<bool>)> = search.clocks.iter().map(|(&n, k)| (n, k.root, k.phase)).collect();
            c.sort_unstable();
            c.hash(&mut h);
            let mut d: Vec<u32> = search.dynamic.iter().copied().collect();
            d.sort_unstable();
            d.hash(&mut h);
            search.roots.hash(&mut h);
            from_data.hash(&mut h);
            ctrl.hash(&mut h);
            search.reach_top.hash(&mut h);
            h.finish()
        };
        let cached = self.last.borrow().get(&key).cloned();
        let findings: std::rc::Rc<Vec<Finding>> = match cached {
            Some(f) => {
                crate::stats::search(true);
                f
            }
            None => {
                // stage 0 = the clocked ports of this level (the TOP clocks at the
                // top), except those clocked by a pulse root made from data
                let srcs: Vec<String> = ckt
                    .flat
                    .top_ports
                    .iter()
                    .filter(|n| {
                        search.clocks.get(n).is_some_and(|c| c.root == latchfind::analysis::MULTI || !from_data.get(c.root).copied().unwrap_or(false))
                    })
                    .map(|&n| ckt.flat.name(n).to_string())
                    .collect();
                let t0 = std::time::Instant::now();
                let det = Detector::new_from_data(ckt, &g, search, &srcs, self.opt, from_data.to_vec()).with_ctrl(ctrl.to_vec()).with_loop_memo(&self.loops, ckt_key).with_reconv_memo(&self.reconv);
                crate::stats::time(crate::stats::Step::Setup, t0);
                crate::stats::search(false);
                let f = std::rc::Rc::new(det.run());
                let (used, skipped) = det.data_work();
                let mut dw = self.data_work.borrow_mut();
                dw.0 += used;
                if skipped > 0 {
                    let m = master.unwrap_or("(top)");
                    if !dw.1.iter().any(|x| x.0 == m) {
                        dw.1.push((m.to_string(), skipped));
                    }
                }
                // bounded by findings held, not by searches: one search of a
                // large level can hold many thousands
                let mut last = self.last.borrow_mut();
                let held: usize = last.values().map(|v| v.len()).sum();
                if last.len() >= 256 || held + f.len() > LAST_FINDINGS {
                    last.clear();
                }
                if f.len() <= LAST_FINDINGS {
                    last.insert(key, f.clone());
                }
                f
            }
        };
        let findings = &findings[..];
        let sel = select_roots(findings, search);
        let nm = |n: u32| ckt.flat.name(n).to_string();
        let mut roots = vec![];
        for (i, name, clear_osc) in &sel {
            let f = &findings[*i];
            let mut fields: Vec<(String, Field)> = vec![
                ("kind".into(), Field::Raw(format!("\"{}\"", kind_str(f)))),
                ("net".into(), Field::Net(f.net)),
                ("from_clock".into(), Field::Raw(f.from_clock.to_string())),
                ("confidence".into(), Field::Raw(format!("\"{}\"", f.confidence))),
            ];
            if let Some(st) = f.stem {
                fields.push(("stem".into(), Field::Net(st)));
            }
            if !f.cond.is_empty() {
                let mut parts = vec![];
                for (k, alt) in f.cond.iter().enumerate() {
                    if k > 0 {
                        parts.push(TextPart::Lit(" | ".into()));
                    }
                    for (j, &(n, v)) in alt.iter().enumerate() {
                        if j > 0 {
                            parts.push(TextPart::Lit(",".into()));
                        }
                        parts.push(TextPart::Net(n));
                        parts.push(TextPart::Lit(format!("={}", v as u8)));
                    }
                }
                fields.push(("condition".into(), Field::Text(parts)));
            }
            let pulses = f
                .pulses
                .iter()
                .map(|p| {
                    format!(
                        "{{\"edge\":\"{}\",\"level\":\"{}\",\"start_stages\":{},\"width_stages\":{}}}",
                        p.edge.as_str(),
                        p.level.ch(),
                        p.start,
                        p.width
                    )
                })
                .collect::<Vec<_>>()
                .join(",");
            fields.push(("pulses".into(), Field::Raw(format!("[{pulses}]"))));
            roots.push(DerivedRoot {
                derived: Derived { net: f.net, name: name.clone(), clear_osc: *clear_osc },
                fields,
                review: root_tags(f, None, &nm),
                // a pulse made from a data net (or a free-running oscillator):
                // what it clocks is data in a flat run too
                from_data: !f.from_clock,
            });
        }
        // ambiguous findings that reach a clock net of this level (a latch ctrl candidate)
        let rooted: HashSet<usize> = sel.iter().map(|x| x.0).collect();
        let t0 = std::time::Instant::now();
        let ctrl_review = ambiguous_reach(ckt, &g, rep, findings, &rooted, self.opt.depth, &|x| rep.clocks.contains_key(&x), false);
        crate::stats::time(crate::stats::Step::Review, t0);
        LevelDerived { roots, ctrl_review }
    }
}

/// Counts of a [`run`].
#[derive(Debug, Default, Clone)]
pub struct RunStats {
    pub latches: usize,
    pub roots_shown: usize,
    pub root_instances: usize,
    pub hier: HierStats,
    /// Reconvergence points examined from data stems (all levels).
    pub data_used: usize,
    /// Levels where the data-stem budget ran out: (master, data stems skipped).
    pub data_limited: Vec<(String, usize)>,
    /// `--profile` lines (see `latchfind::hier::Hier::write_profile`), when
    /// `latchfind::hier::PROFILE` was set.
    pub profile: Vec<u8>,
    /// Supplies of unknown level a result depends on (`latchfind::rails`).
    pub rails: latchfind::rails::Asks,
    /// Where clocks stop without reaching a latch (`latchfind::diag`).
    pub ends: Vec<latchfind::diag::End>,
    /// Large cells a clocked structure crosses into, kept closed.
    pub notes: Vec<(String, String, &'static str)>,
    /// Reconvergence regions simulated (the others had the shape of one
    /// simulated before; see [`crate::pulse::ReconvMemo`]).
    pub reconv_simulated: usize,
}

/// Run the hierarchical analysis and write JSONL: one `root` record per TOP clock,
/// one `latch` record per latch instance, and one `root` record per derived root
/// instance that controls a latch (all of them with `all`).
#[allow(clippy::too_many_arguments)]
pub fn run(
    lib: &Library,
    top: Option<&str>,
    cfg: &Config,
    clocks: &[String],
    opt: Options,
    open_all: bool,
    all: bool,
    w: &mut dyn Write,
) -> Result<RunStats, String> {
    let mut cache = CccCache::default();
    let mut state = ConeState::default();
    let mut opt = opt;
    if all {
        // every pulse is listed, not only those that control a latch
        opt.latch_only = false;
    }
    let hook = PulseHook { opt, open_all, data_work: Default::default(), last: Default::default(), loops: Default::default(), reconv: Default::default() };
    let h = Hier::run_hooked(lib, top, cfg, clocks, &mut cache, &mut state, false, false, Some(&hook))?;
    // the searches' memos are not needed for the output
    hook.last.borrow_mut().clear();
    hook.loops.borrow_mut().clear();
    let reconv_simulated = hook.reconv.borrow().misses;
    *hook.reconv.borrow_mut() = Default::default();
    let io = |e: std::io::Error| e.to_string();
    // The derived roots are walked twice rather than kept: a full chip has
    // hundreds of thousands of root instances. First their review tags (only
    // the roots that have some), then, after the latches, the records of
    // those a latch uses.
    let mut review: FxHashMap<String, Vec<String>> = FxHashMap::default();
    let mut root_instances = 0usize;
    h.for_each_derived_root(false, &mut |n, _, r| {
        root_instances += 1;
        // the last record of a name counts (as a map collected from all)
        if r.is_empty() {
            review.remove(n);
        } else {
            review.insert(n.to_string(), r.to_vec());
        }
        Ok(())
    })
    .map_err(io)?;
    for c in clocks {
        let name = c.split(':').next().unwrap_or("");
        writeln!(w, "{{\"type\":\"root\",\"name\":{},\"kind\":\"top_clock\"}}", latchfind::latches::js(name)).map_err(io)?;
    }
    let mut used = FxHashSet::default();
    // pulsefind's record form: `type` and `id` first, `input`, ctrl `phase`
    let latches = h.write_latches_ext(&mut *w, &review, &mut used, true).map_err(io)?;
    drop(review);
    let mut shown = 0usize;
    // the first record of each name (with `all`, of every root; else of the
    // roots a latch uses: each is taken out of `used` once written)
    let mut seen: FxHashSet<String> = FxHashSet::default();
    h.for_each_derived_root(true, &mut |name, line, _| {
        let first = if all { seen.insert(name.to_string()) } else { used.remove(name) };
        if first {
            writeln!(w, "{line}")?;
            shown += 1;
        }
        Ok(())
    })
    .map_err(io)?;
    let (data_used, data_limited) = hook.data_work.borrow().clone();
    let mut profile = vec![];
    if h.profile {
        h.write_profile(&mut profile).map_err(io)?;
    }
    let st = RunStats { latches, roots_shown: shown, root_instances, hier: h.stats.clone(), data_used, data_limited, profile, rails: h.rail_asks(), ends: latchfind::diag::hier_ends(&h), notes: h.boundary_notes_all(), reconv_simulated };
    // skip freeing per-cell results of a big run
    std::mem::forget(h);
    Ok(st)
}

