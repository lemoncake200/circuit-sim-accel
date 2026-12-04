//! skillview: turn latchfind / pulsefind results into a *review file* that the
//! Virtuoso SKILL package in `skill/` loads to open the right schematic and
//! highlight latches, clock trees and pulses.
//!
//! The hard part is not the file format but the names. latchfind flattens the
//! CDL hierarchy and names every net by its highest-level spelling
//! (`XA/XB/n1` = net `n1` inside instance `XB` inside `XA`). A latch's control
//! net is usually spelled at a higher level (`XA/ckb`) than the latch cell
//! (`XA/XB`), so it would not be found inside the latch schematic. This crate
//! uses the instance port map (`Flat.instances[].ports`) to *project* each net
//! into the cell the user will look at: a net that enters the cell through a
//! port gets the port (pin) name there. Nets that cannot be projected are shown
//! at their own (canonical) cell instead.
//!
//! CDL-to-schematic spelling differences (the `X` / `M` prefix added by the
//! netlister, bus bit syntax, ...) are NOT handled here: the SKILL side does
//! that with site config (`skill/csaConfig.il`), because it is a property of
//! the netlister setup, not of the netlist.
//!
//! Review file (UTF-8, one record per line, TAB separated, `-` = empty field,
//! `.` = top cell; SKILL reads it with `parseString(line "\t")`):
//!
//! ```text
//! #skillview<TAB>1<TAB><top subckt or ->
//! I<TAB>index<TAB>kind<TAB>name<TAB>tags<TAB>summary
//! H<TAB>index<TAB>cell<TAB>role<TAB>N|I<TAB>local name<TAB>flat name
//! ```
//!
//! `kind` = latch | clock | pulse | finding. `tags` = comma-joined review tags.
//! `H` = one object to highlight: `cell` is the instance path of the schematic
//! (`XA/XB`), `N` = net, `I` = instance (subckt instance or device) named
//! `local name` in that schematic. An item's `H` lines are grouped by cell; the
//! first cell is the one to open first (for a latch: the cell holding its
//! storage devices).

pub mod json;
pub mod margin;

use latchfind::analysis::{Report, MULTI};
use latchfind::cdl::{DevKind, Flat};
use std::collections::{BTreeMap, HashMap};
use std::fmt::Write;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Obj {
    Net,
    Inst,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Entry {
    /// Instance path of the schematic ("" = top).
    pub cell: String,
    pub role: String,
    pub obj: Obj,
    /// Name inside `cell` (CDL spelling).
    pub local: String,
    /// Flat (canonical) name, for messages.
    pub flat: String,
}

#[derive(Debug, Clone)]
pub struct Item {
    pub kind: String,
    pub name: String,
    pub tags: Vec<String>,
    pub summary: String,
    /// Clock root of a latch ("" for other kinds).
    pub root: String,
    pub entries: Vec<Entry>,
}

impl Item {
    /// Cells of this item in display order (first = open first).
    pub fn cells(&self) -> Vec<&str> {
        let mut v: Vec<&str> = vec![];
        for e in &self.entries {
            if !v.contains(&e.cell.as_str()) {
                v.push(&e.cell);
            }
        }
        v
    }
    pub fn find(&self, role: &str, local: &str) -> Option<&Entry> {
        self.entries
            .iter()
            .find(|e| e.role == role && e.local == local)
    }
}

/// Directory part of a flat name ("" at top).
fn dir(s: &str) -> &str {
    s.rfind('/').map(|i| &s[..i]).unwrap_or("")
}
fn base(s: &str) -> &str {
    s.rfind('/').map(|i| &s[i + 1..]).unwrap_or(s)
}
/// Longest common instance-path prefix (whole components only).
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
/// `inner` relative to `cell` if `inner` is `cell` or below it.
fn below<'a>(inner: &'a str, cell: &str) -> Option<&'a str> {
    if cell.is_empty() {
        return Some(inner);
    }
    if inner == cell {
        return Some("");
    }
    inner.strip_prefix(cell)?.strip_prefix('/')
}

