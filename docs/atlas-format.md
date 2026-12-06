# Local atlas decoding

The atlas reader supports version-five binary metadata, normalized
sprite keys, source page stems, sprite rectangles, trim offsets, and
linked names. The RLE page decoder produces bounded row-major RGBA,
supports opaque and alpha runs, and exposes borrowed rectangular crops.
Malformed lengths, dimensions, repeated sprite keys, unsafe page stems,
unsupported versions, and trailing data are rejected.

The Linux 1.4.0.0 asset collection was checked privately: 22 metadata
files, 8,371 sprite records, 18 links, and six compressed RLE pages.
All 7,312 sprite rectangles on those six pages were in bounds. An
independent streaming reader reproduced all 624 bytes of one player
sprite crop. Other page types, texture compositing, animation, and
in-game visual parity are not implemented by this reader. CI uses
synthetic inputs and includes no original assets.
