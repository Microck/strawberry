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
