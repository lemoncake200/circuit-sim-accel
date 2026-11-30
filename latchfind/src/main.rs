use latchfind::{analysis, cache::CccCache, cdl, circuit::Circuit, config::Config, latches};
use std::time::Instant;

const USAGE: &str = "usage: latchfind FILE.cdl... [--top SUBCKT] [--config rules.cfg] --clock CK [--clock WCK]
                 [--latches OUT.jsonl|-] [--all] [--report] [--timing] [--cache FILE]
  --clock     TOP clock net; CK_t:CK_c declares a differential pair (one root, CK_c inverted)
  --latches   write one JSON line per clocked latch (data / ctrl / storage / out nets)
  --all       also list unclocked bistables (SR latches) in --latches
  --report    print the full loop/clock report (default when --latches is not given)
  --timing    per-phase wall time on stderr
  --cache     CCC shape cache file: loaded if present, saved after the run
              (unchanged cells are not re-evaluated on the next run)";

fn main() {
    let mut files = vec![];
    let mut clocks = vec![];
    let mut top = None;
    let mut cfg = Config::default();
    let (mut latch_out, mut all, mut report, mut timing) = (None, false, false, false);
    let mut cache_path: Option<String> = None;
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
            "--cache" => cache_path = Some(args.next().expect("--cache FILE")),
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
    let mut cache = match &cache_path {
        Some(p) => CccCache::load(p).unwrap_or_else(|e| panic!("{p}: {e}")),
        None => CccCache::default(),
    };
    lap("cache load", &mut t);
    let ckt = Circuit::build_cached(flat, &cfg, &mut cache);
    lap("build", &mut t);
    if timing {
        eprintln!(
            "[cache] {} CCCs: {} hits, {} evaluated, {} shapes ({} loaded from file)",
            ckt.cccs.len(),
            cache.hits,
            cache.misses,
            cache.len(),
            cache.loaded
        );
    }
    if let Some(p) = &cache_path {
        if cache.misses > 0 {
            cache.save(p).unwrap_or_else(|e| panic!("{p}: {e}"));
        }
        lap("cache save", &mut t);
    }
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
