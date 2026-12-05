# MoonPorter

MoonPorter is an unofficial native Windows port of the Wii game *Michael Jackson: The
Experience*, written in Rust.

No decompilation of the game exists, so MoonPorter is a clean-room engine. It does not run
or translate the game's code. Instead it reads the game's data from your own disc and plays
it with its own renderer, audio engine, controller support and scoring.

## Status

Early development. Nothing is playable yet.

## You need your own disc

MoonPorter contains no game content. To play, you need a dump of your own copy of the Wii
disc. MoonPorter is built from two programs:

- `moonporter-import` reads your disc dump once and cooks it into a local `game.pak`.
- `moonporter` plays that `game.pak`.

Your disc dump and the `game.pak` built from it stay on your machine. Do not share them.

## Building

You need Windows, Rust 1.100 or newer, and the MSVC build tools (Visual Studio or Build
Tools for Visual Studio with the C++ workload).

```powershell
cargo build --workspace
cargo test --workspace
```

## Repository layout

| Crate | Role |
|-------|------|
| `crates/moonporter-shared` | Types shared by every crate |
| `crates/moonporter-import` | The disc importer |
| `crates/moonporter` | The runtime |
| `spikes/disc-survey` | Throwaway research tool that maps the files on your disc |

## Acknowledgements

The importer-plus-runtime design follows [Nebula](https://github.com/keepvaibin/nebula), a
native PC port of Super Mario Galaxy. MoonPorter shares no code with it.

## Legal

MoonPorter is a fan project. It is not affiliated with, endorsed by or sponsored by
Ubisoft, Nintendo or the Estate of Michael Jackson. All trademarks belong to their owners.

This repository holds no disc files, extracted assets or game code, and it never will.

## License

MoonPorter is licensed under the GNU General Public License, version 3 only
(`GPL-3.0-only`). See [LICENSE](LICENSE).
