//! End-to-end tests on a small pipeline (see tests/netlists/pipeline.cdl):
//!   DIN0 -> XL0 -> XG0 -> XL1 -> XG1 -> XG2(+SIDE) -> XT -> XG3 -> XL2 -> XG4 -> XL3 -> Q
use std::path::Path;

use amsplan::ams::{self, Env};
use amsplan::region::{self, Dir, LatchSide, Partition, Plan};
use amsplan::session::{AnalyzeRequest, Session};

fn session() -> Session {
    let m = env!("CARGO_MANIFEST_DIR");
    Session::analyze(AnalyzeRequest {
        netlists: vec![
            format!("{m}/../latchfind/tests/netlists/cells.cdl"),
            format!("{m}/tests/netlists/pipeline.cdl"),
        ],
        top: "TOP".into(),
        clocks: vec!["CK".into()],
        rules: format!("{m}/tests/netlists/models.rules"),
        allow_undefined: false,
    })
    .unwrap()
}

/// Latch id of the storage core inside instance `inst`.
fn latch(s: &Session, inst: &str) -> String {
    s.summary
        .latches
        .iter()
        .find(|l| l.instance == inst)
        .unwrap_or_else(|| panic!("no latch in {inst}"))
        .id
        .clone()
}

fn plan(s: &Session, before: &[&str], after: &[&str], side: LatchSide) -> Plan {
    Plan {
        target: "XT".into(),
        latches_before: before.iter().map(|i| latch(s, i)).collect(),
        latches_after: after.iter().map(|i| latch(s, i)).collect(),
        latch_side: side,
    }
}

fn nets(p: &Partition, d: Dir) -> Vec<&str> {
    p.boundary
        .iter()
        .filter(|b| b.dir == d)
        .map(|b| b.net.as_str())
        .collect()
}

#[test]
fn suggests_nearest_latches() {
    let s = session();
    let g = region::suggest(&s, "XT").unwrap();
    assert_eq!(g.before, vec![latch(&s, "XL1")]);
    assert_eq!(g.after, vec![latch(&s, "XL2")]);
    assert_eq!(g.top_ports, vec!["SIDE"]);
    assert_eq!(g.target_inputs, vec!["n2"]);
    assert_eq!(g.target_outputs, vec!["tout"]);
}

#[test]
fn nearest_latches_stay_digital() {
    let s = session();
    let p = region::partition(&plan(&s, &["XL1"], &["XL2"], LatchSide::Mls), &s).unwrap();
    // The latch cells stay MLS; the logic between them and the target is analog.
    assert_eq!(p.analog_insts, vec!["XG1", "XG2", "XG3", "XT"]);
    assert_eq!(nets(&p, Dir::ToAnalog), vec!["SIDE", "q1"]);
    assert_eq!(nets(&p, Dir::FromAnalog), vec!["a3"]);
    assert!(p.latches_inside.is_empty());
    assert!(p.warnings.is_empty(), "{:?}", p.warnings);
    let rails: Vec<(&str, &str)> = p
        .supplies
        .iter()
        .map(|x| (x.net.as_str(), x.rail.as_str()))
        .collect();
    assert_eq!(rails, vec![("VDD", "high"), ("VSS", "low")]);
}

#[test]
fn farther_latches_pull_in_the_stages_between() {
    let s = session();
    let p = region::partition(&plan(&s, &["XL0"], &["XL3"], LatchSide::Mls), &s).unwrap();
    assert_eq!(
        p.analog_insts,
        vec!["XG0", "XG1", "XG2", "XG3", "XG4", "XL1", "XL2", "XT"]
    );
    assert_eq!(p.latches_inside, {
        let mut v = vec![latch(&s, "XL1"), latch(&s, "XL2")];
        v.sort();
        v
    });
    assert_eq!(nets(&p, Dir::ToAnalog), vec!["SIDE", "ckb", "ckbuf", "q0"]);
    assert_eq!(nets(&p, Dir::FromAnalog), vec!["a4"]);
    assert!(p.boundary.iter().filter(|b| b.clock).count() == 2);
}

#[test]
fn chosen_latches_can_run_analog() {
    let s = session();
    let p = region::partition(&plan(&s, &["XL1"], &["XL2"], LatchSide::Analog), &s).unwrap();
    assert_eq!(
        p.analog_insts,
        vec!["XG1", "XG2", "XG3", "XL1", "XL2", "XT"]
    );
    // TOP-port-free cut: latch inputs from MLS, latch output to MLS, clocks from MLS
    assert_eq!(nets(&p, Dir::ToAnalog), vec!["SIDE", "ckb", "ckbuf", "d1"]);
    assert_eq!(nets(&p, Dir::FromAnalog), vec!["q2"]);
}

#[test]
fn no_latches_means_target_only() {
    let s = session();
    let p = region::partition(&plan(&s, &[], &[], LatchSide::Mls), &s).unwrap();
    assert_eq!(p.analog_insts, vec!["XT"]);
    assert_eq!(nets(&p, Dir::ToAnalog), vec!["n2"]);
    assert_eq!(nets(&p, Dir::FromAnalog), vec!["tout"]);
}

