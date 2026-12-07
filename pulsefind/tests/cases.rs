use latchfind::{cdl, circuit::Circuit, config::Config};
use pulsefind::latches::LatchIo;
use pulsefind::pulse::{Finding, Kind, Options};
use pulsefind::{run, Output};

/// The test netlists name their MOS models `nch` / `pch`: P / N comes only
/// from these model rules (sizes are never used).
fn models() -> Config {
    Config::parse("nmos = nch.*\npmos = pch.*\n").unwrap()
}

const CELLS: &str = include_str!("netlists/cells.cdl");

fn go(extra: &str, top: &str, clocks: &[&str]) -> (Circuit, Output) {
    go_opt(extra, top, clocks, Options::default())
}

fn go_opt(extra: &str, top: &str, clocks: &[&str], opt: Options) -> (Circuit, Output) {
    let texts = vec![CELLS.to_string(), extra.to_string()];
    let cfg = models();
    let flat = cdl::load(&texts, Some(top), &cfg).expect("load");
    let ckt = Circuit::build(flat, &cfg);
    let clocks: Vec<String> = clocks.iter().map(|s| s.to_string()).collect();
    let out = run(&ckt, &clocks, opt).expect("run");
    (ckt, out)
}

// generator-only netlists (no latch): every finding, as with --all-findings
fn pulses(top: &str) -> (Circuit, Output) {
    go_opt(include_str!("netlists/pulses.cdl"), top, &["CK"], Options { latch_only: false, ..Options::default() })
}

fn latches(top: &str, clocks: &[&str]) -> (Circuit, Output) {
    go(include_str!("netlists/latches.cdl"), top, clocks)
}

fn only(o: &Output, k: Kind) -> &Finding {
    let v: Vec<&Finding> = o.findings.iter().filter(|f| f.kind == k).collect();
    assert_eq!(v.len(), 1, "expected one {k:?}: {:#?}", o.findings);
    v[0]
}

fn width(f: &Finding, rise: bool) -> Option<u32> {
    f.pulses.iter().find(|p| (p.edge == pulsefind::pulse::Edge::Rise) == rise).map(|p| p.width)
}

fn names(c: &Circuit, v: &[u32]) -> Vec<String> {
    v.iter().map(|&n| c.flat.name(n).to_string()).collect()
}

fn latch_with_input<'a>(c: &Circuit, o: &'a Output, input: &str) -> &'a LatchIo {
    o.latches.iter().find(|l| names(c, &l.data).iter().any(|n| n == input)).unwrap_or_else(|| panic!("no latch with input {input}"))
}

// ---------------- pulse generators ----------------

#[test]
fn chop_rise_and_fall() {
    let (_, o) = pulses("CHOP_RISE");
    let f = only(&o, Kind::PulseGen);
    assert_eq!((width(f, true), width(f, false)), (Some(3), None));
    let (_, o) = pulses("CHOP_FALL");
    let f = only(&o, Kind::PulseGen);
    assert_eq!((width(f, true), width(f, false)), (None, Some(3)));
}

#[test]
fn both_edges_and_window() {
    let (_, o) = pulses("EDGE_BOTH");
    let f = only(&o, Kind::PulseGen);
    assert!(width(f, true).is_some() && width(f, false).is_some());
    let (_, o) = pulses("WINDOW");
    let f = only(&o, Kind::PulseGen);
    assert_eq!(f.stem_stage, 2);
    assert_eq!(width(f, true), Some(5));
}

#[test]
fn enabled_and_bias_conditions() {
    let (_, o) = pulses("CHOP_EN");
    assert_eq!(only(&o, Kind::PulseGen).condition.as_deref(), Some("EN=1"));
    // VCP / VCN are V* (power, no exception) used only on gates: their level
    // is unknown, so the starved delay stages are never guessed on and the
    // chopper is not found (a warning lists VCP / VCN)
    let (c, o) = pulses("CSCHOP");
    assert!(o.findings.iter().all(|f| f.kind != Kind::PulseGen));
    let mut urg: Vec<&str> = c.unknown_rail_gates.iter().map(|&n| c.flat.name(n)).collect();
    urg.sort_unstable();
    assert_eq!(urg, ["VCN", "VCP"]);
}

#[test]
fn non_pulses() {
    let (_, o) = pulses("STRETCH");
    only(&o, Kind::AsymmetricDelay);
    assert!(o.findings.iter().all(|f| f.kind != Kind::PulseGen));
    let (_, o) = pulses("GATE");
    assert!(o.findings.is_empty());
    // a one-stage chop is a pulse too (R7: no width threshold)
    let (_, o) = pulses("HAZARD");
    assert_eq!(only(&o, Kind::PulseGen).confidence, "high");
}

#[test]
fn loops() {
    let (_, o) = pulses("ONESHOT");
    let f = only(&o, Kind::OneShot);
    assert_eq!(width(f, true), Some(7));
    assert!(o.findings.iter().all(|f| f.kind != Kind::Oscillator));
    let (_, o) = pulses("RINGOSC");
    assert!(only(&o, Kind::Oscillator).detail.contains("oscillates when EN=1"));
    let (_, o) = pulses("SRLATCH");
    assert!(o.findings.is_empty());
}

