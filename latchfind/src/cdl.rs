//! Minimal CDL reader + flattener.
//!
//! Only *structure* is extracted, plus the names that user-given rules in
//! `config::Config` interpret (supply nets, MOS model -> N/P, standard cells).
//! No other name is ever looked at by the analysis.
//!
//! Supported: `.SUBCKT/.ENDS`, `.GLOBAL`, `+` continuation, `*` full-line and
//! `$` inline comments (everything from `$` to end of line), `M` (d g s b model
//! params), `R`, `C`, `X` (with or without `/`), bus ports `A<3:0>` (expanded to
//! ordered bits `A<3>..A<0>`, also in instance node lists).
//!
//! Metal straps / EM resistors: an `X` line carrying an `Rt=` parameter is a
//! resistor, not an instance. `Rt >= 10T` is an open (dropped); a smaller value
//! is a short, and its two nets are merged into one (the lowest net id, i.e. the
//! highest-level spelling, names the merged net; the other spellings still
//! resolve through `Flat::net`). A subckt made only of `Rt` resistors (an EM
//! selector cell) keeps only its single lowest-`Rt` closed resistor.
//! An unparseable `Rt` becomes an ordinary finite resistor.
//!
//! A MOS with drain == source is a MOS capacitor and is recorded as a `Cap`
//! between gate and drain.
//! Ignored: `D`, `Q`, `L`, `I`, `V`, other dot-directives.

use crate::config::Config;
use crate::fx::FxHashMap;
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DevKind {
    Mos,
    Res,
    Cap,
}

#[derive(Clone, Debug)]
pub struct Device {
    /// Hierarchical instance path, for reporting only.
    pub name: String,
    pub kind: DevKind,
    /// Mos: [d, g, s, b]; Res/Cap: [a, b]
    pub pins: Vec<u32>,
    pub w: f64,
    pub l: f64,
    /// MOS model name (only interpreted through `Config::model_is_p`).
    pub model: Name,
}

#[derive(Default, Debug)]
pub struct Flat {
    pub net_names: Vec<String>,
    pub is_supply: Vec<bool>,
    pub devices: Vec<Device>,
    pub top_ports: Vec<u32>,
    /// Every subckt instance in the flattened hierarchy (depth-first order).
    pub instances: Vec<Instance>,
    /// Black-boxed instances (not flattened): hub net id + the instance index in `instances`.
    pub blackboxes: Vec<(u32, usize)>,
    /// Instances left closed by `Library::flatten_with` (not flattened; index in `instances`).
    pub closed: Vec<usize>,
    /// Instances of subckts matching `std_cell` patterns: (instance path, master, gate type).
    pub std_cells: Vec<(String, String, String)>,
    /// Names of nets merged away by `Rt` shorts -> the surviving net id.
    pub aliases: FxHashMap<String, u32>,
}

/// Answer of the `flatten_with` predicate for one instance.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Open {
    /// keep closed (ports only)
    No,
    /// expand this level; ask again for each child
    Yes,
    /// expand the whole subtree
    All,
}

/// `Rt` at or above this is an open strap (same threshold as circuit-kb).
pub const RT_OPEN: f64 = 1e13;

#[derive(Debug, Clone)]
pub struct Instance {
    /// Hierarchical path, e.g. "XA/XB".
    pub path: String,
    pub master: String,
    /// (master port name, flat net id), in port order.
    pub ports: Vec<(Name, u32)>,
}

impl Flat {
    pub fn net(&self, name: &str) -> Option<u32> {
        self.net_names
            .iter()
            .position(|n| n == name)
            .map(|i| i as u32)
            .or_else(|| self.aliases.get(name).copied())
    }
    pub fn name(&self, n: u32) -> &str {
        &self.net_names[n as usize]
    }
}


#[derive(Debug, Clone)]
enum Elem {
    Dev { name: Name, kind: DevKind, nodes: Vec<Name>, w: f64, l: f64, model: Name },
    Inst { name: Name, nodes: Vec<Name>, master: Name },
    /// `X` with `Rt=`: a strap, closed (short) when rt < RT_OPEN.
    Strap { a: Name, b: Name, rt: f64 },
}