#[test]
fn unrelated_latch_is_reported() {
    let s = session();
    // XL3 is after the target, so choosing it as "before" has no path.
    let p = region::partition(&plan(&s, &["XL3"], &[], LatchSide::Mls), &s).unwrap();
    assert_eq!(p.analog_insts, vec!["XT"]);
    assert!(p.warnings[0].contains("no signal path"), "{:?}", p.warnings);
}

#[test]
fn validation_errors() {
    let s = session();
    let mut p = plan(&s, &["XL1"], &["XL1"], LatchSide::Mls);
    assert!(region::partition(&p, &s).unwrap_err().contains("both"));
    p.target = "NOPE".into();
    assert!(region::partition(&p, &s).unwrap_err().contains("NOPE"));
    assert!(region::suggest(&s, "").is_err());
}

#[test]
fn generate_with_example_env() {
    let s = session();
    let env = Env::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("env/example")).unwrap();
    let out = std::env::temp_dir().join(format!("amsplan-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&out);
    let g = ams::generate(
        &plan(&s, &["XL1"], &["XL2"], LatchSide::Mls),
        &s,
        &env,
        &out,
    )
    .unwrap();
    assert_eq!(g.files.len(), 4 + env.config.templates.len());
    assert!(g.warnings.is_empty(), "{:?}", g.warnings);

    let read = |f: &str| std::fs::read_to_string(out.join(f)).unwrap();
    let init = read("vcsAD.init");
    assert!(init.contains("use_spice -inst tb.dut.XT;"), "{init}");
    assert!(
        init.contains("port_dir -cell NAND2 (input a; input b; output y; );"),
        "{init}"
    );
    assert!(
        init.contains("d2a hiv=1.1 lov=0 trise=20p tfall=20p node=tb.dut.q1;"),
        "{init}"
    );
    assert!(
        init.contains("a2d hith=0.7 loth=0.4 node=tb.dut.a3;"),
        "{init}"
    );

    // analog.cdl: masters of the analog instances and what they instantiate, nothing else
    let cdl = read("analog.cdl");
    for m in ["INV", "NAND2", "BUF2"] {
        assert!(cdl.contains(&format!(".SUBCKT {m} ")), "{m} missing");
    }
    assert!(
        !cdl.contains(".SUBCKT TOP") && !cdl.contains(".SUBCKT TGLAT"),
        "{cdl}"
    );

    let setup: serde_json::Value = serde_json::from_str(&read("setup.json")).unwrap();
    assert_eq!(setup["TARGET_V"], "tb.dut.XT");
    assert_eq!(setup["SUPPLIES"][0]["volt"], "1.1");
    assert!(std::fs::metadata(out.join("run_ams.sh")).is_ok());
    let _ = std::fs::remove_dir_all(&out);
}

#[test]
fn missing_supply_voltage_is_a_warning() {
    let s = session();
    let mut env = Env::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("env/example")).unwrap();
    env.config.supply_volts.clear();
    let out = std::env::temp_dir().join(format!("amsplan-test2-{}", std::process::id()));
    let g = ams::generate(&plan(&s, &[], &[], LatchSide::Mls), &s, &env, &out).unwrap();
    assert_eq!(
        g.warnings
            .iter()
            .filter(|w| w.contains("no voltage"))
            .count(),
        2
    );
    let _ = std::fs::remove_dir_all(&out);
}

fn boxed_session() -> Session {
    let m = env!("CARGO_MANIFEST_DIR");
    Session::analyze(AnalyzeRequest {
        netlists: vec![
            format!("{m}/../latchfind/tests/netlists/cells.cdl"),
            format!("{m}/tests/netlists/blackbox.cdl"),
        ],
        top: "TOP".into(),
        clocks: vec!["CK".into()],
        rules: format!("{m}/tests/netlists/blackbox.rules"),
        allow_undefined: false,
    })
    .unwrap()
}

#[test]
fn walks_stop_at_black_boxes() {
    let s = boxed_session();
    // XL9 sits behind the black box XM: only reachable through its hub, so not suggested.
    let g = region::suggest(&s, "XT").unwrap();
    assert_eq!(g.before, vec![latch(&s, "XL1")]);
    assert_eq!(g.after, vec![latch(&s, "XL2")]);
    assert_eq!(g.black_boxes, vec!["XM"]);
    let p = region::partition(&plan(&s, &["XL1"], &["XL2"], LatchSide::Mls), &s).unwrap();
    assert_eq!(p.analog_insts, vec!["XG1", "XG2", "XG3", "XT"]);
    assert!(
        p.warnings.iter().any(|w| w.contains("black box XM")),
        "{:?}",
        p.warnings
    );
    // Choosing the latch behind the box finds no path through it.
    let p = region::partition(&plan(&s, &["XL1"], &["XL9"], LatchSide::Mls), &s).unwrap();
    assert!(p.warnings.iter().any(|w| w.contains("no signal path")));
}

#[test]
fn black_box_cannot_be_the_target() {
    let s = boxed_session();
    let e = region::suggest(&s, "XM").unwrap_err();
    assert!(e.contains("black box"), "{e}");
}
