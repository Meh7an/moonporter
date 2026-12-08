//! Throwaway spike for the MoonPorter phone link (M0.6): wire format v0, pairing, and the
//! receiver's measurements. The production link (M3.4) starts from this crate's wire format.

pub mod link;
pub mod pairing;
pub mod stats;
pub mod wire;
