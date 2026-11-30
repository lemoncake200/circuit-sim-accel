//! Minimal CDL reader + flattener.
//!
//! Only *structure* is extracted, plus the names that user-given rules in
//! `config::Config` interpret (supply nets, MOS model -> N/P, standard cells).
//! No other name is ever looked at by the analysis.
//!
//! Supported: `.SUBCKT/.ENDS`, `.GLOBAL`, `+` continuation, `*` comments,
//! `M` (d g s b model params), `R`, `C`, `X` (with or without `/`).
//! Ignored: `D`, other elements, `$...` tokens, other dot-directives.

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
    pub model: String,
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
    /// Instances of subckts matching `std_cell` patterns: (instance path, master, gate type).
    pub std_cells: Vec<(String, String, String)>,
}

#[derive(Debug, Clone)]
pub struct Instance {
    /// Hierarchical path, e.g. "XA/XB".
    pub path: String,
    pub master: String,
    /// (master port name, flat net id), in port order.
    pub ports: Vec<(String, u32)>,
}

impl Flat {
    pub fn net(&self, name: &str) -> Option<u32> {
        self.net_names.iter().position(|n| n == name).map(|i| i as u32)
    }
    pub fn name(&self, n: u32) -> &str {
        &self.net_names[n as usize]
    }
}


#[derive(Debug, Clone)]
enum Elem {
    Dev { name: String, kind: DevKind, nodes: Vec<String>, w: f64, l: f64, model: String },
    Inst { name: String, nodes: Vec<String>, master: String },
}

#[derive(Debug, Clone, Default)]
struct Subckt {
    ports: Vec<String>,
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
            _ => 1.0,
        }
    };
    Some(v * m)
}

