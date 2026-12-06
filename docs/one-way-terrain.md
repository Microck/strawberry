# Standing collision with one-way platforms

Room collision loads authored solid tiles and the stationary
`jumpThru` entity. The standing collider sees solids in every direction.
A one-way platform obstructs only a downward crossing from above;
standing ground probes use that same rule. A separate overlap query
allows the normal actor's upward assist before its usual axis sweeps.
Dynamic entities, ledge blockers, and other player states are not
included. A room-local query does not stitch adjacent rooms.

All 824 room records in the 27 privately supplied original maps parsed,
including 876 authored one-way placements. A private game probe seeded
upward motion below a platform in Linux 1.4.0.0. The actor rose through
it and landed on it. Two fresh original runs agreed, and Rust matched
85 updates for both coordinates, both speeds, both carries, ground and
axis contacts. The original's contact was a one-way platform; leaving
out the upward assist created 18 differing rows. This tests that seeded
scenario, not a naturally played room or a room transition. No original
game data or captured trajectory is committed.

## Intact bridge preview

The room loader also reconstructs the bridge's one-way plank spans,
including its wider posts and the gap specified by two map nodes.
Native Linux captures matched all 85 spans at entry and respawn in
two separate runs. All 27 original maps still load room collision
for their 824 room records. This is a geometry check, not a test of
the original bridge collapse, visual variants, or full-room play.


## Collapse timing model

The separate bridge model queues shaking planks and reports when their
collision should be released. It uses world time, not the player update
count. It is wired to room collision in the opt-in replay below and
in the [playable bridge preview](debug-viewport.md). Older replays
still use intact geometry.

Two private Linux 1.4.0.0 captures recorded 18 queue events and 18
releases each. The model reproduced their world ticks and plank order
from captured player positions and the native initial random durations.
In both runs the last plank took 11 world updates after queuing, though
the player only updated three times before dying. This checks the early
collapse scheduler and shake lifetime, not the random stream, later
collapse thresholds in a live crossing, death, respawn, or the renderer.

## Collapse replay

`replay-collapse` takes the same arguments as [story replay](story-replay.md)
plus a final path to a local, whitespace-separated file of shake durations
in seconds. It uses a duration only when the bridge requests a random
draw, rejects missing, unused, or out-of-range values, and reports a
`bridge-events` column. For example, `q0:11` queues the twelfth plank of
the first bridge, and `r0:11` removes its collider. The actor moves
before the world step, so the removal affects the next actor update.

With the initial native draws and story cues supplied, this entry point
matched all 2,702 and 2,691 actor updates in two original traces through
leaving the preview's room bounds. It also matched all 34 plank events
in each range. The world-clock model independently covered the remaining
post-death timing, but the replay does not continue after the actor leaves
the room. No original data or recordings are bundled.
