# Ordinary dash motion

The fixed-step dash actor is separate from the prologue's bird lesson.
At entry and the next three ticks it does not move. The launch samples the
current digital aim; changing aim after launch does not redirect the burst.
Neutral aim uses facing. The actor moves for ten ticks at 240 px/s, followed by
an exit step at 160 px/s with a 0.75 multiplier on upward speed.

This slice covers the unobstructed digital dash and scoped contact with
stationary foreground tiles. It does not cover all collision corrections,
pre-dash momentum, special jumps, moving-solid dash effects, assistance, or
full Forsaken City play.

In either Linux SDL preview command, add `--ordinary-dash` and press **X**
while holding the arrow keys for the desired direction. The option supplies
one initial charge and refills it on stable ground. It is mutually exclusive
with `--story-content` and leaves the prologue launcher unchanged. While
enabled, this mode stops at room bounds instead of using the prologue-only
fall checkpoint. Vertical and special collision responses remain outside
the preview scope.

## Reference check

CelesteTAS on the local Linux 1.4.0.0 game exercised three stationary dash
starts in Forsaken City: hold up, release up before launch, and hold up-right.
From the press through the exit step (15 ticks each), all velocity components
matched at f32 precision. Both axes matched bit for bit in the last two
profiles; the up-only position differed by one f32 rounding unit on two
ticks. This does not verify the subsequent normal movement or any collision
case.

To start directly at Forsaken City's authored arrival with locally supplied
graphics, use `strawberry-parity play-city-preview <content-dir>`.

## Buffered dash input

The SDL preview remembers a fresh dash press for up to 0.08 seconds
while X stays held. If dash becomes available in that window, the press
is consumed once. Release or expiration cancels it. An upward handoff
restores dash charge and climbing stamina, without skipping the entry
cooldown. Explicit edge-only replay callers remain unchanged.

Three native Linux CelesteTAS runs checked held, released and expired
dash presses around the cooldown after a City upward handoff. Rust
matched all 72 movement samples; actual SDL playback also accepted only
the held press. A longer authored-start route now matches the first
225 original movement rows before a later mid-dash jump differs.

## Grounded duck dash

The room preview accepts a ground dash while crouched and keeps the
shorter collider through the burst. A grounded dash started with Down
translates a downward diagonal at launch into a horizontal slide:
about 203.65 px/s during the burst, with the usual 160 px/s exit.
A horizontal dash from a crouch retains its ordinary 240 px/s burst.
Holding Down keeps the actor crouched on the ground.

Four Linux CelesteTAS starts covered both horizontal directions,
standing and already ducked downward diagonals, and an ordinary ducked
horizontal dash. All 60 player position and velocity samples through
dash exit agreed at f32 precision. Airborne landing conversions,
jump extensions and the subsequent wall-slide response are separate.

A falling crouch stands again when the standing collider fits and the
brief ground grace period has expired. Duck-dash motion updates that
grace while crossing a ledge. Two native Linux CelesteTAS ledge replays
matched all 66 position, velocity and posture samples, including the
different stand-up ticks after horizontal and downward-diagonal dashes.
This does not cover overhead dash entry or wall-jump extensions.

## Jumping out of a grounded dash

A fresh Jump press can cancel a horizontal burst that is still on the
ground, if the standing hitbox fits. A standing launch starts at
260 px/s horizontally and 105 px/s upward. A crouched launch stands up
and starts at 325 px/s horizontally and 52.5 px/s upward. This does not
cover airborne coyote-time variants, moving-platform lift, or wall
jump extensions.

Three original Linux CelesteTAS launches matched all 84 Rust movement
and posture samples at f32 precision. The same change matched the
grounded dash-jump beside the wall in room two. A longer authored-start
replay agrees with the original on its first 321 movement samples; it
still diverges later in room two.

## After a free dash

After an unobstructed dash ends, automatic jump remains active until landing
or a new jump or dash. Near the apex, gravity remains reduced even if Jump
is not held.

