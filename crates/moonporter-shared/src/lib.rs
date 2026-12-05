//! Types shared by every MoonPorter crate.

mod disc;
mod error;

pub use disc::{KNOWN_DISCS, KnownDisc, Region, find_known_disc};
pub use error::SharedError;
