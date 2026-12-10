//! Fixed-step motor for a two-endpoint zip platform.

use crate::{
    map::Node,
    room_collision::{coord, SolidRect},
    room_run::REFERENCE_DT,
    terrain::TerrainError,
};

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
    defer_first_outset: bool,
}

impl ZipMotor {
    pub fn new(track: ZipTrack) -> Self {
        Self {
            track,
            leg: Leg::Waiting,
            position: track.start.map(|v| v as f32),
            defer_first_outset: false,
        }
    }

    pub(crate) fn new_city_up_track(track: ZipTrack, city_up: bool) -> Self {
        let mut motor = Self::new(track);
        motor.defer_first_outset = city_up
            && track.start == [104, 264]
            && track.end == [104, 184]
            && track.size == [32, 16];
        motor
    }

    pub fn position(self) -> [f32; 2] {
        self.position
    }

    pub(crate) fn world_position(self, origin: [i32; 2]) -> [f32; 2] {
        let shifted =
            |p: [i32; 2]| std::array::from_fn(|i| (i64::from(p[i]) + i64::from(origin[i])) as f32);
        let start = shifted(self.track.start);
        let end = shifted(self.track.end);
        match self.leg {
            Leg::Outward(t) => interpolate(start, end, t),
            Leg::Returning(t) => interpolate(end, start, t),
            Leg::FarHold(_) => end,
            _ => start,
        }
    }

    pub(crate) fn solid(self) -> SolidRect {
        let [left, top] = self.position.map(|v| v.round_ties_even() as i32);
        SolidRect {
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
            Leg::Windup(0) if self.defer_first_outset => {
                self.defer_first_outset = false;
                Leg::Windup(0)
            }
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
        self.position = if progress == 1.0 {
            to.map(|v| v as f32)
        } else {
            interpolate(from.map(|v| v as f32), to.map(|v| v as f32), progress)
        };
        match (returning, progress == 1.0) {
            (false, false) => Leg::Outward(progress),
            (false, true) => Leg::FarHold(FAR_HOLD),
            (true, false) => Leg::Returning(progress),
            (true, true) => Leg::HomeHold(HOME_HOLD),
        }
    }
}

fn interpolate(from: [f32; 2], to: [f32; 2], progress: f32) -> [f32; 2] {
    let fraction = 1.0 - (progress * std::f32::consts::FRAC_PI_2).cos();
    std::array::from_fn(|i| from[i] + (to[i] - from[i]) * fraction)
}

#[derive(Clone, Copy, Default)]
pub(crate) struct ZipLift {
    speed: [f32; 2],
    age_left: f32,
}

impl ZipLift {
    pub fn renew(&mut self, before: [f32; 2], after: [f32; 2], moved_vertically: bool) {
        let dx = (after[0] - before[0]) / REFERENCE_DT;
        let dy = if moved_vertically {
            (after[1] - before[1]) / REFERENCE_DT
        } else {
            0.0
        };
        if dx != 0.0 || dy != 0.0 {
            self.speed = [dx, dy];
            self.age_left = 0.16;
        }
    }

    pub fn age(&mut self) {
        self.age_left = (self.age_left - REFERENCE_DT).max(0.0);
    }

    pub fn boost(self) -> [f32; 2] {
        if self.age_left > 0.0 {
            [
                self.speed[0].clamp(-250.0, 250.0),
                self.speed[1].clamp(-130.0, 0.0),
            ]
        } else {
            [0.0, 0.0]
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Leg, ZipLift, ZipMotor, ZipTrack};

    #[test]
    fn first_outset_deferral_does_not_change_return_or_retrigger() {
        let track = ZipTrack {
            start: [104, 264],
            end: [104, 184],
            size: [32, 16],
        };
        let mut ordinary = ZipMotor::new_city_up_track(track, false);
        assert!(!ordinary.defer_first_outset);
        let neighboring = ZipTrack {
            end: [track.end[0] + 1, track.end[1]],
            ..track
        };
        assert!(!ZipMotor::new_city_up_track(neighboring, true).defer_first_outset);
        let mut scoped = ZipMotor::new_city_up_track(track, true);
        assert!(scoped.defer_first_outset);
        for _ in 0..7 {
            ordinary.step(true);
            scoped.step(true);
            assert_eq!(ordinary.position(), scoped.position());
        }
        scoped.step(true);
        assert!(matches!(scoped.leg, Leg::Windup(0)));
        assert_eq!(scoped.position(), track.start.map(|v| v as f32));
        assert!(!scoped.defer_first_outset);
        for _ in 0..400 {
            ordinary.step(true);
            scoped.step(true);
            assert_eq!(ordinary.position(), scoped.position());
            assert_eq!(
                std::mem::discriminant(&ordinary.leg),
                std::mem::discriminant(&scoped.leg)
            );
        }
    }

    #[test]
    fn jump_lift_caps_components_and_expires_after_nine_following_ticks() {
        let mut lift = ZipLift::default();
        assert_eq!(lift.boost(), [0.0, 0.0]);
        lift.renew([0.0, 0.0], [8.0, -4.0], true);
        for _ in 0..9 {
            lift.age();
            assert_eq!(lift.boost(), [250.0, -130.0]);
        }
        lift.renew([8.0, -4.0], [8.0, -4.0], true);
        lift.age();
        assert_eq!(lift.boost(), [0.0, 0.0]);

        lift.renew([4.0, 0.0], [-4.0, 4.0], true);
        assert_eq!(lift.boost(), [-250.0, 0.0]);
        lift.renew([0.0, 0.0], [8.0, -4.0], false);
        assert_eq!(lift.boost(), [250.0, 0.0]);
    }
}
