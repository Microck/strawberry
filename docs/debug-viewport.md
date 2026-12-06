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
