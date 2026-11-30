//! Run every red-team case and print one line per case (or a Markdown table with --md).
use redteam::{cases, run_case, Outcome, Status};

fn main() {
    let md = std::env::args().any(|a| a == "--md");
    let filter: Option<String> = std::env::args().skip(1).find(|a| !a.starts_with("--"));
    let (mut ok, mut bad) = (0, 0);
    if md {
        println!("| case | area | expected | result | detail |\n| --- | --- | --- | --- | --- |");
    }
    for c in cases::all() {
        if filter.as_ref().is_some_and(|f| !c.name.contains(f.as_str())) {
            continue;
        }
        let o = run_case(&c);
        let (res, detail) = match &o {
            Outcome::Pass => ("pass", String::new()),
            Outcome::Fail(v) => ("FAIL", v.join("; ")),
            Outcome::Error(e) => ("ERROR", e.clone()),
        };
        let exp = match c.status {
            Status::Pass => "pass",
            Status::Known(_) => "known",
        };
        let matches = matches!((c.status, &o), (Status::Pass, Outcome::Pass) | (Status::Known(_), Outcome::Fail(_) | Outcome::Error(_)));
        if matches { ok += 1 } else { bad += 1 }
        if md {
            println!("| {} | {:?} | {exp} | {res} | {} |", c.name, c.area, detail.replace('|', "/"));
        } else {
            println!("{} {:<28} {:<7} exp={exp:<5} {res:<5} {detail}", if matches { " " } else { "!" }, c.name, format!("{:?}", c.area));
        }
    }
    eprintln!("{ok} as expected, {bad} unexpected");
}