/// A derived clock root from pulsefind: (name, net, kind).
pub type PulseRoot = (String, String, String);

pub struct Exporter<'a> {
    pub flat: &'a Flat,
    names: HashMap<&'a str, u32>,
    inst: HashMap<&'a str, usize>,
    /// channel-connected devices of each net (MOS d/s, resistor ends)
    chan: Vec<Vec<u32>>,
    /// names in the input that were not found in the netlist
    pub unknown: Vec<String>,
}

impl<'a> Exporter<'a> {
    pub fn new(flat: &'a Flat) -> Self {
        let mut names: HashMap<&str, u32> =
            HashMap::with_capacity(flat.net_names.len() + flat.aliases.len());
        for (i, n) in flat.net_names.iter().enumerate() {
            names.insert(n, i as u32);
        }
        for (n, &i) in &flat.aliases {
            names.entry(n).or_insert(i);
        }
        let inst = flat
            .instances
            .iter()
            .enumerate()
            .map(|(i, x)| (x.path.as_str(), i))
            .collect();
        let mut chan = vec![vec![]; flat.net_names.len()];
        for (i, d) in flat.devices.iter().enumerate() {
            let pins: &[u32] = match d.kind {
                DevKind::Mos => &[d.pins[0], d.pins[2]],
                DevKind::Res => &[d.pins[0], d.pins[1]],
                DevKind::Cap => &[],
            };
            for &p in pins {
                if !flat.is_supply[p as usize] && !chan[p as usize].contains(&(i as u32)) {
                    chan[p as usize].push(i as u32);
                }
            }
        }
        Exporter {
            flat,
            names,
            inst,
            chan,
            unknown: vec![],
        }
    }

    pub fn net_id(&self, name: &str) -> Option<u32> {
        self.names.get(name).copied()
    }

    /// Canonical flat name (resolves strap aliases); unknown names are kept as is.
    fn canon(&mut self, name: &str) -> String {
        match self.net_id(name) {
            Some(id) => self.flat.name(id).to_string(),
            None => {
                if !self.unknown.iter().any(|u| u == name) {
                    self.unknown.push(name.to_string());
                }
                name.to_string()
            }
        }
    }

    /// Where a net can be seen inside schematic `cell`:
    /// the net itself, the pin it enters through, or the child instance it lives in.
    pub fn project(&self, flat_name: &str, cell: &str) -> Option<(Obj, String)> {
        let d = dir(flat_name);
        if let Some(rel) = below(d, cell) {
            return Some(if rel.is_empty() {
                (Obj::Net, base(flat_name).to_string())
            } else {
                // lives inside a child instance only: highlight that instance
                (Obj::Inst, rel.split('/').next().unwrap().to_string())
            });
        }
        // spelled above the cell: does it enter the cell through a port?
        let id = self.net_id(flat_name)?;
        let inst = &self.flat.instances[*self.inst.get(cell)?];
        inst.ports
            .iter()
            .find(|(_, n)| *n == id)
            .map(|(p, _)| (Obj::Net, p.to_string()))
    }

    /// Entry for a net in `cell` if it can be seen there, else at its own cell.
    fn net_entry(&mut self, name: &str, role: &str, cell: Option<&str>) -> Entry {
        let flat = self.canon(name);
        if let Some(c) = cell {
            if let Some((obj, local)) = self.project(&flat, c) {
                return Entry {
                    cell: c.to_string(),
                    role: role.into(),
                    obj,
                    local,
                    flat,
                };
            }
        }
        Entry {
            cell: dir(&flat).to_string(),
            role: role.into(),
            obj: Obj::Net,
            local: base(&flat).to_string(),
            flat,
        }
    }