impl Library {
    pub fn parse(&mut self, text: &str) -> Result<(), String> {
        let mut lines: Vec<String> = Vec::new();
        for raw in text.lines() {
            let ts = raw.trim();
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
        let mut cur: Option<(String, Subckt)> = None;
        for line in lines {
            let toks: Vec<&str> = line
                .split_whitespace()
                .filter(|t| !t.starts_with('$'))
                .collect();
            if toks.is_empty() {
                continue;
            }
            let head = toks[0].to_ascii_lowercase();
            if head == ".subckt" {
                let name = toks.get(1).ok_or("SUBCKT without name")?.to_string();
                let ports = toks[2..].iter().filter(|t| !t.contains('=')).map(|s| s.to_string()).collect();
                cur = Some((name, Subckt { ports, elems: vec![] }));
                continue;
            }
            if head == ".ends" {
                if let Some((n, s)) = cur.take() {
                    self.order.push(n.clone());
                    self.subckts.insert(n, s);
                }
                continue;
            }
            if head == ".global" {
                self.globals.extend(toks[1..].iter().map(|s| s.to_string()));
                continue;
            }
            if head.starts_with('.') {
                continue;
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
                'm' => {
                    if toks.len() < 5 {
                        return Err(format!("bad MOS line: {line}"));
                    }
                    let (w, l) = params(5);
                    Some(Elem::Dev {
                        name: toks[0].into(),
                        kind: DevKind::Mos,
                        nodes: toks[1..5].iter().map(|s| s.to_string()).collect(),
                        w,
                        l,
                        model: toks.get(5).filter(|t| !t.contains('=')).map(|t| t.to_string()).unwrap_or_default(),
                    })
                }
                'r' | 'c' if toks.len() >= 3 => Some(Elem::Dev {
                    name: toks[0].into(),
                    kind: if first == 'r' { DevKind::Res } else { DevKind::Cap },
                    nodes: toks[1..3].iter().map(|s| s.to_string()).collect(),
                    w: 1.0,
                    l: 1.0,
                    model: String::new(),
                }),
                'x' => {
                    let body: Vec<&str> = toks[1..].iter().copied().filter(|t| !t.contains('=')).collect();
                    let (nodes, master) = if let Some(p) = body.iter().position(|t| *t == "/") {
                        (body[..p].to_vec(), body.get(p + 1).ok_or("X without master")?.to_string())
                    } else {
                        let (m, n) = body.split_last().ok_or("X without master")?;
                        (n.to_vec(), m.to_string())
                    };
                    Some(Elem::Inst {
                        name: toks[0].into(),
                        nodes: nodes.iter().map(|s| s.to_string()).collect(),
                        master,
                    })
                }
                _ => None,
            };
            if let Some(e) = elem {
                match &mut cur {
                    Some((_, s)) => s.elems.push(e),
                    None => self.top_elems.push(e),
                }
            }
        }
        Ok(())
    }

    /// Flatten from `top` (a subckt name), or from top-level elements, or from
    /// the last subckt that nobody instantiates.
    pub fn flatten(&self, top: Option<&str>, cfg: &Config) -> Result<Flat, String> {
        let mut f = Flat::default();
        let mut names: FxHashMap<String, u32> = FxHashMap::default();
        let top_sub: Subckt;
        let mut map = HashMap::new();
        let top_name = match top {
            Some(t) => Some(t.to_string()),
            None if !self.top_elems.is_empty() => None,
            None => {
                let used: std::collections::HashSet<&str> = self
                    .subckts
                    .values()
                    .flat_map(|s| s.elems.iter())
                    .filter_map(|e| if let Elem::Inst { master, .. } = e { Some(master.as_str()) } else { None })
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
        self.inst(&mut f, &mut names, &top_sub, "", &map, 0, cfg)?;
        Ok(f)
    }

    fn inst(
        &self,
        f: &mut Flat,
        names: &mut FxHashMap<String, u32>,
        sub: &Subckt,
        prefix: &str,
        map: &HashMap<String, u32>,
        depth: usize,
        cfg: &Config,
    ) -> Result<(), String> {
        if depth > 200 {
            return Err("hierarchy too deep / recursive".into());
        }
        let get = |f: &mut Flat, names: &mut FxHashMap<String, u32>, n: &str| -> u32 {
            let id = if let Some(&id) = map.get(n) {
                id
            } else if self.globals.iter().any(|g| g == n) {
                new_net(f, names, n)
            } else {
                new_net(f, names, &format!("{prefix}{n}"))
            };
            if cfg.is_supply(n) {
                f.is_supply[id as usize] = true;
            }
            id
        };
        for e in &sub.elems {
            match e {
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
                    let m = self.subckts.get(master).ok_or(format!("unknown subckt {master}"))?;
                    if m.ports.len() != nodes.len() {
                        return Err(format!("{prefix}{name}: {} pins vs {} ports", nodes.len(), m.ports.len()));
                    }
                    let mut sub_map = HashMap::new();
                    for (p, n) in m.ports.iter().zip(nodes) {
                        let id = get(f, names, n);
                        if cfg.is_supply(p) {
                            f.is_supply[id as usize] = true;
                        }
                        sub_map.insert(p.clone(), id);
                    }
                    f.instances.push(Instance {
                        path: format!("{prefix}{name}"),
                        master: master.clone(),
                        ports: m.ports.iter().map(|p| (p.clone(), sub_map[p])).collect(),
                    });
                    if let Some(t) = cfg.std_cell_type(master) {
                        f.std_cells.push((format!("{prefix}{name}"), master.clone(), t.to_string()));
                    }
                    if cfg.is_blackbox(master) {
                        let hub = new_net(f, names, &format!("{prefix}{name}/__blackbox__"));
                        f.blackboxes.push((hub, f.instances.len() - 1));
                        continue;
                    }
                    self.inst(f, names, m, &format!("{prefix}{name}/"), &sub_map, depth + 1, cfg)?;
                }
            }
        }
        Ok(())
    }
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
    let mut lib = Library::default();
    for t in texts {
        lib.parse(t)?;
    }
    lib.flatten(top, cfg)
}
