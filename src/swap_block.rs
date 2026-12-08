//! Map-authored Mirror Temple solids which extend on a room-wide dash cue.

use crate::{
    map::Node,
    movement::PixelAxis,
    room_collision::{coord, SolidRect},
    terrain::TerrainError,
};

const FORWARD_SPEED: f32 = 360.0;
const RETURN_SPEED: f32 = 144.0;
const HOLD_SECONDS: f32 = 0.8;

pub(crate) struct SwapBlock {
    home: SolidRect,
    span: [i32; 2],
    length: f32,
    axes: [PixelAxis; 2],
    along: f32,
    speed: f32,
    hold: f32,
}

impl SwapBlock {
    pub(crate) fn load(room: &Node<'_>) -> Result<Vec<Self>, TerrainError> {
        const BAD: TerrainError = TerrainError("invalid swap block geometry");
        room.children
            .iter()
            .filter(|section| section.name == "entities")
            .flat_map(|section| &section.children)
            .filter(|entity| entity.name == "swapBlock")
            .map(|entity| {
                let bounded =
                    |node: &Node<'_>, k| coord(node, k).filter(|v| v.unsigned_abs() <= 1_000_000);
                let dim = |k| coord(entity, k).filter(|v| (1..=16_384).contains(v));
                let x = bounded(entity, "x").ok_or(BAD)?;
                let y = bounded(entity, "y").ok_or(BAD)?;
                let mut nodes = entity.children.iter().filter(|n| n.name == "node");
                let end = nodes.next().ok_or(BAD)?;
                if nodes.next().is_some() {
                    return Err(BAD);
                }
                let span = [
                    bounded(end, "x").ok_or(BAD)? - x,
                    bounded(end, "y").ok_or(BAD)? - y,
                ];
                let length = (span[0] as f32).hypot(span[1] as f32);
                if length == 0.0 {
                    return Err(BAD);
                }
                Ok(Self {
                    home: SolidRect {
                        left: x,
                        right: x + dim("width").ok_or(BAD)?,
                        top: y,
                        bottom: y + dim("height").ok_or(BAD)?,
                    },
                    span,
                    length,
                    axes: [x, y].map(PixelAxis::new),
                    along: 0.0,
                    speed: 0.0,
                    hold: 0.0,
                })
            })
            .collect()
    }

    pub(crate) fn dash(&mut self) {
        self.hold = HOLD_SECONDS;
        let forward = FORWARD_SPEED / self.length;
        let ease = (self.along / 0.2).clamp(0.0, 1.0);
        self.speed = forward * 0.333 + (forward - forward * 0.333) * ease;
    }

    pub(crate) fn extending(&self) -> bool {
        self.hold > 0.0
    }

    pub(crate) fn solid(&self) -> SolidRect {
        let [x, y] = self.axes.map(PixelAxis::position);
        SolidRect {
            left: x,
            top: y,
            right: x + self.home.right - self.home.left,
            bottom: y + self.home.bottom - self.home.top,
        }
    }

    pub(crate) fn world_position(&self, origin: [i32; 2]) -> Option<[f32; 2]> {
        let mut world = [0.0; 2];
        for (i, start) in [self.home.left, self.home.top].into_iter().enumerate() {
            world[i] = origin[i].checked_add(start)? as f32 + self.span[i] as f32 * self.along;
        }
        Some(world)
    }

    pub(crate) fn step(&mut self, origin: [i32; 2], dt: f32) -> Option<()> {
        if self.hold > 0.0 {
            self.hold = (self.hold - dt).max(0.0);
            if self.hold == 0.0 {
                self.speed = 0.0;
            }
        }
        let forward = self.extending();
        if self.along == 0.0 && !forward {
            return Some(());
        }
        let (limit, ramp) = if forward {
            (FORWARD_SPEED, 0.2)
        } else {
            (RETURN_SPEED, 1.5)
        };
        let limit = limit / self.length;
        self.speed = (self.speed + (limit / ramp) * dt).min(limit);
        let direction = if forward { 1.0 } else { -1.0 };
        self.along = (self.along + direction * self.speed * dt).clamp(0.0, 1.0);
        let world = self.world_position(origin)?;
        for (i, axis) in self.axes.iter_mut().enumerate() {
            let at = origin[i].checked_add(axis.position())?;
            axis.advance((world[i] - at as f32) - axis.remainder())?;
        }
        Some(())
    }
}