    /// One latch: storage devices, and storage / data / ctrl / out nets shown in
    /// the cell that holds the storage devices.
    pub fn latch_item(
        &mut self,
        name: String,
        root: String,
        roles: &[(&str, Vec<String>)],
        tags: Vec<String>,
        summary: String,
    ) -> Item {
        let storage: Vec<String> = roles
            .iter()
            .filter(|(r, _)| *r == "storage")
            .flat_map(|(_, v)| v.iter().cloned())
            .collect();
        let mut devs: Vec<u32> = vec![];
        for s in &storage {
            if let Some(id) = self.net_id(s) {
                for &d in &self.chan[id as usize] {
                    if !devs.contains(&d) {
                        devs.push(d);
                    }
                }
            }
        }
        // the latch cell: common parent of its storage devices (else of its storage nets)
        let mut cell: Option<String> = None;
        let mut join = |p: &str| {
            cell = Some(match &cell {
                None => p.to_string(),
                Some(c) => common(c, p),
            })
        };
        if devs.is_empty() {
            for s in &storage {
                join(dir(&self.canon(s)));
            }
        } else {
            for &d in &devs {
                join(dir(&self.flat.devices[d as usize].name));
            }
        }
        let cell = cell.unwrap_or_default();
        let mut entries: Vec<Entry> = vec![];
        for &d in &devs {
            let dn = &self.flat.devices[d as usize].name;
            let rel = below(dn, &cell).unwrap_or(dn);
            let local = rel.split('/').next().unwrap().to_string();
            let e = Entry {
                cell: cell.clone(),
                role: "dev".into(),
                obj: Obj::Inst,
                local,
                flat: dn.clone(),
            };
            if !entries
                .iter()
                .any(|x| x.cell == e.cell && x.local == e.local && x.obj == e.obj)
            {
                entries.push(e);
            }
        }
        for (role, nets) in roles {
            for n in nets {
                entries.push(self.net_entry(n, role, Some(&cell)));
            }
        }
        Item {
            kind: "latch".into(),
            name,
            tags,
            summary,
            root,
            entries: order(entries, &cell),
        }
    }

    /// Latch records of `latchfind --latches` (one JSON object per line).
    pub fn latchfind_items(&mut self, text: &str) -> Result<Vec<Item>, String> {
        let mut out = vec![];
        for (ln, line) in text.lines().enumerate() {
            if line.trim().is_empty() {
                continue;
            }
            let v = json::parse(line).map_err(|e| format!("line {}: {e}", ln + 1))?;
            let ctrl: Vec<String> = v
                .get("ctrl")
                .map(|c| c.arr().iter().filter_map(|x| x.text("net")).collect())
                .unwrap_or_default();
            let class = v.text("class").unwrap_or_default();
            let root = v.text("root").unwrap_or_else(|| "?".into());
            let mut summary = format!("{class} root={root}");
            if let Some(t) = v.text("transparent_when") {
                summary.push_str(&format!(" transparent when {root}={t}"));
            }
            let mut tags = v.strs("review");
            if v.get("samples_clock") == Some(&json::Json::Bool(true))
                && !tags.iter().any(|t| t == "samples_clock")
            {
                tags.push("samples_clock".to_string());
            }
            if v.get("divider") == Some(&json::Json::Bool(true)) {
                tags.push("divider".to_string());
            }
            let roles = [
                ("storage", v.strs("storage")),
                ("data", v.strs("data")),
                ("ctrl", ctrl),
                ("out", v.strs("out")),
            ];
            out.push(self.latch_item(format!("L{}", out.len()), root, &roles, tags, summary));
        }
        Ok(out)
    }

