//! Static artwork preview using files from a local game installation.

use std::{collections::BTreeMap, path::Path};

use strawberry_parity::{
    atlas::Sprite,
    room_run::RoomRun,
    terrain::RoomTiles,
    tileset::{Tilesets, MAX_TILESET_BYTES},
};

use super::{check, FrameTexture, GameplayAssets, Rect, Renderer, SDL_RenderCopyEx};

pub(super) struct TerrainArt<'a> {
    textures: BTreeMap<String, FrameTexture<'a>>,
    foreground: Tilesets<'a>,
    background: Tilesets<'a>,
}

#[derive(Clone, Copy)]
struct Paint<'a> {
    tile: [u8; 2],
    texture: &'a FrameTexture<'a>,
}

struct PaintGrid<'a> {
    width: usize,
    height: usize,
    cells: Vec<Option<Paint<'a>>>,
}

pub(super) struct RoomPicture<'a> {
    back: PaintGrid<'a>,
    front: PaintGrid<'a>,
}

impl<'a> TerrainArt<'a> {
    pub(super) fn load(
        renderer: &'a Renderer,
        assets: &mut GameplayAssets<'_>,
        fg: &'a [u8],
        bg: &'a [u8],
    ) -> Result<Self, String> {
        let foreground = Tilesets::decode(fg).map_err(|e| e.to_string())?;
        let background = Tilesets::decode(bg).map_err(|e| e.to_string())?;
        let mut textures = BTreeMap::new();
        for material in foreground.sets.values().chain(background.sets.values()) {
            if textures.contains_key(material.path) {
                continue;
            }
            let key = format!("tilesets/{}", material.path);
            let texture = assets.upload(renderer, &key, |sprite| {
                sprite.rect.width <= 512 && sprite.rect.height <= 512
            })?;
            textures.insert(material.path.to_owned(), texture);
        }
        Ok(Self {
            textures,
            foreground,
            background,
        })
    }

    pub(super) fn rules(dir: &Path) -> Result<(Vec<u8>, Vec<u8>), String> {
        let read =
            |file| super::super::read_limit(&dir.join(file), MAX_TILESET_BYTES, "local tile rules");
        Ok((read("ForegroundTiles.xml")?, read("BackgroundTiles.xml")?))
    }

    pub(super) fn prepare(
        &'a self,
        room: &RoomRun,
        bg: RoomTiles,
    ) -> Result<RoomPicture<'a>, String> {
        let fg = &room.collision.terrain;
        Ok(RoomPicture {
            back: self.grid(&self.background, bg.dimensions(), |x, y| bg.material(x, y))?,
            front: self.grid(&self.foreground, fg.dimensions(), |x, y| fg.material(x, y))?,
        })
    }

    fn grid(
        &'a self,
        rules: &Tilesets<'_>,
        (width, height): (i32, i32),
        material: impl Fn(i32, i32) -> Option<u8>,
    ) -> Result<PaintGrid<'a>, String> {
        let mut cells = Vec::with_capacity(width as usize * height as usize);
        for y in 0..height {
            for x in 0..width {
                let paint = match material(x, y) {
                    None => None,
                    Some(id) => {
                        let style = rules
                            .sets
                            .get(&id)
                            .ok_or_else(|| format!("unknown tile material: {}", char::from(id)))?;
                        let texture = self
                            .textures
                            .get(style.path)
                            .ok_or("missing terrain texture")?;
                        let sample = |tx, ty| {
                            if (0..width).contains(&tx) && (0..height).contains(&ty) {
                                material(tx, ty)
                            } else {
                                Some(id)
                            }
                        };
                        rules
                            .preview_tile(id, x, y, sample)
                            .map(|tile| Paint { tile, texture })
                    }
                };
                cells.push(paint);
            }
        }
        Ok(PaintGrid {
            width: width as usize,
            height: height as usize,
            cells,
        })
    }
}

impl RoomPicture<'_> {
    pub(super) fn draw(&self, x: i32, y: i32) -> Result<(), String> {
        self.back.draw(x, y)?;
        self.front.draw(x, y)
    }
}

