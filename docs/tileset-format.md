# Local tileset rules

The bounded tileset reader recognizes the UTF-8 subset used by the
foreground and background tile-definition files: material IDs, local
texture keys, optional inherited rules, neighbor masks, center and
padding rules, variant coordinates, and optional overlay names. It
does not process external references, load textures, or choose a
variant. The material’s own rows precede a direct copy source’s authored rows,
including repeated coordinates used as weights. Each material keeps
its own texture key and ignore policy.

Neither the XML nor any texture is bundled. Room stitching, tile
selection and rendering are separate from rule decoding.

The map importer keeps authored foreground material identifiers and
can read the separate `bg` layer without treating it as collision.
Empty cells and room-local bounds use the same grid rules as before.
