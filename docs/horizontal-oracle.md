# Horizontal movement source oracle

The first migrated unit covers only horizontal run/friction in the
public [Celeste Player.NormalUpdate](https://github.com/NoelFB/Celeste/blob/1b0ce45c75e05649ae91b44a8bb6b196684e4352/Source/Player/Player.cs#L2878-L2895),
with the public [Monocle float Approach](https://github.com/JamesMcMahon/monocle-engine/blob/759c15ad6a59c4855db36fd0dfc1970cef9607a5/Monocle/Util/Calc.cs#L852-L855).
The extractor verifies exact source hashes. It lifts the branch unchanged
apart from replacing surrounding engine objects with scalar inputs, and
compiles it with .NET 8 in a temporary directory. The downloaded C# and DLL
are not committed. CI fixtures contain only small generated numerical data.

Rust Anything 5.1.1 analyzed the isolated C# unit as a P/Invoke candidate.
For this scalar check the Rust function is compared directly to the C#
oracle with raw f32 bit patterns, including signed zero and speeds next to
the cap. This avoids inferring precision behavior from JSON numbers or
introducing a native bridge into either game.

Use local copies of the pinned, publicly released files linked above:

    python3 scripts/generate_horizontal_oracle.py /local/Player.cs /local/Calc.cs > /tmp/recorded.tsv
    cmp /tmp/recorded.tsv tests/oracles/horizontal-source.tsv
    python3 scripts/generate_horizontal_oracle.py /local/Player.cs /local/Calc.cs --full > /tmp/full.tsv
    STRAWBERRY_HORIZONTAL_ORACLE=/tmp/full.tsv cargo test --test horizontal -- --ignored

Rows are input speed bits, direction (-1/0/1), context bitmask, elapsed
seconds bits, and output speed bits. Context bits in order are grounded,
ducking, Cold Core, holding, and in space. Timing inputs are controlled test
values; they do not establish the fixed step actually used by the shipped
Linux game. The full catalog tests 4,992 exact scalar outcomes; 768 run in
ordinary CI. This does not yet test the shipped executable, engine state
transitions, collisions, jump/dash, or a full room.

## Whole-pixel integration

A separate `PixelAxis` applies movement as whole pixels and carries the
fractional remainder into the next tick. Restoring a replay checkpoint
requires both values, not just the visible position. Synthetic unit tests
exercise positive and negative midpoint ties, nonzero carry, and invalid
movements.

A private Linux 1.4.0.0 prologue probe recorded 139 original grounded
updates after a local checkpoint. The Rust probe reproduced X position,
horizontal velocity, and fractional carry bit for bit when supplied the
same horizontal inputs, tick interval, and starting snapshot. The
instrumented original injected a short horizontal axis sequence. This
checks one unobstructed walk-and-stop scenario only, not the input
subsystem, spawn behavior, collision, room parity, or a full-game replay.

## Collision-aware pixel stepping

`advance_until_blocked` queries each successive whole-pixel destination,
stopping before the first blocked pixel and discarding fractional carry
on contact. The caller supplies the collision query and handles any
change in velocity or actor state. The original's moving solids, corner
correction, state-specific responses, and vertical locomotion are not
implemented by this API.

A private Linux 1.4.0.0 prologue test replayed a held horizontal input
into a static wall. Two fresh original runs agreed across the checked
window. With identical initial position, carry, velocity, input, and
tick interval, the Rust probe matched X position, horizontal velocity,
fractional carry, and the horizontal contact flag on all 190 checked
updates (36 contacts). The candidate used room-local authored terrain.
It did not use reference position or contact to drive subsequent steps.
This verifies that single grounded wall scenario, not full room parity.
