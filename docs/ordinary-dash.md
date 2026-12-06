# Ordinary dash motion

The fixed-step dash actor is separate from the prologue's bird lesson.
At entry and the next three ticks it does not move. The launch samples the
current digital aim; changing aim after launch does not redirect the burst.
Neutral aim uses facing. The actor moves for ten ticks at 240 px/s, followed by
an exit step at 160 px/s with a 0.75 multiplier on upward speed.

This slice covers the unobstructed digital dash and a preview-only stop on
stationary collision. It does not expose a new keybinding on its own or cover
inventory, refill, collision correction, pre-dash momentum, special jumps,
moving platforms, assistance, or full Forsaken City play.
