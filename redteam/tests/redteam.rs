//! Every case must match its declared status: `Pass` cases pass, `Known` cases
//! still fail (when one starts passing, flip it to `Pass`).
use redteam::{cases, run_case, Outcome, Status};

#[test]
fn all_cases_match_status() {
    let mut bad = vec![];
    for c in cases::all() {
        let o = run_case(&c);
        match (c.status, &o) {
            (Status::Pass, Outcome::Pass) => {}
            (Status::Known(_), Outcome::Fail(_) | Outcome::Error(_)) => {}
            (Status::Pass, other) => bad.push(format!("{}: expected pass, got {other:?}", c.name)),
            (Status::Known(r), Outcome::Pass) => bad.push(format!("{}: known weakness now passes ({r}); flip it to Pass", c.name)),
        }
    }
    assert!(bad.is_empty(), "\n{}", bad.join("\n"));
}

/// Cases where `--cone` still misses a latch the full flattening finds, with
/// the reason. A fix makes the test fail here: remove the entry.
const CONE_KNOWN: &[(&str, &str)] = &[
];

/// `--cone` must find every latch the full flattening finds (no false negatives).
#[test]
fn cone_matches_full() {
    let mut bad = vec![];
    for c in redteam::cases::all() {
        let known = CONE_KNOWN.iter().any(|k| k.0 == c.name);
        match redteam::cone_misses(c.top, c.clocks, c.rules) {
            Ok(m) if m.is_empty() && known => bad.push(format!("{}: cone now finds every latch, remove it from CONE_KNOWN", c.name)),
            Ok(m) if m.is_empty() || known => {}
            Ok(m) => bad.push(format!("{}: cone misses {:?}", c.name, m)),
            Err(e) => bad.push(format!("{}: error {e}", c.name)),
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// Cone size: K_UNCLOCKED is one DFF on CK beside 20 unclocked SR latches and 5
/// free rings. The SR latches are even loops (no clock); the rings are odd but no
/// clock reaches them (latchfind makes no root for them either). All 25 stay closed.
#[test]
fn cone_leaves_unclocked_logic_closed() {
    let (opened, closed) = redteam::cone_stats("K_UNCLOCKED", &["CK"]).unwrap();
    assert_eq!(closed, 25, "K_UNCLOCKED: cone opened {opened} instances, left {closed} closed");
}

/// Cases where `--hier` differs from the full flattening, with the reason.
const HIER_KNOWN: &[(&str, &str)] = &[
];

/// `--hier` must give the same latch list as the full flattening.
#[test]
fn hier_matches_full() {
    let mut bad = vec![];
    for c in redteam::cases::all() {
        let known = HIER_KNOWN.iter().any(|k| k.0 == c.name);
        match redteam::hier_diff(c.top, c.clocks, c.rules) {
            Ok((m, e)) if m.is_empty() && e.is_empty() && known => bad.push(format!("{}: hier now matches, remove it from HIER_KNOWN", c.name)),
            Ok((m, e)) if (m.is_empty() && e.is_empty()) || known => {}
            Ok((m, e)) => bad.push(format!("{}:\n  missing {m:#?}\n  extra {e:#?}", c.name)),
            Err(e) => bad.push(format!("{}: error {e}", c.name)),
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// Hierarchy-split variants whose `--hier` result still differs from the flat
/// original, with the reason. A fix makes the test fail here: remove the entry.
const SPLIT_KNOWN: &[(&str, &str, &str)] = &[
    ("redteam/div2_async_reset", "loop2", "divider with async reset alone in a cell: review gets undetermined_loop"),
    ("redteam/glitch_free_clock_switch", "loop2", "same divider (async reset) alone in a cell: review undetermined_loop"),
    ("redteam/cml_divider", "loop2", "CML divider whose clock complement is made outside its cell: holds state for every clock-consistent vector, no OSC root"),
    ("redteam/quadrature_pulse", "loop2", "P = J0 & !J1 of a Johnson divider: the DIV root's phase reference is one loop net picked by net order (flat changes too)"),
    ("redteam/ring_big_delay_cell", "loop2", "pulsefind --hier: latch on a free ring (no clock) in a cell"),
    ("redteam/oneshot_xor_13_static", "loop2", "sampled window (13 inputs): the sample depends on net order (flat changes too)"),
    ("latchfind/t_cone_loops.cdl", "loop2", "pulsefind --hier lists a latch on a free ring that flat pulsefind does not"),
    ("latchfind/t_cone_loops.cdl", "rand1", "same"),
    ("redteam/ring11_free", "rand1", "pulsefind --hier: latch on a free ring (no clock) in cells"),
    ("redteam/tspc_ff", "ccc", "TSPC with every stage its own cell: the dynamic latch needs the precharge stage beside it"),
];

/// Sources whose flat run cannot be regrouped (black box: the clock is a box pin).
const SPLIT_SKIP: &[&str] = &["redteam/blackboxed_pll_declared"];

/// The same transistors regrouped into generated cells at other boundaries
/// (each gate a cell, each storage loop a two-level cell, random two-level
/// groupings): `--hier` must find what the flat run finds (latchfind latches
/// apart from `out`, pulsefind latches). `cargo run --bin split` runs all
/// strategies.
#[test]
fn hier_split_matches_full() {
    let strategies = ["ccc", "loop2", "rand1"];
    let srcs: Vec<redteam::split::Src> = redteam::split::sources().into_iter().filter(|s| !SPLIT_SKIP.contains(&s.label.as_str())).collect();
    let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(2).min(8);
    let bad = std::sync::Mutex::new(vec![]);
    std::thread::scope(|sc| {
        for t in 0..threads {
            let (srcs, bad) = (&srcs, &bad);
            sc.spawn(move || {
                for s in srcs.iter().skip(t).step_by(threads) {
                    match redteam::split::check(s, &strategies) {
                        Err(e) => bad.lock().unwrap().push(format!("{}: error {e}", s.label)),
                        Ok(ds) => {
                            for d in ds {
                                let differs = !(d.lf_missing.is_empty() && d.lf_extra.is_empty() && d.pf_missing.is_empty() && d.pf_extra.is_empty());
                                let known = SPLIT_KNOWN.iter().any(|k| k.0 == s.label && k.1 == d.strategy);
                                if differs && !known {
                                    bad.lock().unwrap().push(format!(
                                        "{} [{}]: lf missing {:?} extra {:?}; pf missing {:?} extra {:?}",
                                        s.label, d.strategy, d.lf_missing, d.lf_extra, d.pf_missing, d.pf_extra
                                    ));
                                } else if !differs && known {
                                    bad.lock().unwrap().push(format!("{} [{}]: now matches, remove it from SPLIT_KNOWN", s.label, d.strategy));
                                }
                            }
                        }
                    }
                }
            });
        }
    });
    let bad = bad.into_inner().unwrap();
    assert!(bad.is_empty(), "\n{}", bad.join("\n"));
}