Native Linux CelesteTAS up and up-right runs without Jump agreed with 110
Rust position and velocity samples from press through subsequent movement:
107 matched at f32 precision, and the maximum difference was below 0.000005.
The same correction also extended the matching prefix of a separate
seventh-room route to 99 samples. The route later diverged in the original.

A separate Linux SDL input replay with local graphics crossed from the
seventh City preview room's authored left checkpoint into the eighth.
It started directly in room seven, not at the chapter arrival.

## Horizontal contact with foreground tiles

A horizontal-only collision with a tile stops that component for the
current update without ending the dash. An up-right or up-left burst can
resume lateral motion when it clears the corner. Reversing the direction
during a horizontal burst does not let the actor move away from the wall
until normal movement resumes. Pure vertical and simultaneous-axis
collisions, special corrections and entity-contact rules are separate.

Two native Linux CelesteTAS wall contacts at different approach distances
agreed with all 66 Rust position and velocity samples, with maximum error
below 0.000005. A separate seventh-room up-right trace matched a transient
corner contact and resumed motion within a 99-update matching prefix.
Neither check establishes full-room native parity.

## Floor snap after a horizontal dash

For the first six normal updates after a free standing horizontal dash,
the actor can snap down to a surface in its three-pixel probe. The snap
clears vertical carry without cancelling velocity, uses the actor's
current horizontal position, and is skipped when jumping or when the
preview detects spikes in the correction path.

The correction matched the native floor contact and following jump in a
Forsaken City replay from the first authored spawn. The Rust and original
Linux CelesteTAS inputs agreed on all 138 movement samples before entering
the upward handoff. This covers the first room, not the chapter.

## Upward room handoff

The preview can move from the Forsaken City arrival room into the room above
through the unobstructed shared opening. On entry, control is locked for 40
updates, including the short upward movement across the boundary. The actor
then resumes movement with the upward entry jump.

Two native Linux CelesteTAS crossings at distinct horizontal offsets agreed
with the first 52 destination updates in each Rust replay, with position and
velocity errors below 0.000001. Camera movement, transitions in other
directions, obstacles across the opening, and checkpoint logic remain
outside this comparison.

The first locked update also clears fractional horizontal carry. In an
authored-start replay from Forsaken City, the original and Rust traces
agreed on all 209 tracked position and velocity samples: the first room,
the upward handoff, and the first 30 controllable updates in room two.
The remaining chapter was not part of this comparison.

## Timed lateral handoff

The City viewport moves the actor into a clear adjacent room by one pixel
per update until it reaches the landing. For 40 raw updates, movement and
dash input are locked while existing dash direction and progress stay
intact. The transition restores dash charge and climbing stamina. The
older immediate handoff is unchanged for callers that do not opt in.

Linux CelesteTAS crossings in each direction across the same City seam
verified the lock and placement. All 85 samples in the leftward dash and
all 46 samples through the rightward lock agreed with Rust. The original
rightward entry also showed a separate three-update freeze after the lock;
that pause, camera motion and other room-specific effects are not covered.

## Stationary spikes

The ordinary-dash preview renders simple red collision markers for static
spike strips in rooms with authored respawn points and no redirect trigger.
It checks the player's hurtbox and the approach direction after movement.
Two consecutive native deaths on the first upward strip agreed with the two
Rust replays: 182 present actor samples matched at f32 precision, including
both death ticks. Respawn took 95 raw ticks, then 35 more locked ticks
before control became available on the following tick. Other spike directions
have synthetic geometry tests; timed spikes, invincibility, death presentation,
and general fall recovery are outside this scope.

When a room has several authored spawns, the preview chooses the closest to
entry (first authored spawn breaks a tie) and keeps that checkpoint until the
next room. The choice agreed with four native CelesteTAS entrances into the
sixth City preview room: two from below, one from the left, and one from the
right. Two actual SDL death/respawn checks used different spawn points in
that room. A change-respawn trigger with one explicit node selects the authored
spawn closest to that node when the player's collider enters the trigger.
The new checkpoint remains selected after the player leaves it.

