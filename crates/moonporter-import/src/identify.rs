use std::path::Path;

use anyhow::{Context, Result, bail};
use moonporter_shared::{Region, find_known_disc};
use nod::read::{DiscOptions, DiscReader};
use serde::Serialize;

/// Exit status of `identify` for a disc that opened fine but is not supported.
pub(crate) const EXIT_UNSUPPORTED: u8 = 2;

/// What `identify` reports about a disc, printed as one JSON line.
///
/// The field order is the key order of the JSON line. Game ID, revision, region and
/// title come from the disc itself; only the edition comes from the known-disc table.
#[derive(Debug, Serialize)]
pub(crate) struct Identity {
    pub(crate) supported: bool,
    game_id: String,
    revision: u8,
    region: &'static str,
    edition: Option<&'static str>,
    title: String,
}

impl Identity {
    /// Builds the report from the facts read off a disc.
    pub(crate) fn from_disc(game_id: &str, revision: u8, region: Region, title: &str) -> Self {
        let known = find_known_disc(game_id, revision);
        Self {
            supported: known.is_some(),
            game_id: game_id.to_owned(),
            revision,
            region: region.label(),
            edition: known.map(|disc| disc.edition),
            title: title.to_owned(),
        }
    }
}

/// Reads the identity of the Wii disc image at `path`.
///
/// # Errors
/// Fails when the file cannot be opened as a disc image, or when it is not a Wii disc.
pub(crate) fn identify(path: &Path) -> Result<Identity> {
    let disc = DiscReader::new(path, &DiscOptions::default())
        .with_context(|| format!("opening disc image {}", path.display()))?;
    let header = disc.header();
    if !header.is_wii() {
        bail!("{} is not a Wii disc image", path.display());
    }
    let Some(region_block) = disc.region() else {
        bail!("{} has no region setting block", path.display());
    };
    let region_code = u32::from_be_bytes([
        region_block[0],
        region_block[1],
        region_block[2],
        region_block[3],
    ]);
    Ok(Identity::from_disc(
        header.game_id_str(),
        header.disc_version,
        Region::from_code(region_code),
        header.game_title_str(),
    ))
}

#[cfg(test)]
mod tests {
    use moonporter_shared::KNOWN_DISCS;

    use super::*;

    const UNKNOWN_GAME_ID: &str = "ZZZZ99";

    #[test]
    fn test_from_disc_known_release_is_supported_with_edition() {
        for disc in KNOWN_DISCS {
            let identity = Identity::from_disc(disc.game_id, disc.revision, disc.region, "T");
            assert!(identity.supported);
            assert_eq!(identity.edition, Some(disc.edition));
            assert_eq!(identity.region, disc.region.label());
        }
    }

    #[test]
    fn test_from_disc_unknown_release_is_unsupported_without_edition() {
        let identity = Identity::from_disc(UNKNOWN_GAME_ID, 0, Region::NtscU, "T");
        assert!(!identity.supported);
        assert_eq!(identity.edition, None);
    }

    #[test]
    fn test_json_supported_shape_matches_the_contract() {
        let identity = Identity {
            supported: true,
            game_id: "ABCDEF".to_owned(),
            revision: 0,
            region: Region::Pal.label(),
            edition: Some("Edition"),
            title: "TITLE".to_owned(),
        };
        let json = serde_json::to_string(&identity).unwrap();
        assert_eq!(
            json,
            r#"{"supported":true,"game_id":"ABCDEF","revision":0,"region":"PAL","edition":"Edition","title":"TITLE"}"#
        );
    }

    #[test]
    fn test_json_unsupported_shape_has_null_edition() {
        let identity = Identity::from_disc(UNKNOWN_GAME_ID, 1, Region::from_code(3), "TITLE");
        let json = serde_json::to_string(&identity).unwrap();
        assert_eq!(
            json,
            r#"{"supported":false,"game_id":"ZZZZ99","revision":1,"region":"unknown","edition":null,"title":"TITLE"}"#
        );
    }

    #[test]
    fn test_json_title_with_quotes_is_escaped_on_one_line() {
        let identity = Identity::from_disc(UNKNOWN_GAME_ID, 0, Region::NtscJ, "A \"B\"\nC");
        let json = serde_json::to_string(&identity).unwrap();
        assert!(!json.contains('\n'));
        assert!(json.ends_with(r#""title":"A \"B\"\nC"}"#));
    }
}
