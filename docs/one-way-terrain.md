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
