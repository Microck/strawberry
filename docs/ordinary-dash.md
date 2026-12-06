# Ordinary dash motion

The fixed-step dash actor is separate from the prologue's bird lesson.
At entry and the next three ticks it does not move. The launch samples the
current digital aim; changing aim after launch does not redirect the burst.
Neutral aim uses facing. The actor moves for ten ticks at 240 px/s, followed by
an exit step at 160 px/s with a 0.75 multiplier on upward speed.

This slice covers the unobstructed digital dash and a preview-only stop on
stationary collision. It does not cover refill objects, collision correction,
pre-dash momentum, special jumps,
moving platforms, assistance, or full Forsaken City play.

In either Linux SDL preview command, add `--ordinary-dash` and press **X**
while holding the arrow keys for the desired direction. The option supplies
one initial charge and refills it on stable ground. It is mutually exclusive
with `--story-content` and leaves the prologue launcher unchanged. While
enabled, this mode stops at room bounds instead of using the prologue-only
fall checkpoint. Dash contact skips advanced wall and floor responses.
