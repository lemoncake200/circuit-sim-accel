//! Cells without a definition: the tools stop and list them (`--check`), the
//! rules file says what each one is (`short` / `cut` / `switch` / `blackbox`),
//! and `--allow-undefined` reads the rest as black boxes. Flat and `--hier`
//! give the same latches.
use latchfind::{analysis, cache::CccCache, cdl, circuit::Circuit, cone::ConeState, config::Config, hier::Hier, latches};

/// The test netlists name their MOS models `nch*` / `pch*`: P / N comes only
/// from these model rules (sizes are never used).
#[allow(dead_code)]
fn models_parse(extra: &str) -> Result<Config, String> {
    Config::parse(&format!("nmos = nch.*\npmos = pch.*\n{extra}"))
}


const DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/netlists/");
const BASE: &str = "nmos = nch_.*\npmos = pch_.*\n";

/// Issue #61: a resistance switch cell (`X` resistors of an undefined model)
/// in the clock path. Which pins it joins is known only to the user.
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

/// A clock buffered through a cell whose definition is missing, at the top and
/// inside a wrapper.
const MISSING: &str = "\
.SUBCKT WRAP i o VDD VSS
XU i o VDD VSS CKBUF_MISSING
.ENDS
.SUBCKT TOP CK DIN Q Q2 VDD VSS
XB1 CK ckm VDD VSS INV
XU1 ckm ckx VDD VSS CKBUF_MISSING
XB2 ckx ckxb VDD VSS INV
XD DIN dd VDD VSS INV
XL dd Q ckx ckxb VDD VSS TGLAT
XW ckm cky VDD VSS WRAP
XB3 cky ckyb VDD VSS INV
XL2 dd Q2 cky ckyb VDD VSS TGLAT
.ENDS
";

/// A two-pin switch with no definition, on the clock; `SW` is its line tail.
fn switch_net(sw: &str) -> String {
    format!(
        "\
.SUBCKT TOP CK DIN Q VDD VSS
XB1 CK ckm VDD VSS INV
XS ckm ckr {sw}
XB2 ckr ckb VDD VSS INV
XB3 ckb ckbuf VDD VSS INV
XD DIN dd VDD VSS INV
XL dd Q ckbuf ckb VDD VSS TGLAT
.ENDS
"
    )
}

struct Run {
    lib: cdl::Library,
    cfg: Config,
}

fn parse(net: &str, rules: &str) -> Run {
    let texts = vec![std::fs::read_to_string(format!("{DIR}cells.cdl")).unwrap(), net.to_string()];
    let cfg = models_parse(rules).unwrap();
    Run { lib: cdl::parse_all(&texts, &cfg).unwrap(), cfg }
}

impl Run {
    fn undefined(&self) -> Vec<String> {
        self.lib.undefined_masters(Some("TOP"), &self.cfg).unwrap().into_iter().map(|u| u.master).collect()
    }
    /// (root, review codes) per latch, flat and `--hier`, sorted
    fn latches(&self) -> (Vec<(String, Vec<String>)>, Vec<(String, Vec<String>)>) {
        let clocks = vec!["CK".to_string()];
        let ckt = Circuit::build(self.lib.flatten(Some("TOP"), &self.cfg).unwrap(), &self.cfg);
        let rep = analysis::analyze(&ckt, &clocks).unwrap();
        let recs = latches::latches(&ckt, &rep, false);
        let mut flat: Vec<(String, Vec<String>)> = latches::to_jsonl(&ckt, &rep, &recs).lines().map(root_review).collect();
        let (mut cache, mut state) = (CccCache::default(), ConeState::default());
        let h = Hier::run(&self.lib, Some("TOP"), &self.cfg, &clocks, &mut cache, &mut state, false, false).unwrap();
        let mut buf = vec![];
        h.write_latches(&mut buf).unwrap();
        let mut hier: Vec<(String, Vec<String>)> = String::from_utf8(buf).unwrap().lines().map(root_review).collect();
        flat.sort();
        hier.sort();
        (flat, hier)
    }
    fn warnings(&self) -> String {
        self.lib.warnings.join("\n")
    }
}

