# Room-local terrain

`RoomTerrain::from_room` converts a decoded room's authored solid layer
into an occupancy grid. Cells are 8 by 8 pixels. The room dimensions
round up to whole cells, `0` is empty, and missing entries in shortened
rows or absent layers are empty. Rectangle overlap uses integer pixel
coordinates relative to the room, with the right and bottom edges
excluded. Outside this grid, the room contributes no authored solids.

Local acceptance imported the terrain layer of all 824 room records in
the 27 maps from Linux 1.4.0.0. Unit tests use synthetic room nodes.
This is import coverage, not agreement with the running game's collision
grid: neighboring rooms, fillers, chapter borders, and entity colliders
are not in this grid. Player movement does not use this API yet. No
original tile data is included in the repository.
