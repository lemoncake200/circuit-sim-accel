//! Synthetic netlists that exercise the topology-only recognition.
//! Every MOS uses the same model name ("m0"); net names are only used here,
//! in the test, to look up results.
use latchfind::analysis::{analyze, CoreClass, Report, Verdict};
use latchfind::{cdl, circuit::Circuit, config::Config};

fn run(case: &str, clocks: &[&str]) -> (Circuit, Report) {
    run_cfg(case, clocks, &Config::default())
}

fn run_cfg(case: &str, clocks: &[&str], cfg: &Config) -> (Circuit, Report) {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/netlists/");
    let texts = vec![
        std::fs::read_to_string(format!("{dir}cells.cdl")).unwrap(),
        std::fs::read_to_string(format!("{dir}{case}.cdl")).unwrap(),
    ];
    let flat = cdl::load(&texts, Some("TOP"), cfg).unwrap();
    let ckt = Circuit::build(flat, cfg);
    let clocks: Vec<String> = clocks.iter().map(|s| s.to_string()).collect();
    let rep = analyze(&ckt, &clocks).unwrap();
    assert_eq!(ckt.typing.conflicts, 0);
    assert_eq!(ckt.typing.typed, ckt.typing.mos, "all MOS typed without model names");
    (ckt, rep)
}

fn latch(ckt: &Circuit, rep: &Report, net: &str) -> (String, bool) {
    let (_, core) = rep.core_of(ckt, net).expect("net not in a loop");
    match &core.expect("no core").class {
        CoreClass::TransparentLatch { root, transparent_when } => (rep.roots[*root].clone(), *transparent_when),
        other => panic!("{net}: expected latch, got {other:?}"),
    }
}

#[test]
fn tg_latch() {
    let (c, r) = run("t_tglat", &["CK"]);
    assert_eq!(latch(&c, &r, "XL/n1"), ("CK".into(), true));
}

#[test]
fn c2mos_and_jam_latch() {
    let (c, r) = run("t_c2lat", &["CK"]);
    assert_eq!(latch(&c, &r, "XL/n1"), ("CK".into(), true));
    assert_eq!(latch(&c, &r, "XJ/n1"), ("CK".into(), false)); // clocks swapped
}

#[test]
fn flip_flop_divider_and_derived_clock() {
    let (c, r) = run("t_divider", &["CK"]);
    assert_eq!(latch(&c, &r, "XF/XM/n1"), ("CK".into(), false)); // master
    assert_eq!(latch(&c, &r, "XF/XS/n1"), ("CK".into(), true)); // slave
    let (l, _) = r.core_of(&c, "XF/XS/n1").unwrap();
    assert!(l.divider);
    let (root, _) = latch(&c, &r, "XL/n1");
    assert!(root.starts_with("DIV"), "latch on divided clock: {root}");
}

#[test]
fn sr_latch_unclocked() {
    let (c, r) = run("t_sr", &[]);
    let (_, core) = r.core_of(&c, "Q").unwrap();
    assert_eq!(core.unwrap().class, CoreClass::UnclockedBistable);
}

#[test]
fn pll_generated_clock() {
    let (c, r) = run("t_pll", &["CK"]);
    let (osc, _) = r.core_of(&c, "s1").unwrap();
    assert!(osc.oscillator && osc.osc_from_top);
    let (free, _) = r.core_of(&c, "r1").unwrap();
    assert!(free.oscillator && !free.osc_from_top);
    assert!(latch(&c, &r, "XL/n1").0.starts_with("OSC"));
    assert_eq!(latch(&c, &r, "XP/n1"), ("CK".into(), true));
}

#[test]
fn pll_with_feedback_loop() {
    let (c, r) = run("t_pll_fb", &["CK"]);
    let (osc, _) = r.core_of(&c, "s1").unwrap();
    assert!(osc.oscillator && osc.osc_from_top && osc.nets.len() == 3);
    assert!(latch(&c, &r, "XL/n1").0.starts_with("OSC"));
    assert!(r.core_of(&c, "XF/XM/n1").unwrap().0.divider);
    let (_, pd) = r.core_of(&c, "XP/n1").unwrap();
    assert!(pd.unwrap().samples_clock, "phase-detector latch samples a clock");
}

#[test]
fn domino_keeper_is_not_a_latch() {
    let (c, r) = run("t_domino", &["CK"]);
    let (_, core) = r.core_of(&c, "dn").unwrap();
    assert_eq!(core.unwrap().class, CoreClass::Keeper { clocked: true });
}

#[test]
fn sense_amp_is_clocked_storage() {
    let (c, r) = run("t_sa", &["CK"]);
    assert_eq!(latch(&c, &r, "sa").0, "CK");
}

#[test]
fn level_shifter_is_transparent_for_clock() {
    let (c, r) = run("t_ls", &["CK"]);
    let (ls, _) = r.core_of(&c, "a").unwrap();
    assert_eq!(ls.verdict, Verdict::Comb);
    assert_eq!(latch(&c, &r, "XL/n1"), ("CK".into(), true));
}

