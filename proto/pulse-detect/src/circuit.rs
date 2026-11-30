//! Flat transistor circuit -> channel-connected components (CCCs) with
//! exhaustive switch-level truth tables. No device-model or net-name heuristics:
//! - supplies: nets whose local name starts with 'V' (given truth)
//! - device type: devices sharing a bulk net form one class; the class whose
//!   devices are wider in inverter-like pairs is called P (only affects polarity
//!   labels, never parity or detection, by CMOS duality)
//! - rail high/low: a supply touched by P-class bulk/source is high.

use crate::cdl::{is_supply_name, FlatElem};
use std::collections::{BTreeSet, HashMap};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Val { Zero, One, X, Z }

impl Val {
    pub fn from_bool(b: bool) -> Val { if b { Val::One } else { Val::Zero } }
    pub fn ch(self) -> char { match self { Val::Zero => '0', Val::One => '1', Val::X => 'X', Val::Z => 'Z' } }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unate { None, Pos, Neg, Bin, Unk }

impl Unate {
    /// Parity bits reachable: bit0 = non-inverting, bit1 = inverting.
    pub fn bits(self) -> u8 { match self { Unate::None => 0, Unate::Pos => 1, Unate::Neg => 2, Unate::Bin | Unate::Unk => 3 } }
}

#[derive(Debug, Clone)]
pub struct Dev { pub name: String, pub d: usize, pub g: usize, pub s: usize, pub p: bool, pub w: f64, pub l: f64 }

#[derive(Debug, Clone)]
pub struct Ccc {
    pub nets: Vec<usize>,
    pub devs: Vec<usize>,
    /// Edges that always conduct (resistors).
    pub res: Vec<(usize, usize)>,
    pub inputs: Vec<usize>,
    pub outputs: Vec<usize>,
    /// table[o][assignment] where bit i of assignment = value of inputs[i]. None if too many inputs.
    pub table: Option<Vec<Vec<Val>>>,
    pub unate: Vec<Vec<Unate>>, // [out][in]
}

pub struct Circuit {
    pub names: Vec<String>,
    pub id: HashMap<String, usize>,
    /// Some(true) = high rail, Some(false) = low rail, None = signal.
    pub rail: Vec<Option<bool>>,
    pub devs: Vec<Dev>,
    pub cccs: Vec<Ccc>,
    pub driver: Vec<Option<usize>>,   // net -> CCC that has it as output
    pub fanout: Vec<Vec<usize>>,      // net -> CCCs using it as input
    pub ports: Vec<usize>,
    pub notes: Vec<String>,
}

pub const MAX_CCC_INPUTS: usize = 12;

struct Uf(Vec<usize>);
impl Uf {
    fn find(&mut self, x: usize) -> usize { let mut r = x; while self.0[r] != r { r = self.0[r]; } let mut y = x; while self.0[y] != r { let n = self.0[y]; self.0[y] = r; y = n; } r }
    fn union(&mut self, a: usize, b: usize) { let (ra, rb) = (self.find(a), self.find(b)); if ra != rb { self.0[ra] = rb; } }
}

impl Circuit {
    pub fn build(ports: &[String], elems: &[FlatElem]) -> Result<Circuit, String> {
        let mut names: Vec<String> = vec![];
        let mut id: HashMap<String, usize> = HashMap::new();
        let mut get = |n: &str, names: &mut Vec<String>| -> usize {
            if let Some(&i) = id.get(n) { return i; }
            names.push(n.to_string()); id.insert(n.to_string(), names.len() - 1); names.len() - 1
        };
        struct RawMos { name: String, d: usize, g: usize, s: usize, b: usize, w: f64, l: f64 }
        let mut raw = vec![];
        let mut resv = vec![];
        for e in elems {
            match e {
                FlatElem::Mos { name, d, g, s, b, w, l } => {
                    let (d, g, s, b) = (get(d, &mut names), get(g, &mut names), get(s, &mut names), get(b, &mut names));
                    raw.push(RawMos { name: name.clone(), d, g, s, b, w: *w, l: *l });
                }
                FlatElem::Res { a, b, .. } => { let (a, b) = (get(a, &mut names), get(b, &mut names)); resv.push((a, b)); }
            }
        }
        let port_ids: Vec<usize> = ports.iter().map(|p| get(p, &mut names)).collect();
        let n = names.len();
        let mut is_sup: Vec<bool> = names.iter().map(|s| is_supply_name(s)).collect();
        let mut notes = vec![];
        // V* also matches analog nets (VREF, VCTRL...): a V* net that is no device's bulk but
        // drives a gate is a signal (same rule as latchfind's demoted_supplies).
        {
            let (mut bulk, mut gate) = (vec![false; n], vec![false; n]);
            for m in &raw { bulk[m.b] = true; gate[m.g] = true; }
            for i in 0..n {
                if is_sup[i] && !bulk[i] && gate[i] {
                    is_sup[i] = false;
                    notes.push(format!("{} matches V* but is a gate input and no bulk: treated as a signal", names[i]));
                }
            }
        }

        // --- device classes by bulk net ---
        let mut bulks: Vec<usize> = raw.iter().map(|m| m.b).collect::<BTreeSet<_>>().into_iter().collect();
        bulks.sort();
        if bulks.len() > 2 {
            notes.push(format!("{} distinct bulk nets; prototype assumes 2 (multi-well needs the latch thread's parity union-find)", bulks.len()));
        }
        // vote: inverter-like pairs = same gate, share a non-supply S/D net, different bulk.
        let class_of = |b: usize| -> usize { bulks.iter().position(|&x| x == b).unwrap_or(0).min(1) };
        let mut vote: f64 = 0.0; // >0 => class 0 is wider (P)
        let mut by_gate: HashMap<usize, Vec<usize>> = HashMap::new();
        for (i, m) in raw.iter().enumerate() { by_gate.entry(m.g).or_default().push(i); }
        for list in by_gate.values() {
            for &i in list { for &j in list {
                if i >= j { continue; }
                let (a, b) = (&raw[i], &raw[j]);
                if class_of(a.b) == class_of(b.b) { continue; }
                let share = [a.d, a.s].iter().any(|x| !is_sup[*x] && (*x == b.d || *x == b.s));
                if !share { continue; }
                let (wa, wb) = (a.w / a.l.max(1e-12), b.w / b.l.max(1e-12));
                let s = if class_of(a.b) == 0 { wa - wb } else { wb - wa };
                vote += s.signum();
            }}
        }
        if vote == 0.0 { notes.push("P/N orientation undecided (no W/L vote); polarity labels may be complemented".into()); }
        let p_class = if vote >= 0.0 { 0 } else { 1 };
        let devs: Vec<Dev> = raw.iter().map(|m| Dev { name: m.name.clone(), d: m.d, g: m.g, s: m.s, p: class_of(m.b) == p_class, w: m.w, l: m.l }).collect();

        // --- rails ---
        let mut rail: Vec<Option<bool>> = vec![None; n];
        for (i, m) in raw.iter().enumerate() {
            let p = devs[i].p;
            for t in [m.b, m.s, m.d] { if is_sup[t] && rail[t].is_none() { rail[t] = Some(p); } }
        }
        for i in 0..n { if is_sup[i] && rail[i].is_none() { rail[i] = Some(false); } }

        // --- CCC partition ---
        let mut uf = Uf((0..n).collect());
        for d in &devs { if !is_sup[d.d] && !is_sup[d.s] { uf.union(d.d, d.s); } }
        for &(a, b) in &resv { if !is_sup[a] && !is_sup[b] { uf.union(a, b); } }
        let mut groups: HashMap<usize, Ccc> = HashMap::new();
        let touch = |root: usize, groups: &mut HashMap<usize, Ccc>| -> usize {
            groups.entry(root).or_insert_with(|| Ccc { nets: vec![], devs: vec![], res: vec![], inputs: vec![], outputs: vec![], table: None, unate: vec![] });
            root
        };
        for (i, d) in devs.iter().enumerate() {
            let anchor = if !is_sup[d.d] { d.d } else if !is_sup[d.s] { d.s } else { continue };
            let r = uf.find(anchor);
            touch(r, &mut groups);
            groups.get_mut(&r).unwrap().devs.push(i);
        }
        for &(a, b) in &resv {
            let anchor = if !is_sup[a] { a } else if !is_sup[b] { b } else { continue };
            let r = uf.find(anchor);
            touch(r, &mut groups);
            groups.get_mut(&r).unwrap().res.push((a, b));
        }
        let mut keys: Vec<usize> = groups.keys().copied().collect();
        keys.sort();
        let mut cccs: Vec<Ccc> = keys.into_iter().map(|k| groups.remove(&k).unwrap()).collect();
        let mut is_gate = vec![false; n];
        for d in &devs { is_gate[d.g] = true; }
        let mut is_port = vec![false; n];
        for &p in &port_ids { is_port[p] = true; }
        for c in cccs.iter_mut() {
            let mut nets = BTreeSet::new();
            for &di in &c.devs { let d = &devs[di]; for t in [d.d, d.s] { if !is_sup[t] { nets.insert(t); } } }
            for &(a, b) in &c.res { for t in [a, b] { if !is_sup[t] { nets.insert(t); } } }
            c.nets = nets.into_iter().collect();
            let ins: BTreeSet<usize> = c.devs.iter().map(|&di| devs[di].g).filter(|&g| !is_sup[g]).collect();
            c.inputs = ins.into_iter().collect();
            c.outputs = c.nets.iter().copied().filter(|&x| is_gate[x] || is_port[x]).collect();
        }
        let mut driver = vec![None; n];
        let mut fanout = vec![vec![]; n];
        for (ci, c) in cccs.iter().enumerate() {
            for &o in &c.outputs { driver[o] = Some(ci); }
            for &i in &c.inputs { fanout[i].push(ci); }
        }
        let mut circ = Circuit { names, id, rail, devs, cccs, driver, fanout, ports: port_ids, notes };
        for ci in 0..circ.cccs.len() { circ.tabulate(ci); }
        Ok(circ)
    }

