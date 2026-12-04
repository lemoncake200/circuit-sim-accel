//! `--cone` (clock-cone flattening) must give the same latch list as a full
//! flatten wherever the clock reaches the latches by propagation.
use latchfind::{analysis::analyze, cache::CccCache, cdl, circuit::Circuit, cone, config::Config, latches};

/// The test netlists name their MOS models `nch*` / `pch*`: P / N comes only
/// from these model rules (sizes are never used).
#[allow(dead_code)]
fn models_parse(extra: &str) -> Result<Config, String> {
    Config::parse(&format!("nmos = nch.*\npmos = pch.*\n{extra}"))
}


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
    let lib = cdl::parse_all(&texts, cfg).unwrap();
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
        "t_diffrx", "t_wide", "t_cone_loops", "t_cone_osc", "t_xorsrc", "t_xor9",
    ] {
        let (full, cone, _) = both(case, &models_parse("").unwrap());
        assert_eq!(full, cone, "{case}");
        // t_xorsrc / t_xor9: the latch is clocked by a one-shot (a pulse,
        // pulsefind's R7), not by a clock latchfind finds
        assert!(!full.is_empty() || ["t_diffrx", "t_xorsrc", "t_xor9"].contains(&case), "{case}: no latches");
    }
}

#[test]
fn cone_reaches_pll_clock_with_open_rule() {
    let cfg = models_parse("open = PLL\n").unwrap();
    let (full, cone, st) = both("t_pll_sub", &cfg);
    assert_eq!(full, cone);
    // R4: the VCO is an oscillator, never a root: the latch it clocks is not
    // listed (it is when a VCO net is given as --clock)
    assert!(!cone.iter().any(|l| l.contains("\"storage\":[\"XL/n1\",\"XL/n2\"]")), "{cone:?}");
    assert!(st.closed > 0, "unrelated logic stays closed");
}

#[test]
fn cone_opens_free_ring_but_not_sr_latches() {
    let (full, cone, st) = both("t_cone_osc", &models_parse("").unwrap());
    assert_eq!(full, cone);
    assert!(!cone.iter().any(|l| l.contains("\"storage\":[\"XL/n1\",\"XL/n2\"]")), "{cone:?}");
    // the 4 SR latches, the free timer, the inverter behind it and (no
    // oscillator root, R4) what the ring would clock stay closed
    assert_eq!(st.closed, 8, "{st:?}");
}

/// The `.cone` state keeps cell summaries by subtree hash: a second run rebuilds
/// none, and editing one cell rebuilds only it and its ancestors.
#[test]
fn cone_state_reuses_cell_summaries() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/netlists/");
    let cells = std::fs::read_to_string(format!("{dir}cells.cdl")).unwrap();
    let net = std::fs::read_to_string(format!("{dir}t_cone_osc.cdl")).unwrap();
    let cfg = models_parse("").unwrap();
    let clocks = vec!["CK".to_string()];
    let path = std::env::temp_dir().join(format!("latchfind_cone_state_{}.bin", std::process::id()));
    let path = path.to_str().unwrap();
    let run = |net: &str, st: &mut cone::ConeState| {
        let lib = cdl::parse_all(&[cells.clone(), net.to_string()], &cfg).unwrap();
        let (c, r, s) = cone::run_with(&lib, Some("TOP"), &cfg, &clocks, &mut CccCache::default(), st).unwrap();
        (latch_lines(&c, &r), s)
    };
    let mut st = cone::ConeState::default();
    let (l1, s1) = run(&net, &mut st);
    assert!(s1.summaries_built > 5);
    st.save(path).unwrap();
    let mut st = cone::ConeState::load(path).unwrap();
    let (l2, s2) = run(&net, &mut st);
    assert_eq!((l1.clone(), s2.summaries_built), (l2, 0));
    // edit RING3 (one more inverter pair): RING3, TIMER and TOP are rebuilt
    let edited = net.replace("XC y2 Y VDD VSS INV", "XC y2 z VDD VSS INV\nXD z w VDD VSS INV\nXE w Y VDD VSS INV");
    let (l3, s3) = run(&edited, &mut st);
    assert_eq!(s3.summaries_built, 3, "{s3:?}");
    assert_eq!(l3.len(), l1.len());
    let _ = std::fs::remove_file(path);
}
