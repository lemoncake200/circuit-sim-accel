//! Light CDL index of subckt blocks, kept verbatim, to write the analog part of
//! the netlist (`analog.cdl`): the masters of the analog instances and every
//! subckt they instantiate, copied line by line (comments and `$` annotations
//! included). Instance lookups use latchfind's `Flat::instances` instead.
//!
//! Parsing rules follow `latchfind::cdl` (continuation `+`, also after comment
//! lines, `*` comments, `$` comments as in [`latchfind::cdl::code_part`],
//! `X... nodes / MASTER`, `/MASTER` or `X... nodes MASTER`, `k=v` params,
//! `$PINS`, a master written in another letter case).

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
    // `$PINS pin=net` pairs: the master is still named before them
    logical
        .split_whitespace()
        .take_while(|t| !t.eq_ignore_ascii_case("$pins"))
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
    } else if let Some(p) = body.iter().position(|t| t.len() > 1 && t.starts_with('/')) {
        (body[..p].to_vec(), body[p][1..].to_string())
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
        // A `+` line continues the last line with code (comment and blank
        // lines may sit between); its raw text stays in file order.
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        let mut logical: Vec<(String, String)> = vec![];
        let mut last_code: Option<usize> = None;
        for raw in text.split_inclusive('\n') {
            let ts = latchfind::cdl::code_part(raw).trim();
            if let Some(rest) = ts.strip_prefix('+') {
                if let Some(k) = last_code {
                    logical[k].0.push(' ');
                    logical[k].0.push_str(rest);
                    let r = &mut logical.last_mut().expect("k exists").1;
                    r.push_str(raw);
                    if !r.ends_with('\n') {
                        r.push('\n');
                    }
                    continue;
                }
            }
            let body = ts.to_string();
            if !body.is_empty() {
                last_code = Some(logical.len());
            }
            let mut r = raw.to_string();
            if !r.ends_with('\n') {
                r.push('\n');
            }
            logical.push((body, r));
        }
        let mut cur: Option<(String, SubcktInfo)> = None;
        for (line, raw) in logical {
            let line = latchfind::cdl::normalize(line);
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
                    .take_while(|t| !t.ends_with(':'))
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
        fn visit<'a>(ix: &'a CdlIndex, m: &str, done: &mut HashSet<&'a str>, out: &mut Vec<String>) {
            // a master written in another letter case (as latchfind resolves it)
            let key = match ix.subckts.get_key_value(m) {
                Some((k, _)) => k.as_str(),
                None => match ix.subckts.keys().find(|k| k.eq_ignore_ascii_case(m)) {
                    Some(k) => k.as_str(),
                    None => return,
                },
            };
            if !done.insert(key) {
                return;
            }
            for x in &ix.subckts[key].insts {
                visit(ix, &x.master, done, out);
            }
            out.push(key.to_string());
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

    #[test]
    fn dialect() {
        let t = "\u{feff}.SUBCKT inv A Y PARAM: wp=1u
MP Y A VDD VDD p W=1u L=0.1u
.ENDS
.SUBCKT NAND A B Y
MN Y A VSS VSS n W=1u L=0.1u
.ENDS
.SUBCKT BUF A Y
XI1 A
* comment between
+ m /INV $ a comment with words
XI2 NAND $PINS A=m B=m Y=Y
.ENDS
";
        let ix = CdlIndex::parse_all(&[t]).unwrap();
        assert_eq!(ix.subckts["inv"].ports, vec!["A", "Y"]);
        let b = &ix.subckts["BUF"];
        assert_eq!((b.insts[0].master.as_str(), b.insts[0].nodes.clone()), ("INV", vec!["A".to_string(), "m".to_string()]));
        assert_eq!(b.insts[1].master, "NAND");
        assert_eq!(ix.closure(&["BUF".into()]), vec!["inv", "NAND", "BUF"]);
        assert!(ix.extract(&["BUF".into()]).contains("* comment between\n+ m /INV $ a comment with words\n"));
    }
}