#[test]
fn pass_gate_chop() {
    let (_, o) = pulses("TGCHOP");
    // The width in stages depends on how latchfind partitions the pass network into
    // CCCs (and on W/L strength in the TG / pull-down fight), so only check that a
    // rising-edge pulse of intentional width is found.
    let f = only(&o, Kind::PulseGen);
    assert!(width(f, true).is_some_and(|w| w >= 3), "{f:?}");
    assert_eq!(width(f, false), None);
}

// ---------------- latch I/O ----------------

#[test]
fn level_latch_on_clock_tree() {
    let (c, o) = latches("L_LEVEL", &["CK"]);
    assert_eq!(o.latches.len(), 1);
    let l = &o.latches[0];
    assert_eq!((l.class, l.root.as_str(), l.transparent_when), ("TransparentLatch", "CK", Some(true)));
    let mut ctrl: Vec<String> = l.ctrl.iter().map(|x| c.flat.name(x.net).to_string()).collect();
    ctrl.sort();
    assert_eq!(ctrl, ["CKB", "CKBUF"]);
    assert_eq!(names(&c, &l.data), ["DIN"]);
}

#[test]
fn pulsed_latch() {
    let (c, o) = latches("L_PULSED", &["CK"]);
    assert_eq!(o.latches.len(), 1);
    let l = &o.latches[0];
    assert_eq!(l.root, "PULSE0");
    // PULSE0 is the NAND output PB (active-low pulse): transparent while PB=0
    assert_eq!(l.transparent_when, Some(false));
    let mut ctrl: Vec<String> = l.ctrl.iter().map(|x| c.flat.name(x.net).to_string()).collect();
    ctrl.sort();
    assert_eq!(ctrl, ["P", "PB"]);
    assert_eq!(names(&c, &l.data), ["DIN"]);
}

/// A mux in front of the latch: its output is the latch input, its select is not.
#[test]
fn scan_mux_before_pulsed_latch() {
    let (c, o) = latches("L_SCANMUX", &["CK"]);
    assert_eq!(o.latches.len(), 1);
    let l = &o.latches[0];
    assert_eq!(l.root, "PULSE0");
    assert_eq!(names(&c, &l.data), ["DM"]);
    let mut ctrl: Vec<String> = l.ctrl.iter().map(|x| c.flat.name(x.net).to_string()).collect();
    ctrl.sort();
    assert_eq!(ctrl, ["P", "PB"]);
}

/// Set / reset gated by a pulse: the data enters in the gating NANDs, so those
/// inputs are the latch inputs (not an empty list).
#[test]
fn pulse_gated_set_reset() {
    let (c, o) = latches("L_GATEDSR", &["CK"]);
    assert_eq!(o.latches.len(), 1);
    let l = &o.latches[0];
    assert_eq!(l.root, "PULSE0");
    let mut d = names(&c, &l.data);
    d.sort();
    assert_eq!(d, ["D", "DB"]);
}

#[test]
fn c2mos_latch_on_enabled_window_pulse() {
    let (c, o) = latches("L_WINDOW_C2", &["CK"]);
    assert_eq!(o.latches.len(), 1);
    let l = &o.latches[0];
    assert_eq!((l.class, l.root.as_str()), ("TransparentLatch", "PULSE0"));
    assert_eq!(names(&c, &l.data), ["DIN"]);
    assert_eq!(o.findings[o.derived[0].finding].condition.as_deref(), Some("EN=1"));
}

#[test]
fn latch_on_one_shot() {
    let (c, o) = latches("L_ONESHOT", &["CK"]);
    assert_eq!(o.latches.len(), 1);
    let l = &o.latches[0];
    assert_eq!((l.root.as_str(), l.transparent_when), ("ONESHOT0", Some(true)));
    assert_eq!(names(&c, &l.data), ["DIN"]);
}

#[test]
fn mixed_flip_flop_pulsed_latch_and_plain_sr() {
    let (c, o) = latches("L_MIXED", &["CK", "WCK"]);
    assert_eq!(o.latches.len(), 3, "FF master + slave + pulsed latch; SR latch excluded");
    let pl = latch_with_input(&c, &o, "QF");
    assert_eq!(pl.root, "PULSE0");
    let slave = latch_with_input(&c, &o, "XF/QM");
    assert_eq!((slave.root.as_str(), slave.transparent_when), ("CK", Some(true)));
    let master = latch_with_input(&c, &o, "DIN");
    assert_eq!((master.root.as_str(), master.transparent_when), ("CK", Some(false)));
}

// ---------------- paths through muxes and tri-states ----------------

fn paths(top: &str) -> (Circuit, Output) {
    go(include_str!("netlists/paths.cdl"), top, &["CK"])
}

// a generator with no latch on it: every finding, as with --all-findings
fn paths_all(top: &str) -> (Circuit, Output) {
    go_opt(include_str!("netlists/paths.cdl"), top, &["CK"], Options { latch_only: false, ..Options::default() })
}

