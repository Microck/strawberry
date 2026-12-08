# Strawberry

Engineering repository for a native Rust reimplementation of **Celeste
(2018)**. The first target is behavioral parity with the Linux 1.4.0.0 build,
then a complete base-game campaign. No part of the commercial game is included.
The Linux campaign preview has been played from a blank save through the
Celestial Resort results and into Golden Ridge, reaching
the last room (`d-10`) with four preview clears. The gondola reaches its
midpoint with Enter cues in place of dialogue. Press Enter there to try the
active breathing trial: hold Space to rise and let go to fall. Once the meter
fills, Enter resumes the ride. A blank-save replay reached the far dock with
four prior preview clears. The original tutorial and the walk off the dock
are not implemented yet, so Golden Ridge is not cleared.
Play Golden Ridge on its own with
`play-ridge-preview <content-dir>`.
The Ridge preview can play its main and heavy-wind themes and background
ambience with `STRAWBERRY_AUDIO_GAME=/path/to/celeste` (the folder containing
`Content`). Room-specific layers, audio mix, and the ending remain unverified.
Full original-game parity remains unverified.

SDL previews default to hold-to-grab. Add `--grab-mode toggle` to latch
grab on press, or `--grab-mode invert` to grab while Shift is released.

## Port progress

![Strawberry function treemap. Tile area is source lines. Green: reference-tested. Blue: in progress. Gray: not assessed.](docs/port-progress.svg)

One tile per Rust function. Green means tested in a documented scope, not full parity.
[27/27 maps decoded](docs/map-import.md) · [0/27 verified end to end](docs/parity.md)

**Port clock:** Started 6 Dec 2026 at 02:16:41 UTC. Stops when the [full port is verified](docs/parity.md).

GitHub Actions refreshes the treemap after merges to `main`. PR checks attach a `port-progress` preview.

## Run the checks

Use Rust 1.85.1 (pinned in `rust-toolchain.toml`) and Python 3.11+ for the
archive inspection tool. The Rust crate has no external dependencies.

    cargo fmt --check
    cargo clippy --locked --all-targets -- -D warnings
    cargo test --locked
    python3 -m unittest discover -s scripts

Try the compare command with the hand-authored test fixtures:

    cargo run --locked -- compare tests/fixtures/same.tsv tests/fixtures/same.tsv
    cargo run --locked -- compare tests/fixtures/same.tsv tests/fixtures/changed.tsv

The comparator prints the first differing tick and fields. Exit status:
0 = match, 1 = drift, 2 = malformed input or wrong invocation. Fixture results
are labeled synthetic. A matching pair of real traces is evidence only for
that scenario and the builds identified in those traces.

## Private reference copy

Keep the archive and extracted game in a separate directory, outside Git.
`python3 scripts/check_reference.py /path/to/local/reference.tar.xz` checks
basic archive integrity and identifies a plausible Linux game layout without
extracting or running anything. A passing result does not verify launch,
publisher authenticity, or the version claimed in the filename.

See [parity plan](docs/parity.md) and [trace contract](docs/trace-v1.md).
Do not commit the game archive, binaries, assets, decompiled source, private
recordings, local configuration, or transfer URLs.

The [horizontal movement source oracle](docs/horizontal-oracle.md) checks
one Rust routine against an isolated build of publicly released C#. It is
independent of the installed-game parity gate.

Use [map import](docs/map-import.md) to inspect an actual local game map.
