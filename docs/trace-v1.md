# Trace format v1

UTF-8, tab separated, with LF or CRLF and a newline after every row. Maximum
line length 8192 bytes. All columns are case-sensitive. No headers beyond
the first record and no trailing rows. This schema is deliberately small;
an extension that changes semantics must use a new version.

Header columns:

    strawberry-trace-v1    source    build_sha256    scenario    frame_count

- `source`: `vanilla` for the original, `rust` for the candidate, or `synthetic`
  for manually generated test data. These are declarations, not
  independently verified signatures.
- `build_sha256`: exactly 64 lowercase hex characters. Use a digest of the
  actual original managed assembly or Rust binary as appropriate.
- `scenario`: same identifier in both traces. For real runs the scenario
  must identify the same versioned input sequence and initial settings.
- `frame_count`: positive decimal frame count, checked against the stream.

Frame columns:

    tick    input    room    x    y    vx    vy    state    events

Ticks are decimal, contiguous, start at zero, and record state after each
simulation tick. `input` is a decimal u16 bitmask, to be frozen by the first
recorder/candidate pair; until then fictional fixtures use their own mask.
Room IDs and event names use ASCII alphanumerics plus `_-.:/`. Events are
comma-separated in emission order, or `-` for none. `state` is the canonical
decimal u16 player-state ID. Position and velocity columns are exactly eight
lowercase hex digits representing the raw finite IEEE-754 binary32 bits
in pixels or pixels per second. Signed zero is preserved on purpose.

The comparator rejects mixed synthetic/real roles and mismatched scenarios.
It compares state fields strictly, including both source-supplied input
masks, and detects length mismatches and corrupt tails. It never uses the
candidate as evidence for what vanilla should do. The build hashes need
not match: each identifies a separate executable. Keep actual trace data
outside the repository by default.
