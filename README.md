# Strawberry

Private engineering repository for a native Rust reimplementation of **Celeste
(2018)**. The first target is behavioral parity with the Linux 1.4.0.0 build,
then a complete base-game campaign. No part of the commercial game is included.
The current build includes a playable Linux room preview. It is not a
complete or visually faithful port. See the [viewport](docs/debug-viewport.md)
and [room replays](docs/room-replay.md) for what works and what is missing.

## Port progress

Target: Celeste 1.4.0.0 on Linux. Strawberry is a Rust reimplementation,
so progress measures tested behavior, not matching source code or binaries.

| What we measure | Verified so far |
| --- | --- |
| [Original maps decoded](docs/map-import.md) | `██████████` **27 / 27 (100%)** · 824 room records |
| [Maps played start to finish](docs/parity.md) | `░░░░░░░░░░` **0 / 27 (0%)** · Prologue is the first target |

A decoded map is not a playable map. A map earns end-to-end credit after
it can be played from entry to completion in Rust and its required
gameplay, transitions, and story events have been checked against the
original. The bars are separate measures, not an overall completion score.

| Area | Status | What works today |
| --- | --- | --- |
| [Prologue route](docs/room-replay.md) | Partial match | Two rightward transitions across three rooms; 734 player updates matched in each of two original-game runs. Transition animation is not included. |
| [Movement and collision](docs/room-replay.md) | Partial match | Selected walking, jumping, climbing, wall-slide, and crouch behavior checked on static terrain. |
| [Graphics and input](docs/debug-viewport.md) | Playable preview | Linux keyboard controls and local terrain and player art; not original camera, animation, or UI parity. |
| [Story and dialogue](docs/dialogue-format.md) | Parser only | Reads the first prologue scene’s dialogue section in all 10 installed languages. No dialogue playback yet. |
| Campaign, saves, and audio | Not verified | No end-to-end campaign, save/progression, or audio acceptance yet. |

<!-- Update this tracker with verified changes on main. Keep map decoding,
     route replay, and end-to-end acceptance separate. -->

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
recordings, local configuration, or transfer URLs, even to this private repo.

The [horizontal movement source oracle](docs/horizontal-oracle.md) checks
one Rust routine against an isolated build of publicly released C#. It is
independent of the installed-game parity gate.

Use [map import](docs/map-import.md) to inspect an actual local game map.
