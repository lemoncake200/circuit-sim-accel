use pulse_detect::detect;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 4 {
        eprintln!("usage: pulse-detect <netlist.cdl> <top subckt> <clock[,clock...]>");
        std::process::exit(2);
    }
    let text = std::fs::read_to_string(&args[1]).unwrap_or_else(|e| { eprintln!("{e}"); std::process::exit(1) });
    let clocks: Vec<&str> = args[3].split(',').collect();
    match detect(&text, &args[2], &clocks) {
        Ok((c, fs)) => {
            for n in &c.notes { println!("note: {n}"); }
            println!("{} nets, {} devices, {} CCCs", c.names.len(), c.devs.len(), c.cccs.len());
            for f in fs {
                println!("{:?} at {} (stem {}) [{}] {}", f.kind, f.net, if f.stem.is_empty() { "-" } else { &f.stem }, f.confidence, f.detail);
                for (edge, lvl, t0, w) in &f.pulses {
                    println!("    {edge}: pulse level {} starts +{t0} stages after the stem edge, width {w} stages", lvl.ch());
                }
            }
        }
        Err(e) => { eprintln!("error: {e}"); std::process::exit(1); }
    }
}
