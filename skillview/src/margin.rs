//! Margin-point file: one row per (latch data input, latch ctrl net) pair, for
//! a probe-insertion step (the SKILL side in `skill/csaMargin.il` reads it and
//! hands each row to a user-supplied probe procedure).
//!
//! Unlike the review file ([`crate::render`]), this does NOT flatten the whole
//! netlist: full-chip results of `pulsefind --hier` / `latchfind --hier` must
//! not need a flat copy of the chip. Names are projected with one level at a
//! time: each subckt on the way to a latch is flattened once with all its
//! children closed (`Library::flatten_with` + `Open::No`), and a net spelled
//! above the latch cell is followed down through the instance port maps.
//!
//! Where a row is placed (no classification happens here, only naming):
//! - the *latch cell* is the deepest instance path in which every storage net
//!   of the latch is visible as a net (its own net, or a pin it enters through);
//! - the data and ctrl nets are given as pin / net names in the latch cell when
//!   they are visible there, else at their own (canonical) cell;
//! - the flat (canonical) names are always given as well.
//!
//! File (UTF-8, TAB separated, `-` = empty, `.` = top cell):
//!
//! ```text
//! #csamargin<TAB>1<TAB><top subckt or ->
//! #M<TAB>id<TAB>latch<TAB>class<TAB>root<TAB>cell<TAB>data_cell<TAB>data<TAB>ctrl_cell<TAB>ctrl<TAB>ctrl_root<TAB>ctrl_phase<TAB>data_flat<TAB>ctrl_flat<TAB>review
//! M<TAB>0<TAB>P3<TAB>TransparentLatch<TAB>PULSE0<TAB>XA/XL<TAB>XA/XL<TAB>d<TAB>XA/XL<TAB>ck<TAB>PULSE0<TAB>+<TAB>XA/dd<TAB>XA/p<TAB>-
//! ```
//!
//! `ctrl_phase` is `+` (same phase as `ctrl_root`), `-` (inverted) or `?`.
//! `review` is the latch's review codes (comma separated) plus, when a latch
//! has no data input, `no_input` (the row is still written with data `-`, so
//! such a latch is not dropped silently), and `input_is_clock` when the
//! analysis says an input is a clock of another root.

use crate::json;
use latchfind::cdl::{Flat, Library, Open};
use latchfind::config::Config;
use std::collections::HashMap;
use std::fmt::Write;

pub const HEADER: &str = "#M\tid\tlatch\tclass\troot\tcell\tdata_cell\tdata\tctrl_cell\tctrl\tctrl_root\tctrl_phase\tdata_flat\tctrl_flat\treview";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub latch: String,
    pub class: String,
    pub root: String,
    /// latch cell (instance path, "" = top)
    pub cell: String,
    pub data_cell: String,
    pub data: String,
    pub ctrl_cell: String,
    pub ctrl: String,
    pub ctrl_root: String,
    pub ctrl_phase: String,
    pub data_flat: String,
    pub ctrl_flat: String,
    pub review: Vec<String>,
}

/// One subckt level: flattened with every child closed.
struct Level {
    flat: Flat,
    names: HashMap<String, u32>,
    /// instance path (relative to the level) -> index in `flat.instances`
    inst: HashMap<String, usize>,
}

pub struct Levels<'a> {
    lib: &'a Library,
    cfg: &'a Config,
    top: Option<String>,
    /// subckt name ("" = top) -> level
    levels: HashMap<String, Option<Level>>,
    /// instance path ("" = top) -> subckt name of its master
    master: HashMap<String, Option<String>>,
    /// names that were looked up but not found (for a warning)
    pub unknown: usize,
}