/// `A<3:0>` -> A<3>, A<2>, A<1>, A<0>; anything else unchanged.
pub fn expand_bus(tok: &str) -> Vec<String> {
    let parsed = (|| {
        let (base, rest) = tok.split_once('<')?;
        let (a, b) = rest.strip_suffix('>')?.split_once(':')?;
        Some((base, a.trim().parse::<i64>().ok()?, b.trim().parse::<i64>().ok()?))
    })();
    match parsed {
        Some((base, a, b)) if (a - b).abs() < 1 << 20 => {
            let step = if a <= b { 1 } else { -1 };
            let mut v = vec![];
            let mut i = a;
            loop {
                v.push(format!("{base}<{i}>"));
                if i == b {
                    break;
                }
                i += step;
            }
            v
        }
        _ => vec![tok.to_string()],
    }
}

#[derive(Debug, Clone, Default)]
struct Subckt {
    ports: Vec<Name>,
    elems: Vec<Elem>,
}

#[derive(Debug, Default)]
pub struct Library {
    subckts: HashMap<String, Subckt>,
    order: Vec<String>,
    top_elems: Vec<Elem>,
    globals: Vec<String>,
}

pub fn parse_eng(s: &str) -> Option<f64> {
    let t = s.trim().to_ascii_lowercase();
    let end = t
        .char_indices()
        .find(|(_, c)| !(c.is_ascii_digit() || *c == '.' || *c == '-' || *c == '+' || *c == 'e'))
        .map(|(i, _)| i)
        .unwrap_or(t.len());
    // 'e' may have been eaten as exponent even if it is not one; good enough here.
    let (num, suf) = t.split_at(end);
    let v: f64 = num.parse().ok()?;
    let m = if suf.starts_with("meg") {
        1e6
    } else {
        match suf.chars().next() {
            Some('f') => 1e-15,
            Some('p') => 1e-12,
            Some('n') => 1e-9,
            Some('u') => 1e-6,
            Some('m') => 1e-3,
            Some('k') => 1e3,
            Some('g') => 1e9,
            Some('t') => 1e12,
            _ => 1.0,
        }
    };
    Some(v * m)
}

impl Library {
    /// Parse one netlist text into the library. The text is cut at line
    /// boundaries into chunks of about [`PARSE_CHUNK`] bytes that are tokenized
    /// on all cores; the results are then assembled in order (same result as a
    /// sequential parse).
    pub fn parse(&mut self, text: &str) -> Result<(), String> {
        self.parse_chunked(text, PARSE_CHUNK)
    }

    fn parse_chunked(&mut self, text: &str, target: usize) -> Result<(), String> {
        let chunks = split_chunks(text, target);
        let parsed = par_map(&chunks, |c| {
            let mut it = Interner::default();
            logical_lines(c).iter().map(|l| parse_line(l, &mut it)).collect::<Result<Vec<Line>, String>>()
        });
        let mut cur: Option<(String, Subckt)> = None;
        for part in parsed {
            for line in part? {
                match line {
                    Line::Skip => {}
                    Line::Subckt(name, ports) => cur = Some((name, Subckt { ports, elems: vec![] })),
                    Line::Ends => {
                        if let Some((n, s)) = cur.take() {
                            self.order.push(n.clone());
                            self.subckts.insert(n, s);
                        }
                    }
                    Line::Global(g) => self.globals.extend(g),
                    Line::Elem(e) => match &mut cur {
                        Some((_, s)) => s.elems.push(e),
                        None => self.top_elems.push(e),
                    },
                }
            }
        }
        Ok(())
    }