// A scripted viewport can extend past the room on either axis. Intersect
// the half-open pixel view with the room's tile range while it is still signed.
fn visible_tiles(camera: i32, pixels: i32, count: usize) -> std::ops::Range<usize> {
    let first = i64::from(camera).div_euclid(8);
    let last = (i64::from(camera) + i64::from(pixels) - 1).div_euclid(8) + 1;
    let clip = |tile: i64| (tile.max(0) as usize).min(count);
    clip(first)..clip(last)
}

impl PaintGrid<'_> {
    fn draw(&self, camera_x: i32, camera_y: i32) -> Result<(), String> {
        for y in visible_tiles(camera_y, super::HEIGHT, self.height) {
            for x in visible_tiles(camera_x, super::WIDTH, self.width) {
                if let Some(p) = self.cells[y * self.width + x] {
                    p.draw(x as i32 * 8 - camera_x, y as i32 * 8 - camera_y)?;
                }
            }
        }
        Ok(())
    }
}

fn clipped_cell(sprite: Sprite, tile: [u8; 2], x: i32, y: i32) -> Option<(Rect, Rect)> {
    let [tx, ty] = tile.map(|v| i32::from(v) * 8);
    let [dx, dy] = sprite.draw_offset;
    let [max_x, max_y] = sprite.untrimmed_size.map(i32::from);
    let left = tx.max(dx);
    let top = ty.max(dy);
    let right = (tx + 8).min(dx + i32::from(sprite.rect.width)).min(max_x);
    let bottom = (ty + 8).min(dy + i32::from(sprite.rect.height)).min(max_y);
    let w = right - left;
    let h = bottom - top;
    if w <= 0 || h <= 0 {
        return None;
    }
    Some((
        Rect {
            x: left - dx,
            y: top - dy,
            w,
            h,
        },
        Rect {
            x: x + left - tx,
            y: y + top - ty,
            w,
            h,
        },
    ))
}

impl Paint<'_> {
    fn draw(self, x: i32, y: i32) -> Result<(), String> {
        let Some((src, dest)) = clipped_cell(self.texture.sprite, self.tile, x, y) else {
            return Ok(());
        };
        let t = self.texture;
        check(unsafe {
            SDL_RenderCopyEx(
                t.renderer.0.as_ptr(),
                t.handle.as_ptr(),
                &src,
                &dest,
                0.0,
                std::ptr::null(),
                0,
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use strawberry_parity::atlas::SpriteRect;

    #[test]
    fn tile_culling_intersects_signed_half_open_camera_rectangles() {
        assert_eq!(visible_tiles(-8, 320, 43), 0..39);
        assert_eq!(visible_tiles(-7, 320, 43), 0..40);
        assert_eq!(visible_tiles(-319, 320, 43), 0..1);
        assert_eq!(visible_tiles(-320, 320, 43), 0..0);
        assert_eq!(visible_tiles(-8, 180, 24), 0..22);
        assert_eq!(visible_tiles(7, 180, 24), 0..24);
        assert_eq!(visible_tiles(24, 320, 43), 3..43);
        assert_eq!(visible_tiles(344, 320, 43), 43..43);
        assert_eq!(visible_tiles(i32::MIN, 320, 43), 0..0);
        assert_eq!(visible_tiles(i32::MAX, 320, 43), 43..43);
    }

    #[test]
    fn clips_both_source_and_destination_to_the_trimmed_atlas_region() {
        let sprite = Sprite {
            page: 0,
            rect: SpriteRect {
                x: 20,
                y: 30,
                width: 10,
                height: 8,
            },
            draw_offset: [5, 6],
            untrimmed_size: [16, 16],
        };
        let (source, dest) = clipped_cell(sprite, [0, 0], 100, 12).unwrap();
        assert_eq!((source.x, source.y, source.w, source.h), (0, 0, 3, 2));
        assert_eq!((dest.x, dest.y, dest.w, dest.h), (105, 18, 3, 2));
        let (source, dest) = clipped_cell(sprite, [1, 1], 90, 60).unwrap();
        assert_eq!((source.x, source.y, source.w, source.h), (3, 2, 7, 6));
        assert_eq!((dest.x, dest.y, dest.w, dest.h), (90, 60, 7, 6));
        assert!(clipped_cell(sprite, [2, 0], 90, 60).is_none());
    }
}
