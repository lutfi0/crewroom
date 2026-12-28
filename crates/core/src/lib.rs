//! Crewroom core: read-only history readers and crew staffing, in Rust.
pub mod agent_marks;
pub mod archive;
pub mod focus;
pub mod handoff;
pub mod jobs;
pub mod launch;
pub mod office;
pub mod offices;
pub mod staff;
pub mod store;
pub mod talk;
pub mod titles;
pub mod model;
pub mod paths;
pub mod readers;
pub mod redact;
pub mod rooms;
pub mod safe_fs;
pub mod scan;

pub use model::*;
pub use scan::{scan, ScanCache, ScanOptions};

#[cfg(test)]
mod testutil;
pub mod mcp;
