//! Analysis session: run the latchfind backend once and keep the result, so the
//! user can try several targets / latch choices without re-analyzing.
//!
//! Everything returned to a UI is plain serializable data (`Summary`, `LatchInfo`).
//!
//! Current limit (the backend's hierarchy cache will lift it): the whole netlist
//! is flattened and analyzed on every `analyze` call.

use std::collections::HashMap;

use latchfind::analysis::{self, Report};
use latchfind::cdl::{self, DevKind};
use latchfind::circuit::Circuit;
use latchfind::config::Config;
use latchfind::latches::{self, LatchRecord};
use serde::{Deserialize, Serialize};

/// What the user entered on the "Load" panel (or the CLI).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AnalyzeRequest {
    /// CDL files, read in order (cells first, then the top).
    pub netlists: Vec<String>,
    /// Top subckt name; empty = top-level elements of the netlist.
    #[serde(default)]
    pub top: String,
    /// TOP clock net names (given by the user, never guessed).
    pub clocks: Vec<String>,
    /// Optional latchfind rules file (`supply = ...`, `nmos = ...`); empty = defaults.
    #[serde(default)]
    pub rules: String,
    /// Read masters without a definition or a rule as black boxes. Off (the
    /// default): stop before the analysis with the list of such masters and a
    /// rules-file stub (`latchfind --check`).
    #[serde(default)]
    pub allow_undefined: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LatchInfo {
    /// Stable within one analysis: `L<n>` in latchfind's latch-list order.
    pub id: String,
    pub class: String,
    /// Deepest instance path containing all of the storage nets ("" = top level).
    pub instance: String,
    /// Storage (loop) nets.
    pub nets: Vec<String>,
    /// Clock-like control nets.
    pub clocks: Vec<String>,
    /// Where data enters (e.g. the far side of the input pass gate).
    pub data: Vec<String>,
    /// Nets driven from the storage nets outside the latch core.
    pub out: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Summary {
    pub mos: usize,
    pub nets: usize,
    pub clock_roots: Vec<String>,
    pub clock_nets: usize,
    pub instances: Vec<String>,
    pub latches: Vec<LatchInfo>,
    /// The backend's text report, shown as-is in a details pane.
    pub report_text: String,
}

/// Which pin of a device touches a net, reduced to what matters for direction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PinRole {
    /// MOS drain/source, resistor end: can drive the net.
    Channel,
    /// MOS gate: only reads the net.
    Gate,
    /// MOS bulk, capacitor: neither drives nor reads logically.
    Passive,
}

pub struct Session {
    pub request: AnalyzeRequest,
    pub summary: Summary,
    pub ckt: Circuit,
    pub rep: Report,
    /// net -> (device, role) for every device pin on it.
    pub net_devs: Vec<Vec<(u32, PinRole)>>,
    /// net -> latch index in `summary.latches` (storage nets of storage cores only).
    pub latch_of_net: HashMap<u32, usize>,
    /// latch index -> its storage net ids.
    pub latch_nets: Vec<Vec<u32>>,
    /// Black-box hub net -> index in `ckt.flat.instances` (latchfind `blackbox` rule).
    pub hub_inst: HashMap<u32, usize>,
}

impl std::fmt::Debug for Session {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Session")
            .field("request", &self.request)
            .finish_non_exhaustive()
    }
}

