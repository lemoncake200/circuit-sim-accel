//! Minimal CDL (SPICE-like) reader and flattener.
//!
//! Supported subset: `*` comments, `$` trailing comments, `+` continuation,
//! `.SUBCKT/.ENDS`, `.GLOBAL`, `M` (d g s b model params), `R` (a b ...),
//! `X` instances (`Xname nets... [/] cell [params]`). Everything is upper-cased.
//! Throwaway: the real project should share the latch thread's netlist core.

use std::collections::HashMap;

#[derive(Debug, Clone)]
pub enum Elem {
    Mos { name: String, d: String, g: String, s: String, b: String, w: f64, l: f64 },
    Res { name: String, a: String, b: String },
    Inst { name: String, nets: Vec<String>, cell: String },
}

#[derive(Debug, Clone)]
pub struct Subckt {
    pub name: String,
    pub ports: Vec<String>,
    pub elems: Vec<Elem>,
}

#[derive(Debug, Default)]
pub struct Library {
    pub subckts: HashMap<String, Subckt>,
    pub globals: Vec<String>,
}

/// A flat transistor-level element after hierarchy expansion.
#[derive(Debug, Clone)]
pub enum FlatElem {
    Mos { name: String, d: String, g: String, s: String, b: String, w: f64, l: f64 },
    Res { name: String, a: String, b: String },
}

fn parse_value(v: &str) -> f64 {
    let v = v.trim().to_ascii_uppercase();
    let (num, mult) = if let Some(x) = v.strip_suffix("MEG") {
        (x.to_string(), 1e6)
    } else {
        let last = v.chars().last().unwrap_or('0');
        let m = match last {
            'F' => 1e-15, 'P' => 1e-12, 'N' => 1e-9, 'U' => 1e-6, 'M' => 1e-3, 'K' => 1e3, 'G' => 1e9,
            _ => 1.0,
        };
        if m == 1.0 { (v.clone(), 1.0) } else { (v[..v.len() - 1].to_string(), m) }
    };
    num.parse::<f64>().map(|x| x * mult).unwrap_or(0.0)
}

pub fn parse(text: &str) -> Result<Library, String> {
    // Join continuation lines.
    let mut lines: Vec<String> = Vec::new();
    for raw in text.lines() {
        let line = match raw.find('$') { Some(i) => &raw[..i], None => raw };
        let t = line.trim();
        if t.is_empty() || t.starts_with('*') {
            continue;
        }
        if let Some(rest) = t.strip_prefix('+') {
            match lines.last_mut() {
                Some(l) => { l.push(' '); l.push_str(rest.trim()); }
                None => return Err("continuation line without a previous line".into()),
            }
        } else {
            lines.push(t.to_string());
        }
    }
    let mut lib = Library::default();
    let mut cur: Option<Subckt> = None;
    for line in lines {
        let up = line.to_ascii_uppercase();
        let toks: Vec<&str> = up.split_whitespace().collect();
        let head = toks[0];
        if head == ".SUBCKT" {
            if toks.len() < 2 { return Err(format!("bad .SUBCKT: {line}")); }
            let ports = toks[2..].iter().filter(|t| !t.contains('=')).map(|s| s.to_string()).collect();
            cur = Some(Subckt { name: toks[1].to_string(), ports, elems: vec![] });
        } else if head == ".ENDS" {
            let s = cur.take().ok_or("'.ENDS' without '.SUBCKT'")?;
            lib.subckts.insert(s.name.clone(), s);
        } else if head == ".GLOBAL" {
            lib.globals.extend(toks[1..].iter().map(|s| s.to_string()));
        } else if head.starts_with('.') {
            // ignore other dot-cards
        } else {
            let s = cur.as_mut().ok_or_else(|| format!("element outside .SUBCKT: {line}"))?;
            let name = toks[0].to_string();
            match head.as_bytes()[0] {
                b'M' => {
                    if toks.len() < 6 { return Err(format!("bad MOS: {line}")); }
                    let mut w = 0.0;
                    let mut l = 0.0;
                    let mut m = 1.0;
                    for p in &toks[6..] {
                        if let Some((k, v)) = p.split_once('=') {
                            match k { "W" => w = parse_value(v), "L" => l = parse_value(v), "M" => m = parse_value(v), _ => {} }
                        }
                    }
                    s.elems.push(Elem::Mos {
                        name, d: toks[1].into(), g: toks[2].into(), s: toks[3].into(), b: toks[4].into(),
                        w: w * m, l,
                    });
                }
                b'R' => {
                    if toks.len() < 3 { return Err(format!("bad R: {line}")); }
                    s.elems.push(Elem::Res { name, a: toks[1].into(), b: toks[2].into() });
                }
                b'X' => {
                    let mut rest: Vec<&str> = toks[1..].iter().copied().filter(|t| !t.contains('=')).collect();
                    rest.retain(|t| *t != "/");
                    let cell = rest.pop().ok_or_else(|| format!("bad X: {line}"))?.to_string();
                    s.elems.push(Elem::Inst { name, nets: rest.iter().map(|x| x.to_string()).collect(), cell });
                }
                _ => {} // C, D, etc. ignored for logic in this prototype
            }
        }
    }
    if cur.is_some() { return Err("missing .ENDS".into()); }
    Ok(lib)
}