    /// For every subckt: which ports reach a device channel (MOS drain/source,
    /// resistor, closed strap) inside it, directly or through children. A port
    /// that only drives gates is `false`.
    /// Spread known rail values of subckt ports (port index -> high) through the
    /// hierarchy, both ways: a parent net whose rail value is known (its own
    /// port, or a port of some child) gives it to every child port on that net,
    /// and a child's known rail port gives it to the parent net. A gate cell
    /// alone (NAND2 with equal sizing) cannot orient its polarity classes; its
    /// instances in a parent that can tell VDD from VSS can. First value wins.
    /// Only supply-named nets on both sides (a signal port tied high is not a rail).
    pub fn spread_rails(&self, rails: &mut FxHashMap<String, Vec<(u16, bool)>>, is_supply: &dyn Fn(&str) -> bool) {
        for _ in 0..64 {
            let mut changed = false;
            let mut owners: Vec<(Option<&str>, &Vec<Elem>)> = self.order.iter().filter_map(|n| self.subckts.get(n).map(|s| (Some(n.as_str()), &s.elems))).collect();
            owners.push((None, &self.top_elems));
            for (name, elems) in owners {
                let mut known: FxHashMap<&str, bool> = FxHashMap::default();
                if let Some(n) = name {
                    let ports = &self.subckts[n].ports;
                    for &(k, h) in rails.get(n).map(|v| v.as_slice()).unwrap_or(&[]) {
                        if let Some(p) = ports.get(k as usize) {
                            known.entry(&**p).or_insert(h);
                        }
                    }
                }
                for e in elems {
                    if let Elem::Inst { nodes, master, .. } = e {
                        for &(k, h) in rails.get(&**master).map(|v| v.as_slice()).unwrap_or(&[]) {
                            if let Some(x) = nodes.get(k as usize) {
                                known.entry(&**x).or_insert(h);
                            }
                        }
                    }
                }
                if known.is_empty() {
                    continue;
                }
                let mut adds: Vec<(String, u16, bool)> = vec![];
                for e in elems {
                    if let Elem::Inst { nodes, master, .. } = e {
                        let have = rails.get(&**master);
                        let cports = self.subckts.get(&**master).map(|c| c.ports.as_slice()).unwrap_or(&[]);
                        for (k, x) in nodes.iter().enumerate() {
                            if !is_supply(x) || !cports.get(k).is_some_and(|p| is_supply(p)) {
                                continue;
                            }
                            if let Some(&h) = known.get(&**x) {
                                if !have.is_some_and(|v| v.iter().any(|r| r.0 as usize == k)) {
                                    adds.push((master.to_string(), k as u16, h));
                                }
                            }
                        }
                    }
                }
                if let Some(n) = name {
                    for (k, p) in self.subckts[n].ports.iter().enumerate() {
                        if !is_supply(p) {
                            continue;
                        }
                        if let Some(&h) = known.get(&**p) {
                            if !rails.get(n).is_some_and(|v| v.iter().any(|r| r.0 as usize == k)) {
                                adds.push((n.to_string(), k as u16, h));
                            }
                        }
                    }
                }
                for (m, k, h) in adds {
                    let v = rails.entry(m).or_default();
                    if !v.iter().any(|r| r.0 == k) {
                        v.push((k, h));
                        changed = true;
                    }
                }
            }
            if !changed {
                break;
            }
        }
    }

    pub fn channel_ports(&self) -> FxHashMap<String, Vec<bool>> {
        self.port_reach(false)
    }

    /// For every subckt, which ports reach a MOS gate inside its subtree (the
    /// port is read there). With [`Library::channel_ports`] this gives a port
    /// direction: gate only = input, channel = output (or pass-through).
    pub fn gate_ports(&self) -> FxHashMap<String, Vec<bool>> {
        self.port_reach(true)
    }

    fn port_reach(&self, gates: bool) -> FxHashMap<String, Vec<bool>> {
        fn visit(lib: &Library, name: &str, gates: bool, memo: &mut FxHashMap<String, Vec<bool>>, depth: usize) -> Vec<bool> {
            if let Some(v) = memo.get(name) {
                return v.clone();
            }
            let Some(sub) = lib.subckts.get(name) else { return vec![] };
            let mut hit: std::collections::HashSet<&str> = Default::default();
            for e in &sub.elems {
                match e {
                    // a MOS cap (d == s) is not a reader
                    Elem::Dev { kind: DevKind::Mos, nodes, .. } if gates => {
                        if nodes[0] != nodes[2] {
                            hit.insert(&nodes[1]);
                        }
                    }
                    Elem::Dev { kind: DevKind::Mos, nodes, .. } => {
                        hit.insert(&nodes[0]);
                        hit.insert(&nodes[2]);
                    }
                    Elem::Dev { kind: DevKind::Res, nodes, .. } if !gates => {
                        hit.insert(&nodes[0]);
                        hit.insert(&nodes[1]);
                    }
                    Elem::Strap { a, b, .. } if !gates => {
                        hit.insert(a);
                        hit.insert(b);
                    }
                    Elem::Inst { nodes, master, .. } if depth < 200 => {
                        let cp = visit(lib, master, gates, memo, depth + 1);
                        for (n, c) in nodes.iter().zip(cp) {
                            if c {
                                hit.insert(n);
                            }
                        }
                    }
                    _ => {}
                }
            }
            let v: Vec<bool> = sub.ports.iter().map(|p| hit.contains(&**p)).collect();
            memo.insert(name.to_string(), v.clone());
            v
        }
        let mut memo = FxHashMap::default();
        for n in &self.order {
            visit(self, n, gates, &mut memo, 0);
        }
        memo
    }