fn dir(s: &str) -> &str {
    s.rfind('/').map(|i| &s[..i]).unwrap_or("")
}
fn base(s: &str) -> &str {
    s.rfind('/').map(|i| &s[i + 1..]).unwrap_or(s)
}
fn join(a: &str, b: &str) -> String {
    if a.is_empty() {
        b.to_string()
    } else {
        format!("{a}/{b}")
    }
}
/// `inner` relative to `cell` when `inner` is `cell` or below it.
fn below<'s>(inner: &'s str, cell: &str) -> Option<&'s str> {
    if cell.is_empty() {
        return Some(inner);
    }
    if inner == cell {
        return Some("");
    }
    inner.strip_prefix(cell)?.strip_prefix('/')
}
fn common(a: &str, b: &str) -> String {
    let mut out: Vec<&str> = vec![];
    for (x, y) in a.split('/').zip(b.split('/')) {
        if x != y || x.is_empty() {
            break;
        }
        out.push(x);
    }
    out.join("/")
}

impl<'a> Levels<'a> {
    pub fn new(lib: &'a Library, cfg: &'a Config, top: Option<&str>) -> Result<Self, String> {
        let top = lib.top_choice(top)?;
        let mut master = HashMap::new();
        master.insert(String::new(), Some(top.clone().unwrap_or_default()));
        Ok(Levels {
            lib,
            cfg,
            top,
            levels: HashMap::new(),
            master,
            unknown: 0,
        })
    }

    fn level(&mut self, sub: &str) -> Option<&Level> {
        if !self.levels.contains_key(sub) {
            let top = if sub.is_empty() {
                self.top.as_deref()
            } else {
                Some(sub)
            };
            let lv = self
                .lib
                .flatten_with(top, self.cfg, &|_, _, _| Open::No)
                .ok()
                .map(|flat| {
                    let mut names: HashMap<String, u32> = flat
                        .net_names
                        .iter()
                        .enumerate()
                        .map(|(i, n)| (n.clone(), i as u32))
                        .collect();
                    for (n, &i) in &flat.aliases {
                        names.entry(n.clone()).or_insert(i);
                    }
                    let inst = flat
                        .instances
                        .iter()
                        .enumerate()
                        .map(|(i, x)| (x.path.clone(), i))
                        .collect();
                    Level { flat, names, inst }
                });
            self.levels.insert(sub.to_string(), lv);
        }
        self.levels.get(sub).and_then(|l| l.as_ref())
    }

    /// Subckt name of the master at instance path `path` ("" = top).
    fn master_at(&mut self, path: &str) -> Option<String> {
        if let Some(m) = self.master.get(path) {
            return m.clone();
        }
        // walk down from the deepest known ancestor
        let comps: Vec<&str> = path.split('/').collect();
        let mut k = comps.len();
        while k > 0 && !self.master.contains_key(&comps[..k].join("/")) {
            k -= 1;
        }
        let mut cur = comps[..k].join("/");
        let mut i = k;
        while i < comps.len() {
            let Some(sub) = self.master.get(&cur).cloned().flatten() else {
                break;
            };
            // an instance may be several components long inside a level
            // (a child expanded by a strap or `open` rule): longest match first
            let found = {
                let Some(lv) = self.level(&sub) else { break };
                (i + 1..=comps.len()).rev().find_map(|j| {
                    lv.inst
                        .get(&comps[i..j].join("/"))
                        .map(|&x| (j, lv.flat.instances[x].master.clone()))
                })
            };
            let Some((j, m)) = found else { break };
            cur = comps[..j].join("/");
            self.master.insert(cur.clone(), Some(m));
            i = j;
        }
        if i < comps.len() {
            self.master.insert(path.to_string(), None);
        }
        self.master.get(path).cloned().flatten()
    }

