//! The reconvergence region memo (`pulse::ReconvMemo`) answers a region by its
//! shape. Every answer it gives must equal a fresh simulation of that region:
//! `Detector::with_memo_check` simulates again on every memo answer and panics
//! on a difference. One memo is shared over all circuits here, as `--hier`
//! shares it over levels and contexts.

use latchfind::analysis::analyze;
use latchfind::{cdl, circuit::Circuit, config::Config};
use pulsefind::pulse::{Detector, Options, ReconvMemo};
use pulsefind::sim::Graph;
use std::cell::RefCell;

const CELLS: &str = include_str!("netlists/cells.cdl");

fn cfg() -> Config {
    Config::parse("nmos = nch.*\npmos = pch.*\n").unwrap()
}

/// Run the detector on `top` with the shared memo (checked); returns the
/// number of findings.
fn search(text: &str, top: &str, clocks: &[&str], memo: &RefCell<ReconvMemo>) -> usize {
    let texts = vec![CELLS.to_string(), text.to_string()];
    let cfg = cfg();
    let flat = cdl::load(&texts, Some(top), &cfg).expect("load");
    let ckt = Circuit::build(flat, &cfg);
    let clocks: Vec<String> = clocks.iter().map(|s| s.to_string()).collect();
    let rep = analyze(&ckt, &clocks).expect("analyze");
    let g = Graph::new(&ckt);
    let opt = Options { latch_only: false, ..Options::default() };
    let det = Detector::new(&ckt, &g, &rep, &clocks, opt).with_reconv_memo(memo).with_memo_check();
    det.run().len()
}

/// Clock spine of buffer cells with a chop (odd delay chain + NAND) on every
/// branch: the same region shape many times, and from many stems (each spine
/// net above a branch is a stem of it too).
fn spine(n: usize) -> String {
    let mut s = String::from(".SUBCKT SPINE CK EN VDD VSS\n");
    let mut prev = "CK".to_string();
    for p in 0..n {
        s += &format!("XS{p}a {prev} s{p}m VDD VSS INV\nXS{p}b s{p}m s{p} VDD VSS INV\n");
        prev = format!("s{p}");
        let nd = 3 + 2 * (p % 3);
        let mut d = prev.clone();
        for k in 0..nd {
            s += &format!("XD{p}_{k} {d} d{p}_{k} VDD VSS DINV\n");
            d = format!("d{p}_{k}");
        }
        if p % 2 == 0 {
            s += &format!("XN{p} {prev} {d} pb{p} VDD VSS NAND2\n");
        } else {
            // a side input: the pulse only when EN = 1
            s += &format!("XN{p} {prev} {d} EN pb{p} VDD VSS NAND3\n");
        }
        s += &format!("XP{p} pb{p} pp{p} VDD VSS INV\nXL{p} s{p} q{p} pp{p} pb{p} VDD VSS TGLAT\n");
    }
    s + ".ENDS\n"
}

#[test]
fn memo_answers_equal_fresh_simulations() {
    let memo = RefCell::new(ReconvMemo::default());
    let pulses = include_str!("netlists/pulses.cdl");
    let latches = include_str!("netlists/latches.cdl");
    let sp = spine(24);
    // twice: the second pass is answered by the memo (and checked) throughout
    for _ in 0..2 {
        let mut found = 0;
        for top in ["CHOP_RISE", "CHOP_FALL", "EDGE_BOTH", "WINDOW", "CHOP_EN", "STRETCH", "GATE", "HAZARD", "TGCHOP"] {
            found += search(pulses, top, &["CK"], &memo);
        }
        for top in ["L_PULSED", "L_WINDOW_C2", "L_SCANMUX", "L_GATEDSR"] {
            found += search(latches, top, &["CK"], &memo);
        }
        found += search(&sp, "SPINE", &["CK"], &memo);
        assert!(found > 30, "{found} findings");
    }
    let m = memo.borrow();
    assert!(m.hits > m.misses, "memo hits {} misses {}", m.hits, m.misses);
}
