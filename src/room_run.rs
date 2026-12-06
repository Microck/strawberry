//! Runtime for one authored room, with explicit checkpoints and exit boundaries.

use crate::{
    locomotion::{CollisionProbe, LocomotionTick, NormalLocomotion},
    map::{Map, Node, Value},
    movement::Direction,
    room_collision::{coord, RoomCollision},
    terrain::TerrainError,
    vertical::JumpInput,
};

pub const REFERENCE_DT: f32 = 0.0166667;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bounds {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Bounds {
    pub fn contains(self, x: i32, y: i32) -> bool {
        (self.left..self.right).contains(&x) && (self.top..self.bottom).contains(&y)
    }
}

/// Input sampled for a single fixed step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RoomInput {
    pub direction: Direction,
    pub jump_held: bool,
}

impl RoomInput {
    pub fn from_code(code: u8) -> Option<Self> {
        let direction = match code {
            b'0' | b'1' => Direction::Neutral,
            b'2' | b'3' => Direction::Right,
            b'4' | b'5' => Direction::Left,
            _ => return None,
        };
        Some(Self {
            direction,
            jump_held: code % 2 == 1,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SideExit {
    Left,
    Right,
}

/// A detected exit stops this runner; it does not load or animate another room.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RoomTick {
    pub motion: LocomotionTick,
    pub left_bounds: bool,
    pub side_exit: Option<SideExit>,
}

pub struct RoomRun {
    pub bounds: Bounds,
    pub collision: RoomCollision,
    pub actor: NormalLocomotion,
    previous_jump_held: bool,
    neighbors: Vec<Bounds>,
    ended: bool,
}

fn room_bounds(room: &Node<'_>) -> Result<Bounds, TerrainError> {
    let left = coord(room, "x").ok_or(TerrainError("invalid room X"))?;
    let top = coord(room, "y").ok_or(TerrainError("invalid room Y"))?;
    let right = coord(room, "width")
        .filter(|&v| v > 0)
        .and_then(|v| left.checked_add(v))
        .ok_or(TerrainError("invalid room right edge"))?;
    let bottom = coord(room, "height")
        .filter(|&v| v > 0)
        .and_then(|v| top.checked_add(v))
        .ok_or(TerrainError("invalid room bottom edge"))?;
    Ok(Bounds {
        left,
        top,
        right,
        bottom,
    })
}

impl RoomRun {
    pub fn load(map: &Map<'_>, name: &str, actor: NormalLocomotion) -> Result<Self, TerrainError> {
        let levels = map
            .root
            .children
            .iter()
            .filter(|n| n.name == "levels")
            .flat_map(|n| n.children.iter())
            .filter(|n| n.name == "level");
        let mut matches = levels.clone().filter(|n| {
            n.attributes
                .iter()
                .any(|(k, v)| *k == "name" && matches!(v, Value::Text(s) if s == name))
        });
        let room = matches.next().ok_or(TerrainError("room not found"))?;
        if matches.next().is_some() {
            return Err(TerrainError("ambiguous room name"));
        }
        let bounds = room_bounds(room)?;
        let neighbors = levels
            .filter(|n| !std::ptr::eq(*n, room))
            .map(room_bounds)
            .collect::<Result<_, _>>()?;
        if !bounds.contains(actor.horizontal.position(), actor.vertical.axis.position()) {
            return Err(TerrainError("checkpoint is outside room"));
        }
        let collision = RoomCollision::from_room(room)?;
        Ok(Self {
            bounds,
            collision,
            actor,
            previous_jump_held: false,
            neighbors,
            ended: false,
        })
    }

    /// Drive one normal-state frame and report when the actor leaves the
    /// loaded room's bounds. Does not advance further after an exit.
    pub fn step(&mut self, input: RoomInput) -> Option<RoomTick> {
        if self.ended || !self.in_bounds() {
            return None;
        }
        let motion = self.actor.step_with_collision(
            input.direction,
            JumpInput {
                pressed: input.jump_held && !self.previous_jump_held,
                held: input.jump_held,
            },
            REFERENCE_DT,
            |probe, x, y| {
                let (Some(x), Some(y)) = (
                    x.checked_sub(self.bounds.left),
                    y.checked_sub(self.bounds.top),
                ) else {
                    return probe != CollisionProbe::OverlappingOneWay;
                };
                self.collision.blocks_standing(probe, x, y)
            },
        )?;
        self.previous_jump_held = input.jump_held;
        let left_bounds = !self.in_bounds();
        let side_exit = self.side_exit();
        self.ended = left_bounds || side_exit.is_some();
        Some(RoomTick {
            motion,
            left_bounds,
            side_exit,
        })
    }

    fn side_exit(&self) -> Option<SideExit> {
        let x = self.actor.horizontal.position();
        let y = self.actor.vertical.axis.position();
        if y >= self.bounds.bottom || y.checked_sub(11)? < self.bounds.top {
            return None;
        }
        let (offset, dir) = if x.checked_sub(4)? < self.bounds.left {
            (-8, SideExit::Left)
        } else if x.checked_add(4)? > self.bounds.right {
            (8, SideExit::Right)
        } else {
            return None;
        };
        let target_x = x.checked_add(offset)?;
        let target_y = y.checked_sub(6)?;
        self.neighbors
            .iter()
            .any(|b| b.contains(target_x, target_y))
            .then_some(dir)
    }

    fn in_bounds(&self) -> bool {
        self.bounds.contains(
            self.actor.horizontal.position(),
            self.actor.vertical.axis.position(),
        )
    }
}
