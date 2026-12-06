# Linux debug viewport

Build with `cargo build --locked --offline --features sdl2` on Linux
with the SDL2 runtime installed. On Debian/Ubuntu the runtime library
is provided by `libsdl2-2.0-0`. The normal build remains independent of
SDL. Open a room from your own local game copy using:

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
