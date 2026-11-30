use latchfind::{analysis, cdl, circuit::Circuit, config::Config};

fn main() {
    let mut files = vec![];
    let mut clocks = vec![];
    let mut top = None;
    let mut cfg = Config::default();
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
            _ => files.push(a),
        }
    }
    if files.is_empty() {
        eprintln!("usage: latchfind FILE.cdl... [--top SUBCKT] [--config rules.cfg] --clock CK [--clock WCK]");
        std::process::exit(2);
    }
    let texts: Vec<String> = files.iter().map(|f| std::fs::read_to_string(f).expect("read")).collect();
    let flat = cdl::load(&texts, top.as_deref(), &cfg).unwrap_or_else(|e| panic!("{e}"));
    let ckt = Circuit::build(flat, &cfg);
    let rep = analysis::analyze(&ckt, &clocks).unwrap_or_else(|e| panic!("{e}"));
    print!("{}", rep.render(&ckt));
}
