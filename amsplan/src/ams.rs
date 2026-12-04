//! AMS setup generation.
//!
//! Split in two on purpose:
//! - Environment-neutral output, always written: `plan.json` (the choice),
//!   `partition.json` (analog instances, boundary, supplies), `setup.json` (all
//!   values the templates see) and the analog netlist (`analog.cdl`).
//! - Everything simulator/site specific (PrimeSim AMS, FAS cosim, VCS elab
//!   options, tool paths, Verilog naming of the MLS models, supply voltages)
//!   lives in an *environment directory*: `env.json` + templates. Swapping that
//!   directory is the only change needed to adapt the output to a site. See
//!   `env/README.md`.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::cdlindex::CdlIndex;
use crate::region::{self, Dir, Partition, Plan};
use crate::session::Session;
use crate::template;

/// How CDL instance / net names map to the MLS Verilog hierarchy.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VerilogNaming {
    /// Hierarchical path of the netlist's top cell in the Verilog testbench,
    /// e.g. `tb.dut`. Empty = paths start at the CDL top.
    #[serde(default)]
    pub top_path: String,
    /// Hierarchy separator in Verilog (normally `.`).
    #[serde(default = "dot")]
    pub separator: String,
    /// Bus bit brackets in CDL and their Verilog replacement, e.g. `["<>", "[]"]`.
    /// Empty = keep names as they are.
    #[serde(default)]
    pub bus: Vec<String>,
    /// Write names that are not plain Verilog identifiers as escaped identifiers
    /// (`\name `).
    #[serde(default = "yes")]
    pub escape: bool,
}

fn dot() -> String {
    ".".into()
}
fn yes() -> bool {
    true
}

impl Default for VerilogNaming {
    fn default() -> Self {
        VerilogNaming {
            top_path: String::new(),
            separator: dot(),
            bus: vec![],
            escape: true,
        }
    }
}

fn plain_ident(s: &str) -> bool {
    let b = s.as_bytes();
    let id_end = b
        .iter()
        .position(|c| !(c.is_ascii_alphanumeric() || *c == b'_' || *c == b'$'))
        .unwrap_or(b.len());
    if id_end == 0 || b[0].is_ascii_digit() || b[0] == b'$' {
        return false;
    }
    let rest = &s[id_end..];
    rest.is_empty()
        || (rest.starts_with('[')
            && rest.ends_with(']')
            && rest.len() > 2
            && rest[1..rest.len() - 1].bytes().all(|c| c.is_ascii_digit()))
}

impl VerilogNaming {
    fn component(&self, c: &str) -> String {
        let mut c = c.to_string();
        if let [from, to] = self.bus.as_slice() {
            let (f, t): (Vec<char>, Vec<char>) = (from.chars().collect(), to.chars().collect());
            if f.len() == 2 && t.len() == 2 {
                c = c
                    .replace(f[0], &t[0].to_string())
                    .replace(f[1], &t[1].to_string());
            }
        }
        if self.escape && !plain_ident(&c) {
            format!("\\{c} ")
        } else {
            c
        }
    }

    /// CDL instance path `XA/XB` -> Verilog `tb.dut.XA.XB`.
    pub fn inst(&self, cdl_path: &str) -> String {
        let mut parts: Vec<String> = vec![];
        if !self.top_path.is_empty() {
            parts.push(self.top_path.clone());
        }
        parts.extend(
            cdl_path
                .split('/')
                .filter(|c| !c.is_empty())
                .map(|c| self.component(c)),
        );
        parts.join(&self.separator)
    }

    /// Flat net name `XA/n1` -> Verilog `tb.dut.XA.n1`.
    pub fn net(&self, flat: &str) -> String {
        self.inst(flat)
    }
}