#[test]
fn v_net_is_always_a_supply() {
    // Every V* net is a supply, without exception, even one that only drives
    // gates (here a VCO control net). The same PLL with a non-V* control net
    // is `t_pll_fb`.
    // Used only on gates (and an RC node), its level is unknown: the starved
    // VCO devices are not guessed on or off, and VCTRL is listed for a warning.
    let (c, _) = run("t_pll_vctrl", &["CK"]);
    let v = c.flat.net("VCTRL").unwrap();
    assert!(c.flat.is_supply[v as usize]);
    assert_eq!(c.unknown_rail_gates, vec![v]);
    assert!(latchfind::circuit::unknown_rail_warning(&["VCTRL".into()]).unwrap().contains("VCTRL"));
}

#[test]
fn model_patterns_fix_orientation() {
    // without rules: structure still finds the latch, but W/L sizing is misleading,
    // so the absolute phase comes out flipped
    let (c, r) = run("t_models", &["CK"]);
    assert_eq!(latch(&c, &r, "XL/n1"), ("CK".into(), false));
    // with model-name rules: correct phase, no disagreement with structure's polarity classes
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/netlists/");
    let cfg = Config::parse(&std::fs::read_to_string(format!("{dir}rules.cfg")).unwrap()).unwrap();
    let (c, r) = run_cfg("t_models", &["CK"], &cfg);
    assert_eq!(latch(&c, &r, "XL/n1"), ("CK".into(), true));
    assert_eq!(c.typing.model_typed, c.typing.mos);
    assert_eq!(c.typing.model_mismatch, 0);
    assert_eq!(c.flat.std_cells.iter().filter(|s| s.2 == "INV").count(), 5);
}

#[test]
fn wrong_model_pattern_is_flagged() {
    // a pattern that calls every device NMOS contradicts the polarity classes
    let cfg = Config::parse("nmos = nch_.*|pch_.*\n").unwrap();
    let (c, _) = run_cfg("t_models", &["CK"], &cfg);
    assert!(c.typing.model_mismatch > 0);
}

fn rec_names(c: &Circuit, v: &[u32]) -> Vec<String> {
    v.iter().map(|n| c.flat.name(*n).to_string()).collect()
}

#[test]
fn latch_records_name_data_ctrl_and_out_nets() {
    use latchfind::latches::latches;
    let (c, r) = run("t_tglat", &["CK"]);
    let recs = latches(&c, &r, false);
    assert_eq!(recs.len(), 1);
    assert_eq!(rec_names(&c, &recs[0].data), ["dd"]); // channel entry (TG input)
    let mut ctrl = rec_names(&c, &recs[0].ctrl.iter().map(|x| x.net).collect::<Vec<_>>());
    ctrl.sort();
    assert_eq!(ctrl, ["ckb", "ckbuf"]);
    assert_eq!(rec_names(&c, &recs[0].out), ["Q"]);

    let (c, r) = run("t_c2lat", &["CK"]);
    let recs = latches(&c, &r, false);
    let c2 = recs.iter().find(|x| rec_names(&c, &x.storage).contains(&"XL/n1".to_string())).unwrap();
    assert_eq!(rec_names(&c, &c2.data), ["DIN"]); // gate entry (clocked inverter)

    let (c, r) = run("t_sa", &["CK"]);
    let recs = latches(&c, &r, false);
    assert_eq!(rec_names(&c, &recs[0].data), ["bl", "blb"]); // not the tail node

    let (c, r) = run("t_sr", &[]);
    assert!(latches(&c, &r, false).is_empty());
    assert_eq!(latches(&c, &r, true).len(), 1);

    let (c, _) = run("t_divider", &["CK"]);
    let ff = c.flat.instances.iter().find(|i| i.path == "XF").unwrap();
    assert_eq!(ff.master, "DFF");
    assert_eq!(ff.ports.len(), 5);
    assert!(c.flat.instances.iter().any(|i| i.path == "XF/XM" && i.master == "TGLAT"));
}

#[test]
fn broadcast_driver_does_not_merge_latches() {
    // without the static-driver cut all 8 latches share one CCC (> MAX_CCC_INPUTS) and vanish
    let (c, r) = run("t_broadcast", &["CK"]);
    for i in 0..8 {
        assert_eq!(latch(&c, &r, &format!("XL{i}/n1")), ("CK".into(), true));
    }
    let recs = latchfind::latches::latches(&c, &r, false);
    assert_eq!(recs.len(), 8);
    assert!(recs.iter().all(|x| rec_names(&c, &x.data) == ["dd"]));
}

