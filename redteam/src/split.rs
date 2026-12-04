//! Hierarchy-split variants: the same transistors as a case's flat netlist,
//! regrouped into generated cells at different boundaries (every channel-connected
//! group its own cell, every transistor its own cell, each storage loop one cell,
//! a stack split in two, random two-level groupings). `--hier` on a variant must
//! find what the flat run on the original finds: a boundary must not change the
//! answer.
//!
//! Generated instance names are `XQ<k>`, generated cells `SQ<k>`; original
//! hierarchical net names keep their path with `/` written as `~`.
use latchfind::cdl::{self, DevKind, Flat};
use latchfind::circuit::Circuit;
use latchfind::config::Config;
use latchfind::latches;
use pulsefind::pulse::Options;
use std::collections::{BTreeMap, BTreeSet};

/// A netlist to split: its text(s), top cell, TOP clocks and rules.
#[derive(Clone)]
pub struct Src {
    pub label: String,
    pub texts: Vec<String>,
    pub top: String,
    pub clocks: Vec<String>,
    pub rules: String,
}

/// Grouping tree: a leaf is a device index; a node is a generated cell.
enum Node {
    Dev(usize),
    Cell(Vec<Node>),
}

pub const STRATEGIES: &[&str] = &["ccc", "dev", "loop", "loop2", "halfccc", "rand1", "rand2", "rand3"];

fn san(s: &str) -> String {
    s.replace('/', "~")
}

/// Original name of a net / root printed by a run on a variant.
pub fn unsan(s: &str) -> String {
    s.split('/')
        .filter(|p| !(p.len() > 2 && p.starts_with("XQ") && p[2..].chars().all(|c| c.is_ascii_digit())))
        // a cell's port named after a supply-looking signal net (`NQ_`) / a supply (`VQ_`)
        .map(|p| p.strip_prefix("NQ_").or_else(|| p.strip_prefix("VQ_")).unwrap_or(p))
        .collect::<Vec<_>>()
        .join("/")
        .replace('~', "/")
}

/// Channel-connected groups of devices (through non-supply MOS source / drain
/// and resistors), in first-device order.
fn cccs(f: &Flat) -> Vec<Vec<usize>> {
    let n = f.devices.len();
    let mut parent: Vec<usize> = (0..n).collect();
    fn find(p: &mut [usize], x: usize) -> usize {
        let mut r = x;
        while p[r] != r {
            r = p[r];
        }
        let mut y = x;
        while p[y] != r {
            let z = p[y];
            p[y] = r;
            y = z;
        }
        r
    }
    let mut by_net: BTreeMap<u32, usize> = BTreeMap::new();
    for (i, d) in f.devices.iter().enumerate() {
        let ch: Vec<u32> = match d.kind {
            DevKind::Mos => vec![d.pins[0], d.pins[2]],
            DevKind::Res => d.pins.clone(),
            DevKind::Cap => vec![],
        };
        for x in ch {
            if f.is_supply[x as usize] {
                continue;
            }
            match by_net.get(&x) {
                Some(&j) => {
                    let (a, b) = (find(&mut parent, i), find(&mut parent, j));
                    parent[a] = b;
                }
                None => {
                    by_net.insert(x, i);
                }
            }
        }
    }
    let mut groups: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for i in 0..n {
        let r = find(&mut parent, i);
        groups.entry(r).or_default().push(i);
    }
    let mut v: Vec<Vec<usize>> = groups.into_values().collect();
    v.sort_by_key(|g| g[0]);
    v
}

fn leaves(devs: &[usize]) -> Vec<Node> {
    devs.iter().map(|&d| Node::Dev(d)).collect()
}

/// xorshift for the random groupings (deterministic per seed)
fn rng(seed: u64) -> impl FnMut(usize) -> usize {
    let mut x = 0x9e37_79b9_7f4a_7c15u64 ^ seed.wrapping_mul(0x2545_f491_4f6c_dd1d);
    move |m: usize| {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        (x % m.max(1) as u64) as usize
    }
}

