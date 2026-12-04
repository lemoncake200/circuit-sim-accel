//! Margin-point file (`skillview --margins`): rows per (data input, ctrl net),
//! named without flattening the netlist. The names must agree with the review
//! file's projection, which works on the full flatten.
use latchfind::analysis::analyze;
use latchfind::{cdl, circuit::Circuit, config::Config, latches};
use skillview::margin::{render, Levels, HEADER};
use skillview::{Exporter, Obj};

fn netlists(dir: &str, files: &[&str]) -> Vec<String> {
    files
        .iter()
        .map(|f| std::fs::read_to_string(format!("{dir}{f}")).unwrap())
        .collect()
}

#[test]
fn rows_of_a_hierarchical_dff() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/netlists/");
    let texts = netlists(dir, &["cells.cdl", "t_hier.cdl"]);
    let cfg = Config::default();
    let lib = cdl::parse_all(&texts, &cfg).unwrap();
    // pulsefind --hier output for this netlist (field "input", "phase")
    let jsonl = r#"{"type":"root","name":"CK","kind":"top_clock"}
{"type":"latch","id":0,"class":"TransparentLatch","root":"CK","transparent_when":0,"ctrl":[{"net":"XDF/ckb","root":"CK","phase":"-"},{"net":"XDF/cki","root":"CK","phase":"+"}],"input":["dd"],"storage":["XDF/XM/n1","XDF/XM/n2"],"out":["XDF/qm"],"review":[]}
{"type":"latch","id":7,"class":"TransparentLatch","root":"CK","ctrl":[{"net":"XDF/cki","root":"CK","phase":null}],"input":[],"storage":["XDF/XS/n1","XDF/XS/n2"],"out":["Q0"],"review":["dynamic_ctrl"]}
"#;
    let mut lv = Levels::new(&lib, &cfg, Some("TOP")).unwrap();
    let rows = lv.rows(jsonl).unwrap();
    assert_eq!(lv.unknown, 0);
    assert_eq!(rows.len(), 3);
    let r = &rows[0];
    assert_eq!((r.latch.as_str(), r.cell.as_str()), ("P0", "XDF/XM"));
    // data spelled at the top enters the latch cell through pin d; ctrl XDF/ckb through pin ck
    assert_eq!(
        (r.data_cell.as_str(), r.data.as_str(), r.data_flat.as_str()),
        ("XDF/XM", "d", "dd")
    );
    assert_eq!(
        (r.ctrl.as_str(), r.ctrl_phase.as_str(), r.ctrl_flat.as_str()),
        ("ck", "-", "XDF/ckb")
    );
    assert_eq!(
        (rows[1].ctrl.as_str(), rows[1].ctrl_phase.as_str()),
        ("ckb", "+")
    );
    // a latch without an input is kept, marked no_input
    let r = &rows[2];
    assert_eq!(
        (
            r.latch.as_str(),
            r.cell.as_str(),
            r.data.as_str(),
            r.ctrl.as_str(),
            r.ctrl_phase.as_str()
        ),
        ("P7", "XDF/XS", "", "ck", "?")
    );
    assert_eq!(r.review, vec!["dynamic_ctrl", "no_input"]);

    let txt = render(&rows, Some("TOP"));
    let lines: Vec<&str> = txt.lines().collect();
    assert_eq!(lines[0], "#csamargin\t1\tTOP");
    assert_eq!(lines[1], HEADER);
    let ncol = HEADER.split('\t').count();
    for l in &lines[2..] {
        let f: Vec<&str> = l.split('\t').collect();
        assert_eq!(f.len(), ncol, "{l}");
        assert_eq!(f[0], "M");
        assert!(f.iter().all(|x| !x.is_empty()), "empty field in {l}");
    }
    assert_eq!(lines[4], "M\t2\tP7\tTransparentLatch\tCK\tXDF/XS\tXDF/XS\t-\tXDF/XS\tck\tCK\t?\t-\tXDF/cki\tdynamic_ctrl,no_input");
}

