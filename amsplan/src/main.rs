//! amsplan command line: the same flow as the GUI, for batch use on servers
//! without a display. All output is JSON on stdout (except `generate`, which
//! also writes files).

use std::path::PathBuf;
use std::process::exit;

use amsplan::ams::{self, Env};
use amsplan::region::{self, LatchSide, Plan};
use amsplan::session::{AnalyzeRequest, Session};

const USAGE: &str = "\
usage: amsplan COMMAND --netlist FILE [--netlist FILE ...] --clock NET [--clock NET ...]
               [--top SUBCKT] [--rules FILE] [options]

commands:
  analyze     summary: instances, latches, clock roots
  suggest     nearest latches before/after --target
  partition   analog region and boundary for --target and the chosen latches
  generate    partition + write the AMS setup to --out using --env

options:
  --target PATH          instance path of the target cell (e.g. XBANK/XSA0)
  --before ID|auto       latch id before the target (repeatable); auto = nearest
  --after ID|auto        latch id after the target (repeatable); auto = nearest
  --latch-side mls|analog  chosen latches stay digital (default) or run analog
  --env DIR              environment directory (env.json + templates)
  --out DIR              output directory for generate
  --report               include latchfind's text report in analyze output
  --allow-undefined      read cells without a definition or a rule as black
                         boxes (default: stop and list them with a rules stub)
";

fn fail(msg: &str) -> ! {
    eprintln!("amsplan: {msg}");
    exit(1)
}

fn print<T: serde::Serialize>(v: &T) {
    println!("{}", serde_json::to_string_pretty(v).unwrap());
}

fn main() {
    let mut args = std::env::args().skip(1);
    let Some(cmd) = args.next() else {
        eprint!("{USAGE}");
        exit(2)
    };
    if cmd == "-h" || cmd == "--help" {
        print!("{USAGE}");
        return;
    }
    let mut req = AnalyzeRequest::default();
    let mut plan = Plan::default();
    let (mut env, mut out, mut report) = (None, None, false);
    let (mut auto_before, mut auto_after) = (false, false);
    while let Some(a) = args.next() {
        let mut val = || {
            args.next()
                .unwrap_or_else(|| fail(&format!("{a} needs a value")))
        };
        match a.as_str() {
            "--netlist" => req.netlists.push(val()),
            "--clock" => req.clocks.push(val()),
            "--top" => req.top = val(),
            "--rules" => req.rules = val(),
            "--target" => plan.target = val(),
            "--before" => match val().as_str() {
                "auto" => auto_before = true,
                v => plan.latches_before.push(v.to_string()),
            },
            "--after" => match val().as_str() {
                "auto" => auto_after = true,
                v => plan.latches_after.push(v.to_string()),
            },
            "--latch-side" => {
                plan.latch_side = match val().as_str() {
                    "mls" => LatchSide::Mls,
                    "analog" => LatchSide::Analog,
                    v => fail(&format!("--latch-side {v}: use mls or analog")),
                }
            }
            "--env" => env = Some(PathBuf::from(val())),
            "--out" => out = Some(PathBuf::from(val())),
            "--report" => report = true,
            "--allow-undefined" => req.allow_undefined = true,
            other => fail(&format!("unknown option {other}\n{USAGE}")),
        }
    }

    let s = Session::analyze(req).unwrap_or_else(|e| fail(&e));
    if auto_before || auto_after {
        let sug = region::suggest(&s, &plan.target).unwrap_or_else(|e| fail(&e));
        if auto_before {
            plan.latches_before.extend(sug.before);
        }
        if auto_after {
            plan.latches_after.extend(sug.after);
        }
    }
    match cmd.as_str() {
        "analyze" => {
            let mut sum = s.summary.clone();
            if !report {
                sum.report_text.clear();
            }
            print(&sum)
        }
        "suggest" => print(&region::suggest(&s, &plan.target).unwrap_or_else(|e| fail(&e))),
        "partition" => print(&region::partition(&plan, &s).unwrap_or_else(|e| fail(&e))),
        "generate" => {
            let env = env.unwrap_or_else(|| fail("generate needs --env DIR"));
            let out = out.unwrap_or_else(|| fail("generate needs --out DIR"));
            let env = Env::load(&env).unwrap_or_else(|e| fail(&e));
            let g = ams::generate(&plan, &s, &env, &out).unwrap_or_else(|e| fail(&e));
            for w in &g.warnings {
                eprintln!("warning: {w}");
            }
            print(&g.files)
        }
        other => fail(&format!("unknown command {other}\n{USAGE}")),
    }
}
