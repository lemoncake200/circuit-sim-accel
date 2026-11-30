//! `--cone` (clock-cone flattening) must give the same latch list as a full
//! flatten wherever the clock reaches the latches by propagation.
use latchfind::{analysis::analyze, cache::CccCache, cdl, circuit::Circuit, cone, config::Config, latches};

fn latch_lines(ckt: &Circuit, rep: &latchfind::analysis::Report) -> Vec<String> {
    let recs = latches::latches(ckt, rep, false);
    let mut v: Vec<String> = latches::to_jsonl(ckt, rep, &recs).lines().map(String::from).collect();
    v.sort();
    v
}

fn both(case: &str, cfg: &Config) -> (Vec<String>, Vec<String>, cone::ConeStats) {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/netlists/");
    let texts = vec![
        std::fs::read_to_string(format!("{dir}cells.cdl")).unwrap(),
        std::fs::read_to_string(format!("{dir}{case}.cdl")).unwrap(),
    ];
    let clocks = vec!["CK".to_string()];
    let lib = cdl::parse_all(&texts).unwrap();
    let flat = lib.flatten(Some("TOP"), cfg).unwrap();
    let ckt = Circuit::build(flat, cfg);
    let rep = analyze(&ckt, &clocks).unwrap();
    let full = latch_lines(&ckt, &rep);
    let (c2, r2, st) = cone::run(&lib, Some("TOP"), cfg, &clocks, &mut CccCache::default()).unwrap();
    (full, latch_lines(&c2, &r2), st)
}

#[test]
fn cone_matches_full_flatten() {
    for case in [
        "t_tglat", "t_c2lat", "t_divider", "t_domino", "t_sa", "t_ls", "t_broadcast", "t_dialect", "t_gated",
        "t_diffrx", "t_wide", "t_cone_loops",
    ] {
        let (full, cone, _) = both(case, &Config::default());
        assert_eq!(full, cone, "{case}");
        assert!(!full.is_empty() || ["t_domino", "t_diffrx"].contains(&case), "{case}: no latches");
    }
}

#[test]
fn cone_reaches_pll_clock_with_open_rule() {
    let cfg = Config::parse("open = PLL\n").unwrap();
    let (full, cone, st) = both("t_pll_sub", &cfg);
    assert_eq!(full, cone);
    assert!(cone.iter().any(|l| l.contains("\"storage\":[\"XL/n1\",\"XL/n2\"]") && l.contains("OSC")), "{cone:?}");
    assert!(st.closed > 0, "unrelated logic stays closed");
}
