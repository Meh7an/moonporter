//! Helpers for the tests that need the user's own disc.

use std::{env, path::PathBuf};

use archive_survey::disc::DataPartition;

/// Opens the disc named by `MOONPORTER_DISC`, or returns `None` so the test skips.
pub fn open_disc() -> Option<DataPartition> {
    let Some(path) = env::var_os("MOONPORTER_DISC") else {
        eprintln!("skipped: MOONPORTER_DISC is not set");
        return None;
    };
    let path = PathBuf::from(path);
    assert!(
        path.is_absolute(),
        "MOONPORTER_DISC must be an absolute path"
    );
    Some(DataPartition::open(&path).expect("the disc opens"))
}
