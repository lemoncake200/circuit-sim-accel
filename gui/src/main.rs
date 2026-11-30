//! Tauri shell. All logic is in the library (`mlsgui::session`, `mlsgui::ams`).
//!
//! Environment directory (AMS templates), first match wins:
//!   1. `--env DIR` on the command line
//!   2. `MLSGUI_ENV` environment variable
//!   3. `env/` next to the executable
//!   4. `env/example` in the source tree (development default)
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use mlsgui::ams::{self, Env, Plan};
use mlsgui::session::{AnalyzeRequest, Session, Summary};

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
    Path::new(env!("CARGO_MANIFEST_DIR")).join("env/example")
}

#[derive(serde::Serialize)]
struct EnvInfo {
    dir: String,
    name: String,
    error: Option<String>,
}

#[tauri::command]
fn env_info(state: tauri::State<'_, AppState>) -> EnvInfo {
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

/// Runs off the UI thread (`async`), so a large netlist does not freeze the window.
#[tauri::command(async)]
fn analyze(req: AnalyzeRequest, state: tauri::State<'_, AppState>) -> Result<Summary, String> {
    let s = Session::analyze(req)?;
    let summary = s.summary.clone();
    *state.session.lock().map_err(|e| e.to_string())? = Some(s);
    Ok(summary)
}

#[tauri::command(async)]
fn generate(
    plan: Plan,
    out_dir: String,
    state: tauri::State<'_, AppState>,
) -> Result<Vec<String>, String> {
    let guard = state.session.lock().map_err(|e| e.to_string())?;
    let s = guard.as_ref().ok_or("run the analysis first")?;
    if out_dir.trim().is_empty() {
        return Err("choose an output directory".into());
    }
    let env = Env::load(&state.env_dir)?;
    let files = ams::generate(&plan, s, &env, Path::new(out_dir.trim()))?;
    Ok(files.iter().map(|p| p.display().to_string()).collect())
}

fn main() {
    let state = AppState {
        session: Mutex::new(None),
        env_dir: env_dir(),
    };
    tauri::Builder::default()
        .manage(state)
        .invoke_handler(tauri::generate_handler![env_info, analyze, generate])
        .run(tauri::generate_context!())
        .expect("error while running mlsgui");
}
