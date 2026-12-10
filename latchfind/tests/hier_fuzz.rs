//! Random hierarchies (`benches/gen_hier_fuzz.py`, shrunk with a delta
//! debugger) on which `--hier` and the flat run reported different latches.
//! Each case: the storage nets of the latches both report must be the same
//! (flat `opaque_ccc` candidates aside: a wide flat CCC that `--hier` splits at
//! cell ports). Some report no latch in either run now: a loop that only one
//! clock root drives with one `src` is a pass stage in both. `benches/hier_fuzz.py` runs the same check on 900 generated
//! hierarchies in CI.
use latchfind::{analysis::analyze, cache::CccCache, cdl, circuit::Circuit, cone::ConeState, config::Config, hier::Hier, latches};
use std::collections::BTreeSet;

fn list(line: &str, key: &str) -> Vec<String> {
    let k = format!("\"{key}\":[");
    let Some(i) = line.find(&k) else { return vec![] };
    let rest = &line[i + k.len()..];
    let body = &rest[..rest.find(']').unwrap()];
    body.split(',').filter(|s| !s.is_empty()).map(|s| s.trim_matches('"').to_string()).collect()
}

/// Storage nets of the latch lines (`skip_opaque`: without `opaque_ccc` ones).
fn storage(jsonl: &str, skip_opaque: bool) -> BTreeSet<String> {
    jsonl
        .lines()
        .filter(|l| !(skip_opaque && list(l, "review").iter().any(|r| r == "opaque_ccc")))
        .flat_map(|l| list(l, "storage"))
        .collect()
}

fn check(case: &str) -> Result<(), String> {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/netlists/hier_fuzz/");
    let texts = vec![
        std::fs::read_to_string(format!("{dir}leaf.cdl")).unwrap(),
        std::fs::read_to_string(format!("{dir}{case}.cdl")).unwrap(),
    ];
    let cfg = Config::parse("supply = V.*\nnmos = nch.*\npmos = pch.*\n").unwrap();
    let clocks = vec!["CK".to_string(), "WCK".to_string()];
    let lib = cdl::parse_all(&texts, &cfg).unwrap();
    let ckt = Circuit::build(lib.flatten(Some("TOP"), &cfg).unwrap(), &cfg);
    let rep = analyze(&ckt, &clocks).unwrap();
    let recs = latches::latches(&ckt, &rep, false);
    let flat = storage(&latches::to_jsonl(&ckt, &rep, &recs), true);
    let flat_all = storage(&latches::to_jsonl(&ckt, &rep, &recs), false);
    let mut cache = CccCache::default();
    let h = Hier::run(&lib, Some("TOP"), &cfg, &clocks, &mut cache, &mut ConeState::default(), false, false).unwrap();
    let mut buf = vec![];
    h.write_latches(&mut buf).unwrap();
    let hier = storage(&String::from_utf8(buf).unwrap(), false);
    let missed: Vec<&String> = flat.difference(&hier).collect();
    let extra: Vec<&String> = hier.difference(&flat_all).collect();
    if missed.is_empty() && extra.is_empty() {
        Ok(())
    } else {
        Err(format!("{case}: missed by --hier {missed:?}, only in --hier {extra:?}"))
    }
}

#[test]
fn hier_matches_flat_on_shrunk_random_hierarchies() {
    let mut bad = vec![];
    for case in [
        "f_s10_4", "f_s12_4", "f_s23_3", "f_s24_4", "f_s37_4", "f_s3_4", "f_s40_3", "f_s43_3", "f_u23_3", "f_u31_3",
        "f_u38_4", "f_u40_3", "f_u42_3", "f_v3_4", "f_v48_4", "f_v4_3", "f_w4_4", "f_y4_4", "f_z4_4",
        "f_t265_3", "f_t78_3", "f_t273_3", "f_t274_3", "f_r85_3", "f_c203_5", "f_i115_5",
    ] {
        if let Err(e) = check(case) {
            bad.push(e);
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}
