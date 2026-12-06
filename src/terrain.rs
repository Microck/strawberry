//! Room-local static terrain. Chapter stitching and entity colliders are separate.

use crate::map::{Node, Value};
use std::fmt;

const TILE: i32 = 8;
const MAX_TILES: usize = 1 << 20;

#[derive(Debug, PartialEq, Eq)]
pub struct TerrainError(pub &'static str);

impl fmt::Display for TerrainError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for TerrainError {}

#[derive(Debug, PartialEq, Eq)]
pub struct RoomTiles {
    columns: i32,
    rows: i32,
    materials: Vec<u8>,
}

fn attr<'n, 'a>(node: &'n Node<'a>, name: &str) -> Option<&'n Value<'a>> {
    node.attributes
        .iter()
        .find(|(k, _)| *k == name)
        .map(|p| &p.1)
}

fn dimension(room: &Node<'_>, name: &str) -> Option<i32> {
    let n: i32 = match attr(room, name)? {
        Value::Byte(n) => (*n).into(),
        Value::Short(n) => (*n).into(),
        Value::Int(n) => *n,
        _ => return None,
    };
    (n > 0).then_some((n - 1) / TILE + 1)
}

impl RoomTiles {
    /// Import background material identifiers without taking part in collision.
    pub fn background(room: &Node<'_>) -> Result<Self, TerrainError> {
        Self::read(room, "bg")
    }

    fn read(room: &Node<'_>, layer_name: &str) -> Result<Self, TerrainError> {
        if room.name != "level" {
            return Err(TerrainError("expected a level node"));
        }

        let columns = dimension(room, "width").ok_or(TerrainError("invalid room width"))?;
        let rows = dimension(room, "height").ok_or(TerrainError("invalid room height"))?;
        let size = (columns as usize)
            .checked_mul(rows as usize)
            .filter(|&n| n <= MAX_TILES)
            .ok_or(TerrainError("room terrain is too large"))?;
        let mut materials = vec![b'0'; size];
        let mut layers = room.children.iter().filter(|n| n.name == layer_name);
        if let Some(layer) = layers.next() {
            if layers.next().is_some() {
                return Err(TerrainError("multiple terrain layers"));
            }
            match attr(layer, "innerText") {
                None => {}
                Some(Value::Text(text)) => {
                    for (y, line) in text.lines().enumerate() {
                        if y >= rows as usize || line.len() > columns as usize {
                            return Err(TerrainError("terrain layer exceeds room size"));
                        }
                        for (x, tile) in line.bytes().enumerate() {
                            if !tile.is_ascii_alphanumeric() {
                                return Err(TerrainError("invalid terrain material"));
                            }
                            materials[y * columns as usize + x] = tile;
                        }
                    }
                }
                Some(_) => return Err(TerrainError("invalid terrain layer text")),
            }
        }
        Ok(Self {
            columns,
            rows,
            materials,
        })
    }

    pub fn dimensions(&self) -> (i32, i32) {
        (self.columns, self.rows)
    }

    /// Return the authored material, treating zero and out-of-room cells as empty.
    pub fn material(&self, x: i32, y: i32) -> Option<u8> {
        if !(0..self.columns).contains(&x) || !(0..self.rows).contains(&y) {
            return None;
        }
        let material = self.materials[y as usize * self.columns as usize + x as usize];
        (material != b'0').then_some(material)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct RoomTerrain(RoomTiles);

impl RoomTerrain {
    /// Import the room's authored solid tile layer. Missing cells are empty.
    /// No room position, entity, filler, or chapter-edge rules are applied.
    pub fn from_room(room: &Node<'_>) -> Result<Self, TerrainError> {
        RoomTiles::read(room, "solids").map(Self)
    }

    pub fn dimensions(&self) -> (i32, i32) {
        self.0.dimensions()
    }

    pub fn material(&self, x: i32, y: i32) -> Option<u8> {
        self.0.material(x, y)
    }

    pub fn tile_is_solid(&self, x: i32, y: i32) -> bool {
        self.material(x, y).is_some()
    }

    /// Test an integer pixel rectangle, with exclusive right and bottom edges.
    /// Outside the authored tile grid there is no room-local terrain.
    pub fn overlaps(&self, left: i32, top: i32, right: i32, bottom: i32) -> bool {
        if left >= right || top >= bottom {
            return false;
        }
        let x0 = left.div_euclid(TILE).max(0);
        let y0 = top.div_euclid(TILE).max(0);
        let x1 = (right - 1).div_euclid(TILE).min(self.0.columns - 1);
        let y1 = (bottom - 1).div_euclid(TILE).min(self.0.rows - 1);
        (y0..=y1).any(|y| (x0..=x1).any(|x| self.tile_is_solid(x, y)))
    }
}