    /// Name of net `flat` (canonical flat name) inside the schematic at
    /// instance path `cell`, if it is a net there: its own name when it is
    /// spelled in `cell`, or the pin it enters `cell` through.
    pub fn visible(&mut self, flat: &str, cell: &str) -> Option<String> {
        let d = dir(flat);
        if d == cell {
            return Some(base(flat).to_string());
        }
        let rest = below(cell, d)?;
        if rest.is_empty() {
            return None;
        }
        let comps: Vec<&str> = rest.split('/').collect();
        let mut here = d.to_string();
        let mut name = base(flat).to_string();
        let mut i = 0;
        while i < comps.len() {
            let sub = self.master_at(&here)?;
            let lv = self.level(&sub)?;
            let id = *lv.names.get(&name)?;
            let (j, x) = (i + 1..=comps.len())
                .rev()
                .find_map(|j| lv.inst.get(&comps[i..j].join("/")).map(|&x| (j, x)))?;
            let pin = lv.flat.instances[x]
                .ports
                .iter()
                .find(|(_, n)| *n == id)?
                .0
                .to_string();
            // ports of an unresolved (undefined) master are numbered, not named
            if lv.flat.unresolved.contains(&x) {
                return None;
            }
            name = pin;
            here = join(&here, &comps[i..j].join("/"));
            i = j;
        }
        Some(name)
    }

    /// The latch cell: the deepest instance path where every storage net is visible.
    pub fn latch_cell(&mut self, storage: &[String]) -> String {
        let Some(first) = storage.first() else {
            return String::new();
        };
        let mut cell = storage
            .iter()
            .skip(1)
            .fold(dir(first).to_string(), |c, s| common(&c, dir(s)));
        loop {
            let mut next: Vec<String> = storage
                .iter()
                .filter_map(|s| {
                    below(dir(s), &cell)
                        .filter(|r| !r.is_empty())
                        .map(|r| join(&cell, r.split('/').next().unwrap()))
                })
                .collect();
            next.sort();
            next.dedup();
            let mut moved = false;
            for c in next {
                if storage.iter().all(|s| self.visible(s, &c).is_some()) {
                    cell = c;
                    moved = true;
                    break;
                }
            }
            if !moved {
                return cell;
            }
        }
    }

    /// (cell, local name) of a net: in the latch cell if visible there, else its own cell.
    fn place(&mut self, flat: &str, cell: &str) -> (String, String) {
        match self.visible(flat, cell) {
            Some(n) => (cell.to_string(), n),
            None => {
                if self.master_at(dir(flat)).is_none() {
                    self.unknown += 1;
                }
                (dir(flat).to_string(), base(flat).to_string())
            }
        }
    }

    /// Rows of one latch record (pulsefind `--jsonl` or latchfind `--latches`).
    pub fn latch_rows(&mut self, name: String, v: &json::Json) -> Vec<Row> {
        let class = v.text("class").unwrap_or_default();
        let root = v.text("root").unwrap_or_else(|| "?".into());
        // pulsefind: "input"; latchfind: "data"
        let data = if v.get("input").is_some() {
            v.strs("input")
        } else {
            v.strs("data")
        };
        let storage = v.strs("storage");
        let mut review = v.strs("review");
        if v.get("input_is_clock") == Some(&json::Json::Bool(true)) {
            review.push("input_is_clock".into());
        }
        if data.is_empty() {
            review.push("no_input".into());
        }
        let ctrl: Vec<(String, String, String)> = v
            .get("ctrl")
            .map(|c| {
                c.arr()
                    .iter()
                    .filter_map(|x| {
                        let net = x.text("net")?;
                        let r = x.text("root").unwrap_or_else(|| root.clone());
                        // pulsefind: "phase" + / - / null; latchfind: "inverted" 0 / 1 / null
                        let ph = match (x.text("phase").as_deref(), x.text("inverted").as_deref()) {
                            (Some("+"), _) | (_, Some("0")) => "+",
                            (Some("-"), _) | (_, Some("1")) => "-",
                            _ => "?",
                        };
                        Some((net, r, ph.to_string()))
                    })
                    .collect()
            })
            .unwrap_or_default();
        let cell = self.latch_cell(&storage);
        let datas: Vec<Option<String>> = if data.is_empty() {
            vec![None]
        } else {
            data.into_iter().map(Some).collect()
        };
        let ctrls: Vec<Option<(String, String, String)>> = if ctrl.is_empty() {
            vec![None]
        } else {
            ctrl.into_iter().map(Some).collect()
        };
        let mut out = vec![];
        for d in &datas {
            let (dc, dl) = match d {
                Some(d) => self.place(d, &cell),
                None => (cell.clone(), String::new()),
            };
            for c in &ctrls {
                let (cc, cl, cr, cp, cf) = match c {
                    Some((net, r, ph)) => {
                        let (cc, cl) = self.place(net, &cell);
                        (cc, cl, r.clone(), ph.clone(), net.clone())
                    }
                    None => (
                        cell.clone(),
                        String::new(),
                        String::new(),
                        String::new(),
                        String::new(),
                    ),
                };
                out.push(Row {
                    latch: name.clone(),
                    class: class.clone(),
                    root: root.clone(),
                    cell: cell.clone(),
                    data_cell: dc.clone(),
                    data: dl.clone(),
                    ctrl_cell: cc,
                    ctrl: cl,
                    ctrl_root: cr,
                    ctrl_phase: cp,
                    data_flat: d.clone().unwrap_or_default(),
                    ctrl_flat: cf,
                    review: review.clone(),
                });
            }
        }
        out
    }