A native Linux CelesteTAS route through the seventh City preview room
and its Rust replay agreed on all 100 checkpoint samples through the first
spike death. The checkpoint changed from the room entry to the upper-left
spawn on the same update. Both SDL launchers reused the redirected spawn.
Respawn timing in this room was not matched to the original. Changes
without an explicit node and separate respawn-target triggers remain
outside the preview scope.


## Floor springs

The room preview includes stationary, player-usable floor springs. They
trigger on downward contact, launch the player upward without a jump press,
and restore dash charge and climbing stamina. They are marked in green in the
preview. Side springs, moving platforms, spring animation, and audio are not
included in this check.

Two CelesteTAS runs in the second Forsaken City room, one holding jump on later
bounces, agreed with 346 Rust position and velocity samples within 0.00001.
Both matched all three bounce ticks.

## Zip mover motor

For a single-target room zip mover, a rider starts a short windup. The block
accelerates toward the far endpoint, pauses, returns more slowly, and pauses
again before it can depart. Two native Linux CelesteTAS runs at different
rider offsets agreed with 798 Rust platform position samples across a full
round trip and the next departure. 688 samples agreed at f32 precision.
The maximum difference on either axis was 0.000062 pixels. This check is for
the motor only, not passenger collision or visual effects.

A separate Linux SDL input replay from the authored City arrival reached
the fourth room. That verifies reachability in the preview, not that the
same input clears the original rooms.

The Linux ordinary-dash preview renders the mover as a solid orange block.
The top surface carries a standing rider by the mover's whole-pixel
displacement. The two native neutral-input profiles above matched all 726
player position and velocity samples from the first falling tick through
the trip and next departure. Side pushes, crushing, lift boosts, attached
riders, and audiovisual effects are not covered by this check.

### Jumping off a mover

An ordinary jump can inherit recent zip mover motion. Horizontal inheritance
is capped in either direction, and downward motion does not lower the jump.
The most recent nonzero carry expires after a short grace period.

Four native CelesteTAS runs checked jumps during outward and return travel,
before the first departure, and after the platform had paused at the far
end. The Rust preview matched all 267 player position and velocity samples
from the first falling tick through the first 12 updates of each jump.
This does not cover wall jumps or other launches from moving solids.

The Linux City preview route now reaches the fifth room from the authored
arrival, using the zip mover in room four before crossing the upper seam.
This is a played preview route, not a matching original-game replay.

## Crumble blocks

The ordinary-dash preview has solid crumble blocks that warn when stood
on, disappear, then reform if their space is clear. Leaving early makes a
warned block disappear after the minimum warning; staying eventually
breaks it anyway. The preview shows warning and solid states using plain
markers. Climb-triggered crumbling and original artwork are not included.

Five Linux CelesteTAS runs checked staying on top, leaving at different
times, and clearing the block so it could reform. All 524 sampled player
positions and velocities matched, along with the observed solid/absent
transitions. In the two uninterrupted runs it reformed 121 updates after
disappearing.

An actual SDL route from the City arrival used a crumble block in the
fifth room and continued to the sixth. This verifies preview reachability,
not a matched native chapter route.

## Dash blocks

The ordinary-dash preview reads authored dash-block rectangles and shows
intact blocks as plain brown markers. Walking and dashing into blocks
with the dash flag disabled stop against them. In a straight horizontal
burst, the first dash-enabled block stops motion at the contact pixel and
breaks. The actor starts its rebound at 120 px/s away and 120 px/s up,
with a short automatic rise. Terrain or another solid at the same probe
takes precedence over the block.

A block marked permanent with an authored ID stays broken within the
current preview session, including death and room re-entry. IDs are
scoped by room; unmarked blocks return when their room is reloaded.
Resetting the preview starts a clean session. This state is not written
to a save file. Angled dash variants, other break sources, and original
effects remain outside this slice.