#[test]
fn blackboxed_macros_pass_reachability_but_not_clocks() {
    let cfg = Config::parse("blackbox = ANA_.*|ARRAY_.*\n").unwrap();
    let (c, r) = run_cfg("t_blackbox", &["CK"], &cfg);
    assert_eq!(c.flat.blackboxes.len(), 2);
    assert!(c.flat.net("XA/cell").is_none(), "array internals not flattened");
    let (osc, _) = r.core_of(&c, "s1").unwrap();
    assert!(osc.oscillator && osc.osc_from_top, "PLL reached through the black-boxed charge pump");
    assert!(latch(&c, &r, "XL/n1").0.starts_with("OSC"));
    let rd = c.flat.net("rd").unwrap();
    assert!(!r.clocks.contains_key(&rd), "array output must not become clock-like");
}

#[test]
fn real_netlist_dialect() {
    // bus ports, `$` comments, Rt straps (short / open / EM selector), MOS caps,
    // and caps on storage nodes (restored nets stay logic)
    let (c, r) = run("t_dialect", &["CK"]);
    let f = &c.flat;
    assert_eq!(f.net("ckbuf"), f.net("ckb_m"), "closed strap merges nets");
    assert_eq!(f.net("ckb_x"), f.net("ckb"), "EM selector keeps lowest closed Rt");
    assert_ne!(f.net("unused"), f.net("ckb"), "EM selector drops the other strap");
    assert_ne!(f.net("dd_open"), f.net("DIN<1>"), "Rt >= 10T is open");
    assert!(f.net("DIN<0>").is_some() && f.net("Q<1>").is_some(), "bus ports expanded");
    assert!(f.devices.iter().any(|d| d.kind == cdl::DevKind::Cap && d.name == "XR/MC0"), "MOS cap");
    assert_eq!(latch(&c, &r, "XR/XL0/n1"), ("CK".into(), true));
    assert_eq!(latch(&c, &r, "XR/XL1/n1"), ("CK".into(), true));
}

#[test]
fn gated_and_muxed_clocks() {
    // tri-state inverter with CK as data input and an enable: gated clock (phase known);
    // TG mux with CK/CKB as select: clock-like, phase unknown (depends on the data inputs);
    // precharged dynamic node: pulses with CK (clock-like), flagged dynamic
    let (c, r) = run("t_gated", &["CK"]);
    let clk = |n: &str| r.clocks.get(&c.flat.net(n).unwrap()).map(|k| (r.roots[k.root].clone(), k.phase));
    assert_eq!(clk("gy"), Some(("CK".into(), Some(true))));
    assert_eq!(clk("gck"), Some(("CK".into(), Some(false))));
    assert_eq!(latch(&c, &r, "XL1/n1"), ("CK".into(), true));
    assert_eq!(clk("m"), Some(("CK".into(), None)));
    assert_eq!(clk("Q2"), Some(("CK".into(), None)));
    assert_eq!(clk("dyn"), Some(("CK".into(), Some(true))));
    assert_eq!(clk("Q1B"), Some(("CK".into(), Some(false))));
    let dynamic = |n: &str| r.dynamic.contains(&c.flat.net(n).unwrap());
    assert!(dynamic("dyn") && dynamic("gy") && !dynamic("gck") && !dynamic("m"));
}

#[test]
fn wide_window_latch_found_by_sampling() {
    // window has > 12 inputs: not enumerated exhaustively; the corner samples
    // (every enable on, clock off) give a memory witness
    let (c, r) = run("t_wide", &["CK"]);
    let (l, core) = r.core_of(&c, "n1").unwrap();
    assert_eq!(l.verdict, Verdict::Memory);
    assert!(!l.sampled);
    assert!(!core.unwrap().clock_inputs.is_empty());
}

#[test]
fn diff_receiver_with_mirror_load_passes_clock() {
    // the mirror gate node is an output of the same CCC: relaxed, not enumerated freely
    let (c, r) = run("t_diffrx", &["CK"]);
    let clk = |n: &str| r.clocks.get(&c.flat.net(n).unwrap()).map(|k| (r.roots[k.root].clone(), k.phase));
    assert_eq!(clk("out"), Some(("CK".into(), Some(false))));
    assert_eq!(clk("CKO"), Some(("CK".into(), Some(true))));
}

#[test]
fn polarity_xor_in_self_reset_loop_is_a_one_shot() {
    // POL=0 turns the loop into a dynamic latch (memory), POL=1 into a one-shot;
    // POL is a static pin, so the loop is a possible clock root and XL is clocked
    let (c, r) = run("t_xorsrc", &["CK"]);
    let li = r.loop_of[c.flat.net("dn").unwrap() as usize].unwrap();
    assert!(r.loops[li].config_osc && r.loops[li].oscillator && !r.loops[li].storage());
    assert!(latch(&c, &r, "XL/n1").0.starts_with("OSC"));
}

#[test]
fn polarity_xor_loop_with_many_static_inputs() {
    let (c, r) = run("t_xor9", &["CK"]);
    let li = r.loop_of[c.flat.net("dn").unwrap() as usize].unwrap();
    assert!(r.loops[li].config_osc, "{:?}", r.loops[li].verdict);
    assert!(latch(&c, &r, "XL/n1").0.starts_with("OSC"));
}
