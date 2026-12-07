//! R5 source / drain: a clock on one channel end (source / drain) of a MOS
//! makes the net on the other end a clock, whatever the MOS gate is. Flat and
//! `--hier`. Clocks the gate evaluation already found keep their phase; supply
//! nets (V*), roots and loop (storage) nets are never given a clock this way.
use latchfind::{analysis, cache::CccCache, cdl, circuit::Circuit, cone::ConeState, config::Config, hier::Hier, latches};

fn cfg() -> Config {
    Config::parse("nmos = nch.*\npmos = pch.*\n").unwrap()
}

/// (flat latches, `--hier` latches), one JSON line each.
fn run(net: &str) -> (Vec<String>, Vec<String>) {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/netlists/");
    let texts = vec![std::fs::read_to_string(format!("{dir}cells.cdl")).unwrap(), net.to_string()];
    let cfg = cfg();
    let clocks = vec!["CK".to_string()];
    let lib = cdl::parse_all(&texts, &cfg).unwrap();
    let ckt = Circuit::build(lib.flatten(Some("TOP"), &cfg).unwrap(), &cfg);
    let rep = analysis::analyze(&ckt, &clocks).unwrap();
    let recs = latches::latches(&ckt, &rep, false);
    let flat: Vec<String> = latches::to_jsonl(&ckt, &rep, &recs).lines().map(String::from).collect();
    let mut cache = CccCache::default();
    let h = Hier::run(&lib, Some("TOP"), &cfg, &clocks, &mut cache, &mut ConeState::default(), false, false).unwrap();
    let mut buf = vec![];
    h.write_latches(&mut buf).unwrap();
    let hier: Vec<String> = String::from_utf8(buf).unwrap().lines().map(String::from).collect();
    (flat, hier)
}

fn clocks_of(net: &str, names: &[&str]) -> Vec<Option<(String, Option<bool>)>> {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/netlists/");
    let texts = vec![std::fs::read_to_string(format!("{dir}cells.cdl")).unwrap(), net.to_string()];
    let cfg = cfg();
    let lib = cdl::parse_all(&texts, &cfg).unwrap();
    let ckt = Circuit::build(lib.flatten(Some("TOP"), &cfg).unwrap(), &cfg);
    let rep = analysis::analyze(&ckt, &["CK".to_string()]).unwrap();
    names
        .iter()
        .map(|n| {
            let k = rep.clocks.get(&ckt.flat.net(n).unwrap())?;
            Some((if k.root == analysis::MULTI { "multi".into() } else { rep.roots[k.root].clone() }, k.phase))
        })
        .collect()
}

/// The pass device's far side is also driven by a static gate (a fight when
/// both drive: X, never 0 / 1 with the clock), and the clock buffer output
/// is read only through that channel. Before the rule the clock stopped here.
const FIGHT: &str = "\
.SUBCKT TOP CK EN D2 DIN Q VDD VSS
XB1 CK ckb VDD VSS INV
XD2 D2 y VDD VSS INV
MN ckb EN y VSS nch W=1u L=0.1u
XB2 y yb VDD VSS INV
XD DIN dd VDD VSS INV
XL dd Q y yb VDD VSS TGLAT
.ENDS
";

#[test]
fn clock_through_pass_into_a_driven_net() {
    let (flat, hier) = run(FIGHT);
    assert_eq!(flat.len(), 1, "{flat:?}");
    assert_eq!(flat, hier);
    assert!(flat[0].contains("\"ctrl\":[{\"net\":\"y\",\"root\":\"CK\""), "{}", flat[0]);
    assert!(flat[0].contains("\"data\":[\"dd\"]"), "{}", flat[0]);
    // the channel does not invert: y has the phase of ckb
    assert_eq!(clocks_of(FIGHT, &["ckb", "y"]), [Some(("CK".into(), Some(true))), Some(("CK".into(), Some(true)))]);
}

