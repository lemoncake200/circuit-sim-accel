use latchfind::{cdl, circuit::Circuit, config::Config};
use pulsefind::pulse::{Kind, Options, ValExt};
use pulsefind::{run, Output};
use std::io::Write;

fn main() {
    let mut files = vec![];
    let mut clocks = vec![];
    let mut top = None;
    let mut cfg = Config::default();
    let mut jsonl = false;
    let mut all = false;
    let mut use_hier = false;
    let mut timing = false;
    let mut open_all = false;
    let mut profile: Option<String> = None;
    let mut allow_undefined = false;
    let mut ends_max: usize = 5;
    let mut opt = Options::default();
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
            "--jsonl" => jsonl = true,
            "--all-findings" => {
                all = true;
                opt.latch_only = false;
            }
            "--hier" => use_hier = true,
            "--timing" => timing = true,
            "--hier-open-all" => open_all = true,
            "--allow-undefined" => allow_undefined = true,
            "--clock-ends" => ends_max = val(&mut args, "--clock-ends N").parse().unwrap_or_else(|_| fail("--clock-ends N: a number (0 = off)")),
            "--profile" => profile = Some(val(&mut args, "--profile FILE")),
            "--data-depth" => opt.data_depth = val(&mut args, "--data-depth N").parse().unwrap_or_else(|_| fail("--data-depth N: a number")),
            "--data-budget" => opt.data_budget = val(&mut args, "--data-budget N").parse().unwrap_or_else(|_| fail("--data-budget N: a number")),
            "-h" | "--help" => {
                files.clear();
                clocks.clear();
                break;
            }
            o if o.starts_with("--") => fail(&format!("unknown option {o} (see --help)")),
            _ => files.push(a),
        }
    }
    if files.is_empty() || clocks.is_empty() {
        eprintln!("usage: pulsefind FILE.cdl... [--top SUBCKT] [--config rules.cfg] --clock CK [--clock WCK] [--jsonl] [--all-findings] [--data-depth N (0 = pulses from clock nets only)] [--data-budget N (default 20000, 0 = no limit)] [--hier [--hier-open-all] [--timing] [--profile FILE]] [--allow-undefined] [--clock-ends N]");
        eprintln!("  --hier: analyze each subckt once per clock context (full chip); JSONL output");
        eprintln!("  --clock: a net of the top cell or one inside a cell by its instance path (XB/XC/CK), any case; CK_T:CK_C = differential pair");
        eprintln!("  --hier-open-all: also expand small cells no clock reaches (pulses made from data nets)");
        eprintln!("  --profile FILE: per-cell sizes, time and RSS as JSON lines, no names (see latchfind --profile)");
        eprintln!("  --clock-ends N: stderr: per given clock, where it stops without reaching a latch (first N, default 5, 0 = off; see latchfind --help)");
        eprintln!("  --allow-undefined: read masters without a definition or a rule as black boxes (default: stop and list them, see latchfind --check)");
        std::process::exit(2);
    }
    let args_top = top.clone();
    let (texts, read_warn) = cdl::read_netlists(&files).unwrap_or_else(|e| {
        eprintln!("pulsefind: {e}");
        std::process::exit(1)
    });
    cdl::print_warnings(&read_warn, 40);
    let t0 = std::time::Instant::now();
    latchfind::cone::PROGRESS.store(timing, std::sync::atomic::Ordering::Relaxed);
    let lib = cdl::parse_all(&texts, &cfg).unwrap_or_else(|e| fail(&e));
    drop(texts);
    cdl::print_warnings(&lib.warnings, 40);
    let top = lib.resolve_top(top.as_deref()).unwrap_or_else(|e| fail(&e));
    if let Some(t) = &top {
        note_top(&args_top, t);
    }
    let clocks = {
        let r = lib.resolve_clocks(top.as_deref(), &cfg, &clocks).unwrap_or_else(|e| {
            eprintln!("pulsefind: {e}");
            std::process::exit(2)
        });
        for n in &r.notes {
            eprintln!("[clock] {n}");
        }
        r.specs
    };
    match cdl::gate_undefined(&lib, top.as_deref(), &cfg, allow_undefined) {
        Ok(Some(w)) => eprintln!("[netlist] warning: {w}"),
        Ok(None) => {}
        Err(e) => {
            eprintln!("pulsefind: {e}");
            std::process::exit(3)
        }
    }
    if use_hier {
        latchfind::hier::PROFILE.store(profile.is_some(), std::sync::atomic::Ordering::Relaxed);
        run_hier(&lib, t0, top.as_deref(), &cfg, &clocks, opt, open_all, all, timing, profile.as_deref(), ends_max);
        // skip freeing a large heap at exit
        std::mem::forget(lib);
        return;
    }
    let flat = lib.flatten(top.as_deref(), &cfg).unwrap_or_else(|e| fail(&e));
    let ckt = Circuit::build(flat, &cfg);
    let out = run(&ckt, &clocks, opt).unwrap_or_else(|e| fail(&e));
    if !ckt.unknown_rail_gates.is_empty() {
        let needs = latchfind::rails::rail_needs(&ckt, &out.report, &latchfind::latches::latches(&ckt, &out.report, false));
        if let Some(w) = latchfind::rails::Asks::of_circuit(&ckt, &needs).render(true) {
            eprint!("{w}");
        }
    }
    latchfind::analysis::warn_capped();
    if ends_max > 0 {
        let (ends, nets) = latchfind::diag::flat_ends(&ckt, &out.report);
        let given = latchfind::diag::given_roots(&clocks);
        latchfind::diag::print_ends(&ends, &nets, &clocks, ends_max, &|r| given.iter().any(|g| g == r) || r == "(several roots)");
    }
    if out.data_skipped > 0 {
        eprintln!(
            "[pulsefind] warning: data-stem pulse search stopped at --data-budget {} ({} data stems skipped); pulses made from data (ATD) may be missing. Raise --data-budget (0 = no limit) to search all",
            opt.data_budget, out.data_skipped
        );
    }
    if jsonl {
        print!("{}", render_jsonl(&ckt, &out, all));
    } else {
        print!("{}", render_text(&ckt, &out, all));
    }
}

