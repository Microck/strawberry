<div align="center">
<h1>strawberry</h1>
<p>Play Celeste in a native Rust engine using the Content directory from your own copy of the game.</p>
</div>

## Requirements

Strawberry runs on Linux, macOS and Windows. Install Rust 1.88 or later and, for
windowed play, SDL2:

| System | SDL2 |
| --- | --- |
| Linux | Install the development package, such as `libsdl2-dev`. |
| macOS | Run `brew install sdl2`, then `export LIBRARY_PATH="$(brew --prefix)/lib"`. |
| Windows | Install CMake and the Visual Studio C++ build tools, then add `--features sdl2/bundled` to each windowed `cargo` command to build SDL2 from source. |

Keep your copy of the game intact. You can pass its folder, `Celeste.app` on
macOS, or the `Content` folder in either.

### Sound

Strawberry loads FMOD from your copy of the game, so the build must be for the
same processor type as the game's FMOD libraries. Without them, it plays with no
sound and says why.

- **Linux:** On glibc 2.42 or later, if the loader refuses FMOD's executable
  stack, prefix the launch command with
  `GLIBC_TUNABLES=glibc.rtld.execstack=2`. This allows an executable stack for
  that process. Use it only with trusted libraries.
- **macOS:** If the libraries are Intel only, an Apple silicon Mac needs an Intel
  build, which runs through Rosetta: `--target x86_64-apple-darwin`. Its SDL2
  must be an Intel build too.
- **Windows:** If strawberry reports that `fmod.dll` is not a 64-bit library, use
  a 32-bit build: `--target i686-pc-windows-msvc`.

Add a target with `rustup target add <target>` before you build for it.

## Run

Replace `<content>` with your game path and `<dir>` with a separate folder for
strawberry saves and settings. Keep it outside the original game's folder.
Quote paths that contain spaces.

```sh
cargo run -- <content> --save <dir>
```

The menus require `--save`. To start a chapter directly, use `--map` with the
map filename minus `.bin`. Add `--room` to choose a starting room. Direct play
uses the first save slot and ends with the chapter. Omit `--save` for a run
that leaves no save file.

```sh
cargo run -- <content> --map <name> --room <room>
cargo run -- <content> --save <dir> --language french --bind Jump=Space
```

## Controls

| Action | Keyboard | Controller |
| --- | --- | --- |
| Move | Arrow keys | Left stick or D-pad |
| Jump | C | A or Y |
| Confirm | C | A |
| Dash | X | X or B |
| Talk | X | B |
| Grab | Z, V or Left Shift | Either trigger or shoulder button |
| Pause | Enter or Esc | Start |
| Cancel | X or Backspace | B or X |
| Journal | Tab | Left trigger |

Repeat `--bind <action=key>` to add keys. Strawberry stores bindings and the
`--language` selection in the settings folder.

## Record and replay

Use `--record <file>` in a window to capture input. Start playback from the
same game state. For example, use the same map without saving in either run.

```sh
cargo run -- <content> --map <name> --record run.txt
cargo run --no-default-features -- <content> --map <name> --headless run.txt --trace ticks.txt --screenshot final.ppm
```

The headless build omits SDL2. Playback runs without a window or sound and
exits after the replay. Each tick goes to standard output unless you specify
`--trace`. The optional `--screenshot` saves the final frame as a PPM image.

## Tests

```sh
cargo test --no-default-features
```

Integration tests marked `#[ignore]` require a local game installation.

## Assets and copyright

Strawberry is an unofficial, non-commercial project unaffiliated with EXOK Games
or Maddy Makes Games. It requires a legitimately owned copy of Celeste.

This repository includes no game assets, maps, dialog, audio, or binaries.
Celeste and its content belong to their respective rights holders.

## Contact

Rights holders can email [contact@micr.dev](mailto:contact@micr.dev) with
concerns or removal requests.