Both Linux SDL commands were checked for walking contact, break and
rebound, a disabled block, reset, and quit using a synthetic room.
Separate synthetic fixtures verify permanent and temporary breaks
through spike death and an outward and return room crossing. These are
not matched room replays.

The Linux 1.4.0.0 map import loaded 109 dash blocks, 43 marked permanent,
across all 824 room records. Both Linux SDL commands also broke the
authored block in Forsaken City's sixth preview room from a direct start
and restored it on a fresh reset. Neither check establishes original-game
break persistence or route parity.

## Repeatable single-dash crystals

The City preview restores a spent dash when the actor touches a repeatable
single-dash crystal. Its cyan marker disappears, a short world freeze begins,
and it returns after 150 simulated updates, counting the pickup update.
A pickup on the dash-press frame shares the dash freeze. A pickup reached
during the burst adds its own three raw frozen updates. A full dash charge
does not consume the crystal. The current slice does not handle low-stamina
pickup at full charge, one-use and two-dash variants, or original effects.

Two native Linux CelesteTAS runs used the authored crystal in the seventh
City preview room. One picked it up on the dash press; the other started at
the exact horizontal boundary and picked it up four raw updates later.
The Rust preview matched all 370 crystal-availability samples, including the
return 152 raw updates after each pickup. Both original starts restored one
dash before the next ground contact. This comparison does not establish
later wall-grab or full-route motion parity.

The pickup collision extends 8 pixels to either side, 6 pixels above
the authored position and 8 below; merely touching an edge does not
consume it. Twenty-four native starts checked the vertical sides of the
hitbox and the approach near a horizontal edge. A falling pickup in a
separate room-seven route now agrees with the original on contact, its
three frozen updates and the continuation, within a 200-update matching
movement prefix. The complete room route still differs later.

## Wall-jump steering during a dash

A wall jump can briefly lock horizontal steering. Dash startup and simulated
dash updates consume that lock; the three raw hitstop updates do not. In an
authored-arrival Linux CelesteTAS route, the Rust replay agrees on all 365
compared movement samples through the first room and into the second. The
route still stops at a later downward edge that is not covered by this check.

## Bottomless pits

In an ordinary room with a supported checkpoint and no lower room at the
drop, falling past the bottom keeps simulating until the player's collider
clears the death boundary. The original Linux City replay now matches 473
visible position and velocity samples and 66 player-absent ticks, including
checkpoint respawn and resumed steering. Downward room transitions are not
covered by this check.

## Grabbing jump around a tile corner

An airborne jump toward a stationary wall while holding grab spends stamina
and launches upward. A horizontal collision can hold its takeoff speed
briefly and restore it once the wall clears. The alternate Linux City replay
matches 253 movement samples through the first grab-jump corner before the
next unsupported dash-to-wall jump.

## Wall jump from a horizontal dash

A fresh, non-grabbing Jump near a stationary tile wall can end an airborne
horizontal dash and launch away from the wall. The two sides use the same
takeoff speeds. The alternate Linux City replay now matches 298 visible
movement samples through this case and the next fall; the earlier respawn
triggered by a confirm press is a separate behavior.

Press **Enter** after a pit death to shorten the wait before reload. In the
Linux capture, confirming on the fourth or nineteenth raw update after the
fall caused a reload 32 updates after the press. Confirming late did not
delay the default reload.

Spike deaths have four initial raw updates when confirming is ignored. Once
that freeze ends, confirming can shorten the reload the same way. Four
Linux CelesteTAS cases matched 2,160 visible movement samples and 360
player-absent ticks, including both pit and spike checkpoint recoveries.

## Old Site arrival