/// Exit with a message (no panic backtrace for input errors).
fn fail(e: &str) -> ! {
    eprintln!("pulsefind: {e}");
    std::process::exit(1)
}

/// The value after an option, or a message and exit.
fn val(args: &mut impl Iterator<Item = String>, what: &str) -> String {
    match args.next() {
        Some(v) if !v.starts_with("--") => v,
        _ => fail(&format!("{} needs a value: {what}", what.split(' ').next().unwrap_or(what))),
    }
}

fn note_top(typed: &Option<String>, t: &str) {
    if let Some(x) = typed {
        if x != t {
            eprintln!("[top] --top {x}: read as {t}");
        }
    }
}

fn kind_str(k: Kind) -> &'static str {
    pulsefind::kind_name(k)
}

fn esc(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + 2);
    o.push('"');
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            c if (c as u32) < 0x20 => o.push_str(&format!("\\u{:04x}", c as u32)),
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

fn render_text(ckt: &Circuit, o: &Output, all: bool) -> String {
    use std::fmt::Write;
    let nm = |n: u32| ckt.flat.name(n).to_string();
    let used = o.used_roots();
    let mut s = String::new();
    let _ = writeln!(s, "clock roots:");
    for r in &o.report.roots {
        let d = o.derived.iter().find(|d| &d.name == r);
        if d.is_some() && !all && !used.contains(r.as_str()) {
            continue;
        }
        match d {
            None => {
                let _ = writeln!(s, "  {r}");
            }
            Some(d) => {
                let f = &o.findings[d.finding];
                let _ = write!(s, "  {r}: {} at net {} [{}]", kind_str(f.kind), nm(f.net), f.confidence);
                if let Some(st) = f.stem {
                    if f.from_clock {
                        let _ = write!(s, " from {} (stem {}, stage {})", f.root, nm(st), f.stem_stage);
                    } else {
                        let _ = write!(s, " from data net {}", nm(st));
                    }
                }
                for p in &f.pulses {
                    let _ = write!(s, "; {} edge -> level {} pulse, +{} stages, width {} stages", p.edge.as_str(), p.level.ch(), p.start, p.width);
                }
                if let Some(c) = &f.condition {
                    let _ = write!(s, "; only when {c}");
                }
                let _ = writeln!(s);
            }
        }
    }
    let _ = writeln!(s, "latches controlled by clock tree / pulses: {}", o.latches.len());
    for l in &o.latches {
        let during = during_pulse(o, &l.root, l.transparent_when)
            .map(|d| if d { " (during the pulse)" } else { " (outside the pulse)" })
            .unwrap_or("");
        let tw = l.transparent_when.map(|t| format!(", transparent when {}={}{during}", l.root, t as u8)).unwrap_or_default();
        let _ = writeln!(s, "  #{} {} root={}{}", l.id, l.class, l.root, tw);
        let ctrl: Vec<String> = l
            .ctrl
            .iter()
            .map(|c| format!("{}({}{})", nm(c.net), c.root, match c.inverted { Some(false) => ",+", Some(true) => ",-", None => ",?" }))
            .collect();
        let _ = writeln!(s, "     ctrl:    {}", ctrl.join(" "));
        let _ = writeln!(s, "     input:   {}{}", l.data.iter().map(|&n| nm(n)).collect::<Vec<_>>().join(" "), if l.data_is_clock { "  (an input is a clock of another root)" } else { "" });
        let _ = writeln!(s, "     storage: {}", l.storage.iter().map(|&n| nm(n)).collect::<Vec<_>>().join(" "));
        let _ = writeln!(s, "     out:     {}", l.out.iter().map(|&n| nm(n)).collect::<Vec<_>>().join(" "));
        for r in &l.review {
            let _ = writeln!(s, "     review:  {r}");
        }
    }
    let others: Vec<_> = o.findings.iter().enumerate().filter(|(i, _)| !o.derived.iter().any(|d| d.finding == *i)).collect();
    if all && !others.is_empty() {
        let _ = writeln!(s, "other findings (not used as clock roots):");
        for (_, f) in others {
            let _ = writeln!(s, "  {} at net {} [{}] {}{}", kind_str(f.kind), nm(f.net), f.confidence, f.detail, f.condition.as_ref().map(|c| format!(", only when {c}")).unwrap_or_default());
        }
    }
    s
}

