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
| Windows | Install CMake and the Visual Studio C++ build tools, then add `--features sdl2/bundled` to each windowed `cargo` command to build SDL2 from source. On CMake 4+, set `CMAKE_POLICY_VERSION_MINIMUM=3.5` (and `CMAKE_GENERATOR="NMake Makefiles"` if your CMake predates your Visual Studio version). |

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

## Optional extras

By default, strawberry plays as Celeste 1.4 does: one picture for each of 60
ticks a second. The options below are off unless you ask for them, and none of
them changes the physics.

| Option | Effect |
| --- | --- |
| `--no-draw` | With `--headless`, skips drawing and leaves the art's pixels on disk, so a replay starts and runs much faster. The trace has zeros for the frame hash and is otherwise the same. Cannot go with `--screenshot`. |
| `--interpolate` | Draws as often as your display shows a picture, moving things smoothly between two ticks. Rooms, respawns and teleports still cut. What you see is up to one tick later. |
| `--fps <n>` | As `--interpolate`, but `n` times a second, from 61 to 1000, or `uncapped`. Turns vsync off. |
| `--gpu` | Puts the interface over the picture and scales both on the graphics card. The processor still draws the picture itself. Without a usable card, strawberry says so and goes on without it. |

```sh
cargo run --no-default-features --release -- <content> --map <name> --headless run.txt --no-draw --trace ticks.txt
cargo run --release -- <content> --save <dir> --gpu --fps 144
```

### Snapshots

Code that uses strawberry as a library can put a running level aside and go back
to it, for searches or practice tools:

```rust
let before = level.snapshot();
level.tick(&input);
level.restore(&before);
```

The same input then gives the same ticks and pictures. A snapshot is a copy that
shares the art, and usually takes well under a millisecond. While a scene or boss
fight runs a script, restoring replays the ticks since the level's last copy
instead, which can take tens of milliseconds, or more in long scenes. Save files, settings and sound are not taken
back.

## Tests

```sh
cargo test --no-default-features
```

Integration tests marked `#[ignore]` require a local game installation.

## Parity status

| Area | Status | Details |
| --- | --- | --- |
| **Physics, movement & state machine** | 1:1 | Verified byte-exact against Celeste 1.4 (`90,162/90,162` continuous title-to-Pie Any% WR ticks across all 11 chapters + 3D overworld, `82,089/82,089` ticks on Summit A, `844/844` matched plays across all 27 maps, and `313/313` API replays). |
| **Chapters, entities, mechanics & RNG** | 1:1 | Prologue, Chapters 1-9 (A/B/C sides), Epilogue, Farewell, PICO-8 Celeste Classic, cutscenes, room transitions, and shared `Calc.Random` stream parity. |
| **Menus, overworld, saves, dialog & audio routing** | 1:1 | File select, chapter select, 3D mountain overworld, journal, credits, save/settings XML format, localization, pause/options, and FMOD event/snapshot routing (verified on Linux). |
| **Tilemaps, sprites, animations & backdrops** | 1:1 | Real `Content/` atlases, autotiling, animation IDs/timing, parallax backdrops, 16x16x16 3D LUT color grading, and software 320x180 light/bloom pipeline. |
| **Screen wipes on chapter entry & death reload** | 1:1 | Each chapter's own shape at 1920x1080 over every death and on every reload or checkpoint start, and the 1.8 s spotlight at the respawn point where a chapter begins, menus and `--map` alike, with its sound. The mirror's void in Chapter 5 closes with that chapter's own shape too. Random shapes use a visual stream, not the level's. |
| **Displacement shockwaves (`DisplacementRenderer`)** | 1:1 | Bursts stamp the game's `util/displacementCircle` on a displacement map, which shifts the lit gameplay layer with the constants of the original shader. |
| **Trail afterimages (`TrailManager`)** | 1:1 | 64x64 silhouettes of the caster's live sprite, with hair for Madeline and Badeline, in the original colors, depths and fades. |
| **Slash bursts (`SlashFx`)** | 1:1 | The four `effects/slash` frames, turned to the direction of the slash. |
| **Dynamic entity lights & bloom points** | 1:1 | Feathers, refills, boosters, bumpers, Badeline and her orbs, the bosses, hearts, cassettes, berries, seeds and scores, keys, touch switches, torches, lookouts, campfires, payphones, the satellite and the player, including the glow of a feather flight and the fade at death. The birds and people of every chapter's scenes shine where Celeste lights them. Refills and feathers sway two pixels with their bloom while their light stays still; each starts at an angle of its own, off the level's random stream. The payphone's lamp is round, as in Celeste, which marks it as a cone but never draws one. Dream, Swap, Core and Kevin blocks have neither in Celeste. |
| **Cross-platform builds, SDL2 & FMOD** | 1:1 (Linux & Windows) / Partial (macOS) | Headless builds, unit tests (`478`), and continuous Any% WR TAS traces (`90,162` frames) match byte-for-byte on Linux x64, macOS ARM64, and Windows 11 ARM64; windowed SDL2 linking is verified on Linux, macOS ARM64, and Windows (`i686-pc-windows-msvc` + `sdl2/bundled`), and live FMOD sound is verified on Linux and Windows (`fmod.dll` / `fmodstudio.dll`). Only live macOS `libfmod.dylib` playback from a macOS Celeste install remains unverified. |

## Assets and copyright

Strawberry is an unofficial, non-commercial project unaffiliated with EXOK Games
or Maddy Makes Games. It requires a legitimately owned copy of Celeste.

This repository includes no game assets, maps, dialog, audio, or binaries.
Celeste and its content belong to their respective rights holders.

## Contact

Rights holders can email [contact@micr.dev](mailto:contact@micr.dev) with
concerns or removal requests.
