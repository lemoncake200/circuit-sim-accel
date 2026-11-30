use latchfind::{cdl, circuit::Circuit, config::Config};
use pulsefind::pulse::{Kind, Options, ValExt};
use pulsefind::{run, Output};

fn main() {
    let mut files = vec![];
    let mut clocks = vec![];
    let mut top = None;
    let mut cfg = Config::default();
    let mut jsonl = false;
<<<<<<< HEAD
    let mut opt = Options::default();
=======
>>>>>>> 0cf8e9436bda15ac3fdead5883ad638cb85fd18b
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
            "--jsonl" => jsonl = true,
<<<<<<< HEAD
            "--data-depth" => opt.data_depth = args.next().expect("--data-depth N").parse().expect("number"),
=======
>>>>>>> 0cf8e9436bda15ac3fdead5883ad638cb85fd18b
            _ => files.push(a),
        }
    }
    if files.is_empty() || clocks.is_empty() {
<<<<<<< HEAD
        eprintln!("usage: pulsefind FILE.cdl... [--top SUBCKT] [--config rules.cfg] --clock CK [--clock WCK] [--jsonl] [--data-depth N (0 = pulses from clock nets only)]");
=======
        eprintln!("usage: pulsefind FILE.cdl... [--top SUBCKT] [--config rules.cfg] --clock CK [--clock WCK] [--jsonl]");
>>>>>>> 0cf8e9436bda15ac3fdead5883ad638cb85fd18b
        std::process::exit(2);
    }
    let texts: Vec<String> = files.iter().map(|f| std::fs::read_to_string(f).expect("read")).collect();
    let flat = cdl::load(&texts, top.as_deref(), &cfg).unwrap_or_else(|e| panic!("{e}"));
    let ckt = Circuit::build(flat, &cfg);
<<<<<<< HEAD
    let out = run(&ckt, &clocks, opt).unwrap_or_else(|e| panic!("{e}"));
=======
    let out = run(&ckt, &clocks, Options::default()).unwrap_or_else(|e| panic!("{e}"));
>>>>>>> 0cf8e9436bda15ac3fdead5883ad638cb85fd18b
    if jsonl {
        print!("{}", render_jsonl(&ckt, &out));
    } else {
        print!("{}", render_text(&ckt, &out));
    }
}

fn kind_str(k: Kind) -> &'static str {
    match k {
        Kind::PulseGen => "pulse_generator",
        Kind::RedundantNoPulse => "redundant_reconvergence",
        Kind::BinateLogic => "binate_reconvergence",
        Kind::AsymmetricDelay => "asymmetric_delay",
        Kind::Oscillator => "oscillator",
        Kind::OneShot => "one_shot",
        Kind::OddLoopStable => "odd_loop_unclassified",
    }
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

fn render_text(ckt: &Circuit, o: &Output) -> String {
    use std::fmt::Write;
    let nm = |n: u32| ckt.flat.name(n).to_string();
    let mut s = String::new();
    let _ = writeln!(s, "clock roots:");
    for r in &o.report.roots {
        let d = o.derived.iter().find(|d| &d.name == r);
        match d {
            None => {
                let _ = writeln!(s, "  {r}");
            }
            Some(d) => {
                let f = &o.findings[d.finding];
                let _ = write!(s, "  {r}: {} at net {} [{}]", kind_str(f.kind), nm(f.net), f.confidence);
                if let Some(st) = f.stem {
<<<<<<< HEAD
                    if f.from_clock {
                        let _ = write!(s, " from {} (stem {}, stage {})", f.root, nm(st), f.stem_stage);
                    } else {
                        let _ = write!(s, " from data net {}", nm(st));
                    }
=======
                    let _ = write!(s, " from {} (stem {}, stage {})", f.root, nm(st), f.stem_stage);
>>>>>>> 0cf8e9436bda15ac3fdead5883ad638cb85fd18b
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
    }
    let others: Vec<_> = o.findings.iter().enumerate().filter(|(i, _)| !o.derived.iter().any(|d| d.finding == *i)).collect();
    if !others.is_empty() {
        let _ = writeln!(s, "other findings (not used as clock roots):");
        for (_, f) in others {
            let _ = writeln!(s, "  {} at net {} [{}] {}{}", kind_str(f.kind), nm(f.net), f.confidence, f.detail, f.condition.as_ref().map(|c| format!(", only when {c}")).unwrap_or_default());
        }
    }
    s
}

fn render_jsonl(ckt: &Circuit, o: &Output) -> String {
    use std::fmt::Write;
    let nm = |n: u32| esc(ckt.flat.name(n));
    let list = |v: &mut dyn Iterator<Item = String>| format!("[{}]", v.collect::<Vec<_>>().join(","));
    let mut s = String::new();
    for r in &o.report.roots {
        match o.derived.iter().find(|d| &d.name == r) {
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
<<<<<<< HEAD
                    "{{\"type\":\"root\",\"name\":{},\"kind\":\"{}\",\"net\":{},\"from_clock\":{},\"source\":{},\"stem\":{},\"stem_stage\":{},\"confidence\":\"{}\",\"condition\":{},\"detail\":{},\"pulses\":{pulses}}}",
                    esc(r),
                    kind_str(f.kind),
                    nm(f.net),
                    f.from_clock,
=======
                    "{{\"type\":\"root\",\"name\":{},\"kind\":\"{}\",\"net\":{},\"source\":{},\"stem\":{},\"stem_stage\":{},\"confidence\":\"{}\",\"condition\":{},\"pulses\":{pulses}}}",
                    esc(r),
                    kind_str(f.kind),
                    nm(f.net),
>>>>>>> 0cf8e9436bda15ac3fdead5883ad638cb85fd18b
                    esc(&f.root),
                    f.stem.map(nm).unwrap_or_else(|| "null".into()),
                    if f.stem_stage == u32::MAX { "null".to_string() } else { f.stem_stage.to_string() },
                    f.confidence,
                    f.condition.as_deref().map(esc).unwrap_or_else(|| "null".into()),
<<<<<<< HEAD
                    esc(&f.detail),
=======
>>>>>>> 0cf8e9436bda15ac3fdead5883ad638cb85fd18b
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
            "{{\"type\":\"latch\",\"id\":{},\"class\":\"{}\",\"root\":{},\"transparent_when\":{},\"transparent_during_pulse\":{},\"ctrl\":{ctrl},\"input\":{},\"input_is_clock\":{},\"storage\":{}}}",
            l.id,
            l.class,
            esc(&l.root),
            l.transparent_when.map(|t| (t as u8).to_string()).unwrap_or_else(|| "null".into()),
            during_pulse(o, &l.root, l.transparent_when).map(|d| d.to_string()).unwrap_or_else(|| "null".into()),
            list(&mut l.data.iter().map(|&n| nm(n))),
            l.data_is_clock,
            list(&mut l.storage.iter().map(|&n| nm(n))),
        );
    }
    for (i, f) in o.findings.iter().enumerate() {
        if o.derived.iter().any(|d| d.finding == i) {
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