fn render_jsonl(ckt: &Circuit, o: &Output, all: bool) -> String {
    use std::fmt::Write;
    let nm = |n: u32| esc(ckt.flat.name(n));
    let list = |v: &mut dyn Iterator<Item = String>| format!("[{}]", v.collect::<Vec<_>>().join(","));
    let used = o.used_roots();
    let mut s = String::new();
    for r in &o.report.roots {
        match o.derived.iter().find(|d| &d.name == r) {
            Some(_) if !all && !used.contains(r.as_str()) => {}
            None => {
                let kind = if r.starts_with("OSC") { "oscillator_from_top" } else if r.starts_with("DIV") { "divider" } else { "top_clock" };
                let _ = writeln!(s, "{{\"type\":\"root\",\"name\":{},\"kind\":\"{kind}\"}}", esc(r));
            }
            Some(d) => {
                let f = &o.findings[d.finding];
                let pulses = list(&mut f.pulses.iter().map(|p| {
                    format!("{{\"edge\":\"{}\",\"level\":\"{}\",\"start_stages\":{},\"width_stages\":{}}}", p.edge.as_str(), p.level.ch(), p.start, p.width)
                }));
                let _ = writeln!(
                    s,
                    "{{\"type\":\"root\",\"name\":{},\"kind\":\"{}\",\"net\":{},\"from_clock\":{},\"source\":{},\"stem\":{},\"stem_stage\":{},\"confidence\":\"{}\",\"condition\":{},\"detail\":{},\"pulses\":{pulses}}}",
                    esc(r),
                    kind_str(f.kind),
                    nm(f.net),
                    f.from_clock,
                    esc(&f.root),
                    f.stem.map(nm).unwrap_or_else(|| "null".into()),
                    if f.stem_stage == u32::MAX { "null".to_string() } else { f.stem_stage.to_string() },
                    f.confidence,
                    f.condition.as_deref().map(esc).unwrap_or_else(|| "null".into()),
                    esc(&f.detail),
                );
            }
        }
    }
    for l in &o.latches {
        let ctrl = list(&mut l.ctrl.iter().map(|c| {
            format!(
                "{{\"net\":{},\"root\":{},\"phase\":{}}}",
                nm(c.net),
                esc(&c.root),
                match c.inverted { Some(false) => "\"+\"", Some(true) => "\"-\"", None => "null" }
            )
        }));
        let _ = writeln!(
            s,
            "{{\"type\":\"latch\",\"id\":{},\"class\":\"{}\",\"root\":{},\"transparent_when\":{},\"transparent_during_pulse\":{},\"ctrl\":{ctrl},\"input\":{},\"input_is_clock\":{},\"storage\":{},\"out\":{},\"review\":{}}}",
            l.id,
            l.class,
            esc(&l.root),
            l.transparent_when.map(|t| (t as u8).to_string()).unwrap_or_else(|| "null".into()),
            during_pulse(o, &l.root, l.transparent_when).map(|d| d.to_string()).unwrap_or_else(|| "null".into()),
            list(&mut l.data.iter().map(|&n| nm(n))),
            l.data_is_clock,
            list(&mut l.storage.iter().map(|&n| nm(n))),
            list(&mut l.out.iter().map(|&n| nm(n))),
            list(&mut l.review.iter().map(|r| esc(r))),
        );
    }
    for (i, f) in o.findings.iter().enumerate() {
        if !all || o.derived.iter().any(|d| d.finding == i) {
            continue;
        }
        let _ = writeln!(s, "{{\"type\":\"finding\",\"kind\":\"{}\",\"net\":{},\"confidence\":\"{}\",\"detail\":{}}}", kind_str(f.kind), nm(f.net), f.confidence, esc(&f.detail));
    }
    s
}