/// The top-level node list for one strategy. `loops`: net sets of the flat
/// analysis' loops.
fn plan(f: &Flat, strategy: &str, loops: &[Vec<u32>]) -> Vec<Node> {
    let groups = cccs(f);
    match strategy {
        "ccc" => groups.iter().map(|g| Node::Cell(leaves(g))).collect(),
        "dev" => (0..f.devices.len())
            .map(|d| if f.devices[d].kind == DevKind::Mos { Node::Cell(vec![Node::Dev(d)]) } else { Node::Dev(d) })
            .collect(),
        "loop" | "loop2" => {
            // the CCCs a loop's nets belong to (channel or gate output) in one cell
            let mut owner: Vec<Option<usize>> = vec![None; groups.len()];
            for (li, nets) in loops.iter().enumerate() {
                let set: BTreeSet<u32> = nets.iter().copied().collect();
                for (gi, g) in groups.iter().enumerate() {
                    if owner[gi].is_none()
                        && g.iter().any(|&d| {
                            let dv = &f.devices[d];
                            let ch: &[u32] = if dv.kind == DevKind::Mos { &[dv.pins[0], dv.pins[2]] } else { &dv.pins };
                            ch.iter().any(|x| set.contains(x))
                        })
                    {
                        owner[gi] = Some(li);
                    }
                }
            }
            let mut out = vec![];
            let mut per: BTreeMap<usize, Vec<Node>> = BTreeMap::new();
            for (gi, g) in groups.iter().enumerate() {
                match owner[gi] {
                    None => out.extend(leaves(g)),
                    Some(li) if strategy == "loop2" => per.entry(li).or_default().push(Node::Cell(leaves(g))),
                    Some(li) => per.entry(li).or_default().extend(leaves(g)),
                }
            }
            out.extend(per.into_values().map(Node::Cell));
            out
        }
        "halfccc" => groups
            .iter()
            .flat_map(|g| {
                if g.len() >= 3 {
                    let h = g.len() / 2;
                    vec![Node::Cell(leaves(&g[..h])), Node::Cell(leaves(&g[h..]))]
                } else {
                    leaves(g)
                }
            })
            .collect(),
        s if s.starts_with("rand") => {
            let mut r = rng(s[4..].parse().unwrap_or(1));
            // CCC cells of 1..4 whole groups, some left at the top, 1..3 such
            // units per outer cell (a group is never split)
            let mut units: Vec<Vec<Node>> = vec![];
            let mut i = 0;
            while i < groups.len() {
                let k = 1 + r(4);
                let chunk: Vec<usize> = groups[i..(i + k).min(groups.len())].iter().flatten().copied().collect();
                i += k;
                if r(5) == 0 {
                    units.push(leaves(&chunk));
                } else {
                    units.push(vec![Node::Cell(leaves(&chunk))]);
                }
            }
            let mut out = vec![];
            let mut it = units.into_iter().peekable();
            while it.peek().is_some() {
                let k = 1 + r(3);
                let part: Vec<Node> = it.by_ref().take(k).flatten().collect();
                if k > 1 && r(2) == 0 {
                    out.push(Node::Cell(part));
                } else {
                    out.extend(part);
                }
            }
            out
        }
        _ => leaves(&(0..f.devices.len()).collect::<Vec<_>>()),
    }
}

struct Writer<'a> {
    f: &'a Flat,
    cfg: &'a Config,
    /// how many devices use each net, in total
    uses: Vec<usize>,
    cells: Vec<String>,
}

