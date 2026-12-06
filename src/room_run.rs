//! Runtime for one authored room, with explicit checkpoints and exit boundaries.

use crate::{
    locomotion::{CollisionProbe, LocomotionTick, NormalLocomotion},
    map::{Map, Node, Value},
    movement::{Direction, PixelAxis},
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
    pub name: String,
    pub bounds: Bounds,
    pub collision: RoomCollision,
    pub actor: NormalLocomotion,
    previous_jump_held: bool,
    neighbors: Vec<(String, Bounds)>,
    ended: bool,
}

fn room_name<'n>(room: &'n Node<'_>) -> Result<&'n str, TerrainError> {
    match room.attributes.iter().find(|(k, _)| *k == "name") {
        Some((_, Value::Text(name))) if !name.is_empty() => Ok(name),
        _ => Err(TerrainError("invalid room name")),
    }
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
        let mut matches = levels.clone().filter(|n| room_name(n) == Ok(name));
        let room = matches.next().ok_or(TerrainError("room not found"))?;
        if matches.next().is_some() {
            return Err(TerrainError("ambiguous room name"));
        }
        let bounds = room_bounds(room)?;
        let neighbors = levels
            .filter(|n| !std::ptr::eq(*n, room))
            .map(|n| Ok((room_name(n)?.to_owned(), room_bounds(n)?)))
            .collect::<Result<_, TerrainError>>()?;
        if !bounds.contains(actor.horizontal.position(), actor.vertical.axis.position()) {
            return Err(TerrainError("checkpoint is outside room"));
        }
        let collision = RoomCollision::from_room(room)?;
        Ok(Self {
            name: name.to_owned(),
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
        let dir = if x.checked_sub(4)? < self.bounds.left {
            SideExit::Left
        } else if x.checked_add(4)? > self.bounds.right {
            SideExit::Right
        } else {
            return None;
        };
        self.side_neighbor(dir).map(|_| dir)
    }

    fn side_neighbor(&self, side: SideExit) -> Option<&(String, Bounds)> {
        let offset = match side {
            SideExit::Left => -8,
            SideExit::Right => 8,
        };
        let target_x = self.actor.horizontal.position().checked_add(offset)?;
        let target_y = self.actor.vertical.axis.position().checked_sub(6)?;
        self.neighbors
            .iter()
            .find(|(_, b)| b.contains(target_x, target_y))
    }

    /// Build the next room at the end of an unobstructed side handoff.
    /// This skips animation, camera time, input processing during transition,
    /// and transition effects outside normal momentum and fractional carry.
    pub fn enter_side_room(&self, map: &Map<'_>, side: SideExit) -> Result<Self, TerrainError> {
        if !self.ended || self.side_exit() != Some(side) {
            return Err(TerrainError("no matching pending side exit"));
        }
        let (name, bounds) = self
            .side_neighbor(side)
            .ok_or(TerrainError("side room not found"))?;
        let source_x = self.actor.horizontal.position();
        let target_x = match side {
            SideExit::Left => source_x.min(
                bounds
                    .right
                    .checked_sub(5)
                    .ok_or(TerrainError("invalid destination right margin"))?,
            ),
            SideExit::Right => source_x.max(
                bounds
                    .left
                    .checked_add(4)
                    .ok_or(TerrainError("invalid destination left margin"))?,
            ),
        };
        let y = self.actor.vertical.axis.position().min(bounds.bottom - 1);
        let mut actor = self.actor;
        actor.horizontal = PixelAxis::new(target_x);
        actor.horizontal_speed = actor.horizontal_speed.round_ties_even();
        actor.vertical.finish_side_transition(y);
        let mut next = Self::load(map, name, actor)?;
        let local_y = y
            .checked_sub(bounds.top)
            .ok_or(TerrainError("invalid transition Y"))?;
        let source_y = y
            .checked_sub(self.bounds.top)
            .ok_or(TerrainError("invalid source transition Y"))?;
        let (start, end) = (source_x.min(target_x), source_x.max(target_x));
        if i64::from(end) - i64::from(start) > 16 {
            return Err(TerrainError("side exit spans a gap"));
        }
        for x in start..=end {
            let from_x = x
                .checked_sub(self.bounds.left)
                .ok_or(TerrainError("invalid source transition X"))?;
            let to_x = x
                .checked_sub(bounds.left)
                .ok_or(TerrainError("invalid transition X"))?;
            if self
                .collision
                .blocks_standing(CollisionProbe::Horizontal, from_x, source_y)
                || next
                    .collision
                    .blocks_standing(CollisionProbe::Horizontal, to_x, local_y)
            {
                return Err(TerrainError("side exit landing is obstructed"));
            }
        }
        next.previous_jump_held = self.previous_jump_held;
        Ok(next)
    }

    fn in_bounds(&self) -> bool {
        self.bounds.contains(
            self.actor.horizontal.position(),
            self.actor.vertical.axis.position(),
        )
    }
}
