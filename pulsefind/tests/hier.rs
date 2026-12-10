//! `--hier` finds the same latches, controlled by the same kind of root, as the
//! flat run on every test netlist with latches.

use latchfind::{cdl, circuit::Circuit, config::Config};
use pulsefind::pulse::Options;
use std::collections::BTreeSet;

/// The test netlists name their MOS models `nch` / `pch`: P / N comes only
/// from these model rules (sizes are never used).
fn models() -> Config {
    Config::parse("nmos = nch.*\npmos = pch.*\n").unwrap()
}

const CELLS: &str = include_str!("netlists/cells.cdl");

/// (storage, input, ctrl nets, a ctrl net belongs to a derived root)
type Key = (Vec<String>, Vec<String>, Vec<String>, bool);

fn flat(extra: &str, top: &str, clocks: &[String]) -> BTreeSet<Key> {
    let texts = vec![CELLS.to_string(), extra.to_string()];
    let cfg = models();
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
    let lib = cdl::parse_all(&texts, &models()).unwrap();
    let mut out = vec![];
    pulsefind::hier::run(&lib, Some(top), &models(), clocks, Options::default(), open_all, false, &mut out).unwrap();
    let text = String::from_utf8(out).unwrap();
    text.lines()
        .filter(|l| l.contains("\"type\":\"latch\""))
        .map(|l| {
            let ctrl: Vec<String> = {
                let mut v: Vec<String> = l.split("{\"net\":\"").skip(1).map(|s| s[..s.find('"').unwrap()].to_string()).collect();
                v.sort();
                v
            };
            // a ctrl driven by a root other than a TOP clock (several roots: null)
            let derived = l.split("\"root\":\"").skip(2).any(|r| !clocks.iter().any(|c| r.starts_with(&format!("{c}\""))))
                || l.split("\"ctrl\":").nth(1).is_some_and(|c| c.contains("\"root\":null"));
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
        (include_str!("netlists/latches.cdl"), "L_SCANMUX", &["CK"]),
        (include_str!("netlists/latches.cdl"), "L_GATEDSR", &["CK"]),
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
        // a pulse made from data (ATD, the HAZARD enable) needs its gate cells
        // expanded, which only --hier-open-all does when no clock reaches them
        for open_all in [false, true] {
            if (*top == "ATD" || *top == "HAZARD") && !open_all {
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
    let cfg = models();
    let ckt = Circuit::build(cdl::load(&texts, Some("TOP"), &cfg).unwrap(), &cfg);
    let o = pulsefind::run(&ckt, &clocks, Options::default()).unwrap();
    assert_eq!(o.latches.len(), 1);
    assert_eq!(o.latches[0].class, "ClockedOther");
    let lib = cdl::parse_all(&texts, &models()).unwrap();
    let mut out = vec![];
    pulsefind::hier::run(&lib, Some("TOP"), &cfg, &clocks, Options::default(), false, false, &mut out).unwrap();
    let text = String::from_utf8(out).unwrap();
    let latches: Vec<&str> = text.lines().filter(|l| l.contains("\"type\":\"latch\"")).collect();
    assert_eq!(latches.len(), 1, "{text}");
    assert!(latches[0].contains("\"class\":\"ClockedOther\",\"root\":null"), "{}", latches[0]);
}

/// Random 4-deep hierarchy (reduced): a level stops on a round cycle at a
/// round where a closed child derived its own pulse root, whose index is past
/// the level analysis' roots. Regression: naming that root indexed the
/// analysis' roots unchecked and panicked in `Hier::finish`. The run ends,
/// every root has a name, and no latch of the flat run is missing except one
/// whose pulse comes from a data net (`from_data_net`): `--hier` searches
/// data-net pulses only in cells a clock reaches, and here the stem is an
/// undriven net in such a cell. (The round cycle came from a TG to a dangling
/// net that made its port look driven by the TG's gate; since the CCC build
/// no longer does that, the level settles.)
#[test]
fn child_root_past_level_roots() {
    let texts = vec![
        CELLS.to_string(),
        include_str!("netlists/pulses.cdl").to_string(),
        include_str!("netlists/latches.cdl").to_string(),
        include_str!("netlists/hier_rootref.cdl").to_string(),
    ];
    let clocks = vec!["CK".to_string(), "WCK".to_string()];
    let cfg = models();
    let ckt = Circuit::build(cdl::load(&texts, Some("TOP"), &cfg).unwrap(), &cfg);
    let o = pulsefind::run(&ckt, &clocks, Options::default()).unwrap();
    let flat_nets: BTreeSet<String> = o.latches.iter().flat_map(|l| l.storage.iter().map(|&n| ckt.flat.name(n).to_string())).collect();
    let data_nets: BTreeSet<String> = o
        .latches
        .iter()
        .filter(|l| l.review.iter().any(|r| r.starts_with("from_data_net")))
        .flat_map(|l| l.storage.iter().map(|&n| ckt.flat.name(n).to_string()))
        .collect();
    assert!(!flat_nets.is_empty());
    let lib = cdl::parse_all(&texts, &cfg).unwrap();
    let mut out = vec![];
    pulsefind::hier::run(&lib, Some("TOP"), &cfg, &clocks, Options::default(), false, false, &mut out).unwrap();
    let text = String::from_utf8(out).unwrap();
    assert!(!text.contains("\"?"), "a root without a name:\n{text}");
    let hier_nets: BTreeSet<String> =
        text.lines().filter(|l| l.contains("\"type\":\"latch\"")).flat_map(|l| list(l, "storage")).collect();
    let missed: Vec<&String> = flat_nets.difference(&hier_nets).filter(|n| !data_nets.contains(*n)).collect();
    assert!(missed.is_empty(), "missed by --hier: {missed:?}\n{text}");
    assert_eq!(latchfind::hier::BAD_ROOT_REFS.load(std::sync::atomic::Ordering::Relaxed), 0);
}

/// Clock chain of 100 stages alternating a closed buffer cell and an inline
/// inverter, with a chop pulse generator + pulsed latch every 25 stages
/// (`benches/gen_chain.py 100 25`). `--hier` settles the level without running
/// out of rounds and finds the same latches and pulse roots as the flat run,
/// the one after the last stage included.
#[test]
fn long_cell_chain() {
    let mut t = String::from(".SUBCKT BUF A Y VDD VSS\nXA A m VDD VSS INV\nXB m Y VDD VSS INV\n.ENDS\n.SUBCKT TOP CK D VDD VSS\n");
    let chop = |t: &mut String, tag: &str, ck: &str| {
        t.push_str(&format!("XD{tag}0 {ck} {tag}d0 VDD VSS DINV\nXD{tag}1 {tag}d0 {tag}d1 VDD VSS DINV\nXD{tag}2 {tag}d1 {tag}d2 VDD VSS DINV\n"));
        t.push_str(&format!("XN{tag} {ck} {tag}d2 {tag}pb VDD VSS NAND2\nXO{tag} {tag}pb {tag}p VDD VSS INV\n"));
        t.push_str(&format!("XL{tag} D {tag}q {tag}p {tag}pb VDD VSS TGLAT\n"));
    };
    let mut prev = "CK".to_string();
    for i in 0..100 {
        t.push_str(&format!("XB{i} {prev} c{i}a VDD VSS BUF\n"));
        t.push_str(&format!("MP{i} c{i} c{i}a VDD VDD pch W=1u L=0.1u\nMN{i} c{i} c{i}a VSS VSS nch W=0.5u L=0.1u\n"));
        prev = format!("c{i}");
        if (i + 1) % 25 == 0 && i < 99 {
            chop(&mut t, &format!("s{i}"), &prev);
        }
    }
    chop(&mut t, "end", &prev);
    t.push_str(".ENDS\n");
    let clocks = vec!["CK".to_string()];
    let f = flat(&t, "TOP", &clocks);
    assert_eq!(f.len(), 4, "{f:?}");
    assert!(f.iter().all(|k| k.3), "{f:?}");
    let texts = vec![CELLS.to_string(), t.clone()];
    let lib = cdl::parse_all(&texts, &models()).unwrap();
    let mut out = vec![];
    let st = pulsefind::hier::run(&lib, Some("TOP"), &models(), &clocks, Options::default(), false, false, &mut out).unwrap();
    assert_eq!(st.hier.unconverged, 0);
    assert_eq!(hier(&t, "TOP", &clocks, false), f);
}

/// A flop pipeline at one level, with a chop made of gate cells on every flop
/// output: a flop's output is a clock (it toggles with CK) only once the flop
/// cell before it is known to pass it on, so opening the cells on reconvergent
/// clock paths one wave at a time would re-flatten the level once per stage.
/// The level is opened in a few passes and finds what the flat run finds.
#[test]
fn flop_pipeline_opens_in_few_passes() {
    let mut t = String::from(".SUBCKT TOP CK D VDD VSS\nXF0 D q0 CK VDD VSS DFF\n");
    for k in 0..12 {
        t.push_str(&format!("XF{} q{k} q{} CK VDD VSS DFF\n", k + 1, k + 1));
        t.push_str(&format!("XD{k}a q{k} d{k}a VDD VSS DINV\nXD{k}b d{k}a d{k}b VDD VSS DINV\nXD{k}c d{k}b d{k}c VDD VSS DINV\n"));
        t.push_str(&format!("XN{k} q{k} d{k}c pb{k} VDD VSS NAND2\nXO{k} pb{k} p{k} VDD VSS INV\nXL{k} D l{k} p{k} pb{k} VDD VSS TGLAT\n"));
    }
    t.push_str(".ENDS\n");
    let clocks = vec!["CK".to_string()];
    let f = flat(&t, "TOP", &clocks);
    assert_eq!(f.iter().filter(|k| k.3).count(), 12, "{f:?}");
    let texts = vec![CELLS.to_string(), t.clone()];
    let lib = cdl::parse_all(&texts, &models()).unwrap();
    let mut out = vec![];
    let st = pulsefind::hier::run(&lib, Some("TOP"), &models(), &clocks, Options::default(), false, false, &mut out).unwrap();
    let top = st.hier.slowest.iter().find(|s| s.1 == "TOP" || s.1 == "(top)").unwrap_or_else(|| panic!("{:?}", st.hier.slowest));
    assert!(top.5 <= latchfind::hier::HOOK_WAVES + 3, "top level flattened {} times", top.5);
    assert_eq!(hier(&t, "TOP", &clocks, false), f);
}

/// `--hier` keeps where a given clock stops (`[clock-end]`, as latchfind):
/// here a differential buffer whose reference is an unknown supply.
#[test]
fn clock_end_is_kept() {
    let t = "\
.SUBCKT DBUF in vref vb out VDD VSS
MN1 x in t VSS nch W=2u L=0.1u
MN2 y vref t VSS nch W=2u L=0.1u
MN3 t vb VSS VSS nch W=4u L=0.5u
MP1 x x VDD VDD pch W=2u L=0.1u
MP2 y x VDD VDD pch W=2u L=0.1u
XI y out VDD VSS INV
.ENDS
.SUBCKT TOP CK VREF VB DIN Q VDD VSS
XB1 CK VREF VB ckr VDD VSS DBUF
XB2 ckr ckb VDD VSS INV
XB3 ckb ckbuf VDD VSS INV
XL DIN Q ckbuf ckb VDD VSS TGLAT
.ENDS
";
    let cfg = Config::parse("supply = V.*\nnmos = nch.*\npmos = pch.*\n").unwrap();
    let texts = vec![CELLS.to_string(), t.to_string()];
    let lib = cdl::parse_all(&texts, &cfg).unwrap();
    let mut out = vec![];
    let st = pulsefind::hier::run(&lib, Some("TOP"), &cfg, &["CK".to_string()], Options::default(), false, false, &mut out).unwrap();
    assert!(st.ends.iter().any(|(r, l, _)| r == "CK" && l.contains("XB1")), "{:?}", st.ends);
}
