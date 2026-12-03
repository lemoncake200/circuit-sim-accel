//! `--hier` finds the same latches, controlled by the same kind of root, as the
//! flat run on every test netlist with latches.

use latchfind::{cdl, circuit::Circuit, config::Config};
use pulsefind::pulse::Options;
use std::collections::BTreeSet;

const CELLS: &str = include_str!("netlists/cells.cdl");

/// (storage, input, ctrl nets, a ctrl net belongs to a derived root)
type Key = (Vec<String>, Vec<String>, Vec<String>, bool);

fn flat(extra: &str, top: &str, clocks: &[String]) -> BTreeSet<Key> {
    let texts = vec![CELLS.to_string(), extra.to_string()];
    let cfg = Config::default();
    let ckt = Circuit::build(cdl::load(&texts, Some(top), &cfg).unwrap(), &cfg);
    let o = pulsefind::run(&ckt, clocks, Options::default()).unwrap();
    let nm = |v: &[u32]| {
        let mut v: Vec<String> = v.iter().map(|&n| ckt.flat.name(n).to_string()).collect();
        v.sort();
        v
    };
    o.latches
        .iter()
        .map(|l| {
            let ctrl: Vec<u32> = l.ctrl.iter().map(|c| c.net).collect();
            (nm(&l.storage), nm(&l.data), nm(&ctrl), l.ctrl.iter().any(|c| !clocks.contains(&c.root)))
        })
        .collect()
}

/// Values of `"key":[...]` (a list of strings) in a JSON line.
fn list(line: &str, key: &str) -> Vec<String> {
    let k = format!("\"{key}\":[");
    let Some(i) = line.find(&k) else { return vec![] };
    let rest = &line[i + k.len()..];
    let body = &rest[..rest.find(']').unwrap()];
    let mut v: Vec<String> = body.split(',').filter(|s| !s.is_empty()).map(|s| s.trim_matches('"').to_string()).collect();
    v.sort();
    v
}

fn hier(extra: &str, top: &str, clocks: &[String], open_all: bool) -> BTreeSet<Key> {
    let texts = vec![CELLS.to_string(), extra.to_string()];
    let lib = cdl::parse_all(&texts).unwrap();
    let mut out = vec![];
    pulsefind::hier::run(&lib, Some(top), &Config::default(), clocks, Options::default(), open_all, false, &mut out).unwrap();
    let text = String::from_utf8(out).unwrap();
    text.lines()
        .filter(|l| l.contains("\"type\":\"latch\""))
        .map(|l| {
            let ctrl: Vec<String> = {
                let mut v: Vec<String> = l.split("{\"net\":\"").skip(1).map(|s| s[..s.find('"').unwrap()].to_string()).collect();
                v.sort();
                v
            };
            // a ctrl driven by a root other than a TOP clock
            let derived = l.split("\"root\":\"").skip(2).any(|r| !clocks.iter().any(|c| r.starts_with(&format!("{c}\""))));
            (list(l, "storage"), list(l, "input"), ctrl, derived)
        })
        .collect()
}

#[test]
fn hier_matches_flat() {
    let cases: &[(&str, &str, &[&str])] = &[
        (include_str!("netlists/latches.cdl"), "L_LEVEL", &["CK"]),
        (include_str!("netlists/latches.cdl"), "L_PULSED", &["CK"]),
        (include_str!("netlists/latches.cdl"), "L_WINDOW_C2", &["CK"]),
        (include_str!("netlists/latches.cdl"), "L_ONESHOT", &["CK"]),
        (include_str!("netlists/latches.cdl"), "L_MIXED", &["CK", "WCK"]),
        (include_str!("netlists/paths.cdl"), "TRICLK", &["CK"]),
        (include_str!("netlists/paths.cdl"), "MUXCLK", &["CK"]),
        (include_str!("netlists/paths.cdl"), "ATD", &["CK"]),
        (include_str!("netlists/paths.cdl"), "TRILAT", &["CK"]),
        (include_str!("netlists/paths.cdl"), "HAZARD", &["CK"]),
        (include_str!("netlists/xlevel.cdl"), "XLEVEL", &["CK"]),
    ];
    let mut bad = vec![];
    for (text, top, clocks) in cases {
        let clocks: Vec<String> = clocks.iter().map(|s| s.to_string()).collect();
        let f = flat(text, top, &clocks);
        // a pulse made from data (ATD) needs its gate cells expanded, which only
        // --hier-open-all does when no clock reaches them
        for open_all in [false, true] {
            if *top == "ATD" && !open_all {
                continue;
            }
            let h = hier(text, top, &clocks, open_all);
            if f != h {
                bad.push(format!("{top} (open_all {open_all}):\n  flat {f:?}\n  hier {h:?}"));
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// A latch whose one ctrl net carries two roots (CK / WCK mux): both runs list it
/// with no root. Regression: `--hier` indexed the roots with MULTI and panicked.
#[test]
fn latch_on_multi_root_ctrl() {
    let texts = vec![
        include_str!("../../latchfind/tests/netlists/cells.cdl").to_string(),
        include_str!("../../latchfind/tests/netlists/t_multi.cdl").to_string(),
    ];
    let clocks = vec!["CK".to_string(), "WCK".to_string()];
    let cfg = Config::default();
    let ckt = Circuit::build(cdl::load(&texts, Some("TOP"), &cfg).unwrap(), &cfg);
    let o = pulsefind::run(&ckt, &clocks, Options::default()).unwrap();
    assert_eq!(o.latches.len(), 1);
    assert_eq!(o.latches[0].class, "ClockedOther");
    let lib = cdl::parse_all(&texts).unwrap();
    let mut out = vec![];
    pulsefind::hier::run(&lib, Some("TOP"), &cfg, &clocks, Options::default(), false, false, &mut out).unwrap();
    let text = String::from_utf8(out).unwrap();
    let latches: Vec<&str> = text.lines().filter(|l| l.contains("\"type\":\"latch\"")).collect();
    assert_eq!(latches.len(), 1, "{text}");
    assert!(latches[0].contains("\"class\":\"ClockedOther\",\"root\":null"), "{}", latches[0]);
}
