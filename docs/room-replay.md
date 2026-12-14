# Replay one room from a checkpoint

`strawberry-parity replay-room <map.bin> <room> <x> <y> <carry-x> <carry-y> <inputs.txt>`
reads an existing local map, starts at a stationary normal-state checkpoint,
and executes one step per input digit. Start positions use world pixels; the
two carry values are fractions in [-0.5, 0.5]. Input digits are 0 neutral,
1 neutral with jump held, 2 right, 3 right with jump held, 4 left, and
5 left with jump held. Jump presses are inferred from rising edges. The
command prints debug TSV with exact float bits and stops on a geometric
bounds exit or eligible side exit. It does not enter the neighboring room.

A private route from settled prologue movement to the first side exit
matched both positions, both speeds, both carries, ground state and
axis contacts over all 260 checked updates. Two fresh original Linux
1.4.0.0 runs replayed the same injected inputs. Both original runs
entered the neighboring room on the next player update. The Rust
command matched the motion through the last update **before** that room
change. This is a fixed route in one room, not native input handling,
rendering, transitions, full room coverage, or chapter parity. The
original maps, controls replay and captured state are kept out of Git.

## Replay across a side exit

`replay-route` accepts the same arguments and adds a room-name column.
It follows unobstructed horizontal handoffs in the map, resetting
fractional carries and rounding exit momentum before the next room's
first normal update. It skips non-player transition time, audiovisual
effects, and controls during that period. It does not handle vertical
or obstructed transitions.

Through one prologue right-side handoff, the native Linux original and
the Rust command matched 279 normal updates, including 19 in the
adjacent room. The original captured room identities were verified
in two fresh runs. This does not compare the intervening animation,
camera easing, other transition directions, or other room pairs.

`replay-climb` uses the same arguments and room-following output as
`replay-route`, adding `attached` and `stamina-bits` columns.
It accepts ordinary input codes `0`–`5` (which release the grip)
and the following extended grip codes:

- `6`, `7`, `8`: face right with up, hold or down.
- `U`, `H`, `D`: face left with up, hold or down.
- `u`, `h`, `d`: no horizontal direction with up, hold or down.

This covers a stationary room wall and ordinary airborne wall jumps
with grab released. Down also changes the airborne fall-speed limit.
Grounded crouching uses the shorter collider and ground friction.
Moving surfaces, jumps from an attached grip, and dash/grab interactions
remain out of scope.

An airborne press toward a stationary wall can slow the fall, with
the limit easing as slide time elapses. Down releases that slide
limit. Moving walls, wall-slide blockers, and wall effects remain
outside the room preview.

## Held jump buffering

`replay-buffered` takes the same arguments and 0–5 input codes as
`replay-room`. It keeps a jump eligible for up to 0.08 seconds while
the button stays held, so pressing just before landing or reaching a
wall can still jump. Release, expiry, or a successful jump clears the
buffer. The existing commands keep their edge-only input semantics for
older traces that recorded inputs after the original game's buffer.

In a local CelesteTAS v3.47.1 run on Everest 1.6722.0 and Celeste Linux
1.4.0.0, two repeats of the same 230 inputs produced byte-identical
exports. At update 215, a held press from update 214 fired a wall jump.
The edge-only replay passed the first 214 updates but missed it.
`replay-buffered` matches all 230 position, velocity, room, and normal
state observations at the export's precision. Those results are not a
claim of general mod compatibility or a substitute for vanilla tests.

## Bridge fall and respawn

