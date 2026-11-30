use latchfind::{analysis, cdl, circuit::Circuit};

fn main() {
    let mut files = vec![];
    let mut clocks = vec![];
    let mut top = None;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--clock" => clocks.push(args.next().expect("--clock NET")),
            "--top" => top = Some(args.next().expect("--top SUBCKT")),
            _ => files.push(a),
        }
    }
    if files.is_empty() {
        eprintln!("usage: latchfind FILE.cdl... [--top SUBCKT] --clock CK [--clock WCK]");
        std::process::exit(2);
    }
    let texts: Vec<String> = files.iter().map(|f| std::fs::read_to_string(f).expect("read")).collect();
    let flat = cdl::load(&texts, top.as_deref()).unwrap_or_else(|e| panic!("{e}"));
    let ckt = Circuit::build(flat);
    let rep = analysis::analyze(&ckt, &clocks).unwrap_or_else(|e| panic!("{e}"));
    print!("{}", rep.render(&ckt));
}
