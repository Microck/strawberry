# Linux debug viewport

Build with `cargo build --locked --offline --features sdl2` on Linux
with the SDL2 runtime installed. On Debian/Ubuntu the runtime library
is provided by `libsdl2-2.0-0`. The normal build remains independent of
SDL. To start the prologue preview at the authored arrival-room spawn:

`strawberry-parity play-prologue-preview <content-dir>`

Point it at your local game's `Content` directory. This uses the local
player and terrain graphics, enables the English encounter, and follows
room exits. It starts at the spawn, not the original menu or arrival
cinematic. It stops at the prologue exit without loading chapter one.

A private SDL keyboard-queue run used this launcher from the authored
spawn, crossed all four room handoffs, confirmed all 12 English pages,
crossed the collapsing bridge, completed the dash lesson, and reached
the preview exit. Reset restarted the launcher and Escape closed it.
This checks the playable preview, not original prologue parity.

Open a room from your own local game copy using:

`strawberry-parity play-room <map.bin> <room> <x> <y>`

The last two arguments are a standing checkpoint in world pixels.
Left/Right move, Space jumps, R resets to the checkpoint, and Escape
closes the window. Leaving the room stops simulation; reset to start
again. This is a geometric debug view, not original game presentation:
it shows authored solids, stationary one-way platforms, and the actor's
standing bounds. Other entities, authentic assets, UI, sound, and room
transitions are not implemented here.

Private native Linux QA drove SDL keyboard events through a prologue
route, reached a right-side exit, reset, and closed the window. An
offscreen framebuffer capture was inspected for the terrain, actor,
and camera. This tests the debug viewport and input event handling;
desktop compositor and original visual/audio parity are unverified.

Use `play-route` with the same arguments to follow an unobstructed
side exit. The debug camera switches to the next room immediately.
This does not reproduce the original transition animation or timing.

In live ordinary-dash gameplay, P pauses. Release P and press it again
once the pause card is shown to resume the same room and player. Release
held gameplay keys and press them again to move after resuming. Chapter
results do not open the ordinary pause card. This pause does not save
anything. Escape still closes the viewport, and the separate Old Site
Save & Quit option keeps its own controls.

Select an installed B- or C-side for a staged geometry preview without
typing room names or coordinates:

`strawberry-parity play-side-preview <content-dir> <chapter 1–7 or 9> <B|C>`

For example, `play-side-preview /local/Content 1 B` selects chapter
one's local B-side. The command requires one matching installed map
with the correct header, then uses the first authored spawn in the
first room with a player spawn in map order. It runs the same geometry
controls as `play-room` and accepts the same grab mode. It is not the
original selector or canonical arrival, does not follow room transitions,
and never loads or writes a campaign save or unlocks a side.

Both commands accept an optional `--atlas-dir <dir>` pointing to the
local `Content/Graphics/Atlases` directory. This draws trimmed player
body frames with the game's player origin and mirrors them around that
origin. Idle, run, ascent and descent cycle selected frames at fixed
preview intervals. The geometric terrain and camera remain unchanged.
Hair, effects, and the original animation state machine are not
implemented. No original textures are bundled, and a missing or
incompatible atlas results in an error rather than a silent fallback.

Use `--graphics-dir <dir>` instead of `--atlas-dir` to preview both
terrain layers and the player. Point it to the local `Content/Graphics`
directory. The preview places background before foreground, chooses
weighted variants by stable room coordinates, and clips trim for each
8×8 tile. It does not reproduce chapter-wide stitching, the original
random stream, parallax, decals, animated overlays or foreground effects.

Hold Shift near a stationary wall to grab it. While holding Shift,
Up climbs and Down descends; let go to drop. Away from a grip,
Down allows fast-fall once the player reaches ordinary falling speed.
On the ground, Down engages the shorter crouch collider and slows
horizontal movement. The asset preview does not have a crouch pose. Climbing from the
normal state and ordinary static ledge hops are experimental.
Space can launch an ordinary stationary-wall jump while airborne
and not grabbing. Jumping while attached, moving walls and a separate
climb sprite are not implemented.

