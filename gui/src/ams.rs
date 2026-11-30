//! AMS setup generation.
//!
//! Split in two on purpose:
//! - [`Plan`] is the tool's own, environment-neutral output (what the user chose).
//!   It is always written as `plan.json`.
//! - Everything simulator/company specific (PrimeSim AMS, FAS cosim, VCS elab
//!   options, tool paths, init files) lives in an *environment directory*:
//!   `env.json` + text templates. Swapping that directory is the only change
//!   needed to adapt the output to another site. See `env/README.md`.
//!
//! Template syntax: `{{NAME}}` is replaced by a variable. Unknown names are an
//! error, so a typo in a template is caught at generation time.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::session::Session;

/// The user's partition choice.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Plan {
    /// Instance path of the target cell (runs analog).
    pub target: String,
    /// Latch ids (from `Summary::latches`) on the input side of the target.
    pub latches_before: Vec<String>,
    /// Latch ids on the output side of the target.
    pub latches_after: Vec<String>,
}

/// `env.json` in an environment directory.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct EnvConfig {
    /// Free text shown in the GUI, e.g. "example (generic)" or "company PrimeSim 2024".
    pub name: String,
    /// Site variables available to templates, e.g. tool paths or license settings.
    #[serde(default)]
    pub vars: BTreeMap<String, String>,
    /// Templates to render: `src` relative to the env dir, `dst` relative to the output dir.
    #[serde(default)]
    pub templates: Vec<TemplateSpec>,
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

/// Check the plan against the analysis it was made from.
pub fn validate(plan: &Plan, s: &Session) -> Result<(), String> {
    if plan.target.trim().is_empty() {
        return Err("choose a target cell".into());
    }
    if !s.summary.instances.iter().any(|i| i == &plan.target) {
        return Err(format!(
            "target {} is not an instance of the loaded netlist",
            plan.target
        ));
    }
    for id in plan.latches_before.iter().chain(&plan.latches_after) {
        if s.latch(id).is_none() {
            return Err(format!("unknown latch id {id}"));
        }
    }
    if let Some(id) = plan
        .latches_before
        .iter()
        .find(|id| plan.latches_after.contains(id))
    {
        return Err(format!(
            "latch {id} is chosen both before and after the target"
        ));
    }
    Ok(())
}

/// Variables available to templates. Site `vars` come first; plan values win on clashes.
pub fn variables(plan: &Plan, s: &Session, env: &Env) -> BTreeMap<String, String> {
    let mut v = env.config.vars.clone();
    let latch_nets = |ids: &[String]| {
        ids.iter()
            .filter_map(|id| s.latch(id))
            .flat_map(|l| l.nets.iter().cloned())
            .collect::<Vec<_>>()
            .join(" ")
    };
    let r = &s.request;
    v.insert("TOP".into(), r.top.clone());
    v.insert("NETLISTS".into(), r.netlists.join(" "));
    v.insert("CLOCKS".into(), r.clocks.join(" "));
    v.insert("TARGET".into(), plan.target.clone());
    v.insert("LATCHES_BEFORE".into(), plan.latches_before.join(" "));
    v.insert("LATCHES_AFTER".into(), plan.latches_after.join(" "));
    v.insert("LATCH_NETS_BEFORE".into(), latch_nets(&plan.latches_before));
    v.insert("LATCH_NETS_AFTER".into(), latch_nets(&plan.latches_after));
    v
}

pub fn render(template: &str, vars: &BTreeMap<String, String>) -> Result<String, String> {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(i) = rest.find("{{") {
        out.push_str(&rest[..i]);
        let after = &rest[i + 2..];
        let j = after.find("}}").ok_or("unclosed {{ in template")?;
        let key = after[..j].trim();
        let val = vars
            .get(key)
            .ok_or(format!("unknown template variable {{{{{key}}}}}"))?;
        out.push_str(val);
        rest = &after[j + 2..];
    }
    out.push_str(rest);
    Ok(out)
}

/// Write `plan.json` and every template of `env` into `out_dir`. Returns written paths.
pub fn generate(
    plan: &Plan,
    s: &Session,
    env: &Env,
    out_dir: &Path,
) -> Result<Vec<PathBuf>, String> {
    validate(plan, s)?;
    let io = |p: &Path, e: std::io::Error| format!("{}: {e}", p.display());
    std::fs::create_dir_all(out_dir).map_err(|e| io(out_dir, e))?;
    let vars = variables(plan, s, env);
    let mut written = vec![];

    let doc = serde_json::json!({
        "request": &s.request,
        "plan": plan,
        "latches": plan.latches_before.iter().chain(&plan.latches_after)
            .filter_map(|id| s.latch(id)).collect::<Vec<_>>(),
        "env": &env.config.name,
    });
    let p = out_dir.join("plan.json");
    std::fs::write(&p, serde_json::to_string_pretty(&doc).unwrap()).map_err(|e| io(&p, e))?;
    written.push(p);

    for t in &env.config.templates {
        let src = env.dir.join(&t.src);
        let text = std::fs::read_to_string(&src).map_err(|e| io(&src, e))?;
        let body = render(&text, &vars).map_err(|e| format!("{}: {e}", src.display()))?;
        let dst = out_dir.join(&t.dst);
        if let Some(d) = dst.parent() {
            std::fs::create_dir_all(d).map_err(|e| io(d, e))?;
        }
        std::fs::write(&dst, body).map_err(|e| io(&dst, e))?;
        #[cfg(unix)]
        if t.executable {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&dst, std::fs::Permissions::from_mode(0o755))
                .map_err(|e| io(&dst, e))?;
        }
        written.push(dst);
    }
    Ok(written)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn render_vars() {
        let mut v = BTreeMap::new();
        v.insert("A".to_string(), "x".to_string());
        assert_eq!(render("a={{A}} b={{ A }}", &v).unwrap(), "a=x b=x");
        assert!(render("{{B}}", &v).unwrap_err().contains("{{B}}"));
        assert!(render("{{A", &v).is_err());
    }
}