#[test]
fn mux_with_clock_select_makes_a_pulse() {
    let (_, o) = paths_all("MUXCHOP");
    let f = only(&o, Kind::PulseGen);
    assert!(f.from_clock);
    assert_eq!((width(f, true), width(f, false)), (Some(3), None));
}

#[test]
fn mode_dependent_pulse() {
    // CK ? !CK_d3 : EN -> pulse when EN=0, follows the clock when EN=1
    let (_, o) = paths_all("MUXMODE");
    let f = only(&o, Kind::PulseGen);
    assert_eq!(f.condition.as_deref(), Some("EN=0"));
    assert!(f.detail.contains("mode-dependent"), "{}", f.detail);
}

#[test]
fn tri_state_in_the_delay_line() {
    let (_, o) = paths_all("TRIDELAY");
    assert_eq!(only(&o, Kind::PulseGen).condition.as_deref(), Some("EN=1"));
}

#[test]
fn clock_through_tri_state_then_pulsed_latch() {
    let (c, o) = paths("TRICLK");
    // The stem is the tri-state output, which latchfind marks as clock.
    assert!(only(&o, Kind::PulseGen).from_clock);
    assert_eq!(o.latches.len(), 1);
    let l = &o.latches[0];
    assert!(l.root.starts_with("PULSE"), "{}", l.root);
    assert_eq!(names(&c, &l.data), ["DI"]);
}

#[test]
fn latch_clocked_through_mux_select() {
    let (c, o) = paths("MUXCLK");
    assert_eq!(o.latches.len(), 1, "{:#?}", o.latches);
    assert_eq!(o.latches[0].root, "CK");
    assert_eq!(names(&c, &o.latches[0].data), ["DI"]);
}

#[test]
fn pulse_from_data_net_clocks_a_latch() {
    let (c, o) = paths("ATD");
    let f = only(&o, Kind::PulseGen);
    assert!(!f.from_clock);
    assert!(width(f, true).is_some() && width(f, false).is_some());
    assert_eq!(o.latches.len(), 1);
    assert_eq!(o.latches[0].root, "PULSE0");
    assert_eq!(names(&c, &o.latches[0].data), ["DI"]);
}

// ---------------- review tags on latches ----------------

#[test]
fn pulses_that_reach_no_latch_are_not_roots_in_use() {
    let (_, o) = paths_all("TRIDELAY");
    assert!(o.latches.is_empty());
    assert!(o.used_roots().is_empty());
}

/// A pulse that fires only under a side-input condition (gated) still controls
/// its latch: the condition stays on the pulse finding, not on the latch.
#[test]
fn mode_dependent_pulse_controls_its_latch() {
    let (_, o) = paths("TRILAT");
    assert_eq!(o.latches.len(), 1, "{:#?}", o.latches);
    let l = &o.latches[0];
    assert!(l.root.starts_with("PULSE"), "{}", l.root);
    assert!(!l.review.iter().any(|r| r.starts_with("mode_dependent")), "{:?}", l.review);
    assert!(o.findings.iter().any(|f| f.condition.as_deref() == Some("EN=1")));
}

/// A data hazard on a clock enable (GB = NAND(A, !A)) is a pulse (R7, any
/// width): the latch is controlled by CK and by that pulse.
#[test]
fn hazard_on_a_clock_enable_controls_its_latch() {
    let (c, o) = paths("HAZARD");
    assert_eq!(o.latches.len(), 1, "{:#?}", o.latches);
    let l = &o.latches[0];
    assert_eq!(names(&c, &l.data), ["DI"]);
    assert_eq!(l.root, "multi");
    assert!(o.derived.iter().any(|d| d.name.starts_with("PULSE")), "{:?}", o.derived);
}

#[test]
fn clean_latch_has_no_review() {
    let (c, o) = paths("TRICLK");
    assert!(o.latches[0].review.is_empty(), "{:?}", o.latches[0].review);
    // the storage node that drives the output inverter
    assert_eq!(names(&c, &o.latches[0].out), ["XL/N2"]);
}

#[test]
fn equal_delay_reconvergence_latch_is_a_candidate() {
    // no pulse under unit delays, but the latch on it is reported with
    // `possible_glitch` rather than dropped (here the clock already reaches G,
    // so the root is CK; a GLITCHk root is made only when no clock does)
    let (_, o) = paths("GLITCHLAT");
    assert_eq!(o.latches.len(), 1, "{:#?}", o.latches);
    let l = &o.latches[0];
    assert!(l.review.iter().any(|r| r.starts_with("possible_glitch")), "{:?}", l.review);
}

#[test]
fn unconfirmed_pulse_from_data_is_a_candidate() {
    // seven side inputs on the delay line: not enumerated, so no mode gives a
    // 0/1 output; the latch is reported on a PULSEU root, `size_limited`
    let (_, o) = paths("WIDEATD");
    assert_eq!(o.latches.len(), 1, "{:#?}", o.latches);
    let l = &o.latches[0];
    assert!(l.root.starts_with("PULSEU"), "{}", l.root);
    assert!(l.review.iter().any(|r| r.starts_with("size_limited")), "{:?}", l.review);
}