    /// Rows of every latch record in a pulsefind / latchfind JSON Lines text.
    /// pulsefind latches are named `P<id>` (as in the review file), latchfind
    /// latches `L<n>` in file order.
    pub fn rows(&mut self, text: &str) -> Result<Vec<Row>, String> {
        let mut out = vec![];
        self.each_row(text, &mut |r| out.push(r))?;
        Ok(out)
    }

    /// Like [`Levels::rows`], one row at a time (the margin file of a full chip
    /// is written without holding all rows).
    pub fn each_row(&mut self, text: &str, f: &mut dyn FnMut(Row)) -> Result<(), String> {
        let mut n = 0;
        for (ln, line) in text.lines().enumerate() {
            if line.trim().is_empty() {
                continue;
            }
            let v = json::parse(line).map_err(|e| format!("line {}: {e}", ln + 1))?;
            let name = match v.text("type").as_deref() {
                Some("latch") => format!("P{}", v.text("id").unwrap_or_else(|| n.to_string())),
                // latchfind --latches records carry no "type"
                None if v.get("storage").is_some() => format!("L{n}"),
                _ => continue,
            };
            n += 1;
            for r in self.latch_rows(name, &v) {
                f(r);
            }
        }
        Ok(())
    }
}

fn field(s: &str) -> String {
    let t: String = s
        .chars()
        .map(|c| {
            if c == '\t' || c == '\n' || c == '\r' {
                ' '
            } else {
                c
            }
        })
        .collect();
    let t = t.trim();
    if t.is_empty() {
        "-".into()
    } else {
        t.to_string()
    }
}
fn cellf(s: &str) -> String {
    if s.is_empty() {
        ".".into()
    } else {
        field(s)
    }
}

/// First two lines of the margin file.
pub fn header(top: Option<&str>) -> String {
    format!("#csamargin\t1\t{}\n{HEADER}\n", field(top.unwrap_or("")))
}

/// One `M` line (with its newline).
pub fn line(i: usize, r: &Row) -> String {
    let mut s = String::new();
    let _ = writeln!(
        s,
        "M\t{i}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
        field(&r.latch),
        field(&r.class),
        field(&r.root),
        cellf(&r.cell),
        cellf(&r.data_cell),
        field(&r.data),
        cellf(&r.ctrl_cell),
        field(&r.ctrl),
        field(&r.ctrl_root),
        field(&r.ctrl_phase),
        field(&r.data_flat),
        field(&r.ctrl_flat),
        field(&r.review.join(","))
    );
    s
}

/// Write the margin file.
pub fn render(rows: &[Row], top: Option<&str>) -> String {
    let mut s = header(top);
    for (i, r) in rows.iter().enumerate() {
        s.push_str(&line(i, r));
    }
    s
}