/// The same across a cell boundary, the pass device inside a cell too large
/// to expand (more than `OPEN_LIMIT` devices), the clock on its port.
fn big_cell() -> String {
    let mut s = String::from(".SUBCKT FIGHTB ckin en d2 y z VDD VSS\nXD2 d2 y VDD VSS INV\nMN ckin en y VSS nch W=1u L=0.1u\n");
    let mut prev = "d2".to_string();
    for i in 0..300 {
        s += &format!("XP{i} {prev} p{i} VDD VSS INV\n");
        prev = format!("p{i}");
    }
    s += &format!("XPZ {prev} z VDD VSS INV\n.ENDS\n");
    s += ".SUBCKT TOP CK EN D2 DIN Q Z VDD VSS\nXB1 CK ckb VDD VSS INV\nXF ckb EN D2 y Z VDD VSS FIGHTB\n";
    s += "XB2 y yb VDD VSS INV\nXD DIN dd VDD VSS INV\nXL dd Q y yb VDD VSS TGLAT\n.ENDS\n";
    s
}

#[test]
fn clock_through_pass_inside_a_closed_cell() {
    let (flat, hier) = run(&big_cell());
    assert_eq!(flat.len(), 1, "{flat:?}");
    assert_eq!(flat, hier);
}

/// A TG mux, an always-on pass and two NMOS in series: the gate evaluation
/// already finds these, with phases (unchanged by the rule).
#[test]
fn pass_gates_keep_their_phase() {
    let net = "\
.SUBCKT TOP CK EN EN1 EN2 VDD VSS
XB1 CK ckb VDD VSS INV
XE EN enb VDD VSS INV
MN ckb EN y VSS nch W=1u L=0.1u
MP ckb enb y VDD pch W=1u L=0.1u
MA ckb VDD a VSS nch W=1u L=0.1u
M1 ckb EN1 n1 VSS nch W=1u L=0.1u
M2 n1 EN2 s VSS nch W=1u L=0.1u
XU y uy VDD VSS INV
XA a ua VDD VSS INV
XS s us VDD VSS INV
.ENDS
";
    let p = Some(("CK".to_string(), Some(true)));
    assert_eq!(clocks_of(net, &["y", "a", "s"]), [p.clone(), p.clone(), p]);
}

/// Never into a supply (V* nets are power), and not back into the static
/// gate output that drives a pass device (R3 cut): the data input of a TG
/// latch whose storage follows a clock stays data.
#[test]
fn not_into_supplies_or_back_into_a_driver() {
    let net = "\
.SUBCKT TOP CK DIN Q VDD VSS VPP
XB1 CK ckb VDD VSS INV
XB2 ckb ck2 VDD VSS INV
MV ck2 VDD VPP VSS nch W=1u L=0.1u
XD DIN dd VDD VSS INV
XL dd Q ck2 ckb VDD VSS TGLAT
.ENDS
";
    assert_eq!(clocks_of(net, &["VPP", "dd"]), [None, None]);
    let (flat, hier) = run(net);
    assert_eq!(flat.len(), 1);
    assert_eq!(flat, hier);
    assert!(flat[0].contains("\"data\":[\"dd\"]"), "{}", flat[0]);
}

/// Only a clock of one root with a known phase passes a channel. A clock of
/// unknown phase (here the output of a TG mux that CK / CKB select between
/// data inputs) came through logic whose phase nobody knows; it is not spread
/// further through source / drain (it still passes gates as before).
#[test]
fn unknown_phase_does_not_pass_a_channel() {
    let net = "\
.SUBCKT TOP CK A B EN D2 VDD VSS
XB1 CK ckb VDD VSS INV
XB2 ckb ck2 VDD VSS INV
MN1 A ck2 m VSS nch W=1u L=0.1u
MP1 A ckb m VDD pch W=1u L=0.1u
MN2 B ckb m VSS nch W=1u L=0.1u
MP2 B ck2 m VDD pch W=1u L=0.1u
XD2 D2 y VDD VSS INV
MN m EN y VSS nch W=1u L=0.1u
XU m um VDD VSS INV
XY y uy VDD VSS INV
.ENDS
";
    assert_eq!(clocks_of(net, &["m", "y"]), [Some(("CK".into(), None)), None]);
}