`strawberry-parity play-old-site-preview <content-dir>` starts at the first
authored Old Site spawn and plays the local wake-up frames before movement
is available. A Linux replay matched 389 position and velocity updates
from wake-up through the first rightward room handoff, including a direction
held during the lock. Its in-flight horizontal carry is kept until the
landing snaps to a whole pixel. The destination room label currently changes
one update earlier in the preview. Wake-up camera/audio and dream-block
behavior are not covered by this movement comparison.

### Dormant dream blocks

Before dream dash is unlocked, stationary dream blocks in the Old Site
preview are solid. Original Linux TAS comparisons matched all 64 tracked
samples from the diagonal dash clip and 43 from the normal jump and slide,
up to the separate wall-momentum restoration when clearing the bottom edge.
The blocks' moving variants, activation and traversal are not implemented by
this change.

The dormant wall also briefly retains incoming horizontal momentum. If
the standing collider clears its edge before that memory expires, ordinary
steering resumes from the retained speed. After this change, all 78
samples in the normal jump/slide clip match, including movement below the
stationary block; the 64-sample dash comparison is unchanged.

### Stationary dream dash

Direct room probes can unlock stationary dream blocks with
`--ordinary-dash --dream-dash`. Old Site's chapter preview still starts with
the blocks dormant. With the debug unlock, an ordinary dash into a stationary
block enters flight, preserves the resolved dash direction, and restores a
charge after emerging. The exit searches a small clearance around tight
corners, then briefly freezes movement.

Two CelesteTAS inputs started at the same Old Site room spawn with the
original's dream-dash ability enabled. The horizontal and up-left passes
matched Rust position, velocity, and dream-flight state across 187 fixed
updates, including the exit and subsequent movement. The chapter's unlock
scene, moving dream blocks, grab and jump exits, and original effects are not
covered by this check.

### Downward room handoffs

The ordinary-dash preview follows open downward seams as well as sides and
ceilings. An authored room can disable the drop. When the feet cross an
open seam above a mapped room, the handoff locks input for 40 updates,
retains the downward speed, and moves to 12 pixels inside the destination.
The handoff keeps the vertical carry until reaching that target.

Two private Linux CelesteTAS routes from Old Site's early shaft, one
dropping straight down and one stepping off the ledge, matched position,
velocity, and displayed room over 285 fixed updates through the drop and
landing. The preview loads the destination for movement on the seam
update; the original publishes its destination room label on the next
update. This does not compare the camera or transition artwork.

Before the mirror unlock, dream blocks with a path node are also solid at
their authored origin. They do not start their path while dormant. In the
direct unlock probe, traversal still applies only to blocks without a path;
moving-block traversal and carrying are separate work. The original Linux
preview kept the first path block in the long Old Site corridor stationary
for 180 standing updates, and Rust matched a further 42 dash/contact and
fall updates up to the original's spike death.

### The Old Site mirror

Crossing the mirror's interaction area and then leaving its wider range
starts the preview cutscene. Controls lock while Madeline stops and returns
to the mirror. At the end, controls return and stationary dream dash unlocks
for later rooms. The SDL preview uses local atlas sprites for the intact and
broken mirror.

Two private Linux CelesteTAS runs through the mirror from opposite sides
matched 3,670 position, velocity, and control-state samples from the
approaches through the pause and later movement. The chapter preview has reached the upper entrance
of the mirror room; the mirror scene itself was tested starting on the
lower approach. Reflection and shatter animation, camera and sound, and
the moving blocks after the unlock are not covered.

## Mirror Temple red flight

For the rightward launch from the uppermost red booster in a-01, a new
Up+Dash press can leave red flight after ten completed flight updates.
The normal dash takes over and samples the upward aim after its three
stationary updates. A held early press within the normal input buffer takes effect when the
charge is ready; a released or expired press and Up alone do not.

A locally staged Linux 1.4.0.0 comparison tested presses immediately
before and at the charge boundary, later along the same flight, held, released and expired presses, and an
Up-only control. This scope does not establish other booster directions,
a linked ascent to a-08, or a Mirror Temple clear.
