//! mlsgui: GUI-independent core of the partition setup tool.
//!
//! - [`session`]: run the latchfind backend, expose instances and latches to the UI.
//! - [`ams`]: turn the user's choice (target cell, latches before/after) into an
//!   AMS setup through a swappable environment directory (templates).
//!
//! `src/main.rs` is only the Tauri shell around these.
pub mod ams;
pub mod session;
