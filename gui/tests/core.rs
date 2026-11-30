//! Headless tests of the GUI core: analysis session + AMS generation with the example env.
use std::path::Path;

use mlsgui::ams::{self, Env, Plan};
use mlsgui::session::{AnalyzeRequest, Session};

fn netlist(name: &str) -> String {
    format!(
        "{}/../latchfind/tests/netlists/{name}",
        env!("CARGO_MANIFEST_DIR")
    )
}

fn tglat() -> Session {
    Session::analyze(AnalyzeRequest {
        netlists: vec![netlist("cells.cdl"), netlist("t_tglat.cdl")],
        top: "TOP".into(),
        clocks: vec!["CK".into()],
        rules: String::new(),
    })
    .unwrap()
}

#[test]
fn analyze_lists_instances_and_latch() {
    let s = tglat();
    assert!(
        s.summary.instances.iter().any(|i| i == "XL"),
        "{:?}",
        s.summary.instances
    );
    let l = s
        .summary
        .latches
        .iter()
        .find(|l| l.instance == "XL")
        .expect("latch in XL");
    assert!(l.class.starts_with("TransparentLatch(CK="), "{}", l.class);
    assert_eq!(s.summary.clock_roots, vec!["CK".to_string()]);
}

#[test]
fn analyze_reports_errors() {
    assert!(Session::analyze(AnalyzeRequest::default()).is_err());
    let r = Session::analyze(AnalyzeRequest {
        netlists: vec!["/nonexistent.cdl".into()],
        clocks: vec!["CK".into()],
        ..Default::default()
    });
    assert!(r.unwrap_err().contains("/nonexistent.cdl"));
}

#[test]
fn generate_with_example_env() {
    let s = tglat();
    let latch = s
        .summary
        .latches
        .iter()
        .find(|l| l.instance == "XL")
        .unwrap()
        .id
        .clone();
    let env = Env::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("env/example")).unwrap();
    let out = std::env::temp_dir().join(format!("mlsgui-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&out);

    let plan = Plan {
        target: "XD".into(),
        latches_before: vec![],
        latches_after: vec![latch.clone()],
    };
    let files = ams::generate(&plan, &s, &env, &out).unwrap();
    assert_eq!(files.len(), 1 + env.config.templates.len());

    let part = std::fs::read_to_string(out.join("partition.txt")).unwrap();
    assert!(part.contains("target (analog): XD"), "{part}");
    assert!(
        part.contains(&format!("latches after  : {latch}")),
        "{part}"
    );
    let plan_json: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(out.join("plan.json")).unwrap()).unwrap();
    assert_eq!(plan_json["plan"]["target"], "XD");

    // validation
    let bad = Plan {
        target: "NOPE".into(),
        ..Default::default()
    };
    assert!(ams::generate(&bad, &s, &env, &out).is_err());
    let both = Plan {
        target: "XD".into(),
        latches_before: vec![latch.clone()],
        latches_after: vec![latch],
    };
    assert!(ams::generate(&both, &s, &env, &out)
        .unwrap_err()
        .contains("both"));
    let _ = std::fs::remove_dir_all(&out);
}