impl Writer<'_> {
    fn devs(n: &Node, out: &mut Vec<usize>) {
        match n {
            Node::Dev(d) => out.push(*d),
            Node::Cell(v) => v.iter().for_each(|c| Self::devs(c, out)),
        }
    }

    /// A net's name inside a generated cell (`inner`) or at the top. A net is a
    /// supply by its original name (where it is made: the top here), so a
    /// supply net whose name does not say so gets a supply-like name, in cells
    /// too (a net made inside one), and a signal named like a supply does not.
    fn nm(&self, x: u32, inner: bool) -> String {
        let s = san(self.f.name(x));
        let named = self.cfg.is_supply(&s);
        let sup = self.f.is_supply[x as usize];
        if sup && (inner || !named) {
            format!("VQ_{s}")
        } else if !sup && named {
            format!("NQ_{s}")
        } else {
            s
        }
    }

    fn line(&self, d: usize, inner: bool) -> String {
        let dv = &self.f.devices[d];
        let nm = |x: u32| self.nm(x, inner);
        match dv.kind {
            DevKind::Mos => format!(
                "M{d} {} {} {} {} {} W={:e} L={:e}",
                nm(dv.pins[0]),
                nm(dv.pins[1]),
                nm(dv.pins[2]),
                nm(dv.pins[3]),
                dv.model,
                dv.w,
                dv.l
            ),
            DevKind::Res => format!("R{d} {} {} 1k", nm(dv.pins[0]), nm(dv.pins[1])),
            DevKind::Cap => format!("C{d} {} {} 1f", nm(dv.pins[0]), nm(dv.pins[1])),
        }
    }

    /// Body lines of a node list; generated cells are emitted into `self.cells`.
    fn body(&mut self, nodes: &[Node], keep: &dyn Fn(u32) -> bool, inner: bool) -> Vec<String> {
        let mut lines = vec![];
        for n in nodes {
            match n {
                Node::Dev(d) => lines.push(self.line(*d, inner)),
                Node::Cell(kids) => {
                    let mut ds = vec![];
                    Self::devs(n, &mut ds);
                    // nets used inside; ports = used outside too, top ports, supplies
                    let mut cnt: BTreeMap<u32, usize> = BTreeMap::new();
                    for &d in &ds {
                        let mut ps = self.f.devices[d].pins.clone();
                        ps.sort_unstable();
                        ps.dedup();
                        for p in ps {
                            *cnt.entry(p).or_default() += 1;
                        }
                    }
                    let ports: Vec<u32> = cnt
                        .iter()
                        .filter(|(&x, &c)| c < self.uses[x as usize] || keep(x) || self.f.is_supply[x as usize])
                        .map(|(&x, _)| x)
                        .collect();
                    let id = self.cells.len();
                    self.cells.push(String::new());
                    let pset: BTreeSet<u32> = ports.iter().copied().collect();
                    let body = self.body(kids, &|x| pset.contains(&x), true);
                    let own: Vec<String> = ports.iter().map(|&x| self.nm(x, true)).collect();
                    let outer: Vec<String> = ports.iter().map(|&x| self.nm(x, inner)).collect();
                    self.cells[id] = format!(".SUBCKT SQ{id} {}\n{}\n.ENDS\n", own.join(" "), body.join("\n"));
                    lines.push(format!("XQ{id} {} SQ{id}", outer.join(" ")));
                }
            }
        }
        lines
    }
}

/// One variant: CDL text and its top cell name.
pub fn variant(f: &Flat, cfg: &Config, strategy: &str, loops: &[Vec<u32>]) -> (String, String) {
    let mut uses = vec![0usize; f.net_names.len()];
    for d in &f.devices {
        let mut ps = d.pins.clone();
        ps.sort_unstable();
        ps.dedup();
        for p in ps {
            uses[p as usize] += 1;
        }
    }
    let nodes = plan(f, strategy, loops);
    let mut w = Writer { f, cfg, uses, cells: vec![] };
    let tops: BTreeSet<u32> = f.top_ports.iter().copied().collect();
    let mut body = w.body(&nodes, &|x| tops.contains(&x), false);
    // every supply net through a supply-named port, as in the original
    let sups: Vec<u32> = (0..f.net_names.len() as u32).filter(|&x| f.is_supply[x as usize] && w.uses[x as usize] > 0).collect();
    if !sups.is_empty() {
        let own: Vec<String> = sups.iter().map(|&x| w.nm(x, true)).collect();
        let outer: Vec<String> = sups.iter().map(|&x| w.nm(x, false)).collect();
        w.cells.push(format!(".SUBCKT SQSUP {}\n.ENDS\n", own.join(" ")));
        body.push(format!("XQSUP {} SQSUP", outer.join(" ")));
    }
    let top = "SQTOP".to_string();
    let ports: Vec<String> = f.top_ports.iter().map(|&x| san(f.name(x))).collect();
    let mut text = w.cells.concat();
    text.push_str(&format!(".SUBCKT {top} {}\n{}\n.ENDS\n", ports.join(" "), body.join("\n")));
    (text, top)
}

