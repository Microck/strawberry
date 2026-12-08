//! Falling block contacts and their vertical collision clock.

use crate::{
    map::{Node, Value},
    movement::PixelAxis,
    room_collision::{coord, SolidRect},
    terrain::{RoomTerrain, TerrainError},
};

const MIN_WARNING: u8 = 13;
const MAX_WARNING: u8 = 37;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Phase {
    #[default]
    Ready,
    Warning(u8),
    Falling,
    Landed,
    Gone,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct FallingBlock {
    x: [i32; 2],
    y: PixelAxis,
    height: i32,
    climb_fall: bool,
    speed: f32,
    phase: Phase,
}

impl FallingBlock {
    pub(crate) fn from_room(room: &Node<'_>) -> Result<Vec<Self>, TerrainError> {
        const BAD: TerrainError = TerrainError("invalid falling block geometry");
        room.children
            .iter()
            .filter(|n| n.name == "entities")
            .flat_map(|n| &n.children)
            .filter(|n| n.name == "fallingBlock")
            .map(|n| {
                let left = coord(n, "x").ok_or(BAD)?;
                let top = coord(n, "y").ok_or(BAD)?;
                let extent = |key| {
                    coord(n, key)
                        .filter(|&v| (1..=16_384).contains(&v))
                        .ok_or(BAD)
                };
                let right = left.checked_add(extent("width")?).ok_or(BAD)?;
                let height = extent("height")?;
                top.checked_add(height).ok_or(BAD)?;
                Ok(Self {
                    x: [left, right],
                    y: PixelAxis::new(top),
                    height,
                    climb_fall: n
                        .attributes
                        .iter()
                        .any(|(key, value)| *key == "climbFall" && *value == Value::Bool(true)),
                    speed: 0.0,
                    phase: Phase::Ready,
                })
            })
            .collect()
    }

    pub(crate) fn solid(self) -> Option<SolidRect> {
        if self.phase == Phase::Gone {
            return None;
        }
        let top = self.y.position();
        Some(SolidRect {
            left: self.x[0],
            right: self.x[1],
            top,
            bottom: top.checked_add(self.height)?,
        })
    }

    pub(crate) fn climb_fall(self) -> bool {
        self.climb_fall
    }

    pub(crate) fn warning(self) -> bool {
        matches!(self.phase, Phase::Warning(_))
    }

    /// The player has already moved. A top rider is carried by the returned
    /// integer displacement, independent of the block's subpixel accumulator.
    pub(crate) fn advance(
        &mut self,
        start_warning: bool,
        keep_warning: bool,
        terrain: &RoomTerrain,
        room_bottom: i32,
        dt: f32,
    ) -> Option<i32> {
        self.phase = match self.phase {
            Phase::Ready if start_warning => Phase::Warning(0),
            Phase::Warning(age)
                if age + 1 >= MAX_WARNING || (age + 1 >= MIN_WARNING && !keep_warning) =>
            {
                Phase::Falling
            }
            Phase::Warning(age) => Phase::Warning(age + 1),
            state => state,
        };
        if self.phase != Phase::Falling {
            return Some(0);
        }
        let from = self.y.position();
        self.speed = (self.speed + 500.0 * dt).min(160.0);
        let hit = self
            .y
            .advance_until_blocked(self.speed * dt, |y| {
                y.checked_add(self.height)
                    .is_none_or(|bottom| terrain.overlaps(self.x[0], y, self.x[1], bottom))
            })?
            .blocked;
        let to = self.y.position();
        let displacement = to.checked_sub(from)?;
        if hit {
            self.phase = Phase::Landed;
            self.speed = 0.0;
        } else if i64::from(to) > i64::from(room_bottom) + 16 {
            self.phase = Phase::Gone;
        }
        Some(displacement)
    }
}
