//! Fixed-step motor for a two-endpoint zip platform.

use crate::{
    locomotion::{CollisionProbe, NormalLocomotion},
    map::Node,
    room_collision::{coord, RoomCollision, SolidRect},
    room_run::{carry_solid_rider, REFERENCE_DT},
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

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum CityCompact {
    #[default]
    Off,
    AwaitingLip,
    Tucked,
    Toward(i32),
}

#[derive(Clone, Copy, Debug)]
pub struct ZipMotor {
    track: ZipTrack,
    leg: Leg,
    position: [f32; 2],
    defer_first_outset: bool,
    compact: CityCompact,
}

impl ZipMotor {
    pub fn new(track: ZipTrack) -> Self {
        Self {
            track,
            leg: Leg::Waiting,
            position: track.start.map(|v| v as f32),
            defer_first_outset: false,
            compact: CityCompact::Off,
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

// The special timing already binds the authored adjoining room/track. Preserve
// the old timer on all motors; enable this collider response only if unique.
pub(crate) fn register_city_compact(motors: &mut [ZipMotor]) {
    if motors.iter().filter(|m| m.defer_first_outset).count() == 1 {
        if let Some(m) = motors.iter_mut().find(|m| m.defer_first_outset) {
            m.compact = CityCompact::AwaitingLip;
        }
    }
}

fn local_actor(a: NormalLocomotion, origin: [i32; 2]) -> Option<(i32, i32)> {
    Some((
        a.horizontal.position().checked_sub(origin[0])?,
        a.vertical.axis.position().checked_sub(origin[1])?,
    ))
}

fn complete_horizontal(c: &RoomCollision, x: i32, y: i32, delta: i32) -> bool {
    (0..=delta.abs()).all(|i| {
        x.checked_add(i * delta.signum())
            .is_some_and(|p| !c.blocks_posture(CollisionProbe::Horizontal, p, y, true))
    })
}

fn clear_up(c: &RoomCollision, x: i32, y: i32, top: i32, compact: bool) -> bool {
    (top..=y).all(|p| !c.blocks_posture(CollisionProbe::Up, x, p, compact))
}

fn unique_nearest(x: i32, qualifies: impl Fn(i32) -> bool) -> Option<i32> {
    for d in 1..=4 {
        let left = x.checked_sub(d).filter(|&p| qualifies(p));
        let right = x.checked_add(d).filter(|&p| qualifies(p));
        match (left, right) {
            (Some(_), Some(_)) => return None,
            (Some(p), None) | (None, Some(p)) => return Some(p),
            (None, None) => {}
        }
    }
    None
}

// Observed one-update compact nudge, separate from normal horizontal velocity.
// A unique stand-clear candidate at the measured four-pixel lookahead is
// necessary: the first clear compact pixel alone does not choose a side.
pub(crate) fn city_compact_nudge(
    motors: Option<&mut [ZipMotor]>,
    c: &RoomCollision,
    origin: [i32; 2],
    actor: &mut NormalLocomotion,
    dt: f32,
) -> Option<()> {
    let Some(motor) = motors.and_then(|m| m.iter_mut().find(|m| m.compact == CityCompact::Tucked))
    else {
        return Some(());
    };
    let (x, y) = local_actor(*actor, origin)?;
    if actor.horizontal_speed != 0.
        || actor.vertical.speed != 0.
        || !motor.solid().supports(x, y)
        || !matches!(motor.leg, Leg::Outward(_))
        || !c.blocks_posture(CollisionProbe::Horizontal, x, y, false)
    {
        return Some(());
    }
    let Some(target) = unique_nearest(x, |p| {
        !c.blocks_posture(CollisionProbe::Horizontal, p, y, false)
    })
    .filter(|&p| (p - x).abs() == 4 && complete_horizontal(c, x, y, p - x)) else {
        return Some(());
    };
    let sign = (target - x).signum();
    let mut trial = actor.horizontal;
    let moved = trial.advance_until_blocked(50.0 * dt * sign as f32, |p| {
        p.checked_sub(origin[0])
            .is_none_or(|p| c.blocks_posture(CollisionProbe::Horizontal, p, y, true))
    })?;
    if moved.moved == sign && !moved.blocked {
        actor.horizontal = trial;
        motor.compact = CityCompact::Toward(target);
    }
    Some(())
}

/// Motors advance after the player; a supported rider receives integer
/// displacement without spending the actor's fractional carry.
pub(crate) fn advance_room_motors(
    motors: Option<&mut [ZipMotor]>,
    actor: &mut NormalLocomotion,
    crouched: &mut bool,
    collision: &mut RoomCollision,
    lift: &mut ZipLift,
    origin: [i32; 2],
    neutral: bool,
) -> Result<bool, TerrainError> {
    const BAD: TerrainError = TerrainError("zip mover coordinate overflow");
    let Some(motors) = motors else {
        return Ok(false);
    };
    let mut carried = false;
    for (i, motor) in motors.iter_mut().enumerate() {
        let from = motor.solid();
        let (x, y) = local_actor(*actor, origin).ok_or(BAD)?;
        let rider = actor.vertical.speed >= 0.0 && from.supports(x, y);
        let before = motor.world_position(origin);
        // The motor arms after the player's landing settles, not
        // while a downward step merely reaches the top plane.
        motor.step(rider && actor.vertical.speed == 0.0);
        let to = motor.solid();
        let stage = motor.compact;
        if matches!(stage, CityCompact::Tucked | CityCompact::Toward(_)) {
            motor.compact = CityCompact::Off;
        }
        collision.zip_solids[i] = None;
        if rider && from != to {
            let mut current = *actor;
            let mut x = carry_solid_rider(&mut current.horizontal, x, to.left - from.left, |x| {
                collision.blocks_posture(CollisionProbe::Horizontal, x, y, *crouched)
            })
            .ok_or(BAD)?;
            let up = to.top < from.top;
            if neutral && up && to.left == from.left && current.vertical.speed == 0. {
                if stage == CityCompact::AwaitingLip
                    && !*crouched
                    && !collision.blocks_posture(CollisionProbe::Up, x, y, false)
                    && (to.top..y)
                        .rev()
                        .find(|&p| collision.blocks_posture(CollisionProbe::Up, x, p, false))
                        .is_some_and(|p| collision.terrain.overlaps(x - 4, p - 11, x + 4, p))
                    && clear_up(collision, x, y, to.top, true)
                {
                    *crouched = true;
                    motor.compact = CityCompact::Tucked;
                } else if let CityCompact::Toward(target) = stage {
                    if *crouched
                        && !clear_up(collision, x, y, to.top, true)
                        && unique_nearest(x, |p| {
                            complete_horizontal(collision, x, y, p - x)
                                && clear_up(collision, p, y, to.top, true)
                        }) == Some(target)
                        && from.supports(target, y)
                        && to.supports(target, to.top)
                    {
                        x = carry_solid_rider(&mut current.horizontal, x, target - x, |p| {
                            collision.blocks_posture(CollisionProbe::Horizontal, p, y, true)
                        })
                        .ok_or(BAD)?;
                    }
                }
            }
            carry_solid_rider(&mut current.vertical.axis, y, to.top - from.top, |y| {
                collision.blocks_posture(
                    if up {
                        CollisionProbe::Up
                    } else {
                        CollisionProbe::Down
                    },
                    x,
                    y,
                    *crouched,
                )
            })
            .ok_or(BAD)?;
            *actor = current;
            lift.renew(before, motor.world_position(origin), to.top != from.top);
            carried = true;
        }
        collision.zip_solids[i] = Some(to);
    }
    Ok(carried)
}

#[cfg(test)]
mod tests {
    use super::{Leg, ZipLift, ZipMotor, ZipTrack};

    #[test]
    fn compact_carry_needs_a_unique_nearest_clear_side() {
        let eligible = |x| (-4..=4).contains(&x);
        assert_eq!(super::unique_nearest(0, eligible), None);
        assert_eq!(super::unique_nearest(0, |x| x == -2 || x == 3), Some(-2));
        assert_eq!(super::unique_nearest(0, |x| x == 5), None);
    }

    #[test]
    fn compact_carry_registers_only_one_already_scoped_track() {
        let mut candidate = ZipMotor::new(ZipTrack {
            start: [1, 10],
            end: [1, 2],
            size: [8, 4],
        });
        candidate.defer_first_outset = true;
        let mut duplicate = [candidate, candidate];
        super::register_city_compact(&mut duplicate);
        assert!(duplicate
            .iter()
            .all(|m| m.compact == super::CityCompact::Off));
        assert!(duplicate.iter().all(|m| m.defer_first_outset));
        super::register_city_compact(std::slice::from_mut(&mut candidate));
        assert_eq!(candidate.compact, super::CityCompact::AwaitingLip);
    }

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
