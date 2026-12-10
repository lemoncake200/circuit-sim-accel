use latchfind::{analysis, cache::CccCache, cdl, circuit::Circuit, cone, config::Config, hier, latches};
use std::time::Instant;

const USAGE: &str = "usage: latchfind FILE.cdl... [--top SUBCKT] [--config rules.cfg] --clock CK [--clock WCK]
                 [--latches OUT.jsonl|-] [--all] [--report] [--timing] [--cache FILE] [--cone] [--hier [--profile FILE]]
                 [--clock-ends N] [--check] [--allow-undefined]
  --clock     clock net; CK_t:CK_c declares a differential pair (one root, CK_c inverted).
              A net of the top cell, or one inside a cell by its instance path
              (XB/XC/CK; a port is the net it joins above). Case does not matter,
              [n] is read as <n>; a supply or an unknown name stops the run (exit 2)
  --latches   write one JSON line per clocked latch (data / ctrl / storage / out nets)
  --all       also list unclocked bistables (SR latches) in --latches
  --report    print the full loop/clock report (default when --latches is not given)
  --clock-ends N  stderr: per root, where the clock stops without reaching a
              latch (undefined cell, black box, nothing reads it, gates whose
              outputs are not clock-like); first N per root, nearest the root
              first (default 5, 0 = off)
  --check     read the netlist, list the masters used without a definition
              or a rule (with a --config stub to fill in), and exit
              (0 = none left, 3 = some left)
  --allow-undefined  read masters without a definition or a rule as black
              boxes instead of stopping (by default the run stops before the
              analysis and prints the --check list)
  --timing    per-phase wall time on stderr
  --cache     CCC shape cache file: loaded if present, saved after the run
              (unchanged cells are not re-evaluated on the next run); with --cone
              also FILE.cone: cell loop summaries by subtree content hash
  --cone      (old; use --hier) flatten only the instances the clock tree reaches;
              config `open = REGEX` always expands matching subckts (PLL/DLL)
  --hier      analyze each subckt once per clock context and reuse it for every
              instance (see src/hier.rs); memory follows the largest level, not
              the flattened size
  --profile   with --hier: write per-cell sizes and cost as JSON lines, no
              names (masters numbered): ports, devices, children, contexts,
              rounds, time and RSS per level (see Hier::write_profile)";

/// Exit with a message (no panic backtrace for input errors).
fn fail(e: &str) -> ! {
    eprintln!("latchfind: {e}");
    std::process::exit(1)
}

/// The value after an option, or a message and exit.
fn val(args: &mut impl Iterator<Item = String>, what: &str) -> String {
    match args.next() {
        Some(v) if !v.starts_with("--") => v,
        _ => fail(&format!("{} needs a value: {what}", what.split(' ').next().unwrap_or(what))),
    }
}

/// `--clock` values in the netlist's names (case, `[n]`, instance paths
/// through ports), or a message and exit 2. Notes on stderr.
fn resolve_clocks(lib: &cdl::Library, top: Option<&str>, cfg: &Config, clocks: &[String], all: bool) -> Vec<String> {
    let r = lib.resolve_clocks(top, cfg, clocks).unwrap_or_else(|e| {
        eprintln!("latchfind: {e}");
        std::process::exit(2)
    });
    for n in &r.notes {
        eprintln!("[clock] {n}");
    }
    if r.specs.is_empty() && !all {
        eprintln!("[clock] warning: no --clock given: no latch can be clocked, so none is reported (give the clock net(s) with --clock, or --all for unclocked bistables)");
    }
    r.specs
}

