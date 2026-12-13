# Parity plan

## Target and evidence

Start with the user's own Linux Celeste 1.4.0.0 copy. Pin the version, original
assembly hash, test settings, and runtime locally. The Rust application must
ultimately run without the C# executable, though the original build is the
behavioral reference and user-owned game data may be imported externally.
No commercial sources or assets belong in Git, CI artifacts, or release builds.

The first gameplay acceptance is one original room: launch both builds with
matching settings, play identical tick-indexed inputs, and compare the
first differing state. Re-run the same recording twice on the original
before accepting it as a stable baseline. Test one action at a time (idle,
walk/stop, jump with release, wall contact and dash), then a continuous route
that visits multiple rooms and resets after death. Start with state traces;
compare video frames and audio events separately, not by assuming a physics
match proves the UI, visuals, or audio. A diagnostic capture using an
instrumented original should be spot-checked with an unmodified launch.

A full port requires chapter/story transitions, death/checkpoints, entity
and collision behaviors, camera, cutscenes, audio, input/accessibility and
save/progression. Track A/B/C sides, Farewell and every supported option
separately. Do not treat successful map import as campaign coverage.
The acceptance target is end-to-end play on the shipped Rust build, without
falling back to the original runtime. Do not promise mod or cross-platform
parity until separately tested.

## Evidence milestones

These describe increasing evidence, not chapter order. Stage and verify
independent chapter-local behavior in parallel; the shipped build must still
pass the linked campaign and save/progression checks end to end.

1. **Foundation:** strict trace reader/diff, genuine negative fixtures,
   private reference preflight and clean CI. This milestone does not contain
   an original-game recorder or a game engine.
2. **Real baseline:** verify the archive, record and replay one original
   Linux room, and retain private trace evidence. Evaluate the original
   game's CelesteTAS integration versus a minimal read-only observer. Build
   the Rust runner to replay the same input without loading C#.
3. **First playable chapter:** compare core movement, collisions, entities,
   respawns, transitions and start-to-end playback in an installed build.
4. **Campaign:** expand fixture and smoke coverage chapter by chapter, review
   remaining differences, then validate the exact distributed binary.

Use one focused branch/PR per claim, keep fixtures reproducible, and document
every known mismatch. See [contributor coordination](../CONTRIBUTING.md) for
parallel work on independent scopes. Do not bring Releste source into the repository unless
its license for the exact revision and any provenance concerns are resolved;
design and published behavior can be assessed separately.


### Old Site A earned heart in the linked preview

On Linux x86-64, opt in with:

```sh
cargo run --features sdl2 -- play-campaign-preview <content-dir> <new.strawberry> --old-site-save-quit
```

Use a new slot on a filesystem that supports anonymous temporary files,
with Linux procfs available. Earlier linked clears create and advance the
preview checkpoint. In Old Site A, Dash through the marked heart. The
earn indicator belongs to that room visit. Press P, select **Save & Quit**,
and press Enter after the choice appears. Held or repeated Enter, a missed
heart, Reset, Esc, or closing the window do not save it.

The preview writes only to the checkpoint it created. If it detects a
moved parent or replaced slot, it refuses the write; it never replaces
another file to publish this heart. Only the Old Site A key is added,
without changing the earlier clears. Reopen with the normal preview
command, without the opt-in flag. This does not migrate existing saves,
unlock Core, or match the original game’s save and menu behavior.

### Core A first approach

`play-core-approach-preview <content-dir>` starts at the validated authored
entrance and follows only the first right handoff. Local Rust tests cover
the pit jump, diagonal shaft dash, and Reset to the entrance. The later
closed gate also has a standalone preview. The optional `--onward-closed`
flag follows the second earned right handoff to the third room, carrying the
existing actor and mounting the stationary closed gate before play resumes.
Without the flag, the approach still stops at the second room. Neither mode
uses saves, unlocks progress, or establishes an original-game match.

### Core B closed-door preview

The opt-in `9 B --core-b-onward` preview follows the ordinary first right
handoff and mounts two joined stationary collision bodies. The supported
authored map is validated before play. The actor stays on the closed side;
the preview does not interpret heart count, Session flags or saves. The
generic follower and the no-flag B selector do not opt in. Original collision
timing remains unverified.

### Resort B first crossing

The opt-in `3 B --resort-b-first-crossing` preview enables ordinary Dash
in the checked first room. Matched local Rust runs reach full support on
the far floor only with the Dash input. The no-flag selector remains a
geometry preview. No later room, save, unlock or original-game match was
verified.

### Resort C first north handoff