impl Session {
    pub fn analyze(req: AnalyzeRequest) -> Result<Session, String> {
        if req.netlists.is_empty() {
            return Err("no netlist files given".into());
        }
        if req.clocks.is_empty() {
            return Err("give at least one TOP clock net".into());
        }
        let cfg = if req.rules.trim().is_empty() {
            Config::default()
        } else {
            let t =
                std::fs::read_to_string(&req.rules).map_err(|e| format!("{}: {e}", req.rules))?;
            Config::parse(&t).map_err(|e| format!("{}: {e}", req.rules))?
        };
        // `.INCLUDE`, non-UTF-8 comments; netlist problems are warned on stderr
        let (texts, read_warn) = cdl::read_netlists(&req.netlists)?;
        cdl::print_warnings(&read_warn, 40);
        let top = if req.top.trim().is_empty() {
            None
        } else {
            Some(req.top.trim())
        };
        let lib = cdl::parse_all(&texts, &cfg)?;
        cdl::print_warnings(&lib.warnings, 40);
        // names as the netlist spells them (case, `[n]`, instance paths)
        let top = lib.resolve_top(top)?;
        let top = top.as_deref();
        let clocks = lib.resolve_clocks(top, &cfg, &req.clocks)?;
        for n in &clocks.notes {
            eprintln!("[clock] {n}");
        }
        if let Some(w) = cdl::gate_undefined(&lib, top, &cfg, req.allow_undefined)? {
            eprintln!("[netlist] warning: {w}");
        }
        let flat = lib.flatten(top, &cfg)?;
        drop(texts);
        let ckt = Circuit::build(flat, &cfg);
        let rep = analysis::analyze(&ckt, &clocks.specs)?;
        let mut req = req;
        req.top = top.unwrap_or("").to_string();
        req.clocks = clocks.specs;
        Ok(Session::from_parts(req, ckt, rep))
    }

    pub fn from_parts(request: AnalyzeRequest, ckt: Circuit, rep: Report) -> Session {
        let (summary, latch_nets) = summarize(&ckt, &rep);
        let mut latch_of_net = HashMap::new();
        for (i, nets) in latch_nets.iter().enumerate() {
            for &n in nets {
                latch_of_net.insert(n, i);
            }
        }
        let mut net_devs = vec![Vec::new(); ckt.flat.net_names.len()];
        for (d, dev) in ckt.flat.devices.iter().enumerate() {
            for (k, &p) in dev.pins.iter().enumerate() {
                let role = match (dev.kind, k) {
                    (DevKind::Mos, 1) => PinRole::Gate,
                    (DevKind::Mos, 0) | (DevKind::Mos, 2) => PinRole::Channel,
                    (DevKind::Res, _) => PinRole::Channel,
                    _ => PinRole::Passive,
                };
                net_devs[p as usize].push((d as u32, role));
            }
        }
        let hub_inst = ckt.flat.blackboxes.iter().copied().collect();
        Session {
            hub_inst,
            request,
            summary,
            ckt,
            rep,
            net_devs,
            latch_of_net,
            latch_nets,
        }
    }

    /// Edge `e` is a black-box hub edge (reachability only): walks skip it.
    pub fn influence_only(&self, e: usize) -> bool {
        self.ckt.influence_only.get(e).copied().unwrap_or(false)
    }

    /// Paths of the black-box instances whose ports include net `n`.
    pub fn black_boxes_at(&self, n: u32) -> impl Iterator<Item = String> + '_ {
        self.ckt.out_adj[n as usize]
            .iter()
            .filter(|&&e| self.influence_only(e))
            .filter_map(|&e| self.hub_inst.get(&self.ckt.edges[e].to))
            .map(|&i| self.ckt.flat.instances[i].path.clone())
    }

    /// The black-box instance that is `path` or contains it, if any.
    pub fn black_box_of(&self, path: &str) -> Option<&str> {
        self.hub_inst
            .values()
            .map(|&i| self.ckt.flat.instances[i].path.as_str())
            .find(|b| under(path, b))
    }

    pub fn latch(&self, id: &str) -> Option<&LatchInfo> {
        self.summary.latches.iter().find(|l| l.id == id)
    }

    pub fn latch_index(&self, id: &str) -> Option<usize> {
        self.summary.latches.iter().position(|l| l.id == id)
    }

    pub fn net_name(&self, n: u32) -> &str {
        self.ckt.flat.name(n)
    }

    pub fn is_supply(&self, n: u32) -> bool {
        self.ckt.flat.is_supply[n as usize]
    }

    pub fn is_clock(&self, n: u32) -> bool {
        self.rep.clocks.contains_key(&n)
    }

    pub fn is_top_port(&self, n: u32) -> bool {
        self.ckt.flat.top_ports.contains(&n)
    }
}