/// Supply rule (the only name truth allowed): a net whose local name starts with 'V'.
pub fn is_supply_name(net: &str) -> bool {
    net.rsplit('/').next().map(|leaf| leaf.starts_with('V')).unwrap_or(false)
}

impl Library {
    /// Flatten `top`. Returns (top ports, flat elements). Hierarchical names use '/'.
    pub fn flatten(&self, top: &str) -> Result<(Vec<String>, Vec<FlatElem>), String> {
        let top = top.to_ascii_uppercase();
        let t = self.subckts.get(&top).ok_or_else(|| format!("no subckt {top}"))?;
        let mut out = vec![];
        let map: HashMap<String, String> = t.ports.iter().map(|p| (p.clone(), p.clone())).collect();
        self.expand(t, "", &map, &mut out, 0)?;
        Ok((t.ports.clone(), out))
    }

    fn resolve(&self, net: &str, prefix: &str, map: &HashMap<String, String>) -> String {
        if let Some(m) = map.get(net) { return m.clone(); }
        if self.globals.iter().any(|g| g == net) || is_supply_name(net) { return net.to_string(); }
        format!("{prefix}{net}")
    }

    fn expand(&self, s: &Subckt, prefix: &str, map: &HashMap<String, String>, out: &mut Vec<FlatElem>, depth: usize) -> Result<(), String> {
        if depth > 64 { return Err("hierarchy too deep (recursive?)".into()); }
        for e in &s.elems {
            match e {
                Elem::Mos { name, d, g, s: so, b, w, l } => out.push(FlatElem::Mos {
                    name: format!("{prefix}{name}"),
                    d: self.resolve(d, prefix, map), g: self.resolve(g, prefix, map),
                    s: self.resolve(so, prefix, map), b: self.resolve(b, prefix, map), w: *w, l: *l,
                }),
                Elem::Res { name, a, b } => out.push(FlatElem::Res {
                    name: format!("{prefix}{name}"), a: self.resolve(a, prefix, map), b: self.resolve(b, prefix, map),
                }),
                Elem::Inst { name, nets, cell } => {
                    let c = self.subckts.get(cell).ok_or_else(|| format!("unknown cell {cell} in {name}"))?;
                    if c.ports.len() != nets.len() {
                        return Err(format!("{name}: {} nets for {} ports of {cell}", nets.len(), c.ports.len()));
                    }
                    let sub_prefix = format!("{prefix}{name}/");
                    let m: HashMap<String, String> = c.ports.iter().zip(nets)
                        .map(|(p, n)| (p.clone(), self.resolve(n, prefix, map))).collect();
                    self.expand(c, &sub_prefix, &m, out, depth + 1)?;
                }
            }
        }
        Ok(())
    }
}
