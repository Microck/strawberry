//! Authored colored resort platforms and clearance flags.

use crate::{
    map::{Node, Value},
    movement::PixelAxis,
    room_collision::{coord, SolidRect},
    story::{ScriptedWalk, WalkTarget},
    terrain::TerrainError,
};

/// One-way resort shelf with a separate fractional axis and return timer.
pub(crate) struct SinkingShelf {
    pub slot: usize,
    start: i32,
    axis: PixelAxis,
    speed: f32,
    release: f32,
}

impl SinkingShelf {
    pub fn new(slot: usize, top: i32) -> Self {
        Self {
            slot,
            start: top,
            axis: PixelAxis::new(top),
            speed: 0.0,
            release: 0.0,
        }
    }

    pub fn step(&mut self, rider: Option<bool>, dt: f32) -> Option<i32> {
        let (target, acceleration) = match rider {
            Some(crouched) => {
                self.release = 0.1;
                (if crouched { 60.0 } else { 30.0 }, 400.0)
            }
            None if self.release > 0.0 => {
                self.release -= dt;
                (45.0, 600.0)
            }
            None => (-50.0, 400.0),
        };
        let limit = acceleration * dt;
        self.speed += (target - self.speed).clamp(-limit, limit);
        let movement = if self.speed < 0.0 {
            // Return to the authored exact position, never past it.
            let distance =
                self.axis.position().checked_sub(self.start)? as f32 + self.axis.remainder();
            (self.speed * dt).max(-distance.max(0.0))
        } else {
            self.speed * dt
        };
        self.axis.advance(movement)?;
        Some(self.axis.position())
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ClutterColor {
    Red,
    Green,
    Yellow,
}

impl ClutterColor {
    pub(crate) fn bit(self) -> u8 {
        match self {
            Self::Red => 1,
            Self::Green => 2,
            Self::Yellow => 4,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct ClutterGate {
    body: SolidRect,
    color: ClutterColor,
}

impl ClutterGate {
    pub fn from_room(room: &Node<'_>) -> Result<Vec<Self>, TerrainError> {
        const BAD: TerrainError = TerrainError("invalid resort force field");
        room.children
            .iter()
            .filter(|n| n.name == "entities")
            .flat_map(|group| &group.children)
            .filter(|n| n.name == "clutterDoor")
            .take(33)
            .map(|n| {
                let color = match n
                    .attributes
                    .iter()
                    .find(|(k, _)| *k == "type")
                    .map(|(_, v)| v)
                {
                    Some(Value::Text(s)) if s.eq_ignore_ascii_case("red") => ClutterColor::Red,
                    Some(Value::Text(s)) if s.eq_ignore_ascii_case("green") => ClutterColor::Green,
                    Some(Value::Text(s)) if s.eq_ignore_ascii_case("yellow") => {
                        ClutterColor::Yellow
                    }
                    _ => return Err(BAD),
                };
                let left = coord(n, "x").ok_or(BAD)?;
                let top = coord(n, "y").ok_or(BAD)?;
                let width = coord(n, "width")
                    .filter(|n| (1..=16_384).contains(n))
                    .ok_or(BAD)?;
                let height = coord(n, "height")
                    .filter(|n| (1..=16_384).contains(n))
                    .ok_or(BAD)?;
                Ok(Self {
                    color,
                    body: SolidRect {
                        left,
                        top,
                        right: left.checked_add(width).ok_or(BAD)?,
                        bottom: top.checked_add(height).ok_or(BAD)?,
                    },
                })
            })
            .collect::<Result<Vec<_>, _>>()
            .and_then(|gates| {
                if gates.len() <= 32 {
                    Ok(gates)
                } else {
                    Err(BAD)
                }
            })
    }

    pub fn blocked(self, opened: bool, cleared: u8) -> Option<(SolidRect, ClutterColor)> {
        (!opened || cleared & self.color.bit() != 0).then_some((self.body, self.color))
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct ClutterMeeting {
    npc: [i32; 2],
    pub index: u8,
    walk: Option<ScriptedWalk>,
    settled: bool,
    finishing: Option<u16>,
}

impl ClutterMeeting {
    pub fn from_room(
        room: &Node<'_>,
        origin: [i32; 2],
        cleared: u8,
    ) -> Result<Option<Self>, TerrainError> {
        const BAD: TerrainError = TerrainError("invalid Huge Mess conversation location");
        let Some(npc) = room
            .children
            .iter()
            .filter(|n| n.name == "entities")
            .flat_map(|g| &g.children)
            .find(|n| {
                n.name == "npc"
                    && n.attributes.iter().any(|(k, v)| {
                        *k == "npc" && matches!(v,Value::Text(tag) if tag=="oshiro_03_bigroom")
                    })
            })
        else {
            return Ok(None);
        };
        let index = cleared.count_ones().min(3) as u8;
        let place = if index == 0 {
            npc
        } else {
            npc.children
                .iter()
                .filter(|n| n.name == "node")
                .nth(index as usize - 1)
                .ok_or(BAD)?
        };
        let x = coord(place, "x")
            .and_then(|x| x.checked_add(origin[0]))
            .ok_or(BAD)?;
        let y = coord(place, "y")
            .and_then(|y| y.checked_add(origin[1]))
            .ok_or(BAD)?;
        Ok(Some(Self {
            npc: [x, y],
            index,
            walk: None,
            settled: false,
            finishing: None,
        }))
    }

    pub fn near(self, player: [i32; 2]) -> bool {
        self.npc[0].abs_diff(player[0]) <= 24 && self.npc[1].abs_diff(player[1]) <= 12
    }

    pub fn position(self) -> [i32; 2] {
        self.npc
    }

    pub fn start(&mut self, player_x: i32) {
        let side = if matches!(self.index, 1 | 2) { -1 } else { 1 };
        self.walk = Some(ScriptedWalk::new(
            WalkTarget::Exact(self.npc[0].saturating_add(24 * side)),
            player_x,
        ));
    }

    pub fn locked(self) -> bool {
        self.walk.is_some() || self.settled
    }
    pub fn dialogue(self) -> bool {
        self.settled && self.finishing.is_none()
    }
    pub fn walk(self) -> Option<ScriptedWalk> {
        self.walk
    }

    pub fn walked(&mut self) {
        self.walk = None;
        self.settled = true;
    }

    pub fn finish(&mut self) -> bool {
        if !self.dialogue() {
            return false;
        }
        self.finishing = Some(60);
        true
    }

    pub fn advance(&mut self) -> bool {
        let Some(ticks) = &mut self.finishing else {
            return false;
        };
        *ticks -= 1;
        if *ticks == 0 {
            self.finishing = None;
            self.settled = false;
            return true;
        }
        false
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct ClutterBlock {
    pub body: SolidRect,
    pub color: ClutterColor,
    inverted: bool,
}

impl ClutterBlock {
    pub fn solid(self, cleared: u8) -> Option<SolidRect> {
        (((cleared & self.color.bit()) == 0) != self.inverted).then_some(self.body)
    }

    pub fn from_room(room: &Node<'_>) -> Result<Vec<Self>, TerrainError> {
        const BAD: TerrainError = TerrainError("invalid resort clutter geometry");
        let entities = room
            .children
            .iter()
            .filter(|n| n.name == "entities")
            .flat_map(|group| &group.children);
        let mut blocks = Vec::new();
        for n in entities {
            let color = match n.name {
                "redBlocks" => ClutterColor::Red,
                "greenBlocks" => ClutterColor::Green,
                "yellowBlocks" => ClutterColor::Yellow,
                _ => continue,
            };
            let left = coord(n, "x").ok_or(BAD)?;
            let top = coord(n, "y").ok_or(BAD)?;
            let size = |axis| {
                coord(n, axis)
                    .filter(|v| (1..=16_384).contains(v))
                    .ok_or(BAD)
            };
            blocks.push(Self {
                body: SolidRect {
                    left,
                    top,
                    right: left.checked_add(size("width")?).ok_or(BAD)?,
                    bottom: top.checked_add(size("height")?).ok_or(BAD)?,
                },
                color,
                inverted: n
                    .attributes
                    .iter()
                    .any(|(name, value)| *name == "inverted" && matches!(value, Value::Bool(true))),
            });
            if blocks.len() > 256 {
                return Err(BAD);
            }
        }
        Ok(blocks)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finished_color_stays_closed_after_the_other_passages_reopen() {
        let body = SolidRect {
            left: 8,
            right: 40,
            top: 16,
            bottom: 48,
        };
        let red = ClutterGate {
            body,
            color: ClutterColor::Red,
        };
        let green = ClutterGate {
            body,
            color: ClutterColor::Green,
        };
        assert_eq!(red.blocked(false, 0), Some((body, ClutterColor::Red)));
        assert_eq!(green.blocked(false, 0), Some((body, ClutterColor::Green)));
        assert_eq!(red.blocked(true, 0), None);
        assert_eq!(
            red.blocked(true, ClutterColor::Red.bit()),
            Some((body, ClutterColor::Red))
        );
        assert_eq!(green.blocked(true, ClutterColor::Red.bit()), None);
    }

    #[test]
    fn retreat_keeps_controls_locked_after_the_last_text_page() {
        let mut scene = ClutterMeeting {
            npc: [24, 48],
            index: 1,
            walk: None,
            settled: true,
            finishing: None,
        };
        assert!(scene.dialogue());
        assert!(scene.finish());
        assert!(!scene.dialogue());
        for _ in 0..59 {
            assert!(scene.locked());
            assert!(!scene.advance());
        }
        assert!(scene.locked());
        assert!(scene.advance());
        assert!(!scene.locked());
    }

    #[test]
    fn only_the_selected_color_changes_collision_and_inverted_blocks_swap() {
        let body = SolidRect {
            left: 8,
            right: 24,
            top: 24,
            bottom: 40,
        };
        let red = ClutterBlock {
            body,
            color: ClutterColor::Red,
            inverted: false,
        };
        let green = ClutterBlock {
            body,
            color: ClutterColor::Green,
            inverted: false,
        };
        let mut yellow = ClutterBlock {
            body,
            color: ClutterColor::Yellow,
            inverted: true,
        };
        assert_eq!(red.solid(0), Some(body));
        assert_eq!(red.solid(1), None);
        assert_eq!(green.solid(1), Some(body));
        assert_eq!(green.solid(3), None);
        assert_eq!(yellow.solid(3), None);
        assert_eq!(yellow.solid(4), Some(body));
        yellow.inverted = false;
        assert_eq!(yellow.solid(4), None);
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct ClutterButton {
    pub body: SolidRect,
    pub color: Option<ClutterColor>,
    travel: PixelAxis,
    speed: f32,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct ClutterPress {
    pub frozen: u8,
    pub settling: u8,
}

impl ClutterPress {
    pub fn new() -> Self {
        Self {
            frozen: 12,
            settling: 91,
        }
    }
}

impl ClutterButton {
    pub fn from_room(room: &Node<'_>) -> Result<Vec<Self>, TerrainError> {
        const BAD: TerrainError = TerrainError("invalid resort clutter button");
        room.children
            .iter()
            .filter(|n| n.name == "entities")
            .flat_map(|group| &group.children)
            .filter(|n| matches!(n.name, "clutterSwitch" | "colorSwitch"))
            .take(65)
            .map(|n| {
                let left = coord(n, "x").ok_or(BAD)?;
                let top = coord(n, "y").ok_or(BAD)?;
                let color = match n
                    .attributes
                    .iter()
                    .find(|(k, _)| *k == "type")
                    .map(|(_, v)| v)
                {
                    None => Some(ClutterColor::Red),
                    Some(Value::Text(s)) if s.eq_ignore_ascii_case("red") => {
                        Some(ClutterColor::Red)
                    }
                    Some(Value::Text(s)) if s.eq_ignore_ascii_case("green") => {
                        Some(ClutterColor::Green)
                    }
                    Some(Value::Text(s)) if s.eq_ignore_ascii_case("yellow") => {
                        Some(ClutterColor::Yellow)
                    }
                    Some(Value::Text(s)) if s.eq_ignore_ascii_case("lightning") => None,
                    _ => return Err(BAD),
                };
                Ok(Self {
                    body: SolidRect {
                        left,
                        top,
                        right: left.checked_add(32).ok_or(BAD)?,
                        bottom: top.checked_add(28).ok_or(BAD)?.checked_sub(12).ok_or(BAD)?,
                    },
                    color,
                    travel: PixelAxis::new(0),
                    speed: 0.0,
                })
            })
            .collect::<Result<Vec<_>, _>>()
            .and_then(|b| if b.len() > 64 { Err(BAD) } else { Ok(b) })
    }

    pub fn pressed(self, flags: u8) -> bool {
        self.color.is_some_and(|c| flags & c.bit() != 0)
    }

    pub fn solid(self, flags: u8) -> SolidRect {
        let shift = self.travel.position() + if self.pressed(flags) { 10 } else { 0 };
        SolidRect {
            top: self.body.top + shift,
            bottom: self.body.bottom + shift,
            ..self.body
        }
    }

    pub fn step(&mut self, rider: bool, pressed: bool, dt: f32) -> Option<i32> {
        let target = if !rider {
            0
        } else if pressed {
            2
        } else {
            4
        };
        let goal_speed = if rider { 70.0 } else { -150.0 };
        self.speed = if rider {
            self.speed.max(0.0)
        } else {
            self.speed.min(0.0)
        };
        let accel = 200.0 * dt;
        self.speed += (goal_speed - self.speed).clamp(-accel, accel);
        let distance = (target - self.travel.position()) as f32 - self.travel.remainder();
        self.travel.advance(if rider {
            (self.speed * dt).min(distance.max(0.0))
        } else {
            (self.speed * dt).max(distance.min(0.0))
        })
    }
}
