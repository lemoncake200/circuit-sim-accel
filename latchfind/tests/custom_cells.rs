//! Cells without a definition: the tools stop and list them (`--check`), the
//! user says what each one is in the rules file (`cell NAME = ` a boolean
//! expression, `open` or `short`), elements of 10T or more are decided by
//! `open_10t` / `short_10t`, and `--allow-undefined` reads the rest as black
//! boxes. Flat and `--hier` give the same latches.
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

/// The clock gated by an undefined two-input cell (`EN` a static input).
const GATED: &str = "\
.SUBCKT TOP CK EN DIN Q VDD VSS
XB1 CK ckm VDD VSS INV
XG ckm EN ckg VDD VSS GATE_MISSING
XB2 ckg ckb VDD VSS INV
XD DIN dd VDD VSS INV
XL dd Q ckg ckb VDD VSS TGLAT
.ENDS
";

/// A latch that exists only as an undefined cell, written by the user as an
/// expression with its own output in it.
const DLATCH: &str = "\
.SUBCKT TOP CK DIN Q VDD VSS
XB1 CK ckm VDD VSS INV
XB2 ckm ckb VDD VSS INV
XL DIN ckb Q VDD VSS DLAT_MISSING
.ENDS
";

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
    let r = parse(RSW, &format!("{BASE}cell RSW = (T1 T2 T3) short T1 T3\n"));
    assert!(r.undefined().is_empty(), "{:?}", r.undefined());
    assert_eq!(same(&r), [("CK".to_string(), vec![])]);
    assert!(r.warnings().contains("cells read by cell rule: RSW short 1"), "{}", r.warnings());
    // the same by position, without a pin list
    let r = parse(RSW, &format!("{BASE}cell RSW = short 1 3\n"));
    assert_eq!(same(&r), [("CK".to_string(), vec![])]);
    // without a rule the undefined resistors are listed for the user
    let r = parse(RSW, BASE);
    assert_eq!(r.undefined(), ["rppoly"]);
}

#[test]
fn open_and_bad_rules() {
    let r = parse(RSW, &format!("{BASE}cell RSW = open\n"));
    assert!(r.undefined().is_empty());
    assert!(same(&r).is_empty());
    // a pin list of another length: the instance is kept as it was, and said so
    let r = parse(RSW, &format!("{BASE}cell RSW = (A B) short\n"));
    assert!(r.warnings().contains("cell rule for RSW: 1 instance(s) left as they were (the rule names 2 pin(s), the line has 3)"), "{}", r.warnings());
    // a position past the line
    let r = parse(RSW, &format!("{BASE}cell RSW = short 1 4\n"));
    assert!(r.warnings().contains("short names pin 4, the line has 3"), "{}", r.warnings());
    // the template rules are gone: the error says what to write instead
    for old in ["short:t1,t3 = RSW", "cut = RSW", "switch = EMS", "switch:1,2 = EMSEL", "short = RSW"] {
        let e = models_parse(old).unwrap_err();
        assert!(e.contains("replaced by `cell NAME = ...`"), "{old}: {e}");
    }
    for bad in ["cell RSW = (A B C) Y = A", "cell RSW = Y = A", "cell RSW = (A A) open", "cell RSW = (A B) short A", "cell RSW = maybe", "cell ( = open"] {
        assert!(models_parse(bad).is_err(), "{bad}");
    }
}

#[test]
fn expression_cells() {
    // the missing clock buffer as an expression: the clock passes as through any buffer
    let r = parse(MISSING, &format!("{BASE}cell CKBUF_MISSING = (A Y VP VN) Y = A\n"));
    assert!(r.undefined().is_empty(), "{:?}", r.undefined());
    assert_eq!(same(&r), [("CK".to_string(), vec![]), ("CK".to_string(), vec![])]);
    assert!(r.warnings().contains("cells read by cell rule: CKBUF_MISSING expression 2"), "{}", r.warnings());
    // the same written as two inversions, and as a xor with 0
    for e in ["Y = !!A", "Y = A ^ 0"] {
        let r = parse(MISSING, &format!("{BASE}cell CKBUF_MISSING = (A Y VP VN) {e}\n"));
        assert_eq!(same(&r), [("CK".to_string(), vec![]), ("CK".to_string(), vec![])], "{e}");
    }
    // a constant output: the clock stops there, no latch is clocked
    let r = parse(MISSING, &format!("{BASE}cell CKBUF_MISSING = (A Y VP VN) Y = 0\n"));
    assert!(same(&r).is_empty());
    // a clock gate: the gated clock is still the clock
    for e in ["Y = !(A & B)", "Y = A & B", "Y = !(A | B)"] {
        let r = parse(GATED, &format!("{BASE}cell GATE_MISSING = (A B Y VP VN) {e}\n"));
        assert!(r.undefined().is_empty());
        assert_eq!(same(&r), [("CK".to_string(), vec![])], "{e}");
    }
    // a xor: EN decides the clock's polarity, so the latch's phase is unknown
    // (its ctrl nets still come from CK)
    let r = parse(GATED, &format!("{BASE}cell GATE_MISSING = (A B Y VP VN) Y = A ^ B\n"));
    assert_eq!(same(&r).len(), 1);
    // without a rule the gate is listed, with a stub asking for an expression
    let r = parse(GATED, BASE);
    assert_eq!(r.undefined(), ["GATE_MISSING"]);
}

