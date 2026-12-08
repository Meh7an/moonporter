//! Pairing codes and session ids.
//!
//! Randomness comes from the randomly keyed hasher in std, which is enough for a spike on a home
//! network. The production link (M3.4) decides on a real source of randomness.

use std::{
    collections::hash_map::RandomState,
    hash::{BuildHasher, Hasher},
};

/// Number of decimal digits in a pairing code.
pub const CODE_DIGITS: usize = 6;

const CODE_RANGE: u64 = 1_000_000;

fn random_u64() -> u64 {
    RandomState::new().build_hasher().finish()
}

/// Returns a random pairing code of [`CODE_DIGITS`] digits (leading zeros allowed).
pub fn random_code() -> u32 {
    u32::try_from(random_u64() % CODE_RANGE).unwrap_or(0)
}

/// Returns a random non-zero session id; 0 means "no session yet" on the wire.
pub fn random_session() -> u32 {
    match u32::try_from(random_u64() >> 32) {
        Ok(0) | Err(_) => 1,
        Ok(session) => session,
    }
}

/// Formats a code with leading zeros, as the receiver shows it and the phone user types it.
pub fn format_code(code: u32) -> String {
    format!("{code:0width$}", width = CODE_DIGITS)
}

/// Parses exactly [`CODE_DIGITS`] decimal digits.
pub fn parse_code(text: &str) -> Option<u32> {
    if text.len() == CODE_DIGITS && text.bytes().all(|byte| byte.is_ascii_digit()) {
        text.parse().ok()
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_random_code_many_draws_stay_below_one_million() {
        assert!((0..1000).all(|_| random_code() < 1_000_000));
    }

    #[test]
    fn test_random_session_many_draws_are_never_zero() {
        assert!((0..1000).all(|_| random_session() != 0));
    }

    #[test]
    fn test_format_code_small_value_pads_to_six_digits() {
        assert_eq!(format_code(42), "000042");
    }

    #[test]
    fn test_parse_code_valid_and_invalid_inputs() {
        assert_eq!(parse_code("000042"), Some(42));
        assert_eq!(parse_code("123456"), Some(123_456));
        assert_eq!(parse_code("12345"), None);
        assert_eq!(parse_code("1234567"), None);
        assert_eq!(parse_code("12a456"), None);
        assert_eq!(parse_code("+12345"), None);
    }
}
