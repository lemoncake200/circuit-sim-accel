//! Run every hierarchy-split variant of every source and print the differences
//! (`--hier` on the variant vs the flat original), one line per (source, strategy).
//!   split [FILTER] [--strategy S] [-v]
use redteam::split::{check, dump, sources, STRATEGIES};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let verbose = args.iter().any(|a| a == "-v");
    let strat: Vec<&str> = match args.iter().position(|a| a == "--strategy") {
        Some(i) => vec![args[i + 1].as_str()],
        None => STRATEGIES.to_vec(),
    };
    let filter = args.iter().enumerate().find(|(i, a)| !a.starts_with('-') && (*i == 0 || args[i - 1] != "--strategy")).map(|x| x.1.clone());
    let (mut runs, mut bad) = (0, 0);
    for s in sources() {
        if filter.as_ref().is_some_and(|f| !s.label.contains(f.as_str())) {
            continue;
        }
        if args.iter().any(|a| a == "--dump") {
            for st in &strat {
                let p = std::env::temp_dir().join(format!("split_{}_{st}.cdl", s.label.replace(['/', ':'], "_"))).display().to_string();
                std::fs::write(&p, dump(&s, st).unwrap_or_default()).unwrap();
                println!("{p} top SQTOP clocks {:?} rules {:?}", s.clocks, s.rules);
            }
            continue;
        }
        match check(&s, &strat) {
            Err(e) => {
                bad += 1;
                println!("ERR  {} {e}", s.label)
            }
            Ok(ds) => {
                for d in ds {
                    runs += 1;
                    let ok = d.lf_missing.is_empty() && d.lf_extra.is_empty() && d.pf_missing.is_empty() && d.pf_extra.is_empty() && !d.flat_mismatch;
                    if !ok {
                        bad += 1;
                    }
                    println!(
                        "{} {:<44} {:<8} cells {:>4}  lf -{} +{}  pf -{} +{}  out {}{}",
                        if ok { "ok  " } else { "DIFF" },
                        s.label,
                        d.strategy,
                        d.cells,
                        d.lf_missing.len(),
                        d.lf_extra.len(),
                        d.pf_missing.len(),
                        d.pf_extra.len(),
                        d.lf_out_only.len(),
                        if d.flat_mismatch { "  FLAT-MISMATCH" } else { "" }
                    );
                    if verbose && !ok {
                        for x in d.lf_missing.iter() { println!("    lf- {x}"); }
                        for x in d.lf_extra.iter() { println!("    lf+ {x}"); }
                        for x in d.lf_out_only.iter() { println!("    out {x}"); }
                        for x in d.pf_missing.iter() { println!("    pf- {x}"); }
                        for x in d.pf_extra.iter() { println!("    pf+ {x}"); }
                    }
                }
            }
        }
    }
    eprintln!("{runs} variant runs, {bad} with differences");
}