#[test]
fn latch_written_as_an_expression() {
    // Q = D when E, else Q: the generated gate holds Q through its own output
    let r = parse(DLATCH, &format!("{BASE}cell DLAT_MISSING = (D E Q VP VN) Q = D & E | Q & !E\n"));
    assert!(r.undefined().is_empty());
    let l = same(&r);
    assert_eq!(l.len(), 1, "{l:?}");
    assert_eq!(l[0].0, "CK");
}

#[test]
fn elements_of_10t_are_decided_by_open_10t_and_short_10t() {
    // a cell rule makes an instance short, whatever its resistance below 10T
    let r = parse(&switch_net("EMS R=1"), &format!("{BASE}cell EMS = short\n"));
    assert!(r.undefined().is_empty());
    assert_eq!(same(&r).len(), 1);
    // without a rule: listed for the user (the line is not guessed to be a
    // switch); at 10T or more the element itself is listed (open or short?)
    assert_eq!(parse(&switch_net("EMS R=1"), BASE).undefined(), ["EMS"]);
    assert_eq!(parse(&switch_net("EMS R=10T"), BASE).undefined(), ["TOP/XS"]);
    // its cell rule does not decide it: only open_10t / short_10t do
    assert_eq!(parse(&switch_net("EMS R=10T"), &format!("{BASE}cell EMS = short\n")).undefined(), ["TOP/XS"]);
    for (tail, rule, n) in [("EMS R=10T", "open_10t = TOP/XS", 0), ("EMS res=2e13", "short_10t = TOP/XS", 1), ("EMS Rt=20T", "open_10t = TOP/X.*", 0)] {
        let r = parse(&switch_net(tail), &format!("{BASE}{rule}\n"));
        assert!(r.undefined().is_empty(), "{tail} {rule}: {:?}", r.undefined());
        assert_eq!(same(&r).len(), n, "{tail} {rule}");
    }
    // three pins: short_10t joins the first two
    let three = |tail: &str| switch_net(tail).replace("XS ckm ckr", "XS ckm ckr VSS");
    let r = parse(&three("EMSEL R=10T"), &format!("{BASE}short_10t = TOP/XS\n"));
    assert_eq!(same(&r).len(), 1);
    // both rules on one element is an error
    let texts = vec![std::fs::read_to_string(format!("{DIR}cells.cdl")).unwrap(), switch_net("EMS R=10T")];
    let cfg = models_parse("open_10t = TOP/XS\nshort_10t = TOP/.*\n").unwrap();
    assert!(cdl::parse_all(&texts, &cfg).is_err());
}

#[test]
fn missing_cell_is_listed_then_a_black_box_when_allowed() {
    let r = parse(MISSING, BASE);
    let u = r.lib.undefined_masters(Some("TOP"), &r.cfg).unwrap();
    assert_eq!(u.len(), 1);
    assert_eq!((u[0].master.as_str(), u[0].instances, &u[0].pins[..]), ("CKBUF_MISSING", 2, &[4][..]));
    let rep = cdl::undefined_report(&u);
    for k in ["# cell CKBUF_MISSING = (P1 P2 P3 P4) OUT = ...", "# cell CKBUF_MISSING = open", "# cell CKBUF_MISSING = short", "--allow-undefined"] {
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
    let r = parse(MISSING, &format!("{BASE}cell CKBUF_MISSING = short 1 2\n"));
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
    assert!(err.contains("stopped before the analysis") && err.contains("# cell CKBUF_MISSING = (P1 P2 P3 P4) OUT = ..."), "{err}");
    assert!(o.stdout.is_empty());
    let o = run(&["--check"]);
    assert_eq!(o.status.code(), Some(3));
    assert!(String::from_utf8_lossy(&o.stdout).contains("CKBUF_MISSING"));
    let o = run(&["--clock", "CK", "--latches", "-", "--allow-undefined"]);
    assert_eq!(o.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&o.stdout).lines().count(), 2);
    std::fs::write(&rules, format!("nmos = nch.*\npmos = pch.*\n{BASE}cell CKBUF_MISSING = (A Y VP VN) Y = A\n")).unwrap();
    let o = run(&["--check"]);
    assert_eq!(o.status.code(), Some(0));
    // R1: a MOS model that neither rule matches stops the run too
    std::fs::write(&rules, format!("nmos = nch.*\n{BASE}cell CKBUF_MISSING = open\n")).unwrap();
    let o = run(&["--clock", "CK", "--latches", "-"]);
    assert_eq!(o.status.code(), Some(3));
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(err.contains("neither the `nmos` nor the `pmos` rule matches") && err.contains("# pmos = pch"), "{err}");
    let _ = std::fs::remove_dir_all(&dir);
}
