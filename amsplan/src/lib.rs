//! amsplan: from a transistor-level CDL and the user's choice of a target cell
//! and boundary latches, compute the analog region and generate an AMS setup.
//!
//! - [`session`]: run latchfind once, keep the circuit, list instances and latches.
//! - [`region`]: nearest-latch suggestion, analog region, boundary nets, supplies.
//! - [`cdlindex`]: CDL hierarchy index; analog netlist extraction.
//! - [`ams`]: setup data + site templates (environment directory) -> files.
//! - [`template`]: the small template language used by site templates.
//! - [`app`]: the GUI commands, shared by the Tauri window and `mlsweb` (browser mode).
//!
//! No GUI types here: the `amsplan` CLI, `mlsweb` and the `gui/` crate all sit on this.
pub mod ams;
pub mod app;
pub mod cdlindex;
pub mod region;
pub mod session;
pub mod template;