/// Parent instance path of a hierarchical name: `XA/XB/M1` -> `XA/XB`, `M1` -> ``.
pub fn parent(path: &str) -> &str {
    path.rfind('/').map(|i| &path[..i]).unwrap_or("")
}

/// Is `path` equal to or below instance `inst`?
pub fn under(path: &str, inst: &str) -> bool {
    inst.is_empty()
        || (path.len() > inst.len()
            && path.starts_with(inst)
            && path.as_bytes()[inst.len()] == b'/')
        || path == inst
}

/// Longest common instance prefix of hierarchical net names.
fn common_instance(names: &[String]) -> String {
    let mut it = names.iter().map(|n| parent(n));
    let Some(first) = it.next() else {
        return String::new();
    };
    let mut parts: Vec<&str> = if first.is_empty() {
        vec![]
    } else {
        first.split('/').collect()
    };
    for p in it {
        let q: Vec<&str> = if p.is_empty() {
            vec![]
        } else {
            p.split('/').collect()
        };
        let k = parts.iter().zip(&q).take_while(|(a, b)| a == b).count();
        parts.truncate(k);
    }
    parts.join("/")
}

fn class_label(rep: &Report, r: &LatchRecord) -> String {
    match (r.root, r.transparent_when) {
        (Some(root), Some(tw)) => {
            let name = rep.roots.get(root).map(String::as_str).unwrap_or("?");
            format!("{}({name}={})", r.class, tw as u8)
        }
        _ => r.class.clone(),
    }
}

/// Latches come from latchfind's latch list (clocked storage cores; dynamic-node
/// keepers are not latches and are left out).
fn summarize(ckt: &Circuit, rep: &Report) -> (Summary, Vec<Vec<u32>>) {
    let nm = |n: &u32| ckt.flat.name(*n).to_string();
    let mut instances: Vec<String> = ckt.flat.instances.iter().map(|i| i.path.clone()).collect();
    instances.sort();
    instances.dedup();
    let recs = latches::latches(ckt, rep, false);
    let mut list = vec![];
    let mut latch_nets = vec![];
    for (i, r) in recs.iter().enumerate() {
        let nets: Vec<String> = r.storage.iter().map(nm).collect();
        list.push(LatchInfo {
            id: format!("L{i}"),
            class: class_label(rep, r),
            instance: common_instance(&nets),
            clocks: r.ctrl.iter().map(|c| nm(&c.net)).collect(),
            data: r.data.iter().map(nm).collect(),
            out: r.out.iter().map(nm).collect(),
            nets,
        });
        latch_nets.push(r.storage.clone());
    }
    let summary = Summary {
        mos: ckt.typing.mos,
        nets: ckt.flat.net_names.len(),
        clock_roots: rep.roots.clone(),
        clock_nets: rep.clocks.len(),
        instances,
        latches: list,
        report_text: rep.render(ckt),
    };
    (summary, latch_nets)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn common_prefix() {
        let v = |s: &[&str]| s.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        assert_eq!(common_instance(&v(&["XA/XB/n1", "XA/XB/n2"])), "XA/XB");
        assert_eq!(common_instance(&v(&["XA/XB/n1", "XA/n2"])), "XA");
        assert_eq!(common_instance(&v(&["XA/n1", "q"])), "");
        assert_eq!(common_instance(&v(&[])), "");
    }

    #[test]
    fn under_paths() {
        assert!(under("XA/XB", "XA"));
        assert!(under("XA", "XA"));
        assert!(!under("XAB", "XA"));
        assert!(under("anything", ""));
    }
}
