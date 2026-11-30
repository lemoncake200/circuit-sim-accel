//! Light CDL index of subckt blocks, kept verbatim, to write the analog part of
//! the netlist (`analog.cdl`): the masters of the analog instances and every
//! subckt they instantiate, copied line by line (comments and `$` annotations
//! included). Instance lookups use latchfind's `Flat::instances` instead.
//!
//! Parsing rules follow `latchfind::cdl` (continuation `+`, `*` comments, `$`
//! annotations, `X... nodes / MASTER` or `X... nodes MASTER`, `k=v` params).

use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone)]
pub struct XInst {
    pub name: String,
    pub master: String,
    pub nodes: Vec<String>,
}

#[derive(Debug, Clone, Default)]
pub struct SubcktInfo {
    pub ports: Vec<String>,
    pub insts: Vec<XInst>,
    /// The block exactly as in the input (`.SUBCKT` .. `.ENDS`), with newline.
    pub text: String,
}

#[derive(Debug, Default)]
pub struct CdlIndex {
    pub subckts: HashMap<String, SubcktInfo>,
    pub order: Vec<String>,
    pub globals: Vec<String>,
}

fn tokens(logical: &str) -> Vec<&str> {
    logical
        .split_whitespace()
        .filter(|t| !t.starts_with('$'))
        .collect()
}

fn parse_x(toks: &[&str]) -> Option<XInst> {
    let body: Vec<&str> = toks[1..]
        .iter()
        .copied()
        .filter(|t| !t.contains('='))
        .collect();
    let (nodes, master) = if let Some(p) = body.iter().position(|t| *t == "/") {
        (body[..p].to_vec(), body.get(p + 1)?.to_string())
    } else {
        let (m, n) = body.split_last()?;
        (n.to_vec(), m.to_string())
    };
    Some(XInst {
        name: toks[0].to_string(),
        master,
        nodes: nodes.iter().map(|s| s.to_string()).collect(),
    })
}

impl CdlIndex {
    pub fn parse_all<S: AsRef<str>>(texts: &[S]) -> Result<CdlIndex, String> {
        let mut ix = CdlIndex::default();
        for t in texts {
            ix.parse(t.as_ref())?;
        }
        Ok(ix)
    }

    pub fn parse(&mut self, text: &str) -> Result<(), String> {
        // Logical lines (continuations joined) with their raw text.
        let mut logical: Vec<(String, String)> = vec![];
        for raw in text.split_inclusive('\n') {
            let ts = raw.trim();
            if let Some(rest) = ts.strip_prefix('+') {
                if let Some((l, r)) = logical.last_mut() {
                    l.push(' ');
                    l.push_str(rest);
                    r.push_str(raw);
                    continue;
                }
            }
            let body = if ts.is_empty() || ts.starts_with('*') {
                String::new()
            } else {
                ts.to_string()
            };
            let mut r = raw.to_string();
            if !r.ends_with('\n') {
                r.push('\n');
            }
            logical.push((body, r));
        }
        let mut cur: Option<(String, SubcktInfo)> = None;
        for (line, raw) in logical {
            if let Some((_, s)) = &mut cur {
                s.text.push_str(&raw);
            }
            let toks = tokens(&line);
            let Some(first) = toks.first() else { continue };
            let head = first.to_ascii_lowercase();
            if head == ".subckt" {
                let name = toks.get(1).ok_or("SUBCKT without name")?.to_string();
                let ports = toks[2..]
                    .iter()
                    .filter(|t| !t.contains('='))
                    .map(|s| s.to_string())
                    .collect();
                cur = Some((
                    name,
                    SubcktInfo {
                        ports,
                        insts: vec![],
                        text: raw,
                    },
                ));
            } else if head == ".ends" {
                if let Some((n, s)) = cur.take() {
                    self.order.push(n.clone());
                    self.subckts.insert(n, s);
                }
            } else if head == ".global" {
                self.globals.extend(toks[1..].iter().map(|s| s.to_string()));
            } else if head.starts_with('x') {
                let x = parse_x(&toks).ok_or_else(|| format!("X without master: {line}"))?;
                if let Some((_, s)) = &mut cur {
                    s.insts.push(x);
                }
            }
        }
        Ok(())
    }

    /// `masters` and every subckt they instantiate, children before parents.
    pub fn closure(&self, masters: &[String]) -> Vec<String> {
        let mut out = vec![];
        let mut done = HashSet::new();
        fn visit<'a>(
            ix: &'a CdlIndex,
            m: &'a str,
            done: &mut HashSet<&'a str>,
            out: &mut Vec<String>,
        ) {
            if !done.insert(m) {
                return;
            }
            if let Some(s) = ix.subckts.get(m) {
                for x in &s.insts {
                    visit(ix, &x.master, done, out);
                }
                out.push(m.to_string());
            }
        }
        for m in masters {
            visit(self, m, &mut done, &mut out);
        }
        out
    }

    /// The netlist text for `masters` and their sub-hierarchy.
    pub fn extract(&self, masters: &[String]) -> String {
        let mut s = String::new();
        if !self.globals.is_empty() {
            s.push_str(&format!(".GLOBAL {}\n\n", self.globals.join(" ")));
        }
        for m in self.closure(masters) {
            s.push_str(&self.subckts[&m].text);
            s.push('\n');
        }
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NET: &str = "\
* test
.GLOBAL VDD VSS
.SUBCKT INV A Y
MP Y A VDD VDD p W=1u L=0.1u
MN Y A VSS VSS n W=1u
+ L=0.1u
.ENDS
.SUBCKT BUF A Y $X=1
XI1 A m / INV
XI2 m Y INV
.ENDS
.SUBCKT TOP IN OUT
XB IN mid BUF
XC mid OUT / INV
.ENDS
";

    #[test]
    fn closure_and_extract() {
        let ix = CdlIndex::parse_all(&[NET]).unwrap();
        assert_eq!(ix.subckts["BUF"].ports, vec!["A", "Y"]);
        assert_eq!(ix.closure(&["BUF".into()]), vec!["INV", "BUF"]);
        let t = ix.extract(&["BUF".into()]);
        assert!(t.starts_with(".GLOBAL VDD VSS\n"));
        assert!(t.contains("+ L=0.1u\n"));
        assert!(t.contains(".SUBCKT BUF A Y $X=1\n"));
        assert!(!t.contains("TOP"));
    }
}