    /// Number of ports of a subckt (0 if unknown).
    pub fn ports_of(&self, name: &str) -> usize {
        self.subckts.get(name).map_or(0, |s| s.ports.len())
    }

    /// `.GLOBAL` net: same name at every level.
    pub fn is_global(&self, n: &str) -> bool {
        self.globals.iter().any(|g| g == n)
    }

    pub fn has(&self, name: &str) -> bool {
        self.subckts.contains_key(name)
    }

    /// The subckt's own definition (ports and elements, not its children's) as
    /// text, for content hashing.
    pub fn own_text(&self, name: &str) -> String {
        self.subckts.get(name).map(|s| format!("{:?}{:?}", s.ports, s.elems)).unwrap_or_default()
    }

    /// Subckt names in definition order.
    pub fn names(&self) -> &[String] {
        &self.order
    }

    /// Masters of the instances directly inside `name`.
    pub fn children(&self, name: &str) -> Vec<&str> {
        let Some(sub) = self.subckts.get(name) else { return vec![] };
        sub.elems.iter().filter_map(|e| if let Elem::Inst { master, .. } = e { Some(&**master) } else { None }).collect()
    }

    /// Device count of every subckt's full subtree (MOS + R + C).
    pub fn subtree_sizes(&self) -> FxHashMap<String, u64> {
        fn visit(lib: &Library, name: &str, memo: &mut FxHashMap<String, u64>, depth: usize) -> u64 {
            if let Some(&v) = memo.get(name) {
                return v;
            }
            let Some(sub) = lib.subckts.get(name) else { return 0 };
            let mut n = 0u64;
            for e in &sub.elems {
                match e {
                    Elem::Dev { .. } => n += 1,
                    Elem::Inst { master, .. } if depth < 200 => n = n.saturating_add(visit(lib, master, memo, depth + 1)),
                    _ => {}
                }
            }
            memo.insert(name.to_string(), n);
            n
        }
        let mut memo = FxHashMap::default();
        for n in &self.order {
            visit(self, n, &mut memo, 0);
        }
        memo
    }

    /// Flatten from `top` (a subckt name), or from top-level elements, or from
    /// the last subckt that nobody instantiates.
    pub fn flatten(&self, top: Option<&str>, cfg: &Config) -> Result<Flat, String> {
        self.flatten_with(top, cfg, &|_, _, _| Open::All)
    }

    /// Like `flatten`, but an instance is expanded only when
    /// `open(path, master, port net names)` is not `Open::No` (`Open::All`
    /// expands the whole subtree without asking again); others stay closed (listed in `Flat::closed`, ports connected,
    /// contents absent). Pure-strap cells (EM) are always expanded, and so is the
    /// whole subtree of an instance whose master matches a config `open` rule.
    pub fn flatten_with(&self, top: Option<&str>, cfg: &Config, open: &dyn Fn(&str, &str, &[&str]) -> Open) -> Result<Flat, String> {
        let mut f = Flat::default();
        let mut names: FxHashMap<String, u32> = FxHashMap::default();
        let top_sub: Subckt;
        let mut map = FxHashMap::default();
        let top_name = match top {
            Some(t) => Some(t.to_string()),
            None if !self.top_elems.is_empty() => None,
            None => {
                let used: std::collections::HashSet<&str> = self
                    .subckts
                    .values()
                    .flat_map(|s| s.elems.iter())
                    .filter_map(|e| if let Elem::Inst { master, .. } = e { Some(&**master) } else { None })
                    .collect();
                Some(
                    self.order
                        .iter()
                        .rev()
                        .find(|n| !used.contains(n.as_str()))
                        .ok_or("no top cell")?
                        .clone(),
                )
            }
        };
        match &top_name {
            Some(t) => {
                top_sub = self.subckts.get(t).ok_or(format!("top {t} not found"))?.clone();
                for p in &top_sub.ports {
                    let id = new_net(&mut f, &mut names, p);
                    if cfg.is_supply(p) {
                        f.is_supply[id as usize] = true;
                    }
                    map.insert(p.clone(), id);
                    f.top_ports.push(id);
                }
            }
            None => top_sub = Subckt { ports: vec![], elems: self.top_elems.clone() },
        }
        let mut shorts = vec![];
        let sup = std::cell::RefCell::new(Memo::default());
        self.inst(&mut f, &mut names, &top_sub, "", &map, &sup, 0, cfg, &mut shorts, open, false)?;
        merge_shorts(&mut f, &shorts);
        Ok(f)
    }