/// `"root":"X"` and the `"review":[..]` codes of one JSON line.
fn root_review(l: &str) -> (String, Vec<String>) {
    let field = |k: &str| l.split(&format!("\"{k}\":")).nth(1).unwrap_or("").to_string();
    let root = field("root").trim_start_matches('"').split('"').next().unwrap_or("").to_string();
    let rv = field("review");
    let rv = rv.trim_start_matches('[').split(']').next().unwrap_or("");
    let codes = rv.split(',').map(|c| c.trim().trim_matches('"').to_string()).filter(|c| !c.is_empty()).collect();
    (root, codes)
}

fn same(r: &Run) -> Vec<(String, Vec<String>)> {
    let (f, h) = r.latches();
    assert_eq!(f, h, "flat vs --hier");
    f
}

#[test]
fn rsw_short_rule_joins_the_given_pins() {
    // the cell's contents (undefined resistors) are not used: t1 and t3 are one net
    let r = parse(RSW, &format!("{BASE}short:t1,t3 = RSW\n"));
    assert!(r.undefined().is_empty(), "{:?}", r.undefined());
    assert_eq!(same(&r), [("CK".to_string(), vec![])]);
    assert!(r.warnings().contains("custom cells read by rule: RSW short 1"), "{}", r.warnings());
    // the same by position
    let r = parse(RSW, &format!("{BASE}short:1,3 = RSW\n"));
    assert_eq!(same(&r), [("CK".to_string(), vec![])]);
    // without a rule the undefined resistors are listed for the user
    let r = parse(RSW, BASE);
    assert_eq!(r.undefined(), ["rppoly"]);
}

#[test]
fn cut_and_bad_pins() {
    let r = parse(RSW, &format!("{BASE}cut = RSW\n"));
    assert!(r.undefined().is_empty());
    assert!(same(&r).is_empty());
    // an unknown pin: the instance is kept as it was, and said so
    let r = parse(RSW, &format!("{BASE}short:t1,t9 = RSW\n"));
    assert!(r.warnings().contains("custom cell RSW: 1 instance(s) left as they were (no pin t9)"), "{}", r.warnings());
    assert!(models_parse("cut:1,2 = RSW\n").is_err());
}

#[test]
fn switch_by_resistance() {
    // two pins, said to be a switch: open at 10T or more, else a short
    for (tail, n) in [("EMS R=1", 1), ("EMS Rt=0.1", 1), ("EMS res=10T", 0), ("EMS resistance=2e13", 0)] {
        let r = parse(&switch_net(tail), &format!("{BASE}switch = EMS\n"));
        assert!(r.undefined().is_empty(), "{tail}");
        assert_eq!(same(&r).len(), n, "{tail}");
    }
    // without a rule: listed for the user (the line is not guessed to be a
    // switch); at 10T or more the element itself is listed (open or short?)
    assert_eq!(parse(&switch_net("EMS R=1"), BASE).undefined(), ["EMS"]);
    assert_eq!(parse(&switch_net("EMS R=10T"), BASE).undefined(), ["TOP/XS"]);
    assert!(parse(&switch_net("EMS R=10T"), &format!("{BASE}open_10t = TOP/XS\n")).undefined().is_empty());
    // three pins: say which two, the resistance from the line or the master's default
    let three = |tail: &str| switch_net(tail).replace("XS ckm ckr", "XS ckm ckr VSS");
    let r = parse(&three("EMSEL R=10T"), &format!("{BASE}switch:1,2 = EMSEL\n"));
    assert!(same(&r).is_empty());
    let r = parse(&three("EMSEL R=5"), &format!("{BASE}switch:1,2 = EMSEL\n"));
    assert_eq!(same(&r).len(), 1);
    let def = ".SUBCKT EMD a b c PARAM: r=1e14\n.ENDS\n";
    let r = parse(&format!("{def}{}", three("EMD")), &format!("{BASE}switch:a,b = EMD\n"));
    assert!(same(&r).is_empty(), "default 1e14: open");
    let r = parse(&format!("{def}{}", three("EMD r=1k")), &format!("{BASE}switch:a,b = EMD\n"));
    assert_eq!(same(&r).len(), 1, "line r=1k: short");
    // a switch over three pins without a pin list is refused, and said so
    let r = parse(&three("EMSEL R=5"), &format!("{BASE}switch = EMSEL\n"));
    assert!(r.warnings().contains("a switch needs two pins, 3 given"), "{}", r.warnings());
    assert_eq!(r.undefined(), ["EMSEL"]);
}

