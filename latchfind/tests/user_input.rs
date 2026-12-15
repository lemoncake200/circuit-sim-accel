//! Names and black boxes as users give them (usage_matrix.py runs the same
//! things on the synthetic DDR3 chip): `--clock` / `--top` in any case, `[n]`
//! bus bits, instance paths through ports, supplies refused, and black boxes
//! whose clocked output is a cell port (`--hier`) or a flop's D (flat).
use latchfind::{analysis, cache::CccCache, cdl, circuit::Circuit, cone::ConeState, config::Config, hier::Hier, latches};

fn texts(net: &str) -> Vec<String> {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/netlists/");
    vec![std::fs::read_to_string(format!("{dir}cells.cdl")).unwrap(), net.to_string()]
}

fn cfg(extra: &str) -> Config {
    Config::parse(&format!("nmos = nch.*\npmos = pch.*\n{extra}")).unwrap()
}

/// Latch storage nets, flat and `--hier`.
fn both(net: &str, rules: &str, top: &str, clocks: &[&str]) -> (Vec<Vec<String>>, Vec<Vec<String>>) {
    let cfg = cfg(rules);
    let lib = cdl::parse_all(&texts(net), &cfg).unwrap();
    let clocks: Vec<String> = clocks.iter().map(|s| s.to_string()).collect();
    let ckt = Circuit::build(lib.flatten(Some(top), &cfg).unwrap(), &cfg);
    let rep = analysis::analyze(&ckt, &clocks).unwrap();
    let nm = |n: &u32| ckt.flat.name(*n).to_string();
    let mut flat: Vec<Vec<String>> = latches::latches(&ckt, &rep, false).iter().map(|l| l.storage.iter().map(nm).collect()).collect();
    flat.sort();
    let mut cache = CccCache::default();
    let h = Hier::run(&lib, Some(top), &cfg, &clocks, &mut cache, &mut ConeState::default(), false, false).unwrap();
    let mut buf = vec![];
    h.write_latches(&mut buf).unwrap();
    let mut hier: Vec<Vec<String>> = String::from_utf8(buf)
        .unwrap()
        .lines()
        .map(|l| {
            let s = l.split("\"storage\":[").nth(1).unwrap().split(']').next().unwrap();
            s.split(',').map(|x| x.trim_matches('"').to_string()).collect()
        })
        .collect();
    hier.sort();
    (flat, hier)
}

const NAMES: &str = "\
.SUBCKT BLK CK D<1:0> Q<1:0> VDD VSS
XB CK ICK VDD VSS INV
XC ICK ckb VDD VSS INV
XL0 D<0> Q<0> ckb ICK VDD VSS TGLAT
XL1 D<1> Q<1> ckb ICK VDD VSS TGLAT
.ENDS
.SUBCKT TOP CLK D<1:0> Q<1:0> VDD VSS
XA CLK D<1:0> Q<1:0> VDD VSS BLK
.ENDS
";

#[test]
fn clock_names_as_typed() {
    let cfg = cfg("");
    let lib = cdl::parse_all(&texts(NAMES), &cfg).unwrap();
    let r = |s: &str| lib.resolve_net(Some("TOP"), s);
    assert_eq!(r("CLK").unwrap(), "CLK");
    assert_eq!(r("clk").unwrap(), "CLK");
    assert_eq!(r("/CLK").unwrap(), "CLK");
    // a port of XA is the net it is joined to above
    assert_eq!(r("XA/CK").unwrap(), "CLK");
    assert_eq!(r("xa/ck").unwrap(), "CLK");
    // a net made inside XA
    assert_eq!(r("XA/ICK").unwrap(), "XA/ICK");
    assert_eq!(r("D[1]").unwrap(), "D<1>");
    let e = r("ICK").unwrap_err();
    assert!(e.contains("--clock XA/ICK"), "{e}");
    assert!(r("XQ/ICK").unwrap_err().contains("no instance XQ"));
    assert_eq!(lib.resolve_top(Some("top")).unwrap().as_deref(), Some("TOP"));
    assert!(lib.resolve_top(Some("TO")).unwrap_err().contains("TOP"));
    let c = |v: &[&str]| lib.resolve_clocks(Some("TOP"), &cfg, &v.iter().map(|s| s.to_string()).collect::<Vec<_>>());
    assert!(c(&["VDD"]).unwrap_err().contains("supply"));
    assert!(c(&["CLK:"]).is_err());
    assert!(c(&["CLK:clk"]).unwrap_err().contains("same net"));
    assert_eq!(c(&["clk", "CLK"]).unwrap().specs, vec!["CLK"]);
}

#[test]
fn clock_by_any_name_finds_the_same_latches() {
    let want = both(NAMES, "", "TOP", &["CLK"]);
    assert_eq!(want.0.len(), 2);
    let cfg = cfg("");
    let lib = cdl::parse_all(&texts(NAMES), &cfg).unwrap();
    for typed in ["clk", "XA/CK", "xa/ck"] {
        let spec = lib.resolve_clocks(Some("TOP"), &cfg, &[typed.to_string()]).unwrap().specs;
        let spec: Vec<&str> = spec.iter().map(String::as_str).collect();
        assert_eq!(both(NAMES, "", "TOP", &spec), want, "{typed}");
    }
}

#[test]
fn rules_ignore_case_and_bom() {
    let c = Config::parse("\u{feff}supply = V.*\nnmos = NCH\r\n").unwrap();
    assert!(c.is_supply("vdd"));
    assert_eq!(c.model_is_p("nch"), Some(false));
}

/// A black-boxed receiver whose output is a port of its cell: `--hier`
/// analyzes BLK alone, where that output is a port.
const BOX_PORT: &str = "\
.SUBCKT RX inp inn y VDD VSS
MN1 y inp VSS VSS nch
MP1 y inn VDD VDD pch
.ENDS
.SUBCKT BLK DT DC ICK VDD VSS
XR DT DC ICK VDD VSS RX
.ENDS
.SUBCKT TOP DT DC D Q VDD VSS
XB DT DC ICK VDD VSS BLK
XI ICK ckb VDD VSS INV
XL D Q ckb ICK VDD VSS TGLAT
.ENDS
";

#[test]
fn black_box_drives_a_cell_port() {
    let (flat, hier) = both(BOX_PORT, "blackbox = RX", "TOP", &["DT:DC"]);
    assert_eq!(flat.len(), 1, "{flat:?}");
    assert_eq!(hier, flat);
}

/// A black-boxed receiver whose output is also a flop's D (write leveling:
/// the receiver output passes through the flop's input pass gate, which
/// only reads it): still undriven here, a BBOX root.
const BOX_D: &str = "\
.SUBCKT RX inp inn y VDD VSS
MN1 y inp VSS VSS nch
MP1 y inn VDD VDD pch
.ENDS
.SUBCKT TOP DT DC D Q W VDD VSS
XR DT DC ICK VDD VSS RX
XI ICK ckb VDD VSS INV
XL D Q ckb ICK VDD VSS TGLAT
XF ICK W DT VDD VSS DFF
.ENDS
";

#[test]
fn black_box_output_read_by_a_pass_gate() {
    let (flat, hier) = both(BOX_D, "blackbox = RX", "TOP", &["DT:DC"]);
    let has_xl = |v: &Vec<Vec<String>>| v.iter().any(|s| s.iter().any(|n| n.starts_with("XL/")));
    assert!(has_xl(&flat), "{flat:?}");
    assert!(has_xl(&hier), "{hier:?}");
}
