//! Tauri shell. All logic is in the `amsplan` crate (`amsplan::app` holds the
//! commands, shared with the browser mode `mlsweb`); this file only exposes it
//! to the web UI in `ui/`.
//!
//! Environment directory (AMS templates), first match wins:
//!   1. `--env DIR` on the command line
//!   2. `MLSGUI_ENV` environment variable
//!   3. `env/` next to the executable
//!   4. `../amsplan/env/example` in the source tree (development default)
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::path::Path;

use amsplan::ams::Generated;
use amsplan::app::{self, App, EnvInfo};
use amsplan::region::{Partition, Plan, Suggestion};
use amsplan::session::{AnalyzeRequest, Summary};

type State<'a> = tauri::State<'a, App>;

#[tauri::command]
fn env_info(state: State<'_>) -> EnvInfo {
    state.env_info()
}

/// Commands run off the UI thread (`async`), so a large netlist does not freeze the window.
#[tauri::command(async)]
fn analyze(req: AnalyzeRequest, state: State<'_>) -> Result<Summary, String> {
    state.analyze(req)
}

#[tauri::command(async)]
fn suggest(target: String, state: State<'_>) -> Result<Suggestion, String> {
    state.suggest(&target)
}

#[tauri::command(async)]
fn partition(plan: Plan, state: State<'_>) -> Result<Partition, String> {
    state.partition(&plan)
}

#[tauri::command(async)]
fn generate(plan: Plan, out_dir: String, state: State<'_>) -> Result<Generated, String> {
    state.generate(&plan, &out_dir)
}

fn main() {
    let dev_env = Path::new(env!("CARGO_MANIFEST_DIR")).join("../amsplan/env/example");
    tauri::Builder::default()
        .manage(App::new(app::env_dir(&dev_env)))
        .invoke_handler(tauri::generate_handler![
            env_info, analyze, suggest, partition, generate
        ])
        .run(tauri::generate_context!())
        .expect("error while running mlsgui");
}