    fn inst<'s>(
        &self,
        f: &mut Flat,
        names: &mut FxHashMap<String, u32>,
        sub: &'s Subckt,
        prefix: &str,
        map: &FxHashMap<Name, u32>,
        sup: &std::cell::RefCell<Memo>,
        depth: usize,
        cfg: &Config,
        shorts: &mut Vec<(u32, u32)>,
        open: &dyn Fn(&str, &str, &[&str]) -> Open,
        all_open: bool,
    ) -> Result<(), String> {
        if depth > 200 {
            return Err("hierarchy too deep / recursive".into());
        }
        // regex per local name once per run, not once per pin
        let is_sup = |n: &str| -> bool {
            if let Some(&b) = sup.borrow().supply.get(n) {
                return b;
            }
            let b = cfg.is_supply(n);
            sup.borrow_mut().supply.insert(n.to_string(), b);
            b
        };
        // nets local to this instance: `prefix + name` is unique to it, so they
        // need no global name lookup (one string per net, not one per pin)
        let local: std::cell::RefCell<FxHashMap<&'s str, u32>> = Default::default();
        let get = |f: &mut Flat, names: &mut FxHashMap<String, u32>, n: &'s str| -> u32 {
            let id = if let Some(&id) = map.get(n) {
                id
            } else if self.globals.iter().any(|g| g == n) {
                new_net(f, names, n)
            } else {
                let known = local.borrow().get(n).copied();
                known.unwrap_or_else(|| {
                    let id = f.net_names.len() as u32;
                    f.net_names.push(format!("{prefix}{n}"));
                    f.is_supply.push(false);
                    local.borrow_mut().insert(n, id);
                    id
                })
            };
            if is_sup(n) {
                f.is_supply[id as usize] = true;
            }
            id
        };
        // EM selector cell: only Rt straps -> keep the single lowest closed one
        let strap_only = sub.elems.len() >= 2 && sub.elems.iter().all(|e| matches!(e, Elem::Strap { .. }));
        let best = if strap_only {
            sub.elems
                .iter()
                .enumerate()
                .filter_map(|(i, e)| if let Elem::Strap { rt, .. } = e { (*rt < RT_OPEN).then_some((i, *rt)) } else { None })
                .min_by(|x, y| x.1.total_cmp(&y.1))
                .map(|(i, _)| i)
        } else {
            None
        };
        for (ei, e) in sub.elems.iter().enumerate() {
            match e {
                Elem::Strap { a, b, rt } => {
                    if *rt >= RT_OPEN || (strap_only && best != Some(ei)) {
                        continue;
                    }
                    let (x, y) = (get(f, names, a), get(f, names, b));
                    shorts.push((x, y));
                }
                Elem::Dev { name, kind, nodes, w, l, model } => {
                    let pins = nodes.iter().map(|n| get(f, names, n)).collect();
                    f.devices.push(Device {
                        name: format!("{prefix}{name}"),
                        kind: *kind,
                        pins,
                        w: *w,
                        l: *l,
                        model: model.clone(),
                    });
                }
                Elem::Inst { name, nodes, master } => {
                    let m = self.subckts.get(&**master).ok_or(format!("unknown subckt {master}"))?;
                    if m.ports.len() != nodes.len() {
                        return Err(format!("{prefix}{name}: {} pins vs {} ports", nodes.len(), m.ports.len()));
                    }
                    let mut sub_map = FxHashMap::default();
                    for (p, n) in m.ports.iter().zip(nodes) {
                        let id = get(f, names, n);
                        if is_sup(p) {
                            f.is_supply[id as usize] = true;
                        }
                        sub_map.insert(p.clone(), id);
                    }
                    let path = format!("{prefix}{name}");
                    f.instances.push(Instance {
                        path: path.clone(),
                        master: master.to_string(),
                        ports: m.ports.iter().map(|p| (p.clone(), sub_map[p])).collect(),
                    });
                    let known = sup.borrow().master.get(&**master).cloned();
                    let (std_type, blackbox, open_rule) = known.unwrap_or_else(|| {
                        let v = (cfg.std_cell_type(master).map(str::to_string), cfg.is_blackbox(master), cfg.is_open(master));
                        sup.borrow_mut().master.insert(master.to_string(), v.clone());
                        v
                    });
                    if let Some(t) = std_type {
                        f.std_cells.push((path.clone(), master.to_string(), t));
                    }
                    if blackbox {
                        let hub = new_net(f, names, &format!("{path}/__blackbox__"));
                        f.blackboxes.push((hub, f.instances.len() - 1));
                        continue;
                    }
                    let straps = m.elems.iter().all(|e| matches!(e, Elem::Strap { .. }));
                    let mut forced = all_open || open_rule;
                    if !straps && !forced {
                        let pn: Vec<&str> = m.ports.iter().map(|p| f.net_names[sub_map[p] as usize].as_str()).collect();
                        match open(&path, master, &pn) {
                            Open::No => {
                                f.closed.push(f.instances.len() - 1);
                                continue;
                            }
                            Open::Yes => {}
                            Open::All => forced = true,
                        }
                    }
                    self.inst(f, names, m, &format!("{path}/"), &sub_map, sup, depth + 1, cfg, shorts, open, forced)?;
                }
            }
        }
        Ok(())
    }
}