`replay-lifecycle` takes the same arguments and calibrated local durations
as [collapse replay](one-way-terrain.md#collapse-replay). It adds
`lifecycle` markers for falling past the lower boundary, player absence,
the authored spawn, the recovery lock, and the update that returns
control. Inputs are consumed on world updates, including while the
player is absent. Position fields on absent rows retain the last actor
snapshot; those rows do not represent movement.

The opt-in path only extends ordinary downward movement in bridge rooms
with one valid spawn, without a lower handoff or a respawn redirect.
It restores the bridge colliders on reload. The [playable preview](debug-viewport.md)
uses the same lifecycle with local shake timings; older replays are unchanged.
Assists, camera-bound deaths, other
hazards, and more complex checkpoint selection are not covered.

Four native Linux 1.4.0.0 trials matched 2,773, 2,799, 2,826 and 2,781
actor observations, all 36 bridge events per trial, and the respawn
timeline. The replay used the original story cues and initial random
durations as inputs. Reload took 67 world updates; 35 locked actor
updates followed, then a state-change update with no movement.
In the held-Right trial acceleration began on the next update.
A longer replay of that input matched 3,575 actor observations and
212 bridge events across three consecutive fall-and-respawn cycles.

The separate ordinary-dash preview supports a scoped upward handoff. See
[the Forsaken City comparison](ordinary-dash.md#upward-room-handoff).


The ordinary-dash Linux preview can select between authored checkpoints on
room entry. Its scope and reference checks are described in
[Ordinary dash motion](ordinary-dash.md#stationary-spikes).

Old Site dream flight, downward handoffs, and mirror movement have separate
[native comparison scopes](ordinary-dash.md#stationary-dream-dash).

## Old Site post-wake side handoff

The [numbered handoff](https://github.com/Microck/strawberry/issues/564)
stays in `end_0` on the crossing update with 40 locked updates and
shows `end_1` on the next update with 39. The player remains on the
locked course until ordinary control returns; the first ordinary
movement and braking after that agree with the original. The idle guard
stays in `end_0`. The real Linux SDL preview enters the destination
without a reset or another saved clear. This is the post-wake handoff,
not the ending or an Old Site chapter clear.

## Golden Ridge c-09 touch switch

The Linux preview loads the c-09 touch switch and its gate. The four spike
strips on the gate move with it; neighboring spikes stay in place.

Two controlled Linux 1.4.0.0 runs, one touching the switch and one missing it,
were compared against the Rust room runner. The switch flag and integer gate
position agreed on all 180 updates per run. The same four strips moved with
the gate in the original and Rust; the miss kept it stationary. Both tests
moved the player back to the authored safe platform after the first update
to isolate the full movement from falls. This verifies the c-09 mechanism,
not the room exit, a chapter clear, or general touch-switch parity.

## Golden Ridge c-09 climb-triggered falling block

A falling block marked `climbFall` can start its warning when the player
grabs either side. Mere side contact does not start it. Contact can keep an
already-triggered warning active briefly after release, and an attached
climber descends with the block. The ordinary top-triggered test still
checks the existing warning, carry, and landing behavior.

Six controlled Linux 1.4.0.0 cases matched the Rust player's rounded position,
climb state, and the block's rounded position for 343 total updates. They
include holding the left side, short grabs on each side, a lower grab,
releasing without moving away, and a no-grab control. Three short-grab probes
return the player to the starting platform after five updates to isolate the
block's fall. The samples stop before block cleanup or player respawn;
they do not verify the c-09 exit.

## Golden Ridge gondola

Run `cargo run --locked --offline --features sdl2 -- play-ridge-preview <content-dir>`
on Linux. The walk starts as you cross the approach threshold in the
last room and stops on the car. Press Enter at each of the three stops to
step aside, board and start the first ride. When the car stops midway,
choose one of two paths.

- **Space starts the guided preview.** Release Space. Watch the short
  center band shrink and the taller band grow. Once it stops growing,
  press Space again. If you pressed early, release and press again.
  The feather starts moving as the wide practice band appears. Hold
  Space to rise and release to fall. Keep the feather near the middle.
  After about five seconds, the scoring target opens when the feather
  is inside the practice band. If you drift out, steer back in.
- **Enter starts the existing active-only preview.** The window title
  still advertises this shortcut. It starts the moving target immediately.

Keep the feather in the moving band until the meter fills. Enter cannot
skip an unfinished trial. Press Enter to resume the ride, again at the
far dock to walk ashore and once more on shore for the final step, wipe
and results. The preview keeps the passenger parked during the trial.
The bands are geometric cues. Earlier dialogue, tutorial delivery, the
original text and fades, and the passenger's idle motion remain unported.

The guided entrance explicitly supplies the preceding confirmation at
midpoint. The final guide begins growing 31 updates later and finishes
at +44. Only a fresh Jump after that update confirms. Steering begins
18 updates after confirmation, with its direction sampled at first motion.
The first eligibility check is 302 updates after first motion and uses
the post-motion position. The preview includes both edges of the
300-pixel half-height practice band and carries continuous centering into
the first scoring update. The exact inclusive edges and how the original
retains centering are model assumptions.

Six controlled original Linux 1.4.0.0 and Rust cases matched rounded player
position, movement speed within 0.001 pixels per second, and entry control
lock for 625 updates. These include first entry on foot, a stationary miss,
three stationary triggers, and an airborne trigger and landing. The
comparison ends at the first stopped walk, not at a dialogue or ride result.

With those cues aligned to a staged original Linux 1.4.0.0 replay, all 597
step-aside, boarding, and first-ride updates matched the car's whole-pixel
position and the player's position and velocity within 0.001. The 543-update
ride includes the initial swing and settling at midspan. This checks motion
after each cue, not original dialogue timing or the complete chapter.

An ordinary blank-save Linux campaign reached the midpoint with four prior
preview clears, as did two separate Golden Ridge chapter-entry replays.

The guided Rust route was also checked against earlier staged Linux
measurements using the same steering inputs after the preview handoff.
With centered input the panel opened on the first eligible update and
progress began one update later ([#808](https://github.com/Microck/strawberry/issues/808)).
A sustained miss kept the panel closed. Recovery opened it on reentry
and first earned progress 147 updates later. Releasing after that same
opening earned none through the end of the comparison
([#676](https://github.com/Microck/strawberry/issues/676)).
A reversal on the exact update that ends a coast now leaves the feather
stopped until the next update. This reproduced both outside positions
at the first eligibility check when the final confirmation moved by six
updates ([#767](https://github.com/Microck/strawberry/issues/767)).
These checks cover selected milestones after the handoff.

Before the coast correction, an earlier comparison seeded the Rust trial
from one observed active-state snapshot per run. It matched 5,025 updates
across a staged original success and a separate extended miss and recovery.
Feather position and speed, thrust, target
height, dwell, and score matched exactly; target center differed by at most
0.000031 pixels. Subsequent inputs were just the held button and update step.
That comparison does not include the tutorial, fade, or starting the Rust
preview from its centered default.

The ordinary blank-save Linux SDL campaign filled the meter, keeping the
four prior preview clears. Two ordinary chapter-entry replays also filled
it, one after holding the feather outside the band before correcting.
Those replays stopped before the ending. The trial uses a geometric display,
not the original presentation.

With the restart cue aligned, two separate staged original Linux 1.4.0.0
replays each matched 573 consecutive second-leg and dock updates, including
the dock swing and its upright handoff. The car's whole-pixel position and
player speed were exact; player position differed by less than 0.001
pixels. This checks the carried pose and stops before walking onto
land, the ending dialogue, or results.

With the two movement cues aligned, a staged original Linux 1.4.0.0 replay
matched all 98 updates across the disembark and step-back windows.
The gondola did not move, speeds matched within 0.001 pixels per second,
and positions within 0.001 pixels. This check uses normal room collision
and does not cover dialogue, camera or result timing.

The Linux preview displays the local Cliffside results illustration and
heading after the wipe. A replay that stops at the dock does not clear
Golden Ridge; a separate blank-save campaign replay reached the illustration
and saved its fifth preview clear. Two chapter-entry replays also reached
results. This is a Strawberry preview save, not an original save or
full chapter parity.

## Forsaken City B opening

`play-side-preview <content-dir> 1 B --city-b-onward` starts at the
authored City B entry with ordinary movement and dash. Take the first
upward exit to reach the next room and regain ordinary control there.
The preview does not follow another exit, unlock the side, or change
campaign progress. The side preview without this flag is unchanged.

## Old Site C first dream block

`play-side-preview <content-dir> 2 C --old-site-c-dream` starts at the
first authored C-side player and enables ordinary dash, the room's dream
blocks, and its spikes. This is a bounded first-room preview. At its
labeled boundary, R returns to the first authored player. It does not
follow exits, award a collectible or clear, unlock a side, or change
campaign progress. The side preview without this flag is unchanged.

## Golden Ridge B opening

`play-side-preview <content-dir> 4 B --ridge-b-onward` starts at the
authored west entry with ordinary movement and green bubbles. Earn the
first two right exits to follow `lvl_a-00` → `lvl_a-01` → `lvl_a-02`.
Ordinary control returns after each handoff. The preview does not follow
any exit from `lvl_a-02`, unlock the side, or change campaign progress.
R resets to the west entry. Without the flag, the side preview is unchanged.

`play-side-preview <content-dir> 9 B --core-b-onward` starts from the same
authored Core B opener and follows only its first east room handoff.
It permits ordinary movement in that room up to an explicit preview
endpoint before the unmodeled heart gate. No gate collision or unlock
is simulated; R restarts at the opening. The no-flag preview, campaign,
progress and save behavior are unchanged.

## Mirror Temple entrance

After Golden Ridge results, Enter advances to Mirror Temple. The standalone
preview and the shared chapter picker open the same entrance. A five-clear
preview save can reopen Mirror Temple but cannot record a sixth clear.

The entrance starts in `a-00b`, not the first room record in the map.
Normal movement and dash stay locked while the locally loaded portrait
dialogue plays. Enter advances ready pages; the cue order is checked before
the final page restores control. The original room camera, lighting fades,
Theo’s world sprite and exits, and later temple mechanics are not reproduced
by this entrance pass.

Across two staged original Linux 1.4.0.0 runs, Rust matched 420 stationary
updates during the lock and 100 subsequent walking updates with an aligned
release cue. Positions and velocities agreed within 0.001; this does not
compare original dialogue timing or the cross-room camera. Ordinary SDL
replays from a blank save and chapter entry reached `a-00d` with normal
controls. The campaign still has five preview clears.


## Mirror Temple swap blocks

The six swap blocks in `a-00c` use the local room geometry. A dash that
actually launches moves every block toward its endpoint, even if the
player is elsewhere in the room. They hold, then return more slowly.
Dashing again while a block returns sends it back toward its endpoint.
The preview draws simple markers, not the original block artwork.

Three staged original Linux 1.4.0.0 replays matched all six blocks’ whole-pixel
positions over 1,067 updates, including a distant dash, a short moving ride,
a full up-and-back ride and a re-dash during return. Player position and
velocity matched within 0.001 in those samples. This does not verify every
push, crush, jump or later-room puzzle.

A blank-save Linux campaign and a separate chapter-entry replay traversed
the first corridor, stood on the first swap block and rode it up. The
campaign still records five preview clears. The higher phone interaction
and the rest of Mirror Temple remain unverified.


### First Mirror Temple red-booster passage

After the upper phone, exit east and ride the red booster across the first
chamber. The booster holds the player before launch; an early dash press
releases it sooner. Aim resolves once at launch. In this room a rightward
red dash depresses the switch, then the separate gate finishes opening.
The authored persistent switch stays pressed across same-chapter room
handoffs and death reloads. Ordinary dash-switch activation, other Temple
boosters and gates, art/audio, and the chapter clear are not covered here.

Controlled references used the owner-provided Linux 1.4.0.0 build: neutral
automatic launch crosses the room at 240 px/s, presses the switch for one
blocked update without losing speed, then stops at the wall. A separate
early release samples diagonal aim after its startup and hits the opposite
wall. The observed gate collider dropped from full height to zero 23 updates after
switch contact. A staged ordinary jump-and-run through
the opened gate reached the next room. These staged comparisons do not
establish original full-campaign input parity.

### First Mirror Temple music and ambience

With the optional local audio setup, the two rooms around the first red
booster gate use the same music and ambience events observed in original
Linux play. The preview keeps both voices playing across that room
handoff. This checks event selection and playback, not the original
mix, parameters, phone scoring or music elsewhere in the chapter.

An isolated original phone landing uses the same session theme and interior
ambience. The preview starts those tracks there and keeps them through the
first red-booster rooms; exact phone cue timing is not covered.

The original entrance route also selects the same events in a-00b and
a-00d. Local playback keeps them across the approach instead of waiting
until the upper phone room. The original mix and cue timing remain separate.

### Mirror Temple shaft descent

The [scoped replay comparison](https://github.com/Microck/strawberry/pull/555)
checks the scripted descent after the `c-00` wake. Four paired Linux runs
compare position and velocity from wake through the lower-floor hold, including
opposed directions during the fall, an earlier walk-off, and an idle control
that never triggers the fall. The three falling runs land and release
control after the same 60-update ground hold as the original. Separate
rendered blank-save and standalone Rust routes reach that release. The
five-clear blank save does not change.

This is movement and control timing for those routes, not camera, audio,
later-room, or chapter-clear verification.

### Mirror Temple first c-01 entry

The [lower-room comparison](https://github.com/Microck/strawberry/pull/563)
matches the source-side step, the destination's numbered control lock, and
the first ordinary movement in both Rust starts. The no-hop guard stays
in c-00 and the blank-save file stays unchanged.

The [first Badeline stop](https://github.com/Microck/strawberry/issues/570)
compares the automatic control lock, braking, and stationary pose on two
walk-up schedules from both Rust starts. The neutral approach never starts
the scene. The cue uses the room's authored Badeline actor, not a replay
update or the earlier Theo interaction.

The [first Badeline conversation](https://github.com/Microck/strawberry/issues/572)
reads its dialogue from the local game content. Comparison covers the five
page waits, early confirm to finish a reveal, later confirm to advance,
textbox close, and release. A separate natural-read pace reaches the same
release sequence; the neutral control stays on the first page. The next
jump after release matches in both Rust starts. Later encounters, visual
reveal parity, camera, and the chapter clear remain separate.

The [second Badeline stop](https://github.com/Microck/strawberry/issues/576)
uses the actor's first authored destination after the conversation.
Both Rust starts match the first jump across the gap, the second lock,
and the braking into a stationary hold. A delayed walk-up shifts the
same cue; the Right-only spike and respawn control never triggers it.
The [second Badeline conversation](https://github.com/Microck/strawberry/issues/578)
opens its eleven pages from the local game content. Both Rust starts
match natural input waits, paced reveal-skip and page advancement, and
the final close followed by ordinary control. A skip finishes the reveal
without advancing that page; the next confirm acts only after the input
gate. Separate early-press and speaker-transition guards distinguish
ignored and accepted input. Neutral stays parked on the first page, and the
next ordinary jump after the paced release matches the original.
Actor animation, camera, exact visual reveal, later encounters and chapter
completion are not part of this comparison.

The [third Badeline stop](https://github.com/Microck/strawberry/issues/584)
uses the actor's second authored destination and cannot start until the
second conversation returns control. Both Rust starts match the third
automatic lock and braking into a stationary hold. A delayed walk shifts
the same cue; the no-approach guard remains under ordinary control.
The third textbox, later movement and Mirror Temple clear are separate.

### Epilogue first inside arrival

The [cabin comparison](https://github.com/Microck/strawberry/pull/565)
matches the approach, first door lock, scripted walk, inside transfer,
and second lock. The outside neutral remains ordinary, and ordinary
direction and dash inputs after the first lock do not drive the scripted
motion in the tested routes.

The [first inside walk](https://github.com/Microck/strawberry/issues/566)
matches the held start, walk, stationary pose, and first textbox cue.
The outside neutral never enters the cabin.

The [first cabin page](https://github.com/Microck/strawberry/issues/574)
renders from local game content. Neutral reaches the first input wait;
an early confirm can finish the reveal only after the measured gate.
The next ordinary confirmation reaches the second page boundary without
releasing the player. The remainder of the dialogue, the later walk, and
the ending are not implemented. The original follow-on motion comparison
is a separate reference, not a Rust acceptance result.

## Reflection opening room preview

Build the Linux CLI with SDL2, then pass the map from your own local
Celeste installation. The command starts from the authored first spawn:

```sh
cargo build --locked --features sdl2
target/debug/strawberry-parity play-room "$CELESTE_CONTENT/Maps/6-Reflection.bin" \
  lvl_00 spawn 0 --ordinary-dash --reflection-swim
```

Arrows steer and aim, Space jumps, and X dashes. Press R to restart and
release and press any held controls again after restart. Esc exits.
The gray-blue rectangle is the moving collider; the brown rectangles
are the breakable barriers.

This is an opt-in preview of one route through Reflection's opening
room, including the swim, first crush-block movement, and supported ride
or dismount. Unsupported inputs or contacts stop the preview. It does
not reach the upper exit or continue to the next room, change campaign
progress, or write a save. The moving-block ride was checked in the Rust
SDL preview, not against the original game. Maps and other game assets
are not included.

### Reflection onward preview

Use a separate command to start at the same authored spawn and follow the
first two qualified upper exits:

```sh
target/debug/strawberry-parity play-reflection-onward-preview "$CELESTE_CONTENT"
```

After the second swim exit, wait for the crush block to return before
taking the dry western climb. Use the ordinary Jump, Dash and Grab
controls. The first normal timed handoff leads into `lvl_01`. From its
one-way platform, ordinary wall jumps and dashes reach the next upper exit.
Take the open upper passage: the second handoff uses the ordinary
collision checks into `lvl_02`, where you can land on the receiving
one-way platform and move onto adjacent stone. Press R to
restart from the first spawn. The preview does not follow a further exit,
enable flight, change the opening-room command, or change campaign
progress or saves. These routes were checked in Rust SDL, not against
the original game.

## Summit opening preview

Both Summit entrances play through the first two opening rooms by
default with local installed content:

```sh
target/debug/strawberry-parity play-summit-intro-preview "$CELESTE_CONTENT"
target/debug/strawberry-parity play-summit-checkpoint-preview "$CELESTE_CONTENT"
```

The intro command starts before the arrival sequence. The checkpoint
command starts at the same playable opening. Use ordinary movement,
Jump, Dash and Grab to clear the crystal barriers and reach each east
exit. By default, the first exit follows into the next room after the
timed handoff and the second ends the preview. An earned checkpoint
supports an ordinary death and retry; R restarts the chosen entrance.

Add `--third-room` to either command to follow the earned second exit
into Summit's third opening room. Use the upper wall springs and take
the earned east exit to enter the fourth room (`lvl_a-03`). Ordinary
controls resume after the timed handoff. Press R to restart the chosen
entrance. The fourth room has no onward handoff in this preview. The
option does not change the default route, saves, or campaign unlocks.

Only those two commands use the extra dash reserve and map-derived
crystals for this preview. The reserve is used only when the existing
controller starts a dash. Ground recharge, an actual empty-to-ready
refill, a respawn, or the completed handoff restore it. This does not
change the campaign, save files, or general room behavior, and does
not establish original-game parity or a Summit chapter clear.

### Old Site heart-room geometry preview

`strawberry-parity play-old-site-heart-preview <content-dir> [--grab-mode <hold|invert|toggle>]`
opens a separate geometry-only preview on Linux with SDL2. It reads
`Maps/2-OldSite.bin` from your local installation and starts at Old Site A's
first authored standalone spawn. The ordinary route includes the upper
secret-room entrance. In that room, a committed ordinary dash through the
marker opens an authored amber cue. Once the attack ends and you settle on
solid ground, the cue turns green. R restarts; Escape quits.

The cue is not a collected heart and does not change saves, campaign
progress, or unlocks. It does not reproduce the original presentation, and
`play-old-site-preview` is unchanged.
