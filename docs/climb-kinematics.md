# Stationary wall climb kinematics

The attached-climb component advances grab lockout, vertical momentum,
stamina and whole-pixel movement. The caller supplies contact facts
from its own probes. This component does not decide when to enter or
leave the climb state, or implement horizontal grab snap, ledge hops,
climb jumps, moving walls or wall boosters. The room viewport and
replay still use normal locomotion until these transitions are wired.

Two private Linux 1.4.0.0 captures exercised 59 attached updates in
total. Vertical position, speed, fractional carry, stamina and grab
delay matched bit-for-bit over ascent, idle and descent. The probes
did not cover ceiling contact, exhausted release, or the hop that
ended one climb. Only synthetic tests are stored here.