fn main() {
    let mut files = vec![];
    let mut clocks = vec![];
    let mut top = None;
    let mut cfg = Config::default();
    let (mut latch_out, mut all, mut report, mut timing) = (None, false, false, false);
    let mut cache_path: Option<String> = None;
    let mut use_cone = false;
    let mut use_hier = false;
    let mut profile: Option<String> = None;
    let mut ends_max: usize = 5;
    let (mut check, mut allow_undefined) = (false, false);
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--clock" => clocks.push(val(&mut args, "--clock NET")),
            "--top" => top = Some(val(&mut args, "--top SUBCKT")),
            "--config" => {
                let p = val(&mut args, "--config FILE");
                let t = std::fs::read_to_string(&p).unwrap_or_else(|e| fail(&format!("--config {p}: {e}")));
                cfg = Config::parse(&t).unwrap_or_else(|e| fail(&format!("--config {p}: {e}")));
            }
            "--latches" => latch_out = Some(val(&mut args, "--latches FILE")),
            "--all" => all = true,
            "--report" => report = true,
            "--timing" => timing = true,
            "--cache" => cache_path = Some(val(&mut args, "--cache FILE")),
            "--cone" => use_cone = true,
            "--hier" => use_hier = true,
            "--check" => check = true,
            "--allow-undefined" => allow_undefined = true,
            "--profile" => profile = Some(val(&mut args, "--profile FILE")),
            "--clock-ends" => {
                ends_max = args.next().and_then(|v| v.parse().ok()).unwrap_or_else(|| fail("--clock-ends N (a number, 0 = off)"))
            }
            "-h" | "--help" => {
                println!("{USAGE}");
                return;
            }
            o if o.starts_with("--") => fail(&format!("unknown option {o} (see --help)")),
            _ => files.push(a),
        }
    }
    if files.is_empty() {
        eprintln!("{USAGE}");
        std::process::exit(2);
    }
    cone::PROGRESS.store(timing, std::sync::atomic::Ordering::Relaxed);
    let t0 = Instant::now();
    let lap = |what: &str, t: &mut Instant| {
        if timing {
            let (now, peak) = cone::rss_mb();
            eprintln!("[time] {what:<10} {:>8.3} s   RSS {now} MB (peak {peak} MB)", t.elapsed().as_secs_f64());
        }
        *t = Instant::now();
    };
    let mut t = t0;
    let (texts, read_warn) = cdl::read_netlists(&files).unwrap_or_else(|e| fail(&e));
    let mut lib = cdl::parse_all(&texts, &cfg).unwrap_or_else(|e| fail(&e));
    drop(texts);
    lib.warnings.splice(0..0, read_warn);
    cdl::print_warnings(&lib.warnings, 40);
    lap("parse", &mut t);
    let typed_top = top.clone();
    let top = lib.resolve_top(top.as_deref()).unwrap_or_else(|e| fail(&e));
    if let (Some(x), Some(t)) = (&typed_top, &top) {
        if x != t {
            eprintln!("[top] --top {x}: read as {t}");
        }
    }
    let undefined = lib.undefined_masters(top.as_deref(), &cfg).unwrap_or_else(|e| fail(&e));
    if check {
        if undefined.is_empty() {
            println!("every master under the top cell is defined or covered by a rule");
            return;
        }
        println!("{}", cdl::undefined_report(&undefined));
        std::process::exit(3);
    }
    if !undefined.is_empty() {
        if !allow_undefined {
            eprintln!("latchfind: stopped before the analysis.\n{}", cdl::undefined_report(&undefined));
            std::process::exit(3);
        }
        eprintln!("[netlist] warning: {}", cdl::undefined_warning(&undefined));
    }
    let clocks = resolve_clocks(&lib, top.as_deref(), &cfg, &clocks, all);
    let mut cache = match &cache_path {
        Some(p) => CccCache::load(p).unwrap_or_else(|e| fail(&format!("--cache {p}: {e}"))),
        None => CccCache::default(),
    };
    lap("cache load", &mut t);
    if use_hier {
        let state_path = cache_path.as_ref().map(|p| format!("{p}.cone"));
        let mut state = match &state_path {
            Some(p) => cone::ConeState::load(p).unwrap_or_else(|e| fail(&format!("{p}: {e}"))),
            None => cone::ConeState::default(),
        };
        let want_report = report || latch_out.is_none();
        hier::PROFILE.store(profile.is_some(), std::sync::atomic::Ordering::Relaxed);
        let h = hier::Hier::run(&lib, top.as_deref(), &cfg, &clocks, &mut cache, &mut state, all, want_report).unwrap_or_else(|e| {
            eprintln!("latchfind: {e}");
            std::process::exit(2)
        });
        lap("hier", &mut t);
        let st = h.stats.clone();
        if timing {
            eprintln!(
                "[hier] {} cells analyzed, largest level {} devices / {} nets, {} children expanded, {} unconverged, {} probed; {} cell summaries rebuilt",
                st.cells, st.max_devices, st.max_nets, st.opened, st.unconverged, st.probed, st.summaries_built
            );
        }
        latchfind::diag::warn_free_osc(h.free_oscillators_all().into_iter().map(|(_, l)| l).collect());
        latchfind::analysis::warn_capped();
        latchfind::hier::warn_bad_roots();
        latchfind::diag::print_ends(&latchfind::diag::hier_ends(&h), &[], &clocks, ends_max, &|_| true);
        if timing {
            st.print_timing();
        }
        if let Some(w) = h.rail_asks().render(!st.unknown_rail_gates.is_empty()) {
            eprint!("{w}");
        }
        latchfind::diag::hier_warnings(st.unconverged, &st.unconverged_cells, &h.boundary_notes_all());
        if want_report {
            print!("{}", h.render());
        }
        if let Some(p) = &latch_out {
            let n = if p == "-" {
                let so = std::io::stdout();
                let mut w = std::io::BufWriter::new(so.lock());
                h.write_latches(&mut w).unwrap_or_else(|e| fail(&format!("write latches: {e}")))
            } else {
                let mut w = std::io::BufWriter::new(std::fs::File::create(p).unwrap_or_else(|e| fail(&format!("--latches {p}: {e}"))));
                h.write_latches(&mut w).unwrap_or_else(|e| fail(&format!("--latches {p}: {e}")))
            };
            if p != "-" {
                eprintln!("{n} latches -> {p}");
            }
            lap("latches", &mut t);
        }
        if let Some(p) = &profile {
            let mut w = std::io::BufWriter::new(std::fs::File::create(p).unwrap_or_else(|e| fail(&format!("{p}: {e}"))));
            h.write_profile(&mut w).unwrap_or_else(|e| fail(&format!("{p}: {e}")));
            eprintln!("profile -> {p}");
        }
        drop(h);
        if let Some(p) = &state_path {
            state.save(p).unwrap_or_else(|e| fail(&format!("{p}: {e}")));
        }
        if let Some(p) = &cache_path {
            if cache.misses > 0 {
                cache.save(p).unwrap_or_else(|e| fail(&format!("{p}: {e}")));
            }
        }
        if timing {
            eprintln!("[time] total      {:>8.3} s   peak RSS {} MB", t0.elapsed().as_secs_f64(), cone::rss_mb().1);
        }
        std::mem::forget((lib, cache));
        return;
    }
    let (ckt, rep) = if use_cone {
        eprintln!("[cone] warning: --cone is kept for comparison only: it can miss latches that --hier and the flat run find (e.g. pointer-clocked FIFO latches). Use --hier");
        let state_path = cache_path.as_ref().map(|p| format!("{p}.cone"));
        let mut state = match &state_path {
            Some(p) => cone::ConeState::load(p).unwrap_or_else(|e| fail(&format!("{p}: {e}"))),
            None => cone::ConeState::default(),
        };
        let (ckt, rep, st) = cone::run_with(&lib, top.as_deref(), &cfg, &clocks, &mut cache, &mut state).unwrap_or_else(|e| fail(&e));
        if timing {
            eprintln!(
                "[cone] {} iterations, {} instances expanded, {} left closed; {} cell summaries rebuilt",
                st.iterations, st.opened, st.closed, st.summaries_built
            );
        }
        if let Some(p) = &state_path {
            state.save(p).unwrap_or_else(|e| fail(&format!("{p}: {e}")));
        }
        lap("cone", &mut t);
        (ckt, rep)
    } else {
        let flat = lib.flatten(top.as_deref(), &cfg).unwrap_or_else(|e| fail(&e));
        lap("flatten", &mut t);
        let ckt = Circuit::build_cached(flat, &cfg, &mut cache);
        lap("build", &mut t);
        let rep = analysis::analyze(&ckt, &clocks).unwrap_or_else(|e| fail(&e));
        lap("analyze", &mut t);
        (ckt, rep)
    };
    if !ckt.unknown_rail_gates.is_empty() {
        let needs = latchfind::rails::rail_needs(&ckt, &rep, &latches::latches(&ckt, &rep, false));
        if let Some(w) = latchfind::rails::Asks::of_circuit(&ckt, &needs).render(true) {
            eprint!("{w}");
        }
    }
    latchfind::diag::warn_free_osc(rep.free_oscillators().iter().map(|l| l.iter().map(|&n| ckt.flat.name(n).to_string()).collect()).collect());
    analysis::warn_capped();
    if ends_max > 0 {
        let (ends, nets) = latchfind::diag::flat_ends(&ckt, &rep);
        latchfind::diag::print_ends(&ends, &nets, &clocks, ends_max, &|_| true);
    }
    if timing {
        latchfind::hier::print_sim_stats();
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
            cache.save(p).unwrap_or_else(|e| fail(&format!("{p}: {e}")));
        }
        lap("cache save", &mut t);
    }
    if report || latch_out.is_none() {
        print!("{}", rep.render(&ckt));
    }
    if let Some(p) = latch_out {
        let recs = latches::latches(&ckt, &rep, all);
        let s = latches::to_jsonl(&ckt, &rep, &recs);
        if p == "-" {
            print!("{s}");
        } else {
            std::fs::write(&p, s).unwrap_or_else(|e| fail(&format!("--latches {p}: {e}")));
            eprintln!("{} latches -> {p}", recs.len());
        }
        lap("latches", &mut t);
    }
    if timing {
        eprintln!("[time] total      {:>8.3} s   peak RSS {} MB", t0.elapsed().as_secs_f64(), cone::rss_mb().1);
    }
    // the process exits now: freeing millions of small allocations one by one
    // would only add seconds
    std::mem::forget((ckt, rep, lib, cache));
}

