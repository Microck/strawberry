//! Static directional spike strips, separate from solid collision.

use crate::{
    locomotion::NormalLocomotion, map::Node, room_collision::coord, terrain::TerrainError,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Points {
    Up,
    Down,
    Left,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Strip {
    x: i64,
    y: i64,
    width: i64,
    height: i64,
    points: Points,
}

/// Ordinary map-authored spikes only; moving or retracting variants are not imported.
#[derive(Debug, Default)]
pub struct SpikeField(Vec<Strip>);

impl SpikeField {
    /// Import strips in world space. Missing size denotes the single-tile default.
    pub fn from_room(room: &Node<'_>) -> Result<Self, TerrainError> {
        const BAD: TerrainError = TerrainError("invalid static spike geometry");
        let mut strips = Vec::new();
        for entity in room
            .children
            .iter()
            .filter(|n| n.name == "entities")
            .flat_map(|n| &n.children)
        {
            let points = match entity.name {
                "spikesUp" => Points::Up,
                "spikesDown" => Points::Down,
                "spikesLeft" => Points::Left,
                "spikesRight" => Points::Right,
                _ => continue,
            };
            let vertical = matches!(points, Points::Up | Points::Down);
            let dimension = if vertical { "width" } else { "height" };
            let length = if entity.attributes.iter().any(|(key, _)| *key == dimension) {
                i64::from(
                    coord(entity, dimension)
                        .filter(|n| (1..=16_384).contains(n))
                        .ok_or(BAD)?,
                )
            } else {
                8
            };
            let x = i64::from(coord(room, "x").ok_or(BAD)?)
                + i64::from(coord(entity, "x").ok_or(BAD)?)
                - if points == Points::Left { 3 } else { 0 };
            let y = i64::from(coord(room, "y").ok_or(BAD)?)
                + i64::from(coord(entity, "y").ok_or(BAD)?)
                - if points == Points::Up { 3 } else { 0 };
            let (width, height) = if vertical { (length, 3) } else { (3, length) };
            strips.push(Strip {
                x,
                y,
                width,
                height,
                points,
            });
        }
        Ok(Self(strips))
    }

    pub fn rectangles(&self) -> impl Iterator<Item = [i64; 4]> + '_ {
        self.0.iter().map(|strip| {
            [
                strip.x,
                strip.y,
                strip.x + strip.width,
                strip.y + strip.height,
            ]
        })
    }

    /// Check the ordinary hurtbox at the final integer actor position.
    /// The hurtbox ends two pixels above the standing or crouching feet.
    pub fn touches(&self, actor: NormalLocomotion, crouched: bool) -> bool {
        let x = i64::from(actor.horizontal.position());
        let y = i64::from(actor.vertical.axis.position());
        let left = x - 4;
        let right = x + 4;
        let top = y - if crouched { 6 } else { 11 };
        let bottom = y - 2;
        self.0.iter().any(|strip| {
            let base = strip.y + strip.height;
            if right <= strip.x || left >= strip.x + strip.width || bottom <= strip.y || top >= base
            {
                return false;
            }
            match strip.points {
                Points::Up => actor.vertical.speed >= 0.0 && bottom <= base,
                Points::Down => actor.vertical.speed <= 0.0,
                Points::Left => actor.horizontal_speed >= 0.0,
                Points::Right => actor.horizontal_speed <= 0.0,
            }
        })
    }
}
