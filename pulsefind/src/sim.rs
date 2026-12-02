//! Unit-delay ternary evaluation on latchfind's CCC truth tables.
//! Not circuit simulation: each CCC has an integer delay (1 by default), values are
//! {0,1,X}, Z means "keeps its previous value", and a newer evaluation of a CCC
//! cancels its still-pending output (inertial). Used only to find Boolean steady
//! states and to order events by stage count.

use latchfind::circuit::{Circuit, Val};
use latchfind::fx::{FxHashMap as HashMap, FxHashSet as HashSet};
use std::collections::{BTreeMap, BTreeSet};

/// net -> CCCs that use it as a gate input.
pub struct Graph {
    pub fanout: Vec<Vec<usize>>,
}

impl Graph {
    pub fn new(ckt: &Circuit) -> Graph {
        let mut fanout = vec![vec![]; ckt.flat.net_names.len()];
        for (c, cc) in ckt.cccs.iter().enumerate() {
            for &i in &cc.inputs {
                fanout[i as usize].push(c);
            }
        }
        Graph { fanout }
    }
}

/// Ternary evaluation of CCC `c`: X inputs are enumerated (up to 10 of them).
pub fn eval_ternary(ckt: &Circuit, c: usize, val: &dyn Fn(u32) -> Val) -> Vec<Val> {
    let cc = &ckt.cccs[c];
    let no = cc.outputs.len();
    let Some(t) = &ckt.tables[c] else { return vec![Val::X; no] };
    let mut base = 0usize;
    let mut xs = vec![];
    for (i, &n) in cc.inputs.iter().enumerate() {
        match val(n) {
            Val::One => base |= 1 << i,
            Val::Zero => {}
            _ => xs.push(i),
        }
    }
    if xs.len() > 10 {
        return vec![Val::X; no];
    }
    let mut res: Vec<Option<Val>> = vec![None; no];
    for m in 0..(1usize << xs.len()) {
        let mut r = base;
        for (j, &i) in xs.iter().enumerate() {
            if (m >> j) & 1 == 1 {
                r |= 1 << i;
            }
        }
        for (o, slot) in res.iter_mut().enumerate() {
            let v = t.vals[r * no + o];
            *slot = Some(match *slot {
                None => v,
                Some(p) if p == v => p,
                _ => Val::X,
            });
        }
    }
    res.into_iter().map(|v| v.unwrap_or(Val::X)).collect()
}

pub struct Trace {
    /// (time, net, new value), in time order.
    pub events: Vec<(u32, u32, Val)>,
    pub settled: bool,
}

impl Trace {
    pub fn waveform(&self, net: u32, init: Val) -> Vec<(u32, Val)> {
        let mut w = vec![(0, init)];
        for &(t, n, v) in &self.events {
            if n == net && w.last().map(|x| x.1) != Some(v) {
                w.push((t, v));
            }
        }
        w
    }
}

#[derive(Clone)]
pub struct Sim<'a> {
    pub ckt: &'a Circuit,
    pub g: &'a Graph,
    pub region: HashSet<usize>,
    pub vals: HashMap<u32, Val>,
    pub delay: HashMap<usize, u32>,
}

impl<'a> Sim<'a> {
    pub fn new(ckt: &'a Circuit, g: &'a Graph, region: &[usize]) -> Sim<'a> {
        Sim { ckt, g, region: region.iter().copied().collect(), vals: HashMap::default(), delay: HashMap::default() }
    }

    pub fn get(&self, n: u32) -> Val {
        self.vals.get(&n).copied().unwrap_or(Val::X)
    }

    /// Apply `changes` at t=0 (and evaluate every region CCC once), propagate until
    /// quiet or `tmax`.
    pub fn run(&mut self, changes: &[(u32, Val)], tmax: u32) -> Trace {
        let mut events = vec![];
        let mut pending: BTreeMap<u32, Vec<(u32, Val, u64)>> = BTreeMap::new();
        let mut token: HashMap<u32, u64> = HashMap::default();
        let mut next_tok: u64 = 1;
        pending.insert(0, changes.iter().map(|&(n, v)| (n, v, 0)).collect());
        let mut seed: Vec<usize> = self.region.iter().copied().collect();
        seed.sort();
        let mut first = true;
        while let Some((&t, _)) = pending.iter().next() {
            if t > tmax {
                return Trace { events, settled: false };
            }
            let batch = pending.remove(&t).unwrap();
            let mut touched: BTreeSet<usize> = BTreeSet::new();
            for (n, v, tok) in batch {
                if tok != 0 && token.get(&n) != Some(&tok) {
                    continue; // cancelled by a newer evaluation
                }
                if self.get(n) != v {
                    self.vals.insert(n, v);
                    events.push((t, n, v));
                    for &c in &self.g.fanout[n as usize] {
                        if self.region.contains(&c) {
                            touched.insert(c);
                        }
                    }
                }
            }
            if first {
                touched.extend(seed.iter().copied());
                first = false;
            }
            for c in touched {
                let outs = {
                    let vals = &self.vals;
                    eval_ternary(self.ckt, c, &|n| vals.get(&n).copied().unwrap_or(Val::X))
                };
                let d = self.delay.get(&c).copied().unwrap_or(1);
                for (&o, v) in self.ckt.cccs[c].outputs.iter().zip(outs) {
                    if v == Val::Z {
                        continue; // holds charge
                    }
                    next_tok += 1;
                    token.insert(o, next_tok);
                    if self.get(o) != v {
                        pending.entry(t + d).or_default().push((o, v, next_tok));
                    }
                }
            }
        }
        Trace { events, settled: true }
    }
}

/// A waveform that leaves `init` and finally returns to it: (level, start, width).
/// Level is the first binary value seen other than `init`, else X.
pub fn pulse_of(w: &[(u32, Val)], init: Val) -> Option<(Val, u32, u32)> {
    if w.len() < 3 || w.last().unwrap().1 != init {
        return None;
    }
    let t0 = w[1].0;
    let t1 = w.last().unwrap().0;
    let lvl = w[1..w.len() - 1]
        .iter()
        .map(|x| x.1)
        .find(|&v| v != init && matches!(v, Val::Zero | Val::One))
        .unwrap_or(Val::X);
    Some((lvl, t0, t1 - t0))
}
