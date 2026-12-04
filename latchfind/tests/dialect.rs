//! CDL dialect: the same circuit written with different CDL syntax must give
//! the same latch list (flat and `--hier`), and what the reader does not use
//! must be warned. Files: tests/netlists/dialect/.
use latchfind::{analysis::analyze, cache::CccCache, cdl, circuit::Circuit, cone::ConeState, config::Config, hier::Hier, latches};

/// The test netlists name their MOS models `nch*` / `pch*`: P / N comes only
/// from these model rules (sizes are never used).
#[allow(dead_code)]
fn models_parse(extra: &str) -> Result<Config, String> {
    Config::parse(&format!("nmos = nch.*\npmos = pch.*\n{extra}"))
}


fn dir() -> String {
    concat!(env!("CARGO_MANIFEST_DIR"), "/tests/netlists/dialect/").to_string()
}

/// (flat latch lines, --hier latch lines, netlist warnings), `$` dropped from
/// names so that `ck$b` compares with `ckb`.
fn run(file: &str) -> (Vec<String>, Vec<String>, String) {
    let (texts, mut warn) = cdl::read_netlists(&[format!("{}{file}", dir())]).unwrap();
    let cfg = models_parse("open_10t = .*\n").unwrap();
    let lib = cdl::parse_all(&texts, &cfg).unwrap();
    warn.extend(lib.warnings.iter().cloned());
    let clocks = vec!["CK".to_string()];
    let ckt = Circuit::build(lib.flatten(Some("TOP"), &cfg).unwrap(), &cfg);
    let rep = analyze(&ckt, &clocks).unwrap();
    let recs = latches::latches(&ckt, &rep, false);
    let norm = |s: &str| {
        let mut v: Vec<String> = s.lines().map(|l| l.replace('$', "")).collect();
        v.sort();
        v
    };
    let flat = norm(&latches::to_jsonl(&ckt, &rep, &recs));
    let (mut cache, mut cone) = (CccCache::default(), ConeState::default());
    let h = Hier::run(&lib, Some("TOP"), &cfg, &clocks, &mut cache, &mut cone, false, false).unwrap();
    let mut buf = vec![];
    h.write_latches(&mut buf).unwrap();
    (flat, norm(&String::from_utf8(buf).unwrap()), warn.join("\n"))
}

#[test]
fn same_circuit_in_other_syntax() {
    let crlf = std::fs::read(format!("{}crlf.cdl", dir())).unwrap();
    assert!(crlf.starts_with("\u{feff}".as_bytes()) && crlf.windows(2).any(|w| w == b"\r\n"), "crlf.cdl lost its CRLF / BOM");
    let (base, base_h, w) = run("base.cdl");
    assert_eq!(base.len(), 3, "{base:#?}");
    assert_eq!(base, base_h);
    assert!(w.is_empty(), "{w}");
    let mut bad = vec![];
    for (file, warn) in [
        ("comments.cdl", vec![]),
        ("names.cdl", vec!["using INV (same name in another case)"]),
        ("params.cdl", vec![]),
        ("pins.cdl", vec![]),
        ("crlf.cdl", vec![]),
        ("ground.cdl", vec![]),
        ("open_res.cdl", vec!["elements of 10T or more decided by rules: 8 open (open_10t)"]),
        ("ignored.cdl", vec!["element lines not read (no MOS/R/C/X): D 1", "L 1", "Q 1", "directives not read: .connect 1"]),
    ] {
        let (f, h, w) = run(file);
        if f != base || h != base {
            bad.push(format!("{file}:\n  flat {f:#?}\n  hier {h:#?}"));
        }
        for k in &warn {
            if !w.contains(k) {
                bad.push(format!("{file}: missing warning {k:?} in:\n{w}"));
            }
        }
        if warn.is_empty() && !w.is_empty() {
            bad.push(format!("{file}: unexpected warnings:\n{w}"));
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// A non-supply `.GLOBAL` clock used two levels down without ports: `--hier`
/// found nothing before (the net was local to each cell).
#[test]
fn global_clock_inside_cells() {
    let (f, h, w) = run("global.cdl");
    assert_eq!(f.len(), 2, "{f:#?}");
    assert_eq!(f, h);
    assert!(w.contains("2 non-supply .GLOBAL net(s) (GCK, GCKB)"), "{w}");
}