Both interactive commands buffer a held Space press for up to 0.08 seconds
for supported jumps, as in [buffered replay](room-replay.md). Releasing Space
cancels a pending press. Older edge-injected replay commands are unchanged.
Private SDL keyboard-queue tests repeated a 230-update prologue route in each
interactive command and matched every rendered actor position against buffered
replay from the same integer checkpoint, including a wall jump one update
after pressing Space. The previous edge-only build missed that jump. Reset
and quit were checked in both commands, plus one side handoff in `play-route`.

In the bridge room, the normal controls now drive the bridge collapse.
After a fall, the actor disappears, the room reloads at its authored
spawn, and the short respawn pause ends before movement resumes. This
only applies to bridge rooms with one valid spawn and no lower handoff
or checkpoint redirect. Preview shake durations use a repeatable local
random stream, not the original game's shared stream. The bridge drawing
removes released planks; it does not draw the original shake or fall
effects, death animation, or screen wipe.

Private SDL keyboard-queue tests observed two consecutive falls and
respawns in each interactive command, and repeated the same cycle with
terrain and player graphics enabled. Planks returned at respawn, the
actor was hidden during the 67-update absence, and reset and quit
still worked. This checks preview behavior, not native visual parity.

## English prologue conversation

Pass `--story-content <content-dir>` to either viewport command, with the
`Content` directory from your own local Linux 1.4.0.0 game copy. It can be
combined with `--graphics-dir` or `--atlas-dir`. Without it, normal preview
behavior is unchanged.

Walk toward the first prologue encounter to open the textbox. Read each page
and press Enter when the arrow appears. Text and glyphs are read from the
local English dialogue and GUI atlas, not bundled. The preview locks player
input, plays the two scripted walks at their dialogue cues, and returns
control after the last page. Enter does not skip a revealing page.

The preview now draws the local textbox art, speaker portraits and confirm
button. Portraits use a still expression frame and are mirrored when the
script places them on the right. The box closes between speakers or sides
and at non-silent cues. This is not a pixel match: original portrait
animation, exact font layout, cue effects, camera pans, and audio remain
outside the preview.

Private SDL keyboard-queue runs completed all 12 English pages in both
commands (including one run with terrain and player graphics), observed both
scripted walks, and moved again after the textbox closed. A too-early press
and key repeats did not advance pages. Reset reopened the encounter and
Escape closed the window. Without the option, both commands reproduced the
previous 230-update input route and its reset behavior. These are viewport
checks, not a match of the original scene's presentation or full timing.

Private tests checked both character skins, all 12 portrait placements and
flip directions, and the eight textbox close slots against the original
English scene. This checks speaker presentation and transition order, not
pixel output or the length of skipped effects.

## Bridge rescue

In the prologue bridge room, `--story-content` also enables the authored
bird's rescue entrance. After the player jumps into the late-bridge
window, the preview slows the actor and bridge updates to a stop. When
prompted, hold Up and Right and press X to dash to the ledge. Early presses
and presses without both directions do not start the dash. Landing on
the ordinary route starts the end-card sequence. Its text comes from
the local English dialogue file. Both commands stop at the prologue
exit rather than opening the next chapter.

The ending uses a simple backdrop and fade. The alternate ledge climb,
original snow, camera movement, fanfare, saves and chapter selection are
not reproduced.

Two private CelesteTAS crossings reached the original rescue. From their
captured entrance snapshots, the Rust model matched position, carry,
velocity and the first frozen update across 50 updates in each run.
Three further captures matched 100 snapshots each from the prompted
up-right dash through landing and the stationary hold. The original
rejected an edge 338 updates after freezing and accepted one at 339.
These are bounded checks,
not a comparison of the whole crossing or its random stream.

Both SDL commands reached the rescue from the authored bridge spawn with
ordinary keyboard inputs, refused an early press and a right-only press,
then accepted Up and Right plus X and landed. Reset and quit worked.
The same route without the option does not enter the rescue.

Three native TAS runs placed the cutscene end 482 updates after first
ground contact and the level exit 696 updates after it. Both SDL commands
reached the local end card, displayed it centered, then stopped at the
preview exit. This is not a full playthrough from the start or a pixel
comparison of the original ending.