    pub fn net(&self, name: &str) -> Option<usize> { self.id.get(&name.to_ascii_uppercase()).copied() }

    /// Switch-level evaluation of every output of CCC `ci` for a full binary assignment of its inputs.
    /// Gate on a supply: constant. Path to high only = 1, low only = 0, both = X (ratioed fights are
    /// not resolved in this prototype), none = Z (holds charge).
    pub fn switch_eval(&self, ci: usize, assign: &dyn Fn(usize) -> bool) -> Vec<Val> {
        let c = &self.cccs[ci];
        let local: HashMap<usize, usize> = c.nets.iter().enumerate().map(|(i, &n)| (n, i)).collect();
        let hi = c.nets.len();
        let lo = hi + 1;
        let node = |net: usize| -> usize { match self.rail[net] { Some(true) => hi, Some(false) => lo, None => local[&net] } };
        let mut adj: Vec<Vec<usize>> = vec![vec![]; hi + 2];
        let gate_val = |g: usize| -> bool { match self.rail[g] { Some(v) => v, None => assign(g) } };
        for &di in &c.devs {
            let d = &self.devs[di];
            let on = if d.p { !gate_val(d.g) } else { gate_val(d.g) };
            if on { let (a, b) = (node(d.d), node(d.s)); adj[a].push(b); adj[b].push(a); }
        }
        for &(a, b) in &c.res { let (a, b) = (node(a), node(b)); adj[a].push(b); adj[b].push(a); }
        c.outputs.iter().map(|&o| {
            let start = node(o);
            let mut seen = vec![false; hi + 2];
            let mut st = vec![start];
            seen[start] = true;
            while let Some(x) = st.pop() {
                if x == hi || x == lo { continue; } // do not walk through rails
                for &y in &adj[x] { if !seen[y] { seen[y] = true; st.push(y); } }
            }
            match (seen[hi], seen[lo]) { (true, false) => Val::One, (false, true) => Val::Zero, (true, true) => Val::X, _ => Val::Z }
        }).collect()
    }

