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