/// Config regex answers per name, computed once per flatten.
#[derive(Default)]
struct Memo {
    supply: FxHashMap<String, bool>,
    /// master -> (std cell type, black box, `open` rule)
    master: FxHashMap<String, (Option<String>, bool, bool)>,
}

/// Merge nets joined by closed straps and renumber densely.
fn merge_shorts(f: &mut Flat, shorts: &[(u32, u32)]) {
    if shorts.is_empty() {
        return;
    }
    let n = f.net_names.len();
    let mut p: Vec<u32> = (0..n as u32).collect();
    fn find(p: &mut [u32], mut x: u32) -> u32 {
        while p[x as usize] != x {
            p[x as usize] = p[p[x as usize] as usize];
            x = p[x as usize];
        }
        x
    }
    for &(a, b) in shorts {
        let (ra, rb) = (find(&mut p, a), find(&mut p, b));
        if ra != rb {
            // lowest id survives: it is the highest-level spelling
            let (lo, hi) = if ra < rb { (ra, rb) } else { (rb, ra) };
            p[hi as usize] = lo;
        }
    }
    let mut new_id = vec![u32::MAX; n];
    let mut names = vec![];
    let mut sup = vec![];
    for i in 0..n {
        if find(&mut p, i as u32) == i as u32 {
            new_id[i] = names.len() as u32;
            names.push(std::mem::take(&mut f.net_names[i]));
            sup.push(false);
        }
    }
    let mut map = vec![0u32; n];
    for i in 0..n {
        let r = find(&mut p, i as u32) as usize;
        map[i] = new_id[r];
        sup[new_id[r] as usize] |= f.is_supply[i];
        if r != i {
            f.aliases.insert(std::mem::take(&mut f.net_names[i]), new_id[r]);
        }
    }
    let m = |x: &mut u32| *x = map[*x as usize];
    for d in &mut f.devices {
        d.pins.iter_mut().for_each(m);
    }
    f.top_ports.iter_mut().for_each(m);
    for inst in &mut f.instances {
        inst.ports.iter_mut().for_each(|(_, x)| m(x));
    }
    for (hub, _) in &mut f.blackboxes {
        m(hub);
    }
    f.net_names = names;
    f.is_supply = sup;
}

fn new_net(f: &mut Flat, names: &mut FxHashMap<String, u32>, full: &str) -> u32 {
    if let Some(&id) = names.get(full) {
        return id;
    }
    let id = f.net_names.len() as u32;
    f.net_names.push(full.to_string());
    f.is_supply.push(false);
    names.insert(full.to_string(), id);
    id
}

pub fn load(texts: &[String], top: Option<&str>, cfg: &Config) -> Result<Flat, String> {
    parse_all(texts)?.flatten(top, cfg)
}

pub fn parse_all(texts: &[String]) -> Result<Library, String> {
    let mut lib = Library::default();
    for t in texts {
        lib.parse(t)?;
    }
    Ok(lib)
}

/// Target chunk size for parallel parsing.
pub const PARSE_CHUNK: usize = 1 << 20;

