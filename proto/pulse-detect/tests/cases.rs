use pulse_detect::analyze::{Finding, Kind};
use pulse_detect::circuit::Val;
use pulse_detect::detect;

fn run(top: &str) -> Vec<Finding> {
    let text = format!("{}\n{}", include_str!("netlists/cells.cdl"), include_str!("netlists/cases.cdl"));
    let (_, f) = detect(&text, top, &["CK"]).expect("detect");
    f
}

fn only(f: &[Finding], kind: Kind) -> &Finding {
    let v: Vec<&Finding> = f.iter().filter(|x| x.kind == kind).collect();
    assert_eq!(v.len(), 1, "expected one {kind:?}, got {f:#?}");
    v[0]
}

fn pulse<'a>(f: &'a Finding, edge: &str) -> Option<&'a (String, Val, u32, u32)> { f.pulses.iter().find(|p| p.0 == edge) }

#[test]
fn chop_rise() {
    let f = run("CHOP_RISE");
    let p = only(&f, Kind::PulseGen);
    assert_eq!(p.confidence, "high");
    assert_eq!(pulse(p, "rise").map(|x| (x.1, x.3)), Some((Val::Zero, 3))); // NAND output: active-low pulse
    assert!(pulse(p, "fall").is_none());
}

#[test]
fn chop_fall() {
    let f = run("CHOP_FALL");
    let p = only(&f, Kind::PulseGen);
    assert_eq!(pulse(p, "fall").map(|x| (x.1, x.3)), Some((Val::One, 3)));
    assert!(pulse(p, "rise").is_none());
}

#[test]
fn edge_both() {
    let f = run("EDGE_BOTH");
    let p = only(&f, Kind::PulseGen);
    assert!(pulse(p, "rise").is_some() && pulse(p, "fall").is_some());
}

#[test]
fn clock_delayed_window() {
    let f = run("WINDOW");
    let p = only(&f, Kind::PulseGen);
    assert!(p.detail.contains("stem at stage 2"), "{}", p.detail);
    assert_eq!(pulse(p, "rise").map(|x| x.3), Some(5));
}

#[test]
fn enabled_chop_reports_condition() {
    let f = run("CHOP_EN");
    let p = only(&f, Kind::PulseGen);
    assert!(p.detail.contains("pulses when EN=1"), "{}", p.detail);
}

#[test]
fn same_parity_is_not_a_pulse() {
    let f = run("STRETCH");
    assert!(f.iter().all(|x| x.kind != Kind::PulseGen));
    only(&f, Kind::AsymmetricDelay);
}

#[test]
fn plain_gating_reports_nothing() {
    assert!(run("GATE").is_empty());
}

#[test]
fn one_inverter_hazard_is_low_confidence() {
    let f = run("HAZARD");
    let p = only(&f, Kind::PulseGen);
    assert!(p.confidence.starts_with("low"));
}

#[test]
fn self_timed_one_shot() {
    let f = run("ONESHOT");
    only(&f, Kind::PulseGen); // the short set chop
    let o = only(&f, Kind::OneShot);
    assert!(o.detail.contains("even=true odd=true"));
    assert_eq!(pulse(o, "rise").map(|x| (x.1, x.3)), Some((Val::One, 7)));
    assert!(f.iter().all(|x| x.kind != Kind::Oscillator));
}

#[test]
fn ring_oscillator_is_not_a_one_shot() {
    let f = run("RINGOSC");
    let o = only(&f, Kind::Oscillator);
    assert!(o.detail.contains("oscillates when EN=1"), "{}", o.detail);
}

#[test]
fn sr_latch_is_storage() {
    let f = run("SRLATCH");
    only(&f, Kind::Storage);
    assert!(f.iter().all(|x| x.kind != Kind::PulseGen));
}

#[test]
fn pass_gate_chop() {
    let f = run("TGCHOP");
    let p = only(&f, Kind::PulseGen);
    assert_eq!(pulse(p, "rise").map(|x| x.3), Some(4));
}

#[test]
fn current_starved_chop_exposes_bias_as_side_input() {
    let f = run("CSCHOP");
    let p = only(&f, Kind::PulseGen);
    assert!(p.detail.contains("pulses when VCP=0,VCN=1"), "{}", p.detail);
}
