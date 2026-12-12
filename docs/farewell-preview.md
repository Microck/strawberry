# Farewell opening preview

Use a local Linux installation and its English dialogue, graphics and map.
From the repository root, run

```sh
cargo run --locked --offline --features sdl2 -- play-farewell-preview /path/to/Celeste/Content
```

This standalone command starts at the first authored player entry. It takes
no save path and does not add Farewell to chapter select or campaign progress.

## Play the opening

1. Move right with the arrow keys. Use Space to jump up the small steps.
   On the last step, keep moving right and hold the jump long enough to
   cross the story event while rising. A short jump can miss it.
2. In the next room, stop at the gravestone. Nudge left or right until
   the window title says **Enter to talk**. Crossing the stone alone
   leaves you in control.
3. Press Enter once. After the walk, wait for the dialogue advance
   indicator and press Enter for each page. The first movement cue brings
   the player a step closer. When the last panel closes, movement and
   jumping resume in this room.
4. Run right to the edge of the ledge. Hold Space to jump, then press X
   while still holding Right near the top of the jump. Aim to descend
   into the glowing orb. An early dash or a jump alone can miss it.
   After a fall, run back to the edge and try again. You can skip the
   conversation on this retry.
5. Release the arrows during the ascent. The launch carries you through
   the ceiling into the next room. After the first cloud dips and rises,
   you can steer the rebound. R restarts the preview. Escape quits.

## Evidence and limits

The event belongs only to this preview. A successful crossing queues a
single room change. The source update returns before the viewport loads
the destination. The player keeps the room-relative position, rise,
fractional movement, jump state and dash control. A fresh room spawn is
never used for this story transfer.

Paired staged runs of the original with ordinary inputs distinguished a
near-center Talk from waiting on the same support. Talk led to a locked
walk. Advancing the conversation led to a second, smaller movement,
control return and a successful jump. Waiting after Talk remained locked
over the tested interval.

After the conversation, a running jump and eastward dash reached a catch,
a vertical launch and a rebound on the first cloud. The matched jump
without a dash fell and returned to the same room. Further approaches
reached the catch while coasting after releasing Right. These original runs
used the local chapter loader and CelesteTAS. The Rust checks used the
standalone SDL command above.

The preview uses the gravestone and the aligned upper room to place the
catch. It checks a descending approach from the left. The ascent must
reach a real upward exit, and the inlet must contain the matching cloud.
The preview uses the ordinary upward handoff and the moving cloud's own
support and rebound. It never starts the player at an inlet spawn.

The Rust preview uses Enter for this interaction, within two horizontal
pixels of the standing landmark. This stop and the catch window cover
specific approaches. The full interaction ranges, dialogue timing,
cinematic poses, camera, audio and later encounters remain unverified.
The preview starts with player control and omits the opening cinematic.
It does not establish a campaign start or a chapter clear.

For the synthetic checks, run
`cargo test --locked --offline --lib room_farewell_intro`.
