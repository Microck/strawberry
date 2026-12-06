# Stationary normal jump

The vertical step implements ordinary ground grace, a variable jump hold,
gravity, and whole-pixel landing against stationary terrain. Jump inputs
are supplied as explicit pressed and held values, not captured by a game
input subsystem. Horizontal motion and other player states are outside
this module.

Private Linux 1.4.0.0 prologue tests exercised stationary jumps with
10 and 35 ticks of held input. Each original replay agreed across two
fresh runs. Starting from the same checkpoint and using the same inputs
and tick intervals, the Rust step matched Y position, vertical velocity,
fractional carry, pre-movement grounded state, and vertical contact on
all 220 checked updates. Each case includes one takeoff and landing on the
room's authored floor. The original's Y values and contact events were not
used to drive the candidate after its checkpoint. Raising the gravity
coefficient from 900 to 901 caused the short replay to fail.

This is not evidence for ceilings, moving entities, combined movement,
other jump inputs, a full room, or a full chapter. No real-game trace
or original map is included.