#[test]
fn missing_cell_is_listed_then_a_black_box_when_allowed() {
    let r = parse(MISSING, BASE);
    let u = r.lib.undefined_masters(Some("TOP"), &r.cfg).unwrap();
    assert_eq!(u.len(), 1);
    assert_eq!((u[0].master.as_str(), u[0].instances, &u[0].pins[..]), ("CKBUF_MISSING", 2, &[4][..]));
    let rep = cdl::undefined_report(&u);
    for k in ["# blackbox = CKBUF_MISSING", "# short:1,2 = CKBUF_MISSING", "# cut = CKBUF_MISSING", "--allow-undefined"] {
        assert!(rep.contains(k), "{k:?} in\n{rep}");
    }
    assert!(cdl::gate_undefined(&r.lib, Some("TOP"), &r.cfg, false).is_err());
    assert!(cdl::gate_undefined(&r.lib, Some("TOP"), &r.cfg, true).unwrap().is_some());
    // read as black boxes: the latches behind are low-confidence candidates
    let bb = |root: &str| (root.to_string(), vec!["blackbox_clock".to_string()]);
    assert_eq!(same(&r), [bb("BBOX_ckx"), bb("BBOX_cky")]);
    // a blackbox rule says the same on purpose: nothing left to ask
    let r = parse(MISSING, &format!("{BASE}blackbox = CKBUF_.*\n"));
    assert!(r.undefined().is_empty());
    assert_eq!(same(&r), [bb("BBOX_ckx"), bb("BBOX_cky")]);
    // the buffer is a wire as far as the clock goes
    let r = parse(MISSING, &format!("{BASE}short:1,2 = CKBUF_MISSING\n"));
    assert_eq!(same(&r), [("CK".to_string(), vec![]), ("CK".to_string(), vec![])]);
    // only cells under the top are listed
    let r = parse(&format!("{MISSING}.SUBCKT UNUSED a\nXN a NOT_USED_HERE\n.ENDS\n"), BASE);
    assert_eq!(r.undefined(), ["CKBUF_MISSING"]);
}

#[test]
fn cli_stops_on_undefined_cells() {
    let dir = std::env::temp_dir().join(format!("lf_custom_cells_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let net = dir.join("missing.cdl");
    std::fs::write(&net, MISSING).unwrap();
    let rules = dir.join("rules.cfg");
    std::fs::write(&rules, format!("nmos = nch.*\npmos = pch.*\n{BASE}")).unwrap();
    let cells = format!("{DIR}cells.cdl");
    let run = |extra: &[&str]| {
        let mut c = std::process::Command::new(env!("CARGO_BIN_EXE_latchfind"));
        c.arg(&cells).arg(&net).args(["--top", "TOP", "--config"]).arg(&rules).args(extra);
        c.output().unwrap()
    };
    let o = run(&["--clock", "CK", "--latches", "-"]);
    assert_eq!(o.status.code(), Some(3));
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(err.contains("stopped before the analysis") && err.contains("# blackbox = CKBUF_MISSING"), "{err}");
    assert!(o.stdout.is_empty());
    let o = run(&["--check"]);
    assert_eq!(o.status.code(), Some(3));
    assert!(String::from_utf8_lossy(&o.stdout).contains("CKBUF_MISSING"));
    let o = run(&["--clock", "CK", "--latches", "-", "--allow-undefined"]);
    assert_eq!(o.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&o.stdout).lines().count(), 2);
    std::fs::write(&rules, format!("nmos = nch.*\npmos = pch.*\n{BASE}blackbox = CKBUF_MISSING\n")).unwrap();
    let o = run(&["--check"]);
    assert_eq!(o.status.code(), Some(0));
    // R1: a MOS model that neither rule matches stops the run too
    std::fs::write(&rules, format!("nmos = nch.*\n{BASE}blackbox = CKBUF_MISSING\n")).unwrap();
    let o = run(&["--clock", "CK", "--latches", "-"]);
    assert_eq!(o.status.code(), Some(3));
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(err.contains("neither the `nmos` nor the `pmos` rule matches") && err.contains("# pmos = pch"), "{err}");
    let _ = std::fs::remove_dir_all(&dir);
}