    /// Records of `pulsefind --jsonl`: pulse roots, latches (with `review` tags), findings.
    /// Also returns the derived roots (name, net, kind) for clock-tree export.
    pub fn pulsefind_items(&mut self, text: &str) -> Result<(Vec<Item>, Vec<PulseRoot>), String> {
        let mut items = vec![];
        let mut roots = vec![];
        let mut latches_of: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for (ln, line) in text.lines().enumerate() {
            if line.trim().is_empty() {
                continue;
            }
            let v = json::parse(line).map_err(|e| format!("line {}: {e}", ln + 1))?;
            match v.text("type").as_deref() {
                Some("root") => {
                    let (Some(name), Some(net)) = (v.text("name"), v.text("net")) else {
                        continue;
                    }; // TOP clock
                    let kind = v.text("kind").unwrap_or_default();
                    let mut entries = vec![self.net_entry(&net, "pulse", None)];
                    if let Some(stem) = v.text("stem") {
                        entries.push(self.net_entry(&stem, "stem", None));
                    }
                    let from = v.text("source").unwrap_or_default();
                    let conf = v.text("confidence").unwrap_or_default();
                    let mut summary = format!("{kind} from {from} [{conf}]");
                    if let Some(c) = v.text("condition") {
                        summary.push_str(&format!(" only when {c}"));
                    }
                    roots.push((name.clone(), net, kind));
                    items.push(Item {
                        kind: "pulse".into(),
                        name,
                        tags: vec![],
                        summary,
                        root: String::new(),
                        entries,
                    });
                }
                Some("latch") => {
                    let id = v.text("id").unwrap_or_else(|| items.len().to_string());
                    let root = v.text("root").unwrap_or_else(|| "?".into());
                    let ctrl: Vec<String> = v
                        .get("ctrl")
                        .map(|c| c.arr().iter().filter_map(|x| x.text("net")).collect())
                        .unwrap_or_default();
                    let mut summary =
                        format!("{} root={root}", v.text("class").unwrap_or_default());
                    if let Some(t) = v.text("transparent_when") {
                        summary.push_str(&format!(" transparent when {root}={t}"));
                    }
                    if let Some(d) = v.text("transparent_during_pulse") {
                        summary.push_str(if d == "true" {
                            " (during the pulse)"
                        } else {
                            " (outside the pulse)"
                        });
                    }
                    let storage = v.strs("storage");
                    latches_of
                        .entry(root.clone())
                        .or_default()
                        .extend(storage.iter().cloned());
                    let roles = [
                        ("storage", storage),
                        ("data", v.strs("input")),
                        ("ctrl", ctrl),
                        ("out", v.strs("out")),
                    ];
                    items.push(self.latch_item(
                        format!("P{id}"),
                        root,
                        &roles,
                        v.strs("review"),
                        summary,
                    ));
                }
                Some("finding") => {
                    let Some(net) = v.text("net") else { continue };
                    let kind = v.text("kind").unwrap_or_default();
                    let summary = format!(
                        "{kind} [{}] {}",
                        v.text("confidence").unwrap_or_default(),
                        v.text("detail").unwrap_or_default()
                    );
                    let e = self.net_entry(&net, "finding", None);
                    items.push(Item {
                        kind: "finding".into(),
                        name: format!("F{}", items.len()),
                        tags: vec![kind],
                        summary,
                        root: String::new(),
                        entries: vec![e],
                    });
                }
                _ => {}
            }
        }
        // a pulse item also shows the storage nets of the latches it controls
        for it in items.iter_mut().filter(|i| i.kind == "pulse") {
            if let Some(st) = latches_of.get(&it.name) {
                for s in st.clone() {
                    let e = self.net_entry(&s, "storage", None);
                    it.entries.push(e);
                }
                it.summary.push_str(&format!(", {} latch nets", st.len()));
            }
        }
        Ok((items, roots))
    }

