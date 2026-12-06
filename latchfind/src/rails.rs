//! Which supplies of unknown level (R2: no bulk / source use, no `rail_high` /
//! `rail_low` rule) a result actually depends on, so that only those are asked.
//!
//! A MOS whose gate is such a supply is read as X (never guessed on or off).
//! Most of them sit where no clock or pulse goes (bias of an analog block, a
//! reference no latch sees): their level changes nothing that is reported.
//! A supply is asked only when, after the analysis:
//!
//! - `clock`: a clock-like net (clock or pulse) enters a CCC with a MOS gated
//!   by it, and an output of that CCC that is not clock-like (and not a
//!   storage net) is X in some row of the CCC's table: whether the clock gets
//!   through there depends on the supply's level;
//! - `latch`: a reported (clocked) latch has a storage net in a CCC with a MOS
//!   gated by it (review code `unknown_rail`): the loop may exist only through
//!   that device.
//!
//! No level is guessed here: the list only says where to look. A clock that
//! stops before it reaches such a CCC cannot see it, so after a level is given
//! a new run can ask for supplies further down the clock path.

use crate::analysis::Report;
use crate::cdl::DevKind;
use crate::circuit::{Circuit, Val};
use crate::fx::FxHashMap;
use crate::latches::LatchRecord;

/// Why a supply is asked.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Need {
    /// A clock enters a CCC gated by it and stops at an X output.
    Clock,
    /// A latch's storage is in a CCC gated by it.
    Latch,
}

impl Need {
    pub fn name(self) -> &'static str {
        match self {
            Need::Clock => "clock",
            Need::Latch => "latch",
        }
    }
}

/// One place where a supply of unknown level decides a result (net ids of
/// the circuit): `at` is the X output (clock) or a storage net (latch), `by`
/// the clock-like input that enters there (clock; `at` for a latch).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RailNeed {
    pub rail: u32,
    pub need: Need,
    pub at: u32,
    pub by: u32,
}

/// Supplies of unknown level gating a MOS in CCC `c`.
fn x_rails(ckt: &Circuit, c: usize) -> Vec<u32> {
    let mut v: Vec<u32> = ckt.cccs[c]
        .devs
        .iter()
        .filter_map(|&d| {
            let dv = &ckt.flat.devices[d];
            let g = dv.pins[1];
            (dv.kind == DevKind::Mos
                && ckt.flat.is_supply[g as usize]
                && ckt.rail[g as usize].is_none())
            .then_some(g)
        })
        .collect();
    v.sort_unstable();
    v.dedup();
    v
}

/// Places in this circuit where a supply of unknown level decides a clock or
/// latch result (see the module doc). `latches`: the reported latches
/// (unclocked ones are skipped). One entry per (supply, CCC).
pub fn rail_needs(ckt: &Circuit, rep: &Report, latches: &[LatchRecord]) -> Vec<RailNeed> {
    let mut out = vec![];
    if ckt.unknown_rail_gates.is_empty() {
        return out;
    }
    let mut done: FxHashMap<usize, ()> = FxHashMap::default();
    for (c, cc) in ckt.cccs.iter().enumerate() {
        if !ckt.x_ccc.get(c).copied().unwrap_or(false) {
            continue;
        }
        // without a table a clock passes by plain edges (nothing to ask)
        let Some(t) = ckt.tables.get(c).and_then(|t| t.as_ref()) else {
            continue;
        };
        let Some(&by) = cc.inputs.iter().find(|i| rep.clocks.contains_key(i)) else {
            continue;
        };
        let no = cc.outputs.len();
        let rows = t.vals.len() / no.max(1);
        let stuck = cc.outputs.iter().enumerate().find(|&(oi, &o)| {
            !rep.clocks.contains_key(&o)
                && !ckt.flat.is_supply[o as usize]
                && !rep.loop_of[o as usize].is_some_and(|l| rep.loops[l].storage())
                && (0..rows).any(|r| t.vals[r * no + oi] == Val::X)
        });
        if let Some((_, &at)) = stuck {
            done.insert(c, ());
            out.extend(x_rails(ckt, c).into_iter().map(|rail| RailNeed {
                rail,
                need: Need::Clock,
                at,
                by,
            }));
        }
    }
    let mut seen: FxHashMap<usize, ()> = FxHashMap::default();
    for r in latches {
        if r.ctrl.is_empty() {
            continue;
        }
        for &n in &r.storage {
            let Some(c) = ckt.ccc_of[n as usize] else {
                continue;
            };
            if !ckt.x_ccc[c] || seen.insert(c, ()).is_some() {
                continue;
            }
            out.extend(x_rails(ckt, c).into_iter().map(|rail| RailNeed {
                rail,
                need: Need::Latch,
                at: n,
                by: n,
            }));
        }
    }
    out
}

/// Supplies to ask, by full net name, over a whole run: per supply, how many
/// places and the first one seen (reason, `at`, `by`).
#[derive(Default, Debug, Clone)]
pub struct Asks {
    pub by_rail: std::collections::BTreeMap<String, (usize, Need, String, String)>,
}

impl Asks {
    pub fn add(&mut self, rail: String, need: Need, at: String, by: String) {
        let e = self
            .by_rail
            .entry(rail)
            .or_insert((0, need, at.clone(), by.clone()));
        e.0 += 1;
        // a clock stop is the more direct example
        if need < e.1 {
            (e.1, e.2, e.3) = (need, at, by);
        }
    }

    pub fn of_circuit(ckt: &Circuit, needs: &[RailNeed]) -> Asks {
        let mut a = Asks::default();
        for n in needs {
            let name = |x: u32| ckt.flat.name(x).to_string();
            a.add(name(n.rail), n.need, name(n.at), name(n.by));
        }
        a
    }

    pub fn is_empty(&self) -> bool {
        self.by_rail.is_empty()
    }

    /// Lines for stderr (None when nothing is asked). `others`: supplies of
    /// unknown level exist that no result depends on.
    pub fn render(&self, others: bool) -> Option<String> {
        if self.by_rail.is_empty() {
            return others.then(|| {
                "[rail] supplies of unknown level exist, but no clock, pulse or latch result depends on them: no rail_high / rail_low needed\n"
                    .to_string()
            });
        }
        let mut s = format!(
            "[rail] {} supply net(s) of unknown level decide a clock / pulse / latch result: give each a level with rail_high / rail_low \
             in the rules file (a regex on the last part of the name), then run again (a clock that gets through can reach more). \
             Supplies of unknown level not listed here change no result:\n",
            self.by_rail.len()
        );
        for (rail, (count, need, at, by)) in &self.by_rail {
            let more = if *count > 1 {
                format!(" (+{} more place(s))", count - 1)
            } else {
                String::new()
            };
            let why = match need {
                Need::Clock => format!("clock-like {by} goes in, {at} is X there, so the clock stops"),
                Need::Latch => format!("latch on {at} may exist only through it (review unknown_rail)"),
            };
            s.push_str(&format!("  {rail}  [{}] {why}{more}\n", need.name()));
        }
        Some(s)
    }
}