/// Same latch cell and same data / ctrl names as the review file (full flatten)
/// on every latch of the hierarchical test netlists.
#[test]
fn margin_names_match_the_flat_review_projection() {
    let lf = concat!(env!("CARGO_MANIFEST_DIR"), "/../latchfind/tests/netlists/");
    let sv = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/netlists/");
    let plain = Config::default();
    let chip = Config::parse("supply = V.*\nnmos = nch.*\npmos = pch.*\n").unwrap();
    let cases: Vec<(Vec<String>, &str, &Config, Vec<&str>)> = vec![
        (
            netlists(sv, &["cells.cdl", "t_hier.cdl"]),
            "TOP",
            &plain,
            vec!["CK"],
        ),
        (
            netlists(lf, &["cells.cdl", "t_hier_deep.cdl"]),
            "TOP",
            &plain,
            vec!["CK"],
        ),
        (
            netlists(lf, &["cells.cdl", "t_jam_cells.cdl"]),
            "TOP",
            &plain,
            vec!["CK"],
        ),
        (
            netlists(lf, &["cells.cdl", "t_mixchain.cdl"]),
            "TOP",
            &plain,
            vec!["CK", "WCK"],
        ),
        (
            netlists(lf, &["cells.cdl", "t_multi.cdl"]),
            "TOP",
            &plain,
            vec!["CK", "WCK"],
        ),
        (
            netlists(lf, &["t_chip_small.cdl"]),
            "CHIP",
            &chip,
            vec!["CK", "WCK"],
        ),
    ];
    let mut checked = 0;
    let mut bad = vec![];
    for (texts, top, cfg, clocks) in &cases {
        let clocks: Vec<String> = clocks.iter().map(|c| c.to_string()).collect();
        let lib = cdl::parse_all(texts, cfg).unwrap();
        let ckt = Circuit::build(lib.flatten(Some(top), cfg).unwrap(), cfg);
        let rep = analyze(&ckt, &clocks).unwrap();
        let jsonl = latches::to_jsonl(&ckt, &rep, &latches::latches(&ckt, &rep, false));
        let mut ex = Exporter::new(&ckt.flat);
        let items = ex.latchfind_items(&jsonl).unwrap();
        let mut lv = Levels::new(&lib, cfg, Some(top)).unwrap();
        let rows = lv.rows(&jsonl).unwrap();
        assert_eq!(lv.unknown, 0, "{top}");
        for it in &items {
            let mine: Vec<_> = rows.iter().filter(|r| r.latch == it.name).collect();
            assert!(!mine.is_empty(), "{} has no rows", it.name);
            for r in mine {
                checked += 1;
                let flat_cell = it.cells()[0];
                if r.cell != flat_cell {
                    bad.push(format!(
                        "{top} {}: latch cell {} vs review {}",
                        it.name, r.cell, flat_cell
                    ));
                    continue;
                }
                for (role, cell, local, fl) in [
                    ("data", &r.data_cell, &r.data, &r.data_flat),
                    ("ctrl", &r.ctrl_cell, &r.ctrl, &r.ctrl_flat),
                ] {
                    if fl.is_empty() {
                        continue;
                    }
                    let e = it
                        .entries
                        .iter()
                        .find(|e| e.role == role && &e.flat == fl)
                        .unwrap();
                    // the review shows a net inside a child cell as that instance; the
                    // margin file names the net at its own cell instead
                    let want = match e.obj {
                        Obj::Net => (e.cell.clone(), e.local.clone()),
                        Obj::Inst => (
                            fl.rsplit_once('/').map(|x| x.0).unwrap_or("").to_string(),
                            fl.rsplit('/').next().unwrap().to_string(),
                        ),
                    };
                    if (cell.clone(), local.clone()) != want {
                        bad.push(format!(
                            "{top} {} {role} {fl}: ({cell} {local}) vs review {want:?}",
                            it.name
                        ));
                    }
                }
            }
        }
    }
    assert!(
        bad.is_empty(),
        "{} of {checked} rows differ:\n{}",
        bad.len(),
        bad.join("\n")
    );
    assert!(checked > 1000, "{checked} rows");
}
