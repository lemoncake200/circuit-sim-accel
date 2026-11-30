//! Analysis session: runs the latchfind backend and turns its report into plain,
//! serializable data for the UI. No Tauri types here, so this is testable headless.
//!
//! Skeleton limits (to be replaced by the backend's hierarchy cache later):
//! - the whole netlist is flattened and analyzed on every `analyze` call;
//! - the instance list is derived from flat device paths (`XA/XB/M1` -> `XA`, `XA/XB`).

use std::collections::BTreeSet;

use latchfind::analysis::{self, CoreClass, Report};
use latchfind::cdl;
use latchfind::circuit::Circuit;
use latchfind::config::Config;
use serde::{Deserialize, Serialize};

/// What the user entered on the "Load" panel.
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
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LatchInfo {
    /// Stable within one analysis: `L<loop>.<core>`.
    pub id: String,
    pub class: String,
    /// Deepest instance path containing all of the latch's nets ("" = top level).
    pub instance: String,
    pub nets: Vec<String>,
    pub clocks: Vec<String>,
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

#[derive(Debug)]
pub struct Session {
    pub request: AnalyzeRequest,
    pub summary: Summary,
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
        let mut texts = Vec::with_capacity(req.netlists.len());
        for p in &req.netlists {
            texts.push(std::fs::read_to_string(p).map_err(|e| format!("{p}: {e}"))?);
        }
        let top = if req.top.trim().is_empty() {
            None
        } else {
            Some(req.top.trim())
        };
        let flat = cdl::load(&texts, top, &cfg)?;
        let ckt = Circuit::build(flat, &cfg);
        let rep = analysis::analyze(&ckt, &req.clocks)?;
        let summary = summarize(&ckt, &rep);
        Ok(Session {
            request: req,
            summary,
        })
    }

    pub fn latch(&self, id: &str) -> Option<&LatchInfo> {
        self.summary.latches.iter().find(|l| l.id == id)
    }
}

fn parent(path: &str) -> &str {
    path.rfind('/').map(|i| &path[..i]).unwrap_or("")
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

fn class_label(rep: &Report, c: &CoreClass) -> String {
    match c {
        CoreClass::TransparentLatch {
            root,
            transparent_when,
        } => {
            let r = rep.roots.get(*root).map(String::as_str).unwrap_or("?");
            format!("TransparentLatch({r}={})", *transparent_when as u8)
        }
        other => format!("{other:?}"),
    }
}

pub fn summarize(ckt: &Circuit, rep: &Report) -> Summary {
    let nm = |n: &u32| ckt.flat.name(*n).to_string();
    let mut instances = BTreeSet::new();
    for d in &ckt.flat.devices {
        let mut p = parent(&d.name);
        while !p.is_empty() {
            if !instances.insert(p.to_string()) {
                break; // ancestors already present
            }
            p = parent(p);
        }
    }
    let mut latches = vec![];
    for (li, l) in rep.loops.iter().enumerate() {
        if !l.storage() {
            continue;
        }
        for (ci, c) in l.cores.iter().enumerate() {
            let nets: Vec<String> = c.nets.iter().map(nm).collect();
            latches.push(LatchInfo {
                id: format!("L{li}.{ci}"),
                class: class_label(rep, &c.class),
                instance: common_instance(&nets),
                clocks: c.clock_inputs.iter().map(nm).collect(),
                nets,
            });
        }
    }
    Summary {
        mos: ckt.typing.mos,
        nets: ckt.flat.net_names.len(),
        clock_roots: rep.roots.clone(),
        clock_nets: rep.clocks.len(),
        instances: instances.into_iter().collect(),
        latches,
        report_text: rep.render(ckt),
    }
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
}
