//! MoonPorter runtime: plays a `game.pak` cooked by `moonporter-import`.

use anyhow::Result;

fn main() -> Result<()> {
    println!(
        "moonporter {}: nothing to play yet",
        env!("CARGO_PKG_VERSION")
    );
    Ok(())
}
