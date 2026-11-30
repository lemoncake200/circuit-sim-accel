use latchfind::{analysis, cdl, circuit::Circuit, config::Config, latches};
use std::time::Instant;

const USAGE: &str = "usage: latchfind FILE.cdl... [--top SUBCKT] [--config rules.cfg] --clock CK [--clock WCK]
                 [--latches OUT.jsonl|-] [--all] [--report] [--timing]
  --latches   write one JSON line per clocked latch (data / ctrl / storage / out nets)
  --all       also list unclocked bistables (SR latches) in --latches
  --report    print the full loop/clock report (default when --latches is not given)
  --timing    per-phase wall time on stderr";

fn main() {
    let mut files = vec![];
    let mut clocks = vec![];
    let mut top = None;
    let mut cfg = Config::default();
    let (mut latch_out, mut all, mut report, mut timing) = (None, false, false, false);
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--clock" => clocks.push(args.next().expect("--clock NET")),
            "--top" => top = Some(args.next().expect("--top SUBCKT")),
            "--config" => {
                let p = args.next().expect("--config FILE");
                let t = std::fs::read_to_string(&p).expect("read config");
                cfg = Config::parse(&t).unwrap_or_else(|e| panic!("{p}: {e}"));
            }
            "--latches" => latch_out = Some(args.next().expect("--latches FILE")),
            "--all" => all = true,
            "--report" => report = true,
            "--timing" => timing = true,
            "-h" | "--help" => {
                println!("{USAGE}");
                return;
            }
            _ => files.push(a),
        }
    }
    if files.is_empty() {
        eprintln!("{USAGE}");
        std::process::exit(2);
    }
    let t0 = Instant::now();
    let lap = |what: &str, t: &mut Instant| {
        if timing {
            eprintln!("[time] {what:<10} {:>8.3} s", t.elapsed().as_secs_f64());
        }
        *t = Instant::now();
    };
    let mut t = t0;
    let texts: Vec<String> = files.iter().map(|f| std::fs::read_to_string(f).expect("read")).collect();
    let flat = cdl::load(&texts, top.as_deref(), &cfg).unwrap_or_else(|e| panic!("{e}"));
    lap("parse", &mut t);
    let ckt = Circuit::build(flat, &cfg);
    lap("build", &mut t);
    let rep = analysis::analyze(&ckt, &clocks).unwrap_or_else(|e| panic!("{e}"));
    lap("analyze", &mut t);
    if report || latch_out.is_none() {
        print!("{}", rep.render(&ckt));
    }
    if let Some(p) = latch_out {
        let recs = latches::latches(&ckt, &rep, all);
        let s = latches::to_jsonl(&ckt, &rep, &recs);
        if p == "-" {
            print!("{s}");
        } else {
            std::fs::write(&p, s).expect("write latches");
            eprintln!("{} latches -> {p}", recs.len());
        }
        lap("latches", &mut t);
    }
    if timing {
        eprintln!("[time] total      {:>8.3} s", t0.elapsed().as_secs_f64());
    }
}
