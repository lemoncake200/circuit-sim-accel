//! Synthetic netlists that exercise the topology-only recognition.
//! MOS models are `nch*` / `pch*` (P / N from the model rules only); net
//! names are only used here, in the test, to look up results.
use latchfind::analysis::{analyze, CoreClass, Report};
use latchfind::{cdl, circuit::Circuit, config::Config};

/// The test netlists name their MOS models `nch*` / `pch*`: P / N comes only
/// from these model rules (sizes are never used).
#[allow(dead_code)]
fn models_parse(extra: &str) -> Result<Config, String> {
    Config::parse(&format!("nmos = nch.*\npmos = pch.*\n{extra}"))
}


fn run(case: &str, clocks: &[&str]) -> (Circuit, Report) {
    run_cfg(case, clocks, &models_parse("").unwrap())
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
    assert_eq!(ckt.typing.typed, ckt.typing.mos, "all MOS typed by the model rules");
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
fn top_clock_keeps_its_root() {
    // a TOP clock is its own root even where another clock drives the same
    // net (a bidirectional pad written by the output driver)
    let (c, r) = run("t_bidir_pad", &["DQS", "OCK"]);
    assert_eq!(latch(&c, &r, "XL/n1"), ("DQS".into(), true));
}

#[test]
fn c2mos_and_jam_latch() {
    let (c, r) = run("t_c2lat", &["CK"]);
    assert_eq!(latch(&c, &r, "XL/n1"), ("CK".into(), true));
    // jam latch: the write fights the keeper (X, sizes decide nothing): a
    // clocked latch whose transparent phase is not known
    let (_, j) = r.core_of(&c, "XJ/n1").unwrap();
    let j = j.unwrap();
    assert_eq!(j.class, CoreClass::ClockedOther);
    assert!(!j.clock_inputs.is_empty());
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
    // R4: an oscillator (the VCO ring) is never a clock root, only warned;
    // the latch it clocks is found when one of its nets is given as --clock
    let (c, r) = run("t_pll", &["CK"]);
    let (osc, _) = r.core_of(&c, "s1").unwrap();
    assert!(osc.oscillator && osc.osc_from_top);
    let (free, _) = r.core_of(&c, "r1").unwrap();
    assert!(free.oscillator && !free.osc_from_top);
    assert_eq!(r.free_oscillators().len(), 2);
    assert_eq!(r.core_of(&c, "XL/n1").unwrap().1.unwrap().class, CoreClass::UnclockedBistable);
    assert_eq!(latch(&c, &r, "XP/n1"), ("CK".into(), true));
    let (c, r) = run("t_pll", &["CK", "s3"]);
    assert_eq!(latch(&c, &r, "XL/n1").0, "s3");
}

#[test]
fn pll_with_feedback_loop() {
    // the whole PLL is one loop; it does not settle with CK held (the VCO):
    // warned as an oscillator, and the phase detector is a latch of CK
    let (c, r) = run("t_pll_fb", &["CK"]);
    let (osc, _) = r.core_of(&c, "s1").unwrap();
    assert!(osc.oscillator);
    assert_eq!(latch(&c, &r, "XP/n1"), ("CK".into(), true));
}

#[test]
fn domino_keeper_is_a_latch() {
    // R6: an even loop (inverter + keeper) a clock enters, with data: a latch
    // (the data must hold while the clock evaluates)
    let (c, r) = run("t_domino", &["CK"]);
    let (l, core) = r.core_of(&c, "dn").unwrap();
    assert!(l.storage());
    assert!(!core.unwrap().clock_inputs.is_empty());
}

#[test]
fn sense_amp_is_clocked_storage() {
    let (c, r) = run("t_sa", &["CK"]);
    assert_eq!(latch(&c, &r, "sa").0, "CK");
}

#[test]
fn level_shifter_is_transparent_for_clock() {
    let (c, r) = run("t_ls", &["CK"]);
    // R6: the level shifter's inputs are CK's clocks only and it follows them
    // (its fight is X: sizes decide nothing): a pass stage, not a latch
    let (ls, _) = r.core_of(&c, "a").unwrap();
    assert!(ls.pass && !ls.storage(), "{ls:?}");
    let recs = latchfind::latches::latches(&c, &r, false);
    assert_eq!(recs.len(), 1, "only the latch behind the level shifter");
    assert_eq!(rec_names(&c, &recs[0].storage), ["XL/n1", "XL/n2"]);
    assert_eq!(recs[0].root.map(|x| r.roots[x].as_str()), None);
    assert!(recs[0].ctrl.iter().all(|x| x.root.map(|k| r.roots[k].as_str()) == Some("CK")));
}

#[test]
fn v_net_is_always_a_supply() {
    // Every V* net is a supply, without exception, even one that only drives
    // gates (here a VCO control net). The same PLL with a non-V* control net
    // is `t_pll_fb`.
    // Used only on gates (and an RC node), its level is unknown: the starved
    // VCO devices are not guessed on or off, and VCTRL is asked only if a clock or latch result depends on it (`rails`).
    let (c, _) = run("t_pll_vctrl", &["CK"]);
    let v = c.flat.net("VCTRL").unwrap();
    assert!(c.flat.is_supply[v as usize]);
    assert_eq!(c.unknown_rail_gates, vec![v]);
}

#[test]
fn model_rules_decide_polarity() {
    // P / N come only from the model rules: without them nothing is typed
    let (c, _) = {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/netlists/");
        let texts = vec![
            std::fs::read_to_string(format!("{dir}cells.cdl")).unwrap(),
            std::fs::read_to_string(format!("{dir}t_models.cdl")).unwrap(),
        ];
        let cfg = Config::default();
        let flat = cdl::load(&texts, Some("TOP"), &cfg).unwrap();
        let ckt = Circuit::build(flat, &cfg);
        let rep = analyze(&ckt, &["CK".to_string()]).unwrap();
        (ckt, rep)
    };
    assert_eq!(c.typing.typed, 0);
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/netlists/");
    let cfg = models_parse(&std::fs::read_to_string(format!("{dir}rules.cfg")).unwrap()).unwrap();
    let (c, r) = run_cfg("t_models", &["CK"], &cfg);
    assert_eq!(latch(&c, &r, "XL/n1"), ("CK".into(), true));
    assert_eq!(c.flat.std_cells.iter().filter(|s| s.2 == "INV").count(), 5);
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
    let cfg = models_parse("blackbox = ANA_.*|ARRAY_.*\n").unwrap();
    let (c, r) = run_cfg("t_blackbox", &["CK"], &cfg);
    assert_eq!(c.flat.blackboxes.len(), 2);
    assert!(c.flat.net("XA/cell").is_none(), "array internals not flattened");
    let (osc, _) = r.core_of(&c, "s1").unwrap();
    assert!(osc.oscillator && osc.osc_from_top, "PLL reached through the black-boxed charge pump");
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
fn wide_loop_is_a_latch_for_review() {
    // more than 12 held inputs: not simulated (R8); still an even loop a
    // clock enters, so a latch, flagged `undecided_loop`
    let (c, r) = run("t_wide", &["CK"]);
    let (l, core) = r.core_of(&c, "n1").unwrap();
    assert!(l.undecided && l.storage());
    assert!(!core.unwrap().clock_inputs.is_empty());
    let recs = latchfind::latches::latches(&c, &r, false);
    assert!(recs.iter().any(|x| x.review.iter().any(|t| t == "undecided_loop")));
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
fn one_shot_passes_the_clock_with_unknown_phase() {
    // a self-reset loop makes a pulse, which no settled value shows (its
    // width and polarity are R7, pulsefind): the clock entering it still does
    // not stop there, so XL is clocked, phase unknown, and the loop is listed
    for case in ["t_xorsrc", "t_xor9"] {
        let (c, r) = run(case, &["CK"]);
        let (l, _) = r.core_of(&c, "dn").unwrap();
        assert!(l.self_timed, "{case}");
        assert_eq!(r.core_of(&c, "XL/n1").unwrap().1.unwrap().class, CoreClass::ClockedOther, "{case}");
    }
}

#[test]
fn clock_as_latch_data() {
    // same root, fixed phase (phase detector): output constant, not a clock;
    // another root as data: the output follows it. Both are latches of CK.
    let (c, r) = run("t_sample", &["CK", "CK2"]);
    // data and control of one root cannot be told apart by moving the root:
    // a clocked latch, transparent phase not decided
    let (_, p) = r.core_of(&c, "XP/n1").unwrap();
    assert_eq!(p.unwrap().class, CoreClass::ClockedOther);
    assert_eq!(latch(&c, &r, "XS/n1"), ("CK".into(), true));
    let clk = |n: &str| r.clocks.get(&c.flat.net(n).unwrap()).map(|k| r.roots[k.root].clone());
    assert_eq!(clk("QP"), None, "same-root sampling makes no clock");
    assert_eq!(clk("QS"), Some("CK2".into()), "other-root sampling passes CK2");
    let (_, s) = r.core_of(&c, "XS/n1").unwrap();
    assert!(s.unwrap().samples_clock);
}

#[test]
fn pointer_rings_clock_their_fifo_latches() {
    // issue #94: a FIFO pointer generator repeats every 2N (Johnson) or N
    // (one-hot ring) clock periods: a divider whatever the period, so the
    // FIFO latch its output clocks is found. The one-hot ring moves only from
    // the state its reset leaves (all-0 / all-1 starts stay put), also when
    // the reset reaches stage 0 through its own buffer (XR2).
    let (c, r) = run("t_pointer", &["CK"]);
    for (gen, fifo) in [("XJ/XS0/n1", "XFJ/XL/n1"), ("XR/XS0/n1", "XFR/XL/n1"), ("XR2/XS0/n1", "XFS/XL/n1")] {
        let (l, _) = r.core_of(&c, gen).unwrap();
        assert!(l.divider, "{gen}: pointer loop is a divider");
        let (root, _) = latch(&c, &r, fifo);
        assert!(root.starts_with("DIV"), "{fifo}: latch on the pointer: {root}");
    }
}

#[test]
fn long_period_loop_keeps_its_clock() {
    // a loop whose state does not repeat within the simulated cycles (an LFSR
    // of period 511) is undecided, not a clock stop: its nets keep the clock
    // with unknown phase, and the latch they clock is found
    let (c, r) = run("t_lfsr", &["CK"]);
    let (l, _) = r.core_of(&c, "XF0/XS/n1").unwrap();
    assert!(l.undecided, "LFSR loop is listed as undecided");
    let (_, core) = r.core_of(&c, "XL/n1").unwrap();
    let core = core.expect("latch core");
    assert!(!core.clock_inputs.is_empty(), "latch on the LFSR output has a clock input");
}

#[test]
fn self_resetting_sense_amp_keeps_its_clock() {
    // a clock entering an odd loop that settles (a sense pair that resets
    // itself) does not stop there: the pair's nets keep it with unknown phase,
    // so the output latch they drive is clocked; the even parts inside the odd
    // loop (the sense pair, the reset SR pair) are latches for review
    let (c, r) = run("t_saff_selfreset", &["CK"]);
    let (l, _) = r.core_of(&c, "XS/A").unwrap();
    assert!(l.self_timed, "self-reset loop is listed");
    let recs = latchfind::latches::latches(&c, &r, false);
    let sorted = |v: &[u32]| {
        let mut n = rec_names(&c, v);
        n.sort();
        n
    };
    let names: Vec<Vec<String>> = recs.iter().map(|x| sorted(&x.storage)).collect();
    for want in [["Q", "QB"], ["XS/A", "XS/AB"], ["XS/RST", "XS/RSTB"]] {
        assert!(names.iter().any(|n| n == &want), "{want:?} in {names:?}");
    }
    let sa = recs.iter().find(|x| sorted(&x.storage) == ["XS/A", "XS/AB"]).unwrap();
    assert!(sa.review.iter().any(|t| t == "self_timed_loop"), "{:?}", sa.review);
}
