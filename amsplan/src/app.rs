//! The GUI's backend, shared by the two front ends that show `gui/ui/`:
//! the Tauri window (`gui/`, needs WebKitGTK >= 2.24) and the browser mode
//! (`mlsweb`, std only, for hosts without that WebKitGTK such as RHEL 7).
//!
//! Each method is one command of `gui/ui/app.js`; [`App::call`] dispatches by
//! name with the same JSON arguments the UI sends.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::Serialize;
use serde_json::Value;

use crate::ams::{self, Env, Generated};
use crate::region::{self, Partition, Plan, Suggestion};
use crate::session::{AnalyzeRequest, Session, Summary};

pub struct App {
    session: Mutex<Option<Session>>,
    pub env_dir: PathBuf,
}

#[derive(Debug, Clone, Serialize)]
pub struct EnvInfo {
    pub dir: String,
    pub name: String,
    pub error: Option<String>,
}

/// Environment directory (AMS templates), first match wins:
///   1. `--env DIR` on the command line
///   2. `MLSGUI_ENV` environment variable
///   3. `env/` next to the executable (if it has `env.json`)
///   4. `dev_default` (the example env in the source tree)
pub fn env_dir(dev_default: &Path) -> PathBuf {
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        if a == "--env" {
            if let Some(d) = args.next() {
                return PathBuf::from(d);
            }
        }
    }
    if let Some(d) = std::env::var_os("MLSGUI_ENV") {
        return PathBuf::from(d);
    }
    if let Some(d) = std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(|p| p.join("env")))
    {
        if d.join("env.json").is_file() {
            return d;
        }
    }
    dev_default.to_path_buf()
}

impl App {
    pub fn new(env_dir: PathBuf) -> App {
        App {
            session: Mutex::new(None),
            env_dir,
        }
    }

    fn with_session<T>(&self, f: impl FnOnce(&Session) -> Result<T, String>) -> Result<T, String> {
        let guard = self.session.lock().map_err(|e| e.to_string())?;
        let s = guard.as_ref().ok_or("run the analysis first")?;
        f(s)
    }

    pub fn env_info(&self) -> EnvInfo {
        let dir = self.env_dir.display().to_string();
        match Env::load(&self.env_dir) {
            Ok(e) => EnvInfo {
                dir,
                name: e.config.name,
                error: None,
            },
            Err(e) => EnvInfo {
                dir,
                name: String::new(),
                error: Some(e),
            },
        }
    }

    /// Runs without holding the session lock; the new session replaces the old one at the end.
    pub fn analyze(&self, req: AnalyzeRequest) -> Result<Summary, String> {
        let s = Session::analyze(req)?;
        let summary = s.summary.clone();
        *self.session.lock().map_err(|e| e.to_string())? = Some(s);
        Ok(summary)
    }

    pub fn suggest(&self, target: &str) -> Result<Suggestion, String> {
        self.with_session(|s| region::suggest(s, target))
    }

    pub fn partition(&self, plan: &Plan) -> Result<Partition, String> {
        self.with_session(|s| region::partition(plan, s))
    }

    pub fn generate(&self, plan: &Plan, out_dir: &str) -> Result<Generated, String> {
        if out_dir.trim().is_empty() {
            return Err("choose an output directory".into());
        }
        let env = Env::load(&self.env_dir)?;
        self.with_session(|s| ams::generate(plan, s, &env, Path::new(out_dir.trim())))
    }

    /// Dispatch a UI command by name. `args` is the object `app.js` passes to
    /// `invoke(cmd, args)` (camelCase keys, as with Tauri).
    pub fn call(&self, cmd: &str, args: &Value) -> Result<Value, String> {
        fn arg<T: serde::de::DeserializeOwned>(args: &Value, key: &str) -> Result<T, String> {
            let v = args
                .get(key)
                .ok_or_else(|| format!("missing argument {key}"))?;
            serde_json::from_value(v.clone()).map_err(|e| format!("argument {key}: {e}"))
        }
        fn json<T: Serialize>(v: T) -> Result<Value, String> {
            serde_json::to_value(v).map_err(|e| e.to_string())
        }
        match cmd {
            "env_info" => json(self.env_info()),
            "analyze" => json(self.analyze(arg(args, "req")?)?),
            "suggest" => json(self.suggest(&arg::<String>(args, "target")?)?),
            "partition" => json(self.partition(&arg(args, "plan")?)?),
            "generate" => {
                json(self.generate(&arg(args, "plan")?, &arg::<String>(args, "outDir")?)?)
            }
            _ => Err(format!("unknown command {cmd}")),
        }
    }
}