/// Cut `text` into pieces of at least `target` bytes. A piece starts only at a
/// line whose first non-blank character is a letter or `.` (an element or a
/// control line), so a `+` continuation always stays with the line it extends.
fn split_chunks(text: &str, target: usize) -> Vec<&str> {
    let b = text.as_bytes();
    let mut out = vec![];
    let mut start = 0;
    let mut pos = target;
    while pos < b.len() {
        let Some(nl) = b[pos..].iter().position(|&c| c == b'\n').map(|o| o + pos) else { break };
        let line = nl + 1;
        let first = b[line..].iter().find(|c| **c != b' ' && **c != b'\t');
        if first.is_some_and(|c| c.is_ascii_alphabetic() || *c == b'.') {
            out.push(&text[start..line]);
            start = line;
            pos = line.saturating_add(target);
        } else {
            pos = line;
        }
    }
    out.push(&text[start..]);
    out
}

/// Shared, immutable name (netlist token). Every token is stored once per parse
/// chunk: a bus bit like `IN<5>` used by thousands of instance lines costs one
/// allocation, and each use 16 bytes.
pub type Name = std::sync::Arc<str>;

#[derive(Default)]
struct Interner(crate::fx::FxHashSet<Name>);

impl Interner {
    fn get(&mut self, s: &str) -> Name {
        if let Some(n) = self.0.get(s) {
            return n.clone();
        }
        let n: Name = s.into();
        self.0.insert(n.clone());
        n
    }
}

/// One logical netlist line, classified.
enum Line {
    Skip,
    Subckt(String, Vec<Name>),
    Ends,
    Global(Vec<String>),
    Elem(Elem),
}

/// Comment-stripped lines with `+` continuations joined.
fn logical_lines(text: &str) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for raw in text.lines() {
        let ts = raw.split('$').next().unwrap_or("").trim();
        if ts.is_empty() || ts.starts_with('*') {
            continue;
        }
        if let Some(rest) = ts.strip_prefix('+') {
            if let Some(last) = lines.last_mut() {
                last.push(' ');
                last.push_str(rest);
            }
            continue;
        }
        lines.push(ts.to_string());
    }
    lines
}

fn parse_line(line: &str, it: &mut Interner) -> Result<Line, String> {
        let toks: Vec<&str> = line
            .split_whitespace()
            .filter(|t| !t.starts_with('$'))
            .collect();
        if toks.is_empty() {
            return Ok(Line::Skip);
        }
        let head = toks[0].to_ascii_lowercase();
        if head == ".subckt" {
            let name = toks.get(1).ok_or("SUBCKT without name")?.to_string();
            let ports = toks[2..].iter().filter(|t| !t.contains('=')).flat_map(|s| expand_bus(s)).map(|p| it.get(&p)).collect();
            return Ok(Line::Subckt(name, ports));
        }
        if head == ".ends" {
            return Ok(Line::Ends);
        }
        if head == ".global" {
            return Ok(Line::Global(toks[1..].iter().map(|s| s.to_string()).collect()));
        }
        if head.starts_with('.') {
            return Ok(Line::Skip);
        }
        let first = head.chars().next().unwrap();
        let params = |from: usize| -> (f64, f64) {
            let (mut w, mut l) = (1.0, 1.0);
            for t in &toks[from.min(toks.len())..] {
                if let Some((k, v)) = t.split_once('=') {
                    match k.to_ascii_lowercase().as_str() {
                        "w" => w = parse_eng(v).unwrap_or(w),
                        "l" => l = parse_eng(v).unwrap_or(l),
                        _ => {}
                    }
                }
            }
            (w, l)
        };
        let elem = match first {
            'm' if toks.len() >= 5 && toks[1] == toks[3] => {
                // MOS capacitor (d == s): gate-to-channel capacitance only
                Some(Elem::Dev {
                    name: it.get(toks[0]),
                    kind: DevKind::Cap,
                    nodes: vec![it.get(toks[2]), it.get(toks[1])],
                    w: 1.0,
                    l: 1.0,
                    model: it.get(""),
                })
            }
            'm' => {
                if toks.len() < 5 {
                    return Err(format!("bad MOS line: {line}"));
                }
                let (w, l) = params(5);
                Some(Elem::Dev {
                    name: it.get(toks[0]),
                    kind: DevKind::Mos,
                    nodes: toks[1..5].iter().map(|s| it.get(s)).collect(),
                    w,
                    l,
                    model: it.get(toks.get(5).filter(|t| !t.contains('=')).copied().unwrap_or("")),
                })
            }
            'r' | 'c' if toks.len() >= 3 => Some(Elem::Dev {
                name: it.get(toks[0]),
                kind: if first == 'r' { DevKind::Res } else { DevKind::Cap },
                nodes: toks[1..3].iter().map(|s| it.get(s)).collect(),
                w: 1.0,
                l: 1.0,
                model: it.get(""),
            }),
            'x' if toks[1..].iter().any(|t| t.split_once('=').is_some_and(|(k, _)| k.eq_ignore_ascii_case("rt"))) => {
                let nodes: Vec<&str> = toks[1..].iter().copied().filter(|t| !t.contains('=')).collect();
                if nodes.len() < 2 || nodes.len() > 3 {
                    return Err(format!("bad Rt resistor line: {line}"));
                }
                let rt = toks[1..]
                    .iter()
                    .find_map(|t| t.split_once('=').filter(|(k, _)| k.eq_ignore_ascii_case("rt")).map(|(_, v)| v))
                    .and_then(parse_eng);
                Some(match rt {
                    Some(rt) => Elem::Strap { a: it.get(nodes[0]), b: it.get(nodes[1]), rt },
                    None => Elem::Dev {
                        name: it.get(toks[0]),
                        kind: DevKind::Res,
                        nodes: vec![it.get(nodes[0]), it.get(nodes[1])],
                        w: 1.0,
                        l: 1.0,
                        model: it.get(""),
                    },
                })
            }
            'x' => {
                let body: Vec<&str> = toks[1..].iter().copied().filter(|t| !t.contains('=')).collect();
                let (nodes, master) = if let Some(p) = body.iter().position(|t| *t == "/") {
                    (body[..p].to_vec(), body.get(p + 1).ok_or("X without master")?.to_string())
                } else {
                    let (m, n) = body.split_last().ok_or("X without master")?;
                    (n.to_vec(), m.to_string())
                };
                Some(Elem::Inst {
                    name: it.get(toks[0]),
                    nodes: nodes.iter().flat_map(|s| expand_bus(s)).map(|n| it.get(&n)).collect(),
                    master: it.get(&master),
                })
            }
            _ => None,
        };
    Ok(match elem {
        Some(e) => Line::Elem(e),
        None => Line::Skip,
    })
}

