//! Fixed-step motor for a two-endpoint zip platform.

use crate::{map::Node, room_collision::coord, room_run::REFERENCE_DT, terrain::TerrainError};

const BAD: TerrainError = TerrainError("invalid zip mover");
const WINDUP: u8 = 6;
const FAR_HOLD: u8 = 31;
const HOME_HOLD: u8 = 31;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ZipTrack {
    pub start: [i32; 2],
    pub end: [i32; 2],
    pub size: [i32; 2],
}

impl ZipTrack {
    /// Load room-local tracks. Theme and presentation do not affect the motor.
    pub fn from_room(room: &Node<'_>) -> Result<Vec<Self>, TerrainError> {
        room.children
            .iter()
            .filter(|node| node.name == "entities")
            .flat_map(|node| &node.children)
            .filter(|node| node.name == "zipMover")
            .map(|node| {
                let mut endpoints = node.children.iter().filter(|n| n.name == "node");
                let end = endpoints.next().ok_or(BAD)?;
                if endpoints.next().is_some() {
                    return Err(BAD);
                }
                let point = |n: &Node<'_>| -> Result<[i32; 2], TerrainError> {
                    let coord_at = |key| {
                        coord(n, key)
                            .filter(|v| (-1_000_000..=1_000_000).contains(v))
                            .ok_or(BAD)
                    };
                    Ok([coord_at("x")?, coord_at("y")?])
                };
                let extent = |key| {
                    coord(node, key)
                        .filter(|v| (1..=16_384).contains(v))
                        .ok_or(BAD)
                };
                let start = point(node)?;
                let end = point(end)?;
                if (0..2).any(|axis| start[axis].abs_diff(end[axis]) > 16_384) {
                    return Err(BAD);
                }
                Ok(Self {
                    start,
                    end,
                    size: [extent("width")?, extent("height")?],
                })
            })
            .collect()
    }
}

#[derive(Clone, Copy, Debug)]
enum Leg {
    Waiting,
    Windup(u8),
    Outward(f32),
    FarHold(u8),
    Returning(f32),
    HomeHold(u8),
}

#[derive(Clone, Copy, Debug)]
pub struct ZipMotor {
    track: ZipTrack,
    leg: Leg,
    position: [f32; 2],
}

impl ZipMotor {
    pub fn new(track: ZipTrack) -> Self {
        Self {
            track,
            leg: Leg::Waiting,
            position: track.start.map(|v| v as f32),
        }
    }

    pub fn position(self) -> [f32; 2] {
        self.position
    }

    pub(crate) fn solid(self) -> ZipSolid {
        let [left, top] = self.position.map(|v| v.round_ties_even() as i32);
        ZipSolid {
            left,
            top,
            right: left.saturating_add(self.track.size[0]),
            bottom: top.saturating_add(self.track.size[1]),
        }
    }

    /// Advance one gameplay tick; only a waiting motor samples a rider.
    pub fn step(&mut self, rider: bool) {
        self.leg = match self.leg {
            Leg::Waiting if rider => Leg::Windup(WINDUP),
            Leg::Waiting => Leg::Waiting,
            Leg::Windup(0) => self.travel(0.0, false),
            Leg::Windup(ticks) => Leg::Windup(ticks - 1),
            Leg::Outward(progress) => self.travel(progress, false),
            Leg::FarHold(0) => self.travel(0.0, true),
            Leg::FarHold(ticks) => Leg::FarHold(ticks - 1),
            Leg::Returning(progress) => self.travel(progress, true),
            Leg::HomeHold(0) if rider => Leg::Windup(WINDUP),
            Leg::HomeHold(0) => Leg::Waiting,
            Leg::HomeHold(ticks) => Leg::HomeHold(ticks - 1),
        };
    }

    fn travel(&mut self, progress: f32, returning: bool) -> Leg {
        let rate = if returning { 0.5 } else { 2.0 };
        let progress = (progress + REFERENCE_DT * rate).min(1.0);
        let (from, to) = if returning {
            (self.track.end, self.track.start)
        } else {
            (self.track.start, self.track.end)
        };
        let fraction = 1.0 - (progress * std::f32::consts::FRAC_PI_2).cos();
        self.position = if progress == 1.0 {
            to.map(|v| v as f32)
        } else {
            std::array::from_fn(|i| from[i] as f32 + (to[i] as f32 - from[i] as f32) * fraction)
        };
        match (returning, progress == 1.0) {
            (false, false) => Leg::Outward(progress),
            (false, true) => Leg::FarHold(FAR_HOLD),
            (true, false) => Leg::Returning(progress),
            (true, true) => Leg::HomeHold(HOME_HOLD),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ZipSolid {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl ZipSolid {
    pub fn overlaps(self, left: i32, top: i32, right: i32, bottom: i32) -> bool {
        left < self.right && self.left < right && top < self.bottom && self.top < bottom
    }

    pub fn supports(self, x: i32, feet: i32) -> bool {
        feet == self.top
            && i64::from(x) - 4 < i64::from(self.right)
            && i64::from(x) + 4 > i64::from(self.left)
    }
}