/// Sort the elements of every JSON array in a line (net order follows net ids,
/// which differ between netlists). Arrays here hold strings or flat objects.
fn sort_arrays(l: &str) -> String {
    let b = l.as_bytes();
    let mut out = String::new();
    let mut i = 0;
    let mut in_str = false;
    while i < b.len() {
        let c = b[i] as char;
        if c == '"' && (i == 0 || b[i - 1] != b'\\') {
            in_str = !in_str;
        }
        if c == '[' && !in_str {
            // collect elements up to the matching ']'
            let (mut depth, mut j, mut s_in, mut start) = (0i32, i + 1, false, i + 1);
            let mut elems: Vec<String> = vec![];
            while j < b.len() {
                let d = b[j] as char;
                if d == '"' && b[j - 1] != b'\\' {
                    s_in = !s_in;
                } else if !s_in {
                    match d {
                        '{' | '[' => depth += 1,
                        '}' => depth -= 1,
                        ']' if depth == 0 => break,
                        ']' => depth -= 1,
                        ',' if depth == 0 => {
                            elems.push(l[start..j].to_string());
                            start = j + 1;
                        }
                        _ => {}
                    }
                }
                j += 1;
            }
            if j > start {
                elems.push(l[start..j].to_string());
            }
            elems.sort();
            out.push('[');
            out.push_str(&elems.join(","));
            out.push(']');
            i = j + 1;
            continue;
        }
        out.push(c);
        i += 1;
    }
    out
}

/// Latch lines with derived root names reduced to their kind (numbering differs).
fn norm(l: &str) -> String {
    let mut o = String::new();
    for (k, part) in l.split('"').enumerate() {
        if k > 0 {
            o.push('"');
        }
        let part = unsan(part);
        let last = part.rsplit('/').next().unwrap_or(&part);
        if last.len() > 3 && (last.starts_with("OSC") || last.starts_with("DIV")) && last[3..].chars().all(|c| c.is_ascii_digit()) {
            // OSC / DIV: both a root made in a loop the clock drives; which one a
            // clocked ring becomes can depend on where its clock complement is made
            o.push_str("LOOP");
        } else if let Some(p) = ["ACPULSE_", "BBOX_"].into_iter().find(|p| last.starts_with(p)) {
            // named after a net, whose name depends on the grouping
            o.push_str(p);
        } else {
            o.push_str(&part);
        }
    }
    // a loop root's phase reference is one of its nets, picked by net id
    for r in ["LOOP"] {
        for k in ["inverted", "transparent_when"] {
            for v in ["0", "1"] {
                o = o.replace(&format!("\"root\":\"{r}\",\"{k}\":{v}"), &format!("\"root\":\"{r}\",\"{k}\":?"));
            }
        }
    }
    sort_arrays(&o)
}

/// (storage, input, ctrl nets, a ctrl net belongs to a derived root)
type PfKey = (Vec<String>, Vec<String>, Vec<String>, bool);

fn list(line: &str, key: &str) -> Vec<String> {
    let k = format!("\"{key}\":[");
    let Some(i) = line.find(&k) else { return vec![] };
    let rest = &line[i + k.len()..];
    let body = &rest[..rest.find(']').unwrap_or(0)];
    let mut v: Vec<String> = body.split(',').filter(|s| !s.is_empty()).map(|s| unsan(s.trim_matches('"'))).collect();
    v.sort();
    v
}

/// Differences of one variant against the flat original.
pub struct Diff {
    pub strategy: String,
    pub cells: usize,
    /// latchfind: flat latch lines `--hier` misses / adds
    pub lf_missing: Vec<String>,
    pub lf_extra: Vec<String>,
    /// pulsefind: same, by (storage, input, ctrl, derived)
    pub pf_missing: Vec<String>,
    pub pf_extra: Vec<String>,
    /// the variant flattened back gives other latches than the original (writer bug)
    pub flat_mismatch: bool,
    /// latchfind lines that differ only in `out` (the nets the latch drives)
    pub lf_out_only: Vec<String>,
}

/// A latch line without its `out` list.
fn core(l: &str) -> String {
    match l.find("\"out\":[") {
        Some(i) => {
            let j = i + l[i..].find(']').unwrap_or(0);
            format!("{}{}", &l[..i], &l[j + 1..])
        }
        None => l.to_string(),
    }
}

fn lf_flat(texts: &[String], top: &str, cfg: &Config, clocks: &[String]) -> Result<(Vec<String>, Vec<Vec<u32>>, Circuit), String> {
    let flat = cdl::load(texts, Some(top), cfg)?;
    let ckt = Circuit::build(flat, cfg);
    let rep = latchfind::analysis::analyze(&ckt, clocks)?;
    let recs = latches::latches(&ckt, &rep, false);
    let mut v: Vec<String> = latches::to_jsonl(&ckt, &rep, &recs).lines().map(norm).collect();
    v.sort();
    let loops = rep.loops.iter().map(|l| l.nets.clone()).collect();
    // the circuit's flat: supplies as the analysis settled them
    Ok((v, loops, ckt))
}