/// For a latch on a pulse / one-shot root: is it transparent while the pulse is active?
fn during_pulse(o: &Output, root: &str, tw: Option<bool>) -> Option<bool> {
    let tw = tw?;
    let d = o.derived.iter().find(|d| d.name == root)?;
    let lvl = o.findings[d.finding].pulses.first()?.level;
    match lvl {
        latchfind::circuit::Val::One => Some(tw),
        latchfind::circuit::Val::Zero => Some(!tw),
        _ => None,
    }
}

/// `--hier`: pulse detection per (subckt, clock context) on latchfind's `Hier`.
#[allow(clippy::too_many_arguments)]
fn run_hier(lib: &cdl::Library, t0: std::time::Instant, top: Option<&str>, cfg: &Config, clocks: &[String], opt: Options, open_all: bool, all: bool, timing: bool, profile: Option<&str>, ends_max: usize) {
    let so = std::io::stdout();
    let mut out = std::io::BufWriter::new(so.lock());
    let st = pulsefind::hier::run(lib, top, cfg, clocks, opt, open_all, all, &mut out).unwrap_or_else(|e| {
        eprintln!("pulsefind: {e}");
        std::process::exit(2)
    });
    let _ = out.flush();
    if let Some(w) = st.rails.render(!st.hier.unknown_rail_gates.is_empty()) {
        eprint!("{w}");
    }
    if timing {
        eprintln!(
            "[pulsefind --hier] {} latches, {} derived roots shown ({} derived root instances); {} cells analyzed, largest level {} devices / {} nets, {} children expanded, {} unconverged",
            st.latches, st.roots_shown, st.root_instances, st.hier.cells, st.hier.max_devices, st.hier.max_nets, st.hier.opened, st.hier.unconverged
        );
        st.hier.print_timing();
        pulsefind::stats::print(st.reconv_simulated);
        eprintln!("[time] total {:.3} s, peak RSS {} MB", t0.elapsed().as_secs_f64(), latchfind::cone::rss_mb().1);
    }
    if let Some(p) = profile {
        std::fs::write(p, &st.profile).unwrap_or_else(|e| fail(&format!("--profile {p}: {e}")));
        eprintln!("profile -> {p}");
    }
    latchfind::analysis::warn_capped();
    latchfind::hier::warn_bad_roots();
    let given = latchfind::diag::given_roots(clocks);
    latchfind::diag::print_ends(&st.ends, &[], clocks, ends_max, &|r| given.iter().any(|g| g == r) || r == "(several roots)");
    latchfind::diag::hier_warnings(st.hier.unconverged, &st.hier.unconverged_cells, &st.notes);
    if !st.data_limited.is_empty() {
        eprintln!(
            "[pulsefind] warning: data-stem pulse search stopped at --data-budget {} in {} level(s); pulses made from data (ATD) there may be missing. Raise --data-budget (0 = no limit) to search all: {}",
            opt.data_budget,
            st.data_limited.len(),
            st.data_limited.iter().take(10).map(|(m, n)| format!("{m} ({n} stems skipped)")).collect::<Vec<_>>().join(", ")
        );
    }
}
