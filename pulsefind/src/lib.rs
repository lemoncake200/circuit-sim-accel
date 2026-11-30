//! pulsefind: find pulse generators and every latch controlled by the clock tree or by
//! pulses, from a transistor-level CDL netlist, by topology only. Built on latchfind.
//!
//! Flow: latchfind pass 1 (clock map, loops) -> pulse detection -> pulse generator and
//! one-shot outputs become derived clock roots -> latchfind pass 2 with those roots ->
//! latch I/O extraction.

pub mod latches;
pub mod pulse;
pub mod sim;

use latchfind::analysis::{analyze, analyze_with, Derived, Report};
use latchfind::circuit::Circuit;
use pulse::{Detector, Finding, Kind, Options};
use sim::Graph;

/// A derived clock root and the finding that created it.
#[derive(Debug, Clone)]
pub struct DerivedRoot {
    pub name: String,
    pub finding: usize,
}

pub struct Output {
    pub findings: Vec<Finding>,
    pub derived: Vec<DerivedRoot>,
    pub report: Report,
    pub latches: Vec<latches::LatchIo>,
}

pub fn run(ckt: &Circuit, clocks: &[String], opt: Options) -> Result<Output, String> {
    let rep1 = analyze(ckt, clocks)?;
    let g = Graph::new(ckt);
    let findings = Detector::new(ckt, &g, &rep1, clocks, opt).run();
    let mut derived = vec![];
    let mut seeds = vec![];
    let (mut np, mut no, mut nf) = (0, 0, 0);
    for (i, f) in findings.iter().enumerate() {
        let (name, clear_osc) = match f.kind {
<<<<<<< HEAD
            // a pulse made from a data net becomes a root only when it is clearly intentional
            Kind::PulseGen if f.from_clock || f.confidence == "high" => {
=======
            Kind::PulseGen => {
>>>>>>> 0cf8e9436bda15ac3fdead5883ad638cb85fd18b
                np += 1;
                (format!("PULSE{}", np - 1), false)
            }
            Kind::OneShot => {
                no += 1;
                (format!("ONESHOT{}", no - 1), true)
            }
            // free-running oscillators not reached from a TOP clock (latchfind only
            // roots oscillators the TOP clocks reach)
            Kind::Oscillator if !rep1.loop_of[f.net as usize].is_some_and(|l| rep1.loops[l].osc_from_top) => {
                nf += 1;
                (format!("FREEOSC{}", nf - 1), false)
            }
            _ => continue,
        };
        seeds.push(Derived { net: f.net, name: name.clone(), clear_osc });
        derived.push(DerivedRoot { name, finding: i });
    }
    let report = analyze_with(ckt, clocks, &seeds)?;
    let latches = latches::extract(ckt, &report);
    Ok(Output { findings, derived, report, latches })
}