fn pf_flat(texts: &[String], top: &str, cfg: &Config, clocks: &[String]) -> Result<BTreeSet<PfKey>, String> {
    let ckt = Circuit::build(cdl::load(texts, Some(top), cfg)?, cfg);
    let o = pulsefind::run(&ckt, clocks, Options::default())?;
    let nm = |v: &[u32]| {
        let mut v: Vec<String> = v.iter().map(|&n| ckt.flat.name(n).to_string()).collect();
        v.sort();
        v
    };
    let tops: Vec<&str> = clocks.iter().map(|c| c.split(':').next().unwrap_or("")).collect();
    Ok(o.latches
        .iter()
        .map(|l| {
            let ctrl: Vec<u32> = l.ctrl.iter().map(|c| c.net).collect();
            (nm(&l.storage), nm(&l.data), nm(&ctrl), l.ctrl.iter().any(|c| c.root != "multi" && !tops.contains(&c.root.as_str()) && !clocks.contains(&c.root)))
        })
        .collect())
}

fn pf_hier(texts: &[String], top: &str, cfg: &Config, clocks: &[String]) -> Result<BTreeSet<PfKey>, String> {
    let lib = cdl::parse_all(texts, cfg)?;
    let mut out = vec![];
    pulsefind::hier::run(&lib, Some(top), cfg, clocks, Options::default(), true, false, &mut out)?;
    let text = String::from_utf8_lossy(&out).to_string();
    let tops: Vec<String> = clocks.iter().map(|c| c.split(':').next().unwrap_or("").to_string()).collect();
    Ok(text
        .lines()
        .filter(|l| l.contains("\"type\":\"latch\""))
        .map(|l| {
            let mut ctrl: Vec<String> = l.split("{\"net\":\"").skip(1).map(|s| unsan(&s[..s.find('"').unwrap_or(0)])).collect();
            ctrl.sort();
            // a ctrl driven by a root other than a TOP clock
            let derived = l.split("\"root\":\"").skip(2).any(|r| !tops.iter().any(|c| r.starts_with(&format!("{c}\""))));
            (list(l, "storage"), list(l, "input"), ctrl, derived)
        })
        .collect())
}

fn lf_hier(texts: &[String], top: &str, cfg: &Config, clocks: &[String]) -> Result<Vec<String>, String> {
    let lib = cdl::parse_all(texts, cfg)?;
    let mut cache = latchfind::cache::CccCache::default();
    let h = latchfind::hier::Hier::run(&lib, Some(top), cfg, clocks, &mut cache, &mut Default::default(), false, false)?;
    let mut buf = vec![];
    h.write_latches(&mut buf).map_err(|e| e.to_string())?;
    let mut v: Vec<String> = String::from_utf8_lossy(&buf).lines().map(norm).collect();
    v.sort();
    Ok(v)
}

fn sub<T: Ord + Clone + std::fmt::Debug>(a: &[T], b: &[T]) -> Vec<String> {
    a.iter().filter(|x| !b.contains(x)).map(|x| format!("{x:?}")).collect()
}

/// Run every strategy on one source.
pub fn check(src: &Src, strategies: &[&str]) -> Result<Vec<Diff>, String> {
    let cfg = Config::parse(&src.rules)?;
    let (lf_ref, loops, flat) = lf_flat(&src.texts, &src.top, &cfg, &src.clocks)?;
    let pf_ref: Vec<PfKey> = pf_flat(&src.texts, &src.top, &cfg, &src.clocks)?.into_iter().collect();
    let mut out = vec![];
    for &s in strategies {
        let (text, top) = variant(&flat.flat, &cfg, s, &loops);
        let cells = text.matches(".SUBCKT").count() - 1;
        let texts = vec![text];
        let (lf_back, _, _) = lf_flat(&texts, &top, &cfg, &src.clocks)?;
        let lf_h = lf_hier(&texts, &top, &cfg, &src.clocks)?;
        let pf_h: Vec<PfKey> = pf_hier(&texts, &top, &cfg, &src.clocks)?.into_iter().collect();
        let (rc, hc): (Vec<String>, Vec<String>) = (lf_ref.iter().map(|l| core(l)).collect(), lf_h.iter().map(|l| core(l)).collect());
        let lf_out_only: Vec<String> =
            lf_ref.iter().filter(|l| !lf_h.contains(l) && hc.contains(&core(l))).map(|l| format!("{l:?}")).collect();
        out.push(Diff {
            strategy: s.to_string(),
            cells,
            lf_missing: sub(&rc, &hc),
            lf_extra: sub(&hc, &rc),
            lf_out_only,
            pf_missing: sub(&pf_ref, &pf_h),
            pf_extra: sub(&pf_h, &pf_ref),
            flat_mismatch: lf_back != lf_ref,
        });
    }
    Ok(out)
}

