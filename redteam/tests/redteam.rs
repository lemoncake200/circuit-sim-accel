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
