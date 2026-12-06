# Two-axis normal locomotion

The normal locomotion step queries ground at the starting position,
updates horizontal and vertical velocities, adds directional jump boost,
then sweeps horizontally before vertically. Terrain queries are supplied
by the caller. This does not implement other player states, moving
entities, corner correction, or the full collision response.

The shipped Linux 1.4.0.0 replay exposed an airborne horizontal rounding
difference from the .NET source oracle. The combined step uses a separate
path that widens the airborne acceleration product before rounding it to
f32, which matches the checked runtime cases. This is an empirical fit,
not a claim about the original compiler or all input ranges. The public
source-oracle function remains unchanged and still matches all 4,992
generated outcomes.

One directional jump from rest and one with a running start were each
captured twice in fresh original runs. The Rust candidate matched 220
updates for both coordinates, both speeds, both fractional carries,
pre-movement grounded state and axis contacts. Each replay includes one
landing, but no horizontal collision. The candidate used only each
initial snapshot, authored room terrain, tick intervals and input, not
later original outputs. This does not establish an entire playable room.
