//! Tauri shell. All logic is in the `amsplan` crate; this file only exposes it
//! to the web UI in `ui/`.
//!
//! Environment directory (AMS templates), first match wins:
//!   1. `--env DIR` on the command line
//!   2. `MLSGUI_ENV` environment variable
//!   3. `env/` next to the executable
//!   4. `../amsplan/env/example` in the source tree (development default)
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use amsplan::ams::{self, Env, Generated};
use amsplan::region::{self, Partition, Plan, Suggestion};
use amsplan::session::{AnalyzeRequest, Session, Summary};

struct AppState {
    session: Mutex<Option<Session>>,
    env_dir: PathBuf,
}

fn env_dir() -> PathBuf {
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
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../amsplan/env/example")
}

#[derive(serde::Serialize)]
struct EnvInfo {
    dir: String,
    name: String,
    error: Option<String>,
}

type State<'a> = tauri::State<'a, AppState>;

fn with_session<T>(
    state: &State<'_>,
    f: impl FnOnce(&Session) -> Result<T, String>,
) -> Result<T, String> {
    let guard = state.session.lock().map_err(|e| e.to_string())?;
    let s = guard.as_ref().ok_or("run the analysis first")?;
    f(s)
}

#[tauri::command]
fn env_info(state: State<'_>) -> EnvInfo {
    let dir = state.env_dir.display().to_string();
    match Env::load(&state.env_dir) {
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

/// Commands run off the UI thread (`async`), so a large netlist does not freeze the window.
#[tauri::command(async)]
fn analyze(req: AnalyzeRequest, state: State<'_>) -> Result<Summary, String> {
    let s = Session::analyze(req)?;
    let summary = s.summary.clone();
    *state.session.lock().map_err(|e| e.to_string())? = Some(s);
    Ok(summary)
}

#[tauri::command(async)]
fn suggest(target: String, state: State<'_>) -> Result<Suggestion, String> {
    with_session(&state, |s| region::suggest(s, &target))
}

#[tauri::command(async)]
fn partition(plan: Plan, state: State<'_>) -> Result<Partition, String> {
    with_session(&state, |s| region::partition(&plan, s))
}

#[tauri::command(async)]
fn generate(plan: Plan, out_dir: String, state: State<'_>) -> Result<Generated, String> {
    if out_dir.trim().is_empty() {
        return Err("choose an output directory".into());
    }
    let env = Env::load(&state.env_dir)?;
    with_session(&state, |s| {
        ams::generate(&plan, s, &env, Path::new(out_dir.trim()))
    })
}

fn main() {
    let state = AppState {
        session: Mutex::new(None),
        env_dir: env_dir(),
    };
    tauri::Builder::default()
        .manage(state)
        .invoke_handler(tauri::generate_handler![
            env_info, analyze, suggest, partition, generate
        ])
        .run(tauri::generate_context!())
        .expect("error while running mlsgui");
}
