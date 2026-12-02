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

pub struct PulseHook {
    pub opt: Options,
    /// Expand every small child, not only the clock-reached ones (pulses made from
    /// data nets, e.g. address-transition detectors, in a cell a clock reaches).
    pub open_all: bool,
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

    fn derive(&self, _master: Option<&str>, ckt: &Circuit, rep: &Report) -> LevelDerived {
        // stage 0 = the clocked ports of this level (the TOP clocks at the top)
        let srcs: Vec<String> = ckt
            .flat
            .top_ports
            .iter()
            .filter(|n| rep.clocks.contains_key(n))
            .map(|&n| ckt.flat.name(n).to_string())
            .collect();
        let g = Graph::new(ckt);
        let findings = Detector::new(ckt, &g, rep, &srcs, self.opt).run();
        let sel = select_roots(&findings, rep);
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
            });
        }
        // ambiguous findings that reach a clock net of this level (a latch ctrl candidate)
        let rooted: HashSet<usize> = sel.iter().map(|x| x.0).collect();
        let ctrl_review = ambiguous_reach(ckt, &g, rep, &findings, &rooted, self.opt.depth, &|x| rep.clocks.contains_key(&x), false);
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
    let hook = PulseHook { opt, open_all };
    let h = Hier::run_hooked(lib, top, cfg, clocks, &mut cache, &mut state, false, false, Some(&hook))?;
    let roots = h.derived_roots();
    let review: FxHashMap<String, Vec<String>> = roots.iter().map(|(n, _, r)| (n.clone(), r.clone())).collect();
    let io = |e: std::io::Error| e.to_string();
    for c in clocks {
        let name = c.split(':').next().unwrap_or("");
        writeln!(w, "{{\"type\":\"root\",\"name\":{},\"kind\":\"top_clock\"}}", latchfind::latches::js(name)).map_err(io)?;
    }
    let mut used = FxHashSet::default();
    let latches = {
        let mut lw = LatchLines { inner: &mut *w, buf: vec![], id: 0 };
        h.write_latches_ext(&mut lw, &review, &mut used).map_err(io)?
    };
    let mut shown = 0usize;
    let mut seen: HashSet<&str> = HashSet::new();
    for (name, line, _) in &roots {
        if (all || used.contains(name)) && seen.insert(name) {
            writeln!(w, "{line}").map_err(io)?;
            shown += 1;
        }
    }
    let st = RunStats { latches, roots_shown: shown, root_instances: roots.len(), hier: h.stats.clone() };
    // skip freeing per-cell results of a big run
    std::mem::forget(h);
    Ok(st)
}

/// Rewrites latchfind's latch lines into pulsefind's latch record: adds `type` and
/// `id`, `data` -> `input`, ctrl `inverted` 0/1 -> `phase` "+"/"-".
struct LatchLines<'w> {
    inner: &'w mut dyn Write,
    buf: Vec<u8>,
    id: usize,
}

impl Write for LatchLines<'_> {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.buf.extend_from_slice(b);
        while let Some(p) = self.buf.iter().position(|&c| c == b'\n') {
            let line: Vec<u8> = self.buf.drain(..=p).collect();
            let line = String::from_utf8_lossy(&line[..line.len() - 1]).into_owned();
            // net names are JSON strings with their quotes escaped, so these tokens
            // only occur as keys / values of the record itself
            let line = line
                .replacen("{\"class\":", &format!("{{\"type\":\"latch\",\"id\":{},\"class\":", self.id), 1)
                .replacen("\"data\":[", "\"input\":[", 1)
                .replace("\"inverted\":0", "\"phase\":\"+\"")
                .replace("\"inverted\":1", "\"phase\":\"-\"")
                .replace("\"inverted\":null", "\"phase\":null");
            self.id += 1;
            writeln!(self.inner, "{line}")?;
        }
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}
