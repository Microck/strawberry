# Original map import

`cargo run --locked -- map-info /local/Content/Maps/1-ForsakenCity.bin`
inspects a map from a user's local installation without changing it. The
decoder borrows UTF-8 data, resolves the string table, preserves node order
and unknown entity names, and understands all eight attribute tags. It
rejects invalid indices, identifier/header mismatches, truncated fields,
excessive tree depth and RLE expansion, and trailing data. Its 16 MiB input
limit is intentionally above the reference game's largest shipped map.

Format cross-reference: the MIT-licensed
[celeste_rs format reader](https://github.com/maddymakesgames/celeste_rs/blob/master/lib/src/maps/reader.rs)
documents the tags and lookup table. Strawberry has its own bounded
decoder. Tests construct their own files in code and include no game maps.

Local acceptance used the exact 27 BinaryPacker map files from the private
Linux 1.4.0.0 install: all decoded to their last byte. The counts measure
serialized room records, not playable rooms or entity parity. No original
map, map derivative, screenshot or per-map private trace was committed.
