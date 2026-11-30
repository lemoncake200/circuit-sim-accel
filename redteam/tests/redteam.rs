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