The opt-in `3 C --resort-c-north` preview enables ordinary controls and
mounted dust in the first two rooms of the checked local map. Debug markers show the
active dust positions. It follows
only the first earned upward exit. Local Rust runs crossed the dust
course, climbed the upper shaft, and landed on the receiving one-way
platform. Omitting the last Dash or the shaft Grab blocked that route.
Dust recovery and R restart the relevant room and opening respectively.
Without the flag, Resort C is unchanged, as is Resort B. No later room, save,
unlock, side clear or original-game match was verified.

### Resort C first sinking shelf

On Linux, try the first sinking shelf with this standalone preview:

```sh
cargo run --features sdl2 -- play-side-preview <content-dir> 3 C --resort-c-first-sinking-shelf
```

Use the shelf option instead of `--resort-c-north`. The shelf mounts only
after the same player earns the north handoff. An ordinary jump from the
upper ledge can land on the shelf and ride it down. Dust still kills the
player, and respawn restores the shelf. Pressing R starts the route over.
The other shelves, default previews and Resort A progression are unchanged.
This is not a room clear or an original-game match.

### Golden Ridge A first installed gondola page

On Linux x86-64, `play-ridge-first-page-preview <content-dir>` starts at
the authored standalone first station. Only the real supported arrival opens
the first page from the local English export. The normal Rust reveal must
reach its waiting state before a fresh Space closes it. R restores the
entrance. The provider does not read a profile, invoke a dialogue callback
or expose a later page. The default preview is unchanged. This tests the
local Rust dialogue path, not original portrait/layout or callback parity.

### Golden Ridge A first camera pan

Run `play-ridge-first-page-preview <content-dir> --first-camera` to
continue past the first page. After the genuine parked arrival and fresh
Space acknowledgment, the same player faces left, then the camera pans
from its normal view to the room's left edge, using the guide's height.
Loss of focus pauses the pan. R restarts the approach and cancels that pan.
The no-flag and legacy previews stay unchanged. This option stops before
NPC movement or a later page. No save, unlock or original-game match was
verified.

### Core A diagnostic preview session

Run `play-core-session-preview <content-dir> <standard|invincible>`.
The chosen label stays in memory. The actual initial player remains
the same through the two timed arrivals toward the closed gate, but
each arrived room gets a fresh visit. A fresh ordinary Right input
shows the current owner after the transition lock; R discards the old
player and starts a fresh one. Both labels are diagnostic only. This
option does not enable any assist, decide death, read or write a
profile, open the gate, or verify original-game parity. Existing
preview options are unchanged.

### Golden Ridge A first guide entrance

Use `play-ridge-first-page-preview <content-dir> --first-guide-arrival`
instead of `--first-camera`. The bound guide becomes visible only after
the full owned first camera pan. Its marker starts outside the viewport,
then walks to the first authored stopping point on a subsequent update.
Focus loss pauses the walk; R restarts the entire approach. The first-page,
camera-only and legacy previews stay unchanged. This option displays a
debug marker, not sprites. It stops before any further scene action and
does not verify a save, unlock or original-game match.

### Golden Ridge A second guide stop

Use `play-ridge-first-page-preview <content-dir> --first-guide-second-stop`
to continue from the same first guide arrival. The guide stays still for
the first 0.6-second simulation wait, then walks to the second point,
60 pixels right of its retained start. Losing focus pauses the scene;
R restarts the approach and discards the old guide. The earlier options
are unchanged. This standalone debug preview stops there: no later
dialogue, save, chapter clear, or original-game frame match was verified.

### Golden Ridge C opening-room booster

The opt-in `4 C --ridge-c-first-booster` preview enables ordinary Dash in
the checked opening room. Local Rust tests exercise the first green
booster's capture and release, a dash back to the starting shelf, and
Reset. The no-flag selector remains a geometry preview. This option does
not follow later rooms, use saves, unlock progress, or establish an
original-game match.


### Mirror Temple B first red return

The opt-in `5 B --temple-b-red-return` preview shares the checked opening
map and unique red actor with `--temple-b-first-red`, which still ends at
the first hold. The return option requires physical upward flight,
ceiling impact, actual release, then stable full west footing after the
same actor becomes ready. A fresh ordinary Dash must spend charge and
resolve into continuous straight-right flight before it can count as a recapture. Matched local Rust runs
verified the recapture, missed Dash, bounded falls, and fresh Reset in
flight and after recapture. This does not open another room, use saves,
clear the side, or establish original-game equivalence.

### Farewell opening camera

`play-farewell-opening-camera-preview <content-dir>` opts in to the opening
room’s authored vertical camera target. The loaded player and current visit
must qualify; changing rooms retires that owner. Reset reloads the room without
skipping the ordinary update. An ordinary Jump followed by Up+Dash shows the
difference from the default following camera. Other commands, later scenes,
input timing and saves are unchanged. This is a Rust preview, not a
comparison with the original camera.