/// `f` over `items` on all cores, results in input order.
fn par_map<T: Sync, R: Send>(items: &[T], f: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get()).min(items.len());
    if threads <= 1 {
        return items.iter().map(f).collect();
    }
    let next = std::sync::atomic::AtomicUsize::new(0);
    let slots: Vec<std::sync::Mutex<Option<R>>> = items.iter().map(|_| std::sync::Mutex::new(None)).collect();
    std::thread::scope(|sc| {
        for _ in 0..threads {
            sc.spawn(|| loop {
                let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let Some(x) = items.get(i) else { break };
                let r = f(x);
                *slots[i].lock().unwrap() = Some(r);
            });
        }
    });
    slots.into_iter().map(|m| m.into_inner().unwrap().expect("every item mapped")).collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn chunked_parse_matches_sequential() {
        let mut t = String::from("* head\n.GLOBAL G1\n");
        for i in 0..200u32 {
            t += &format!(
                ".SUBCKT C{i} A Y VDD VSS\nM1 Y A VSS VSS nch W=1u\n+ L=0.1u\nX1 A Y VDD VSS C{}\n.ends\n.subckt D{i} A $ ü\nR1 A 0 1k\n.ENDS\n",
                i.saturating_sub(1)
            );
        }
        // one chunk = the sequential parse
        let mut seq = super::Library::default();
        seq.parse_chunked(&t, usize::MAX).unwrap();
        let chunks = super::split_chunks(&t, 300);
        assert!(chunks.len() > 10);
        assert_eq!(chunks.concat(), t);
        assert!(chunks[1..].iter().all(|c| c.starts_with(|ch: char| ch.is_ascii_alphabetic() || ch == '.')));
        let mut par = super::Library::default();
        par.parse_chunked(&t, 300).unwrap();
        assert_eq!(seq.order, par.order);
        for n in &seq.order {
            assert_eq!(seq.own_text(n), par.own_text(n));
        }
        assert_eq!(seq.globals, par.globals);
        // and through the threaded entry point
        let lib = super::parse_all(&[t.clone(), t]).unwrap();
        assert_eq!(lib.order.len(), 2 * seq.order.len());
    }
}
