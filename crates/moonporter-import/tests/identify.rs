//! Runs `identify` as a process, the way the launcher will call it.

use std::{
    env,
    path::Path,
    process::{self, Command, Output},
};

use moonporter_shared::find_known_disc;
use serde_json::Value;

/// Holds the path of the user's own disc image. CI never sets it.
const DISC_ENV: &str = "MOONPORTER_DISC";

fn run_identify(disc_path: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_moonporter-import"))
        .arg("identify")
        .arg(disc_path)
        .output()
        .unwrap()
}

#[test]
fn test_identify_missing_file_exits_1_without_json() {
    let missing = env::temp_dir().join(format!("moonporter-no-such-disc-{}.rvz", process::id()));
    let output = run_identify(&missing);
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
}

#[test]
fn test_identify_non_disc_file_exits_1_without_json() {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
    let output = run_identify(&manifest);
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
}

#[test]
fn test_identify_without_disc_argument_exits_1() {
    let output = Command::new(env!("CARGO_BIN_EXE_moonporter-import"))
        .arg("identify")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
}

#[test]
fn test_identify_user_disc_is_a_supported_release() {
    let Some(disc_path) = env::var_os(DISC_ENV) else {
        eprintln!("skipped: set {DISC_ENV} to your disc image to run this test");
        return;
    };
    let output = run_identify(Path::new(&disc_path));
    assert_eq!(
        output.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let stdout = String::from_utf8(output.stdout).unwrap();
    assert_eq!(stdout.lines().count(), 1, "{stdout}");
    let json: Value = serde_json::from_str(&stdout).unwrap();
    let game_id = json["game_id"].as_str().unwrap();
    let revision = u8::try_from(json["revision"].as_u64().unwrap()).unwrap();
    let known = find_known_disc(game_id, revision).unwrap();
    assert_eq!(json["supported"], Value::Bool(true));
    assert_eq!(json["region"], known.region.label());
    assert_eq!(json["edition"], known.edition);
    assert!(!json["title"].as_str().unwrap().is_empty());
}
