# Ordinary dash motion

The fixed-step dash actor is separate from the prologue's bird lesson.
At entry and the next three ticks it does not move. The launch samples the
current digital aim; changing aim after launch does not redirect the burst.
Neutral aim uses facing. The actor moves for ten ticks at 240 px/s, followed by
an exit step at 160 px/s with a 0.75 multiplier on upward speed.

This slice covers the unobstructed digital dash and a preview-only stop on
stationary collision. It does not cover refill objects, collision correction,
pre-dash momentum, special jumps, moving platforms, assistance, or full
Forsaken City play.

In either Linux SDL preview command, add `--ordinary-dash` and press **X**
while holding the arrow keys for the desired direction. The option supplies
one initial charge and refills it on stable ground. It is mutually exclusive
with `--story-content` and leaves the prologue launcher unchanged. While
enabled, this mode stops at room bounds instead of using the prologue-only
fall checkpoint. Dash contact skips advanced wall and floor responses.


## Reference check

CelesteTAS on the local Linux 1.4.0.0 game exercised three stationary dash
starts in Forsaken City: hold up, release up before launch, and hold up-right.
From the press through the exit step (15 ticks each), all velocity components
matched at f32 precision. Both axes matched bit for bit in the last two
profiles; the up-only position differed by one f32 rounding unit on two
ticks. This does not verify the subsequent normal movement or any collision
case.

To start directly at Forsaken City's authored arrival with locally supplied
graphics, use `strawberry-parity play-city-preview <content-dir>`. The
preview does not yet support the upward exit from the arrival room.