    fn tabulate(&mut self, ci: usize) {
        let k = self.cccs[ci].inputs.len();
        let nout = self.cccs[ci].outputs.len();
        if k > MAX_CCC_INPUTS {
            self.cccs[ci].unate = vec![vec![Unate::Unk; k]; nout];
            return;
        }
        let inputs = self.cccs[ci].inputs.clone();
        let mut table = vec![vec![Val::X; 1 << k]; nout];
        for a in 0..(1usize << k) {
            let f = |net: usize| -> bool { let i = inputs.iter().position(|&x| x == net).unwrap(); (a >> i) & 1 == 1 };
            let v = self.switch_eval(ci, &f);
            for o in 0..nout { table[o][a] = v[o]; }
        }
        let mut unate = vec![vec![Unate::None; k]; nout];
        for o in 0..nout { for i in 0..k {
            let (mut pos, mut neg) = (false, false);
            for a in 0..(1usize << k) {
                if (a >> i) & 1 == 1 { continue; }
                let (v0, v1) = (table[o][a], table[o][a | (1 << i)]);
                match (v0, v1) { (Val::Zero, Val::One) => pos = true, (Val::One, Val::Zero) => neg = true, _ => {} }
            }
            unate[o][i] = match (pos, neg) { (false, false) => Unate::None, (true, false) => Unate::Pos, (false, true) => Unate::Neg, _ => Unate::Bin };
        }}
        self.cccs[ci].table = Some(table);
        self.cccs[ci].unate = unate;
    }

    /// Ternary evaluation of CCC outputs given current net values (X inputs enumerated).
    /// Z (no path) means "holds previous value" and is returned as Z for the caller to resolve.
    pub fn eval_ternary(&self, ci: usize, vals: &[Val]) -> Vec<Val> {
        let c = &self.cccs[ci];
        let nout = c.outputs.len();
        let table = match &c.table { Some(t) => t, None => return vec![Val::X; nout] };
        let mut base = 0usize;
        let mut xs = vec![];
        for (i, &n) in c.inputs.iter().enumerate() {
            match vals[n] { Val::One => base |= 1 << i, Val::Zero => {}, _ => xs.push(i) }
        }
        let mut res: Vec<Option<Val>> = vec![None; nout];
        for m in 0..(1usize << xs.len()) {
            let mut a = base;
            for (j, &i) in xs.iter().enumerate() { if (m >> j) & 1 == 1 { a |= 1 << i; } }
            for o in 0..nout {
                let v = table[o][a];
                res[o] = Some(match res[o] { None => v, Some(p) if p == v => p, _ => Val::X });
            }
        }
        res.into_iter().map(|v| v.unwrap_or(Val::X)).collect()
    }

    pub fn unate_of(&self, ci: usize, out: usize, inp: usize) -> Unate {
        let c = &self.cccs[ci];
        match (c.outputs.iter().position(|&x| x == out), c.inputs.iter().position(|&x| x == inp)) {
            (Some(o), Some(i)) => c.unate[o][i],
            _ => Unate::None,
        }
    }
}
