//! The BIGfile reader of the archive spike, shared with later spikes that read the same
//! archives.
//!
//! Nothing here holds game data. Callers read the user's own disc and keep what they find in
//! the private `plan/research/` folder.

pub mod archive;
pub mod classify;
pub mod disc;
pub mod dwarf;
pub mod format;
pub mod hexdump;
pub mod report;
pub mod walk;