/// `env.json` in an environment directory.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct EnvConfig {
    /// Free text shown in the GUI, e.g. "example (generic)" or "site PrimeSim flow".
    pub name: String,
    /// Site variables available to templates: tool paths, options, engine lines.
    #[serde(default)]
    pub vars: BTreeMap<String, String>,
    /// Templates to render: `src` relative to the env dir, `dst` relative to the output dir.
    #[serde(default)]
    pub templates: Vec<TemplateSpec>,
    #[serde(default)]
    pub verilog: VerilogNaming,
    /// Voltage per supply net name (flat name or local name), e.g. {"VDD": "1.1"}.
    #[serde(default)]
    pub supply_volts: BTreeMap<String, String>,
    /// File name of the extracted analog netlist in the output directory.
    #[serde(default = "analog_cdl")]
    pub analog_netlist: String,
}

fn analog_cdl() -> String {
    "analog.cdl".into()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TemplateSpec {
    pub src: String,
    pub dst: String,
    /// Mark the generated file executable (scripts).
    #[serde(default)]
    pub executable: bool,
}

#[derive(Debug, Clone)]
pub struct Env {
    pub dir: PathBuf,
    pub config: EnvConfig,
}

impl Env {
    pub fn load(dir: &Path) -> Result<Env, String> {
        let p = dir.join("env.json");
        let t = std::fs::read_to_string(&p).map_err(|e| format!("{}: {e}", p.display()))?;
        let config = serde_json::from_str(&t).map_err(|e| format!("{}: {e}", p.display()))?;
        Ok(Env {
            dir: dir.to_path_buf(),
            config,
        })
    }
}

pub use region::validate;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Generated {
    pub files: Vec<String>,
    pub warnings: Vec<String>,
    pub partition: Partition,
}

fn dir_word(d: Dir) -> &'static str {
    match d {
        Dir::ToAnalog => "input",
        Dir::FromAnalog => "output",
        Dir::Bidir | Dir::Undriven => "inout",
    }
}

