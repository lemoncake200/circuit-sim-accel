use latchfind::analysis::{analyze_with, Derived};
use latchfind::{cdl, circuit::Circuit, config::Config};
use skillview::{render, Exporter};

const USAGE: &str = "usage: skillview FILE.cdl... [--top SUBCKT] [--config rules.cfg]
                 [--latches latchfind.jsonl] [--pulses pulsefind.jsonl]
                 [--clock CK [--clock WCK]] -o review.tsv
  --latches  latch records of `latchfind --latches` (one item per latch)
  --pulses   output of `pulsefind --jsonl` (pulse roots, latches with review tags, findings)
  --clock    also run latchfind's clock analysis and add one clock-tree item per root
             (pulse roots from --pulses are added as derived roots)
  -o         review file for the SKILL package (skill/csaReview.il); `-` = stdout
Use the same CDL files, --top and --config as the latchfind / pulsefind run.";

fn main() {
    let mut files = vec![];
    let mut clocks: Vec<String> = vec![];
    let mut top = None;
    let mut cfg = Config::default();
    let (mut latches, mut pulses, mut out) = (None, None, None::<String>);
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
            "--latches" => latches = Some(args.next().expect("--latches FILE")),
            "--pulses" => pulses = Some(args.next().expect("--pulses FILE")),
            "-o" => out = Some(args.next().expect("-o FILE")),
            "-h" | "--help" => {
                println!("{USAGE}");
                return;
            }
            _ => files.push(a),
        }
    }
    let Some(out) = out else {
        eprintln!("{USAGE}");
        std::process::exit(2);
    };
    if files.is_empty() || (latches.is_none() && pulses.is_none() && clocks.is_empty()) {
        eprintln!("{USAGE}");
        std::process::exit(2);
    }
    let read = |p: &str| std::fs::read_to_string(p).unwrap_or_else(|e| panic!("{p}: {e}"));
    let texts: Vec<String> = files.iter().map(|f| read(f)).collect();
    let flat = cdl::load(&texts, top.as_deref(), &cfg).unwrap_or_else(|e| panic!("{e}"));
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
                .unwrap_or_else(|e| panic!("{p}: {e}")),
        );
    }
    let mut derived = vec![];
    if let Some(p) = &pulses {
        let (it, roots) = ex
            .pulsefind_items(&read(p))
            .unwrap_or_else(|e| panic!("{p}: {e}"));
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
        let rep = analyze_with(ckt, &clocks, &derived).unwrap_or_else(|e| panic!("{e}"));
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
        std::fs::write(&out, s).unwrap_or_else(|e| panic!("{out}: {e}"));
        eprintln!("{} items -> {out}", items.len());
    }
}