/// The red-team cases plus the latchfind / pulsefind test netlists.
pub fn sources() -> Vec<Src> {
    let rd = crate::DIR;
    let rules = std::fs::read_to_string(format!("{rd}rules.cfg")).unwrap_or_default();
    let files: Vec<String> = crate::FILES.iter().map(|f| std::fs::read_to_string(format!("{rd}{f}")).unwrap_or_default()).collect();
    let mut v = vec![];
    let mut seen = BTreeSet::new();
    for c in crate::cases::all() {
        if !seen.insert((c.top, c.clocks.to_vec())) {
            continue;
        }
        v.push(Src {
            label: format!("redteam/{}", c.name),
            texts: files.clone(),
            top: c.top.into(),
            clocks: c.clocks.iter().map(|s| s.to_string()).collect(),
            rules: c.rules.map(|r| r.to_string()).unwrap_or_else(|| rules.clone()),
        });
    }
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/..");
    let lcells = std::fs::read_to_string(format!("{root}/latchfind/tests/netlists/cells.cdl")).unwrap_or_default();
    let mut names: Vec<String> = std::fs::read_dir(format!("{root}/latchfind/tests/netlists"))
        .map(|d| d.filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().to_string()).collect())
        .unwrap_or_default();
    names.sort();
    for n in names.iter().filter(|n| n.starts_with("t_") && n.ends_with(".cdl")) {
        let t = std::fs::read_to_string(format!("{root}/latchfind/tests/netlists/{n}")).unwrap_or_default();
        if !t.lines().any(|l| l.to_ascii_uppercase().starts_with(".SUBCKT TOP ")) {
            continue;
        }
        let header = t.lines().find(|l| l.to_ascii_uppercase().starts_with(".SUBCKT TOP ")).unwrap_or("").to_string();
        let clocks: Vec<String> =
            ["CK", "WCK"].iter().filter(|c| header.split_whitespace().any(|p| p == **c)).map(|s| s.to_string()).collect();
        if clocks.is_empty() {
            continue;
        }
        v.push(Src { label: format!("latchfind/{n}"), texts: vec![lcells.clone(), t], top: "TOP".into(), clocks, rules: String::new() });
    }
    let pcells = std::fs::read_to_string(format!("{root}/pulsefind/tests/netlists/cells.cdl")).unwrap_or_default();
    for (file, top, clocks) in [
        ("latches.cdl", "L_LEVEL", &["CK"][..]),
        ("latches.cdl", "L_PULSED", &["CK"]),
        ("latches.cdl", "L_WINDOW_C2", &["CK"]),
        ("latches.cdl", "L_ONESHOT", &["CK"]),
        ("latches.cdl", "L_MIXED", &["CK", "WCK"]),
        ("latches.cdl", "L_SCANMUX", &["CK"]),
        ("latches.cdl", "L_GATEDSR", &["CK"]),
        ("paths.cdl", "TRICLK", &["CK"]),
        ("paths.cdl", "MUXCLK", &["CK"]),
        ("paths.cdl", "TRILAT", &["CK"]),
        ("paths.cdl", "HAZARD", &["CK"]),
        ("xlevel.cdl", "XLEVEL", &["CK"]),
    ] {
        let t = std::fs::read_to_string(format!("{root}/pulsefind/tests/netlists/{file}")).unwrap_or_default();
        v.push(Src {
            label: format!("pulsefind/{file}:{top}"),
            texts: vec![pcells.clone(), t],
            top: top.into(),
            clocks: clocks.iter().map(|s| s.to_string()).collect(),
            rules: String::new(),
        });
    }
    v
}

/// The variant text of one source (for debugging with the command line tools).
pub fn dump(src: &Src, strategy: &str) -> Result<String, String> {
    let cfg = Config::parse(&src.rules)?;
    let (_, loops, flat) = lf_flat(&src.texts, &src.top, &cfg, &src.clocks)?;
    Ok(variant(&flat.flat, &cfg, strategy, &loops).0)
}