/// Everything the templates can use (also written as `setup.json`).
pub fn setup_data(
    p: &Partition,
    s: &Session,
    env: &Env,
    warnings: &mut Vec<String>,
) -> Result<Value, String> {
    let vn = &env.config.verilog;
    let r = &s.request;
    let dir_of: HashMap<&str, Dir> = p.boundary.iter().map(|b| (b.net.as_str(), b.dir)).collect();
    let supply: HashMap<&str, &str> = p
        .supplies
        .iter()
        .map(|x| (x.net.as_str(), x.rail.as_str()))
        .collect();

    let inst_of: HashMap<&str, &latchfind::cdl::Instance> = s
        .ckt
        .flat
        .instances
        .iter()
        .map(|i| (i.path.as_str(), i))
        .collect();
    let mut insts = vec![];
    // master -> port -> merged direction (instances of one master may differ)
    let mut master_ports: Vec<(String, Vec<(String, &'static str)>)> = vec![];
    let mut ports_all = vec![];
    for path in &p.analog_insts {
        let ri = *inst_of
            .get(path.as_str())
            .ok_or_else(|| format!("instance {path} not found in the netlist hierarchy"))?;
        let mut ports = vec![];
        let mut lists: BTreeMap<&str, Vec<String>> = BTreeMap::new();
        for (port, id) in &ri.ports {
            let net = s.net_name(*id);
            let dir = if let Some(rail) = supply.get(net) {
                match *rail {
                    "high" => "supply_high",
                    "low" => "supply_low",
                    _ => "supply",
                }
            } else {
                dir_word(region::port_dir(s, *id, path))
            };
            let crossing = match dir_of.get(net) {
                Some(Dir::ToAnalog) => "d2a",
                Some(Dir::FromAnalog) => "a2d",
                Some(_) => "bidir",
                None => "",
            };
            lists.entry(dir).or_default().push(port.to_string());
            let item = json!({
                "inst": path, "vinst": vn.inst(path), "master": latchfind::cdl::base_name(&ri.master),
                "port": &**port, "net": net, "vnet": vn.net(net), "dir": dir, "crossing": crossing,
            });
            ports.push(item.clone());
            ports_all.push(item);
        }
        let list = |k: &str| lists.get(k).cloned().unwrap_or_default();
        let sup: Vec<String> = [list("supply_high"), list("supply_low"), list("supply")].concat();
        insts.push(json!({
            "path": path, "vpath": vn.inst(path), "master": latchfind::cdl::base_name(&ri.master),
            "inputs": list("input"), "outputs": list("output"), "inouts": list("inout"),
            "supplies": sup,
            "ports": ports,
        }));
        let dirs: Vec<(String, &'static str)> = ports
            .iter()
            .map(|v| {
                let d = match v["dir"].as_str().unwrap() {
                    "input" => "input",
                    "output" => "output",
                    "inout" => "inout",
                    _ => "supply",
                };
                (v["port"].as_str().unwrap().to_string(), d)
            })
            .collect();
        match master_ports.iter_mut().find(|(m, _)| m == latchfind::cdl::base_name(&ri.master)) {
            None => master_ports.push((latchfind::cdl::base_name(&ri.master).to_string(), dirs)),
            Some((_, prev)) => {
                for ((_, a), (_, b)) in prev.iter_mut().zip(&dirs) {
                    if a != b {
                        *a = "inout";
                    }
                }
            }
        }
    }
    let masters_json: Vec<Value> = master_ports
        .iter()
        .map(|(m, ps)| {
            let pick = |k: &str| -> Vec<&String> {
                ps.iter().filter(|(_, d)| *d == k).map(|(p, _)| p).collect()
            };
            json!({"name": m, "inputs": pick("input"), "outputs": pick("output"),
                   "inouts": pick("inout"), "supplies": pick("supply")})
        })
        .collect();

    let local = |net: &str| net.rsplit('/').next().unwrap_or(net).to_string();
    let mut supplies = vec![];
    for x in &p.supplies {
        let volt = env
            .config
            .supply_volts
            .get(&x.net)
            .or_else(|| env.config.supply_volts.get(&local(&x.net)))
            .cloned()
            .unwrap_or_else(|| {
                warnings.push(format!(
                    "no voltage for supply {} (rail {}): set supply_volts in env.json",
                    x.net,
                    if x.rail.is_empty() { "?" } else { &x.rail }
                ));
                "UNSET".into()
            });
        supplies.push(json!({
            "net": x.net, "vnet": vn.net(&x.net), "rail": x.rail,
            "high": x.rail == "high", "low": x.rail == "low", "volt": volt,
        }));
    }
    let bnet = |d: Option<Dir>| -> Vec<Value> {
        p.boundary
            .iter()
            .filter(|b| d.is_none_or(|d| b.dir == d))
            .map(|b| {
                json!({
                    "net": b.net, "vnet": vn.net(&b.net), "dir": dir_word(b.dir),
                    "clock": b.clock, "latch": b.latch.clone().unwrap_or_default(),
                    "top_port": b.top_port, "insts": b.insts,
                })
            })
            .collect()
    };

    let mut data = serde_json::Map::new();
    for (k, v) in &env.config.vars {
        data.insert(k.clone(), Value::String(v.clone()));
    }
    let plan = &p.plan;
    let mut put = |k: &str, v: Value| {
        data.insert(k.to_string(), v);
    };
    put("ENV_NAME", json!(env.config.name));
    put("TOP", json!(r.top));
    put("NETLISTS", json!(r.netlists.join(" ")));
    put(
        "NETLIST_LIST",
        json!(r
            .netlists
            .iter()
            .map(|n| json!({"path": n}))
            .collect::<Vec<_>>()),
    );
    put("CLOCKS", json!(r.clocks.join(" ")));
    put("TARGET", json!(plan.target));
    put("TARGET_V", json!(vn.inst(&plan.target)));
    put("LATCHES_BEFORE", json!(plan.latches_before.join(" ")));
    put("LATCHES_AFTER", json!(plan.latches_after.join(" ")));
    put("LATCH_SIDE", json!(plan.latch_side));
    put("LATCHES_INSIDE", json!(p.latches_inside.join(" ")));
    put("ANALOG_NETLIST", json!(env.config.analog_netlist));
    put("ANALOG_INSTS", json!(insts));
    put("ANALOG_MASTERS", json!(masters_json));
    put("PORTS", json!(ports_all));
    put("BOUNDARY", json!(bnet(None)));
    put("D2A", json!(bnet(Some(Dir::ToAnalog))));
    put("A2D", json!(bnet(Some(Dir::FromAnalog))));
    put("BIDIR", json!(bnet(Some(Dir::Bidir))));
    put("UNDRIVEN", json!(bnet(Some(Dir::Undriven))));
    put("SUPPLIES", json!(supplies));
    put("WARNINGS", json!(warnings.clone()));
    Ok(Value::Object(data))
}

/// Partition, extract the analog netlist and render every template into `out_dir`.
pub fn generate(plan: &Plan, s: &Session, env: &Env, out_dir: &Path) -> Result<Generated, String> {
    let part = region::partition(plan, s)?;
    let mut warnings = part.warnings.clone();
    let io = |p: &Path, e: std::io::Error| format!("{}: {e}", p.display());

    let (texts, _) = latchfind::cdl::read_netlists(&s.request.netlists)?;
    let ix = CdlIndex::parse_all(&texts)?;
    drop(texts);
    let data = setup_data(&part, s, env, &mut warnings)?;
    let masters: Vec<String> = data["ANALOG_MASTERS"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["name"].as_str().unwrap().to_string())
        .collect();

    std::fs::create_dir_all(out_dir).map_err(|e| io(out_dir, e))?;
    let mut written = vec![];
    let mut write = |name: &str, body: String| -> Result<PathBuf, String> {
        let p = out_dir.join(name);
        if let Some(d) = p.parent() {
            std::fs::create_dir_all(d).map_err(|e| io(d, e))?;
        }
        std::fs::write(&p, body).map_err(|e| io(&p, e))?;
        written.push(p.display().to_string());
        Ok(p)
    };
    write("plan.json", pretty(plan))?;
    write("partition.json", pretty(&part))?;
    write("setup.json", pretty(&data))?;
    let header = format!(
        "* analog part for target {} (generated by amsplan)\n* masters: {}\n\n",
        plan.target,
        masters.join(" ")
    );
    write(&env.config.analog_netlist, header + &ix.extract(&masters))?;

    for t in &env.config.templates {
        let src = env.dir.join(&t.src);
        let text = std::fs::read_to_string(&src).map_err(|e| io(&src, e))?;
        let body = template::render(&text, &data).map_err(|e| format!("{}: {e}", src.display()))?;
        let dst = write(&t.dst, body)?;
        #[cfg(unix)]
        if t.executable {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&dst, std::fs::Permissions::from_mode(0o755))
                .map_err(|e| io(&dst, e))?;
        }
        #[cfg(not(unix))]
        let _ = dst;
    }
    Ok(Generated {
        files: written,
        warnings,
        partition: part,
    })
}

fn pretty<T: Serialize>(v: &T) -> String {
    serde_json::to_string_pretty(v).unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verilog_names() {
        let v = VerilogNaming {
            top_path: "tb.dut".into(),
            bus: vec!["<>".into(), "[]".into()],
            ..Default::default()
        };
        assert_eq!(v.inst("XA/XB"), "tb.dut.XA.XB");
        assert_eq!(v.net("XA/D<3>"), "tb.dut.XA.D[3]");
        assert_eq!(v.inst("XA/X-1"), "tb.dut.XA.\\X-1 ");
        let plain = VerilogNaming::default();
        assert_eq!(plain.inst("XA"), "XA");
        assert_eq!(plain.net("n<0>"), "\\n<0> ");
    }
}
