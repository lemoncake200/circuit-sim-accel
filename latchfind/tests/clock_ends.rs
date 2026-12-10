//! Issue #61: where a clock stops without reaching a latch (`--clock-ends`),
//! flat and `--hier`, and `res` rules for `X` resistors.
use latchfind::{analysis, cache::CccCache, cdl, circuit::Circuit, cone::ConeState, config::Config, hier::Hier, latches};

/// The test netlists name their MOS models `nch*` / `pch*`: P / N comes only
/// from these model rules (sizes are never used).
#[allow(dead_code)]
fn models_parse(extra: &str) -> Result<Config, String> {
    Config::parse(&format!("nmos = nch.*\npmos = pch.*\n{extra}"))
}


/// A resistor switch cell (X resistors of an undefined model) in the clock path.
const RSW: &str = "\
.SUBCKT RSW t1 t2 t3
XR1 t1 t3 rppoly w=1u l=2u
XR2 t2 t3 rppoly w=1u l=20u
.ENDS
.SUBCKT TOP CK DIN Q VDD VSS
XS CK sns ckr RSW
XB1 ckr ckb VDD VSS INV
XB2 ckb ckbuf VDD VSS INV
XD DIN dd VDD VSS INV
XL dd Q ckbuf ckb VDD VSS TGLAT
.ENDS
";

/// An analog buffer (differential pair, mirror load) on the clock.
const DBUF: &str = "\
.SUBCKT DBUF in vref vb out VDD VSS
MN1 x in t VSS nch_a W=2u L=0.1u
MN2 y vref t VSS nch_a W=2u L=0.1u
MN3 t vb VSS VSS nch_a W=4u L=0.5u
MP1 x x VDD VDD pch_a W=2u L=0.1u
MP2 y x VDD VDD pch_a W=2u L=0.1u
XI y out VDD VSS INV
.ENDS
.SUBCKT TOP CK VREF VB DIN Q VDD VSS
XB1 CK VREF VB ckr VDD VSS DBUF
XB2 ckr ckb VDD VSS INV
XB3 ckb ckbuf VDD VSS INV
XD DIN dd VDD VSS INV
XL dd Q ckbuf ckb VDD VSS TGLAT
.ENDS
";

/// (latch count, end lines) flat and `--hier`.
fn run(net: &str, rules: &str) -> ((usize, Vec<String>), (usize, Vec<String>)) {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/netlists/");
    let texts = vec![std::fs::read_to_string(format!("{dir}cells.cdl")).unwrap(), net.to_string()];
    let cfg = models_parse(rules).unwrap();
    let clocks = vec!["CK".to_string()];
    let lib = cdl::parse_all(&texts, &cfg).unwrap();
    let ckt = Circuit::build(lib.flatten(Some("TOP"), &cfg).unwrap(), &cfg);
    let rep = analysis::analyze(&ckt, &clocks).unwrap();
    let flat_n = latches::latches(&ckt, &rep, false).len();
    let flat_e: Vec<String> = analysis::clock_ends(&ckt, &rep).iter().map(|e| analysis::describe_end(&ckt, e)).collect();
    let mut cache = CccCache::default();
    let h = Hier::run(&lib, Some("TOP"), &cfg, &clocks, &mut cache, &mut ConeState::default(), false, false).unwrap();
    let mut buf = vec![];
    let hier_n = h.write_latches(&mut buf).unwrap();
    let hier_e: Vec<String> = h.clock_ends_all().into_iter().map(|(r, l, _)| format!("{r}: {l}")).collect();
    ((flat_n, flat_e), (hier_n, hier_e))
}

#[test]
fn undefined_resistor_cell_cuts_the_clock_and_is_named() {
    // the undefined cell is read as a black box (what the tools do with
    // --allow-undefined; by default they stop and list it): the clock stops there (an
    // end), and the undriven output ckr becomes BBOX_ckr, so the latch is
    // still listed as a low-confidence candidate (review blackbox_clock)
    let ((n, e), (hn, he)) = run(RSW, "nmos = nch_.*\npmos = pch_.*\n");
    assert_eq!((n, hn), (1, 1));
    // (the second end: BBOX_ckr makes the other undriven pin, sns, a BBOX root
    // too, which stops at XR2)
    assert!(e.len() == 2 && e[1].starts_with("sns: goes into XS/XR2"), "{e:?}");
    assert!(e[0].starts_with("CK (0 step(s) from the root): goes into XS/XR1 (rppoly), an undefined"), "{e:?}");
    // `--hier` expands the small RSW into TOP (its contents are black boxes)
    assert_eq!(he.len(), 2, "{he:?}");
    assert!(he[0].starts_with("CK: CK (0 step(s) from the root): goes into XS/XR1 (rppoly), an undefined") && he[1].starts_with("BBOX_sns: sns:"), "{he:?}");
    // with a `res` rule the resistors connect and the latch is found, no ends
    let ((n, e), (hn, he)) = run(RSW, "nmos = nch_.*\npmos = pch_.*\nres = rppoly\n");
    assert_eq!((n, hn), (1, 1));
    assert!(e.is_empty() && he.is_empty(), "{e:?} {he:?}");
}

#[test]
fn analog_buffer_stop_is_named() {
    let ((n, e), (hn, he)) = run(DBUF, "nmos = nch_.*\npmos = pch_.*\n");
    assert_eq!((n, hn), (0, 0));
    assert_eq!(e, ["CK (0 step(s) from the root): read by gates in XB1 (e.g. XB1/MN1) whose outputs [XB1/x XB1/t XB1/y] are not clock-like"]);
    assert_eq!(he, ["CK: XB1/in: read by gates in XB1 (e.g. XB1/MN1) whose outputs [XB1/x XB1/t XB1/y] are not clock-like [in DBUF]"]);
}

#[test]
fn a_clock_tree_into_latches_has_no_ends() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/netlists/");
    for case in ["t_tglat", "t_c2lat", "t_divider", "t_gated", "t_multi"] {
        let net = std::fs::read_to_string(format!("{dir}{case}.cdl")).unwrap();
        let ((n, e), (_, he)) = run(&net, "nmos = nch_.*\npmos = pch_.*\n");
        assert!(n > 0, "{case}");
        assert!(e.is_empty() && he.is_empty(), "{case}: {e:?} {he:?}");
    }
}
