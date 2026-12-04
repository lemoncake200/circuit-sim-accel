//! End to end: latchfind on a hierarchical netlist -> review file entries.
use latchfind::analysis::analyze;
use latchfind::{cdl, circuit::Circuit, config::Config, latches};
use skillview::{render, Exporter, Obj};

fn circuit() -> Circuit {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/netlists/");
    let texts = ["cells.cdl", "t_hier.cdl"]
        .map(|f| std::fs::read_to_string(format!("{dir}{f}")).unwrap())
        .to_vec();
    let cfg = Config::parse("nmos = nch\npmos = pch\n").unwrap();
    Circuit::build(cdl::load(&texts, Some("TOP"), &cfg).unwrap(), &cfg)
}

#[test]
fn latch_items_are_shown_in_the_latch_cell() {
    let ckt = circuit();
    let rep = analyze(&ckt, &["CK".to_string()]).unwrap();
    let jsonl = latches::to_jsonl(&ckt, &rep, &latches::latches(&ckt, &rep, false));
    let mut ex = Exporter::new(&ckt.flat);
    let items = ex.latchfind_items(&jsonl).unwrap();
    assert!(ex.unknown.is_empty(), "{:?}", ex.unknown);
    assert_eq!(items.len(), 2);
    let master = items
        .iter()
        .find(|i| i.entries.iter().any(|e| e.flat == "XDF/XM/n1"))
        .unwrap();
    // opened first: the TGLAT instance holding the storage devices
    assert_eq!(master.cells(), vec!["XDF/XM"]);
    assert_eq!(master.root, "CK");
    // storage nets are local nets of the latch cell
    assert_eq!(master.find("storage", "n1").unwrap().obj, Obj::Net);
    // ctrl nets spelled one level up (XDF/ckb, XDF/cki) are shown at the pins they enter through
    assert_eq!(master.find("ctrl", "ck").unwrap().flat, "XDF/ckb");
    assert_eq!(master.find("ctrl", "ckb").unwrap().flat, "XDF/cki");
    // data spelled at the top (dd) enters through pin d
    assert_eq!(master.find("data", "d").unwrap().flat, "dd");
    // storage devices: transistors of the cell and the child inverter instance
    for d in ["MN1", "MP1", "MP3", "MN3", "XI1"] {
        assert!(master.find("dev", d).is_some(), "missing device {d}");
    }
    let slave = items
        .iter()
        .find(|i| i.entries.iter().any(|e| e.flat == "XDF/XS/n1"))
        .unwrap();
    assert_eq!(slave.cells(), vec!["XDF/XS"]);
    assert_eq!(slave.find("out", "q").unwrap().flat, "Q0");
    assert_eq!(slave.find("data", "d").unwrap().flat, "XDF/qm");

    let txt = render(&items, Some("TOP"));
    let lines: Vec<&str> = txt.lines().collect();
    assert_eq!(lines[0], "#skillview\t1\tTOP");
    for l in &lines[1..] {
        let f: Vec<&str> = l.split('\t').collect();
        match f[0] {
            "I" => assert_eq!(f.len(), 6, "{l}"),
            "H" => assert_eq!(f.len(), 7, "{l}"),
            _ => panic!("bad record {l}"),
        }
        assert!(f.iter().all(|x| !x.is_empty()), "empty field in {l}");
    }
    assert!(
        txt.contains("H\t1\tXDF/XM\tctrl\tN\tck\tXDF/ckb\n")
            || txt.contains("H\t0\tXDF/XM\tctrl\tN\tck\tXDF/ckb\n")
    );
}

#[test]
fn clock_tree_item_lists_nets_at_their_own_cells() {
    let ckt = circuit();
    let rep = analyze(&ckt, &["CK".to_string()]).unwrap();
    let jsonl = latches::to_jsonl(&ckt, &rep, &latches::latches(&ckt, &rep, false));
    let mut ex = Exporter::new(&ckt.flat);
    let lat = ex.latchfind_items(&jsonl).unwrap();
    let clk = ex.clock_items(&rep, &lat);
    let ck = clk.iter().find(|i| i.name == "CK").unwrap();
    let has = |cell: &str, role: &str, local: &str| {
        ck.entries
            .iter()
            .any(|e| e.cell == cell && e.role == role && e.local == local)
    };
    assert!(has("", "clk", "CK"));
    assert!(has("", "clk", "ckt"), "{:#?}", ck.entries);
    assert!(has("XCK", "clkb", "ab"));
    assert!(has("XDF", "clkb", "ckb"));
    assert!(has("XDF/XM", "storage", "n1"));
    assert!(ck.summary.contains("2 latches"), "{}", ck.summary);
    // top cell group comes first
    assert_eq!(ck.cells()[0], "");
}

#[test]
fn pulsefind_records() {
    let ckt = circuit();
    let mut ex = Exporter::new(&ckt.flat);
    let text = r#"{"type":"root","name":"CK","kind":"top_clock"}
{"type":"root","name":"PULSE0","kind":"pulse_generator","net":"XDF/cki","from_clock":true,"source":"CK","stem":"ckt","stem_stage":0,"confidence":"high","condition":null,"detail":"x","pulses":[]}
{"type":"latch","id":0,"class":"TransparentLatch","root":"PULSE0","transparent_when":1,"transparent_during_pulse":true,"ctrl":[{"net":"XDF/cki","root":"PULSE0","phase":"+"}],"input":["XDF/qm"],"input_is_clock":false,"storage":["XDF/XS/n1","XDF/XS/n2"],"out":["XDF/XS/n2"],"review":["narrow_pulse"]}
{"type":"finding","kind":"asymmetric_delay","net":"XCK/ab","confidence":"low","detail":"y"}
"#;
    let (items, roots) = ex.pulsefind_items(text).unwrap();
    assert!(ex.unknown.is_empty(), "{:?}", ex.unknown);
    assert_eq!(
        roots,
        vec![("PULSE0".into(), "XDF/cki".into(), "pulse_generator".into())]
    );
    let p = items.iter().find(|i| i.kind == "pulse").unwrap();
    assert_eq!(p.find("pulse", "cki").unwrap().cell, "XDF");
    assert_eq!(p.find("stem", "ckt").unwrap().cell, "");
    assert!(p.find("storage", "n1").is_some());
    let l = items.iter().find(|i| i.kind == "latch").unwrap();
    assert_eq!(l.name, "P0");
    assert_eq!(l.tags, vec!["narrow_pulse".to_string()]);
    assert_eq!(l.find("ctrl", "ck").unwrap().flat, "XDF/cki");
    assert!(l.summary.contains("during the pulse"));
    let f = items.iter().find(|i| i.kind == "finding").unwrap();
    assert_eq!(
        (f.entries[0].cell.as_str(), f.entries[0].local.as_str()),
        ("XCK", "ab")
    );
}

#[test]
fn unknown_names_are_reported_not_fatal() {
    let ckt = circuit();
    let mut ex = Exporter::new(&ckt.flat);
    let items = ex
        .latchfind_items(
            r#"{"class":"X","root":"CK","ctrl":[],"data":[],"storage":["XQ/zz"],"out":[]}"#,
        )
        .unwrap();
    assert_eq!(ex.unknown, vec!["XQ/zz".to_string()]);
    assert_eq!(items[0].cells(), vec!["XQ"]);
}
