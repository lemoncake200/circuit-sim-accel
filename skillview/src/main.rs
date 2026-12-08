use latchfind::analysis::{analyze_with, Derived};
use latchfind::{cdl, circuit::Circuit, config::Config};
use skillview::{margin, render, Exporter};

const USAGE: &str = "usage: skillview FILE.cdl... [--top SUBCKT] [--config rules.cfg]
                 [--latches latchfind.jsonl] [--pulses pulsefind.jsonl]
                 [--clock CK [--clock WCK]] [-o review.tsv] [--margins margins.tsv]
  --latches  latch records of `latchfind --latches` (one item per latch)
  --pulses   output of `pulsefind --jsonl` (pulse roots, latches with review tags, findings)
  --clock    also run latchfind's clock analysis and add one clock-tree item per root
             (pulse roots from --pulses are added as derived roots)
  -o         review file for the SKILL package (skill/csaReview.il); `-` = stdout
  --margins  margin-point file (latch data input x ctrl net, one row per pair) for
             skill/csaMargin.il; `-` = stdout. Reads --pulses or --latches, also
             from --hier runs: the netlist is NOT flattened for this file
             (one subckt level at a time), so it works on a full chip
Use the same CDL files, --top and --config as the latchfind / pulsefind run.";

/// Exit with a message (no panic backtrace for input errors).
macro_rules! die {
    ($($t:tt)*) => {{
        eprintln!("skillview: {}", format!($($t)*));
        std::process::exit(1)
    }};
}

