/// The region a Wii disc is locked to.
///
/// Read from the first word of the disc's region setting block, the value the console
/// itself uses for region locking. The game ID's region letter is not used: letters such
/// as `Y` cover several regions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Region {
    /// Japan and Taiwan.
    NtscJ,
    /// The Americas.
    NtscU,
    /// Europe, Australia and the other PAL territories.
    Pal,
    /// South Korea.
    NtscK,
    /// A value the Wii does not define.
    Unknown(u32),
}

impl Region {
    /// Maps the region word stored on the disc to a region.
    pub fn from_code(code: u32) -> Self {
        match code {
            0 => Self::NtscJ,
            1 => Self::NtscU,
            2 => Self::Pal,
            4 => Self::NtscK,
            other => Self::Unknown(other),
        }
    }

    /// Returns the short label MoonPorter prints for this region.
    pub fn label(self) -> &'static str {
        match self {
            Self::NtscJ => "NTSC-J",
            Self::NtscU => "NTSC-U",
            Self::Pal => "PAL",
            Self::NtscK => "NTSC-K",
            Self::Unknown(_) => "unknown",
        }
    }
}

/// A disc release that MoonPorter supports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KnownDisc {
    /// The six-character game ID from the disc header.
    pub game_id: &'static str,
    /// The disc version byte from the disc header.
    pub revision: u8,
    /// The region from the disc's region setting block.
    pub region: Region,
    /// The edition name MoonPorter shows for this release.
    pub edition: &'static str,
}

/// Every disc release MoonPorter supports.
///
/// Each entry was read from a real disc, never filled in from memory.
pub const KNOWN_DISCS: &[KnownDisc] = &[KnownDisc {
    game_id: "SMOY41",
    revision: 0,
    region: Region::Pal,
    edition: "Special Edition",
}];

/// Looks up a disc release by the game ID and revision from its header.
///
/// Returns `None` when MoonPorter does not support the release.
pub fn find_known_disc(game_id: &str, revision: u8) -> Option<&'static KnownDisc> {
    KNOWN_DISCS
        .iter()
        .find(|disc| disc.game_id == game_id && disc.revision == revision)
}

#[cfg(test)]
mod tests {
    use super::*;

    const GAME_ID_LEN: usize = 6;

    #[test]
    fn test_from_code_known_values_map_to_regions() {
        assert_eq!(Region::from_code(0), Region::NtscJ);
        assert_eq!(Region::from_code(1), Region::NtscU);
        assert_eq!(Region::from_code(2), Region::Pal);
        assert_eq!(Region::from_code(4), Region::NtscK);
    }

    #[test]
    fn test_from_code_undefined_value_keeps_the_code() {
        assert_eq!(Region::from_code(3), Region::Unknown(3));
        assert_eq!(Region::Unknown(3).label(), "unknown");
    }

    #[test]
    fn test_find_known_disc_every_table_entry_is_found() {
        for disc in KNOWN_DISCS {
            assert_eq!(find_known_disc(disc.game_id, disc.revision), Some(disc));
        }
    }

    #[test]
    fn test_find_known_disc_other_revision_is_unsupported() {
        for disc in KNOWN_DISCS {
            let other_revision = disc.revision.wrapping_add(1);
            let already_listed = KNOWN_DISCS
                .iter()
                .any(|entry| entry.game_id == disc.game_id && entry.revision == other_revision);
            if !already_listed {
                assert_eq!(find_known_disc(disc.game_id, other_revision), None);
            }
        }
    }

    #[test]
    fn test_find_known_disc_unknown_game_id_is_unsupported() {
        assert_eq!(find_known_disc("ZZZZ99", 0), None);
        assert_eq!(find_known_disc("", 0), None);
    }

    #[test]
    fn test_known_discs_game_ids_are_six_ascii_alphanumerics() {
        for disc in KNOWN_DISCS {
            assert_eq!(disc.game_id.len(), GAME_ID_LEN, "{}", disc.game_id);
            assert!(
                disc.game_id
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric()),
                "{}",
                disc.game_id
            );
        }
    }

    #[test]
    fn test_known_discs_have_no_duplicate_releases() {
        for (index, disc) in KNOWN_DISCS.iter().enumerate() {
            let duplicate = KNOWN_DISCS[index + 1..]
                .iter()
                .any(|other| other.game_id == disc.game_id && other.revision == disc.revision);
            assert!(!duplicate, "{} revision {}", disc.game_id, disc.revision);
        }
    }

    #[test]
    fn test_known_discs_have_defined_regions_and_editions() {
        for disc in KNOWN_DISCS {
            assert!(
                !matches!(disc.region, Region::Unknown(_)),
                "{}",
                disc.game_id
            );
            assert!(!disc.edition.is_empty(), "{}", disc.game_id);
        }
    }
}
