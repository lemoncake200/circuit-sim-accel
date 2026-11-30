//! Unit-delay ternary evaluation on the extracted Boolean (switch-level) graph.
//! This is NOT circuit simulation: every CCC gets delay 1 (or a supplied integer
//! weight), values are {0,1,X}, and Z means "keeps its previous value".
//! It is used only to (a) find Boolean steady states and (b) order events by
//! stage count, which is the structural proxy for delay.

use crate::circuit::{Circuit, Val};
use std::collections::BTreeSet;

pub struct Sim<'a> {
    pub c: &'a Circuit,
    pub in_region: Vec<bool>, // per CCC
    pub vals: Vec<Val>,
    pub delay: Vec<u32>, // per CCC
}

pub struct Trace {
    /// (time, net, new value), in time order.
    pub events: Vec<(u32, usize, Val)>,
    pub settled: bool,
    pub end: u32,
}

impl Trace {
    pub fn waveform(&self, net: usize, init: Val) -> Vec<(u32, Val)> {
        let mut w = vec![(0, init)];
        for &(t, n, v) in &self.events { if n == net && w.last().map(|x| x.1) != Some(v) { w.push((t, v)); } }
        w
    }
}

impl<'a> Sim<'a> {
    pub fn new(c: &'a Circuit, region: &[usize]) -> Sim<'a> {
        let mut in_region = vec![false; c.cccs.len()];
        for &r in region { in_region[r] = true; }
        Sim { c, in_region, vals: vec![Val::X; c.names.len()], delay: vec![1; c.cccs.len()] }
    }

    /// Apply `changes` at t=0 and propagate until quiet or `tmax`.
    /// Inertial delay: a newer evaluation of a CCC cancels its still-pending output event,
    /// so pulses shorter than a stage's delay are swallowed (matters only for delay > 1).
    pub fn run(&mut self, changes: &[(usize, Val)], tmax: u32) -> Trace {
        let mut events = vec![];
        // pending[t] = list of (net, val, token); an entry is live if token == token[net]
        let mut pending: std::collections::BTreeMap<u32, Vec<(usize, Val, u64)>> = Default::default();
        let mut token: std::collections::HashMap<usize, u64> = Default::default();
        let mut next_tok: u64 = 1;
        pending.insert(0, changes.iter().map(|&(n, v)| (n, v, 0)).collect());
        // seed: evaluate every region CCC once at t=0 so unsettled initial states move
        let seed: Vec<usize> = (0..self.c.cccs.len()).filter(|&i| self.in_region[i]).collect();
        let mut first = true;
        let mut t_end = 0;
        while let Some((&t, _)) = pending.iter().next() {
            if t > tmax { return Trace { events, settled: false, end: tmax }; }
            let batch = pending.remove(&t).unwrap();
            t_end = t;
            let mut touched: BTreeSet<usize> = BTreeSet::new();
            for (n, v, tok) in batch {
                if tok != 0 && token.get(&n) != Some(&tok) { continue; } // cancelled
                if self.vals[n] != v {
                    self.vals[n] = v;
                    events.push((t, n, v));
                    for &ci in &self.c.fanout[n] { if self.in_region[ci] { touched.insert(ci); } }
                }
            }
            if first { touched.extend(seed.iter().copied()); first = false; }
            for ci in touched {
                let outs = self.c.eval_ternary(ci, &self.vals);
                let d = self.delay[ci];
                for (o, v) in self.c.cccs[ci].outputs.iter().zip(outs) {
                    if v == Val::Z { continue; } // holds charge
                    next_tok += 1;
                    token.insert(*o, next_tok); // cancels any pending event of this output
                    if self.vals[*o] != v { pending.entry(t + d).or_default().push((*o, v, next_tok)); }
                }
            }
        }
        Trace { events, settled: true, end: t_end }
    }
}