    /// One item per clock root: every clock-like net of that root at its own cell
    /// (`clk` = same phase as the root, `clkb` = inverted, `clk?` = unknown phase,
    /// `dyn` = dynamic / tri-state clock node), plus `storage` nets of `latches`
    /// whose root it is. Nets driven by several roots go to an extra item `*multi*`.
    pub fn clock_items(&mut self, rep: &Report, latches: &[Item]) -> Vec<Item> {
        let mut per: Vec<Vec<Entry>> = vec![vec![]; rep.roots.len() + 1];
        let mut ids: Vec<(&u32, &latchfind::analysis::Clk)> = rep.clocks.iter().collect();
        ids.sort_by_key(|(n, _)| **n);
        for (&n, c) in ids {
            if self.flat.is_supply[n as usize] {
                continue;
            }
            let role = if rep.dynamic.contains(&n) {
                "dyn"
            } else {
                match c.phase {
                    Some(false) => "clk",
                    Some(true) => "clkb",
                    None => "clk?",
                }
            };
            let k = if c.root == MULTI {
                rep.roots.len()
            } else {
                c.root
            };
            let name = self.flat.name(n).to_string();
            per[k].push(self.net_entry(&name, role, None));
        }
        let mut out = vec![];
        for (k, mut entries) in per.into_iter().enumerate() {
            let name = rep
                .roots
                .get(k)
                .cloned()
                .unwrap_or_else(|| "*multi*".into());
            let nclk = entries.len();
            if nclk == 0 {
                continue;
            }
            let mut nl = 0;
            for l in latches
                .iter()
                .filter(|l| l.kind == "latch" && l.root == name)
            {
                nl += 1;
                for e in l.entries.iter().filter(|e| e.role == "storage") {
                    entries.push(self.net_entry(&e.flat, "storage", None));
                }
            }
            let cells = entries
                .iter()
                .map(|e| &e.cell)
                .collect::<std::collections::BTreeSet<_>>()
                .len();
            let summary = format!("{nclk} clock nets, {nl} latches, {cells} cells");
            out.push(Item {
                kind: "clock".into(),
                name,
                tags: vec![],
                summary,
                root: String::new(),
                entries: order(entries, ""),
            });
        }
        out
    }
}

/// Group entries by cell: `first` cell first, then by depth and name; dedup.
fn order(mut v: Vec<Entry>, first: &str) -> Vec<Entry> {
    v.sort_by(|a, b| {
        let ka = (
            a.cell != first,
            a.cell.matches('/').count() + !a.cell.is_empty() as usize,
            &a.cell,
        );
        let kb = (
            b.cell != first,
            b.cell.matches('/').count() + !b.cell.is_empty() as usize,
            &b.cell,
        );
        ka.cmp(&kb)
    });
    let mut out: Vec<Entry> = vec![];
    for e in v {
        if !out
            .iter()
            .any(|x| x.cell == e.cell && x.obj == e.obj && x.local == e.local && x.role == e.role)
        {
            out.push(e);
        }
    }
    out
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

/// Write the review file.
pub fn render(items: &[Item], top: Option<&str>) -> String {
    let mut s = String::new();
    let _ = writeln!(s, "#skillview\t1\t{}", field(top.unwrap_or("")));
    for (i, it) in items.iter().enumerate() {
        let _ = writeln!(
            s,
            "I\t{i}\t{}\t{}\t{}\t{}",
            field(&it.kind),
            field(&it.name),
            field(&it.tags.join(",")),
            field(&it.summary)
        );
        for e in &it.entries {
            let cell = if e.cell.is_empty() {
                ".".to_string()
            } else {
                field(&e.cell)
            };
            let obj = match e.obj {
                Obj::Net => "N",
                Obj::Inst => "I",
            };
            let _ = writeln!(
                s,
                "H\t{i}\t{cell}\t{}\t{obj}\t{}\t{}",
                field(&e.role),
                field(&e.local),
                field(&e.flat)
            );
        }
    }
    s
}

#[cfg(test)]
mod t {
    use super::*;
    #[test]
    fn paths() {
        assert_eq!(common("XA/XB", "XA/XC"), "XA");
        assert_eq!(common("XA/XB", "XA/XB"), "XA/XB");
        assert_eq!(common("XAB", "XA"), "");
        assert_eq!(below("XA/XB/XC", "XA"), Some("XB/XC"));
        assert_eq!(below("XAB", "XA"), None);
        assert_eq!(below("XA", ""), Some("XA"));
        assert_eq!(field("a\tb"), "a b");
        assert_eq!(field(""), "-");
    }
}
