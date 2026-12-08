//! Collision and straight-line travel for Golden Ridge's arrow blocks.

use crate::{
    map::{Node, Value},
    movement::PixelAxis,
    room_collision::{coord, SolidRect},
    terrain::TerrainError,
};

#[derive(Clone, Copy)]
enum Phase {
    Idle,
    Starting(f32),
    Moving,
    Breaking(f32),
    Absent(f32),
}

#[derive(Clone, Copy)]
pub(crate) struct RidgeMover {
    home: SolidRect,
    axis: PixelAxis,
    vertical: bool,
    sign: i32,
    cruise: f32,
    speed: f32,
    stalled: f32,
    phase: Phase,
}

impl RidgeMover {
    pub(crate) fn load(room: &Node<'_>) -> Result<Vec<Self>, TerrainError> {
        const BAD: TerrainError = TerrainError("invalid arrow block geometry");
        room.children
            .iter()
            .filter(|n| n.name == "entities")
            .flat_map(|n| &n.children)
            .filter(|n| n.name == "moveBlock")
            .map(|n| {
                let coord_at = |k| coord(n, k).filter(|v| v.unsigned_abs() <= 1_000_000);
                let dim = |k| coord(n, k).filter(|v| (1..=16_384).contains(v));
                let left = coord_at("x").ok_or(BAD)?;
                let top = coord_at("y").ok_or(BAD)?;
                let home = SolidRect {
                    left,
                    top,
                    right: left + dim("width").ok_or(BAD)?,
                    bottom: top + dim("height").ok_or(BAD)?,
                };
                let (vertical, sign) = match n.attributes.iter().find(|(k, _)| *k == "direction") {
                    None => (false, 1),
                    Some((_, Value::Text(v))) => match v.as_ref() {
                        "Left" => (false, -1),
                        "Right" => (false, 1),
                        "Up" => (true, -1),
                        "Down" => (true, 1),
                        _ => return Err(BAD),
                    },
                    _ => return Err(BAD),
                };
                let fast = n
                    .attributes
                    .iter()
                    .any(|(k, v)| *k == "fast" && *v == Value::Bool(true));
                Ok(Self {
                    home,
                    axis: PixelAxis::new(0),
                    vertical,
                    sign,
                    cruise: if fast { 75.0 } else { 60.0 },
                    speed: 0.0,
                    stalled: 0.0,
                    phase: Phase::Idle,
                })
            })
            .collect()
    }

    fn at(self, shift: i32) -> SolidRect {
        let (x, y) = if self.vertical {
            (0, shift)
        } else {
            (shift, 0)
        };
        SolidRect {
            left: self.home.left + x,
            top: self.home.top + y,
            right: self.home.right + x,
            bottom: self.home.bottom + y,
        }
    }

    pub(crate) fn solid(self) -> Option<SolidRect> {
        (!matches!(self.phase, Phase::Absent(_))).then(|| self.at(self.axis.position()))
    }

    pub(crate) fn step(
        &mut self,
        rider: bool,
        dt: f32,
        blocked: impl Fn(SolidRect) -> bool,
        player: SolidRect,
    ) -> Option<()> {
        self.phase = match self.phase {
            Phase::Idle if rider => Phase::Starting(0.2),
            Phase::Idle => Phase::Idle,
            Phase::Starting(remaining) if remaining > 0.0 => Phase::Starting(remaining - dt),
            Phase::Starting(_) | Phase::Moving => {
                self.speed = (self.speed + 300.0 * dt).min(self.cruise);
                let geometry = *self;
                let travel = self
                    .axis
                    .advance_until_blocked(self.speed * self.sign as f32 * dt, |shift| {
                        shift.unsigned_abs() > 32_768 || blocked(geometry.at(shift))
                    })?;
                self.stalled = if travel.blocked {
                    self.stalled + dt
                } else {
                    0.0
                };
                if self.stalled >= 0.15 {
                    Phase::Breaking(0.2)
                } else {
                    Phase::Moving
                }
            }
            Phase::Breaking(remaining) if remaining > 0.0 => Phase::Breaking(remaining - dt),
            Phase::Breaking(_) => Phase::Absent(2.2),
            Phase::Absent(remaining) if remaining > 0.0 => Phase::Absent(remaining - dt),
            Phase::Absent(_)
                if blocked(self.home)
                    || self
                        .home
                        .overlaps(player.left, player.top, player.right, player.bottom) =>
            {
                Phase::Absent(0.0)
            }
            Phase::Absent(_) => {
                self.axis = PixelAxis::new(0);
                self.stalled = 0.0;
                self.speed = 0.0;
                Phase::Idle
            }
        };
        Some(())
    }
}
