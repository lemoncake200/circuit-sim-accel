pub mod analyze;
pub mod cdl;
pub mod circuit;
pub mod sim;

use analyze::{Analysis, Finding, Options};
use circuit::Circuit;

/// Parse CDL text, flatten `top`, and run the detector with the given TOP clock names.
pub fn detect(cdl_text: &str, top: &str, clocks: &[&str]) -> Result<(Circuit, Vec<Finding>), String> {
    let lib = cdl::parse(cdl_text)?;
    let (ports, flat) = lib.flatten(top)?;
    let c = Circuit::build(&ports, &flat)?;
    let roots: Vec<usize> = clocks.iter().filter_map(|n| c.net(n)).collect();
    let f = Analysis::new(&c, &roots, Options::default()).run();
    Ok((c, f))
}
