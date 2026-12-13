# Strawberry

Engineering repository for a native Rust reimplementation of **Celeste
(2018)**. The first target is behavioral parity with the Linux 1.4.0.0 build,
then a complete base-game campaign. No part of the commercial game is included.
With five earlier preview clears, the Linux blank-save replay opens the
lower `b-09` gate, returns to `b-04` for the Depths key, and spends it at the
`b-06` lock, rides all five red boosters in `b-19`, and climbs into `b-16`,
where it rides the first red booster, presses both floor switches, and
starts the grounded mirror scene from the curtain. Both the blank-save and
standalone replays enter `void`, break three cracked blocks, and turn into
the west passage. Replays match the original's free horizontal repeat-dash,
first cracked-block recharge, and seeker slowdown and homing to first
contact with Madeline. Both Rust routes wake in `c-00`, descend the shaft,
and match the first `c-01` entry and Badeline conversation. Both replays
then jump the first gap and match the second Badeline stop, conversation,
control return and next jump, then match the third Badeline stop. Later
dialogue, rooms and the chapter clear remain unfinished.
Other verified routes catch all three `b-03` boosters and reach the optional
`b-22` cassette room.
Other replays reach the lower a-05 passage and activate the three swap blocks
in a-02.
The staged Old Site route also matches the post-wake handoff into `end_1`.
To save Old Site A’s earned heart in the linked Rust preview, run
`cargo run --features sdl2 -- play-campaign-preview <content-dir> <new.strawberry> --old-site-save-quit`
on Linux x86-64 with a new save path. Dash through the marked heart, press
P, select **Save & Quit**, and press Enter. Esc cancels the pause; closing
the window does not save the heart. Reopen the slot without the flag.
In Golden Ridge, Enter stands in for gondola dialogue. Hold Space to rise
and release to fall during the breathing trial; the original tutorial is
not implemented. Run either chapter on its own with
`play-ridge-preview <content-dir>` or
`play-mirror-temple-preview <content-dir>`.
The standalone `play-epilogue-preview <content-dir>` plays the outside
opening. Staged replays match the bridge crossing, cabin entry, and first
inside walk. The first cabin page renders and accepts confirmation; the
rest of the dialogue and the Rust ending remain unfinished.
Run `play-core-approach-preview <content-dir>` for Core A’s first two rooms.
Use the ordinary controls to jump the pit and dash up the shaft; press R to restart.
Add `--onward-closed` to follow the second earned right exit and reach the closed gate.
The separate `play-core-session-preview <content-dir> <standard|invincible>`
mode shows which in-memory preview session owns each visit. Both labels
are diagnostic only and do not change damage or any gameplay.
The standalone `play-core-closed-preview <content-dir>` shows Core's
entrance and closed gate as simple geometry. It does not open the gate,
use or change saves, or unlock campaign progression.
The explicit `play-side-preview <content-dir> 9 B --core-b-onward` mode
continues into the first receiving room and up to its closed door.
The door remains closed; press R to restart the preview.
Run `play-side-preview <content-dir> 3 B --resort-b-first-crossing` to
jump and dash across Resort B's first gap. It stays in the opening room.
Run `play-side-preview <content-dir> 3 C --resort-c-north` to dash past the
dust and climb into the next room. Press R to return to the start.
Use `--resort-c-first-sinking-shelf` instead to add the first sinking shelf
after that same handoff.
Run `play-side-preview <content-dir> 4 C --ridge-c-first-booster` to
use Dash and the first green booster in Golden Ridge C's opening room.
The Ridge preview can play its main and heavy-wind themes and background
ambience with `STRAWBERRY_AUDIO_GAME=/path/to/celeste` (the folder containing
`Content`). Room-specific layers, the mix, and ending audio remain unverified.
On Linux x86-64, run `play-ridge-first-page-preview <content-dir>` to
approach the first Golden Ridge gondola and read its first local English page. Press Space
after it is ready to close it. R restarts and Esc quits; this mode has no save
and stops before the next scene event.
Add `--first-camera` to see the first camera pan after closing that page,
or use `--first-guide-arrival` instead to see the guide marker walk into view.
Use `--first-guide-second-stop` to see the guide wait and take a second walk.

Run `play-side-preview <content-dir> 5 B --temple-b-red-return` to
launch the first red booster upward, land on the west floor, and Dash
back to recapture it. This preview stays in the opening room. Press R to restart.
Run `play-farewell-opening-camera-preview <content-dir>` for Farewell’s
vertical camera target in the opening. Reset keeps its ordinary timing.
The regular Farewell preview and later rooms are unchanged.
Full original-game parity remains unverified.

SDL previews default to hold-to-grab. Add `--grab-mode toggle` to latch
grab on press, or `--grab-mode invert` to grab while Shift is released.

## Port progress

![Strawberry function treemap. Tile area is source lines. Green: reference-tested. Blue: in progress. Gray: not assessed.](docs/port-progress.svg)

One tile per Rust function. Green means tested in a documented scope, not full parity.
[27/27 maps decoded](docs/map-import.md) · [0/27 verified end to end](docs/parity.md)

**Port clock:** Started 6 Dec 2026 at 02:16:41 UTC. Stops when the [full port is verified](docs/parity.md).

GitHub Actions refreshes the treemap after merges to `main`. PR checks attach a `port-progress` preview.

## Contribute

[Contributor setup and work claims](CONTRIBUTING.md) · [Agent quick start](AGENTS.md)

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