fn main() {
    let mut files = vec![];
    let mut clocks: Vec<String> = vec![];
    let mut top = None;
    let mut cfg = Config::default();
    let (mut latches, mut pulses, mut out) = (None, None, None::<String>);
    let mut margins: Option<String> = None;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--clock" => clocks.push(args.next().filter(|v| !v.starts_with("--")).unwrap_or_else(|| die!("--clock needs a value: NET"))),
            "--top" => top = Some(args.next().filter(|v| !v.starts_with("--")).unwrap_or_else(|| die!("--top needs a value: SUBCKT"))),
            "--config" => {
                let p = args.next().filter(|v| !v.starts_with("--")).unwrap_or_else(|| die!("--config needs a value: FILE"));
                let t = std::fs::read_to_string(&p).unwrap_or_else(|e| die!("--config {p}: {e}"));
                cfg = Config::parse(&t).unwrap_or_else(|e| die!("{p}: {e}"));
            }
            "--latches" => latches = Some(args.next().filter(|v| !v.starts_with("--")).unwrap_or_else(|| die!("--latches needs a value: FILE"))),
            "--pulses" => pulses = Some(args.next().filter(|v| !v.starts_with("--")).unwrap_or_else(|| die!("--pulses needs a value: FILE"))),
            "-o" => out = Some(args.next().filter(|v| !v.starts_with("--")).unwrap_or_else(|| die!("-o needs a value: FILE"))),
            "--margins" => margins = Some(args.next().filter(|v| !v.starts_with("--")).unwrap_or_else(|| die!("--margins needs a value: FILE"))),
            "-h" | "--help" => {
                println!("{USAGE}");
                return;
            }
            o if o.starts_with("--") => die!("unknown option {o} (see --help)"),
            _ => files.push(a),
        }
    }
    if out.is_none() && margins.is_none() {
        eprintln!("{USAGE}");
        std::process::exit(2);
    }
    if files.is_empty() || (latches.is_none() && pulses.is_none() && clocks.is_empty()) {
        eprintln!("{USAGE}");
        std::process::exit(2);
    }
    let read = |p: &str| std::fs::read_to_string(p).unwrap_or_else(|e| die!("{p}: {e}"));
    if let Some(m) = &margins {
        let Some(src) = pulses.as_ref().or(latches.as_ref()) else {
            eprintln!("skillview: --margins needs --pulses or --latches");
            std::process::exit(2);
        };
        let (texts, _) = cdl::read_netlists(&files).unwrap_or_else(|e| {
            eprintln!("skillview: {e}");
            std::process::exit(1)
        });
        let lib = cdl::parse_all(&texts, &cfg).unwrap_or_else(|e| die!("{e}"));
        drop(texts);
        let top = lib.resolve_top(top.as_deref()).unwrap_or_else(|e| die!("{e}"));
        let mut lv =
            margin::Levels::new(&lib, &cfg, top.as_deref()).unwrap_or_else(|e| die!("{e}"));
        let mut w: Box<dyn std::io::Write> = if m == "-" {
            Box::new(std::io::BufWriter::new(std::io::stdout().lock()))
        } else {
            Box::new(std::io::BufWriter::new(
                std::fs::File::create(m).unwrap_or_else(|e| die!("{m}: {e}")),
            ))
        };
        let mut err: Option<std::io::Error> = None;
        let mut n = 0usize;
        let _ = w
            .write_all(margin::header(top.as_deref()).as_bytes())
            .map_err(|e| err = Some(e));
        lv.each_row(&read(src), &mut |r| {
            if err.is_none() {
                if let Err(e) = w.write_all(margin::line(n, &r).as_bytes()) {
                    err = Some(e);
                }
            }
            n += 1;
        })
        .unwrap_or_else(|e| die!("{src}: {e}"));
        if let Some(e) = err.or_else(|| w.flush().err()) {
            eprintln!("skillview: {m}: {e}");
            std::process::exit(1);
        }
        if lv.unknown > 0 {
            eprintln!(
                "warning: {} names whose cell was not found in the netlist (different CDL/--top/--config than the analysis run?)",
                lv.unknown
            );
        }
        if m != "-" {
            eprintln!("{n} margin rows -> {m}");
        }
    }
    let Some(out) = out else { return };
    let (texts, _) = cdl::read_netlists(&files).unwrap_or_else(|e| die!("{e}"));
    let lib = cdl::parse_all(&texts, &cfg).unwrap_or_else(|e| die!("{e}"));
    drop(texts);
    let top = lib.resolve_top(top.as_deref()).unwrap_or_else(|e| die!("{e}"));
    let clocks = {
        let r = lib.resolve_clocks(top.as_deref(), &cfg, &clocks).unwrap_or_else(|e| die!("{e}"));
        for n in &r.notes {
            eprintln!("[clock] {n}");
        }
        r.specs
    };
    let flat = lib.flatten(top.as_deref(), &cfg).unwrap_or_else(|e| die!("{e}"));
    drop(lib);
    // the clock analysis needs the Circuit (which owns the Flat); otherwise skip building it
    let (ckt, flat) = if clocks.is_empty() {
        (None, Some(flat))
    } else {
        (Some(Circuit::build(flat, &cfg)), None)
    };
    let flat_ref = ckt.as_ref().map(|c| &c.flat).or(flat.as_ref()).unwrap();
    let mut ex = Exporter::new(flat_ref);
    let mut items = vec![];
    if let Some(p) = &latches {
        items.extend(
            ex.latchfind_items(&read(p))
                .unwrap_or_else(|e| die!("{p}: {e}")),
        );
    }
    let mut derived = vec![];
    if let Some(p) = &pulses {
        let (it, roots) = ex
            .pulsefind_items(&read(p))
            .unwrap_or_else(|e| die!("{p}: {e}"));
        items.extend(it);
        for (name, net, kind) in roots {
            if let Some(id) = ex.net_id(&net) {
                derived.push(Derived {
                    net: id,
                    name,
                    clear_osc: kind == "one_shot",
                });
            }
        }
    }
    if let Some(ckt) = &ckt {
        let rep = analyze_with(ckt, &clocks, &derived).unwrap_or_else(|e| die!("{e}"));
        let clk = ex.clock_items(&rep, &items);
        // clock trees first: they are the review entry point
        items.splice(0..0, clk);
    }
    if !ex.unknown.is_empty() {
        eprintln!(
            "warning: {} names not found in the netlist (different CDL/--top/--config than the analysis run?), e.g. {}",
            ex.unknown.len(),
            ex.unknown.iter().take(5).cloned().collect::<Vec<_>>().join(" ")
        );
    }
    let s = render(&items, top.as_deref());
    if out == "-" {
        print!("{s}");
    } else {
        std::fs::write(&out, s).unwrap_or_else(|e| die!("{out}: {e}"));
        eprintln!("{} items -> {out}", items.len());
    }
}
