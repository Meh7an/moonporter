//! Cooks the user's own disc dump into `game.pak` for the MoonPorter runtime.

mod identify;

use std::{
    env,
    path::{Path, PathBuf},
    process::ExitCode,
};

use anyhow::{Context, Result, bail};

const USAGE: &str = "usage: moonporter-import identify <disc image>";

fn main() -> Result<ExitCode> {
    let mut args = env::args_os().skip(1);
    let command = args.next();
    match command.as_ref().and_then(|command| command.to_str()) {
        Some("identify") => {
            let Some(disc_path) = args.next().map(PathBuf::from) else {
                bail!("{USAGE}");
            };
            run_identify(&disc_path)
        }
        _ => bail!("{USAGE}"),
    }
}

/// Prints the disc's identity as one JSON line, and exits 2 when it is not supported.
fn run_identify(disc_path: &Path) -> Result<ExitCode> {
    let identity = identify::identify(disc_path)?;
    let line = serde_json::to_string(&identity).context("encoding the identity as JSON")?;
    println!("{line}");
    if identity.supported {
        Ok(ExitCode::SUCCESS)
    } else {
        Ok(ExitCode::from(identify::EXIT_UNSUPPORTED))
    }
}
