//! Fixed-step motor for a two-endpoint zip platform.

use crate::{
    locomotion::{CollisionProbe, NormalLocomotion},
    map::Node,
    room_collision::{coord, RoomCollision, SolidRect},
    room_run::{carry_solid_rider, REFERENCE_DT},
    spikes::SpikeField,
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
    city_up_track: bool,
    city_late_right_rider: bool,
    compact: CityCompact,
}

impl ZipMotor {
    pub fn new(track: ZipTrack) -> Self {
        Self {
            track,
            leg: Leg::Waiting,
            position: track.start.map(|v| v as f32),
            defer_first_outset: false,
            city_up_track: false,
            city_late_right_rider: false,
            compact: CityCompact::Off,
        }
    }

    pub(crate) fn new_city_up_track(track: ZipTrack, city_up: bool) -> Self {
        let mut motor = Self::new(track);
        motor.city_up_track = city_up
            && track.start == [104, 264]
            && track.end == [104, 184]
            && track.size == [32, 16];
        motor.defer_first_outset = motor.city_up_track;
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

    pub(crate) fn city_late_grip_hand(self, x: i32, y: i32) -> bool {
        let rect = self.solid();
        self.city_late_right_rider
            && x.checked_add(1) == Some(rect.right)
            && (rect.top..rect.bottom).contains(&y)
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

const LIFT_WINDOW: f32 = 0.16;
const UPWARD_LIFT_CAP: f32 = -130.0;

#[derive(Clone, Copy, Default)]
pub(crate) struct ZipLift {
    speed: [f32; 2],
    age_left: f32,
    city_carry: bool,
    city_left_edge: Option<SolidRect>,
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
            self.age_left = LIFT_WINDOW;
            self.city_carry = false;
            self.city_left_edge = None;
        }
    }

    pub fn age(&mut self) {
        self.age_left = (self.age_left - REFERENCE_DT).max(0.0);
    }

    pub(super) fn take_city_left(&mut self) -> Option<SolidRect> {
        self.city_left_edge.take()
    }

    pub(super) fn city_departure_support(
        self,
        motors: Option<&[ZipMotor]>,
        actor: NormalLocomotion,
        origin: [i32; 2],
        collision: &mut RoomCollision,
    ) -> Option<SolidRect> {
        let (i, motor) = city_up_motor(motors?)?;
        let (x, y) = local_actor(actor, origin)?;
        let solid = motor.solid();
        let below = y.checked_add(1)?;
        if !self.city_carry
            || self.age_left != LIFT_WINDOW - REFERENCE_DT
            || !matches!(motor.leg, Leg::Outward(_))
            || !solid.supports(x, y)
            || actor.vertical.speed != 0.0
            || self.boost() != [0.0, UPWARD_LIFT_CAP]
        {
            return None;
        }
        let slot = collision.zip_solids.get_mut(i)?;
        if *slot != Some(solid) {
            return None;
        }
        // Exclude only the already verified support. Any second floor,
        // solid or platform makes this dismount ambiguous.
        *slot = None;
        let alternate = collision.blocks_posture(CollisionProbe::Ground, x, below, false);
        collision.zip_solids[i] = Some(solid);
        (!alternate).then_some(solid)
    }

    pub(super) fn record_city_left(
        &mut self,
        support: SolidRect,
        actor: NormalLocomotion,
        origin: [i32; 2],
        collision: &RoomCollision,
    ) {
        self.city_left_edge = local_actor(actor, origin).and_then(|(x, y)| {
            (left_tangent(support, x, y)
                && actor.horizontal_speed < 0.0
                && actor.vertical.speed == 0.0
                && !collision.blocks_posture(CollisionProbe::Ground, x, y.checked_add(1)?, false))
            .then_some(support)
        });
    }

    pub(super) fn city_left_speed(
        self,
        old_rect: SolidRect,
        motors: Option<&[ZipMotor]>,
        actor: NormalLocomotion,
        origin: [i32; 2],
    ) -> Option<f32> {
        let (_, motor) = city_up_motor(motors?)?;
        let (x, y) = local_actor(actor, origin)?;
        let [vx, vy] = self.boost();
        (self.city_carry
            && self.age_left == (LIFT_WINDOW - REFERENCE_DT) - REFERENCE_DT
            && matches!(motor.leg, Leg::Outward(_))
            && left_tangent(old_rect, x, y)
            && actor.horizontal_speed < 0.0
            && actor.vertical.speed == 0.0
            && vx == 0.0
            && vy == UPWARD_LIFT_CAP)
            .then_some(vy)
    }

    pub fn boost(self) -> [f32; 2] {
        if self.age_left > 0.0 {
            [
                self.speed[0].clamp(-250.0, 250.0),
                self.speed[1].clamp(UPWARD_LIFT_CAP, 0.0),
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

pub(crate) fn register_city_late_right_rider(
    motors: &mut [ZipMotor],
    mut qualify: impl FnMut(usize, SolidRect) -> bool,
) {
    const TRACK: ZipTrack = ZipTrack {
        start: [16, 72],
        end: [80, 72],
        size: [24, 32],
    };
    let mut group = motors
        .iter_mut()
        .enumerate()
        .filter(|(_, m)| m.track == TRACK);
    if let Some((index, first)) = group.next() {
        if group.next().is_none() && qualify(index, first.solid()) {
            first.city_late_right_rider = true;
        }
    }
}

pub(crate) fn mount_room_motors(
    level: &Node<'_>,
    (map, room): (&str, &str),
    origin: [i32; 2],
    up_handoff: bool,
    spikes: Option<&mut SpikeField>,
) -> Result<Vec<ZipMotor>, TerrainError> {
    let city_up = (map, room) == ("1-ForsakenCity", "lvl_5") && up_handoff;
    let mut motors: Vec<_> = ZipTrack::from_room(level)?
        .into_iter()
        .map(|track| ZipMotor::new_city_up_track(track, city_up))
        .collect();
    register_city_compact(&mut motors);
    if (map, room) == ("1-ForsakenCity", "lvl_9b") {
        if let Some(spikes) = spikes {
            register_city_late_right_rider(&mut motors, |index, rect| {
                spikes.attach_zip_top(index, rect, origin)
            });
        }
    }
    Ok(motors)
}

pub(crate) fn holds_hand(motors: Option<&[ZipMotor]>, side: i32, [x, y]: [i32; 2]) -> bool {
    side == -1 && motors.is_some_and(|group| group.iter().any(|m| m.city_late_grip_hand(x, y)))
}

fn city_up_motor(motors: &[ZipMotor]) -> Option<(usize, &ZipMotor)> {
    let mut tagged = motors.iter().enumerate().filter(|(_, m)| m.city_up_track);
    let first = tagged.next()?;
    tagged.next().is_none().then_some(first)
}

fn left_tangent(rect: SolidRect, x: i32, feet: i32) -> bool {
    x.checked_add(4) == Some(rect.left) && feet == rect.top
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
    (quiet, facing, spikes): (bool, Option<i32>, Option<&mut SpikeField>),
) -> Result<bool, TerrainError> {
    const BAD: TerrainError = TerrainError("zip mover coordinate overflow");
    let Some(motors) = motors else {
        return Ok(false);
    };
    let tagged = city_up_motor(motors).map(|(i, _)| i);
    let mounted_zip = motors.iter().any(|m| m.city_late_right_rider);
    let mut carried = false;
    for (i, motor) in motors.iter_mut().enumerate() {
        let from = motor.solid();
        let (x, y) = local_actor(*actor, origin).ok_or(BAD)?;
        let rider = actor.vertical.speed >= 0.0 && from.supports(x, y);
        let side_rider = motor.city_late_right_rider
            && facing == Some(-1)
            && !*crouched
            && x.checked_sub(4) == Some(from.right)
            && y > from.top
            && y.checked_sub(11).is_some_and(|head| head < from.bottom);
        let before = motor.world_position(origin);
        // The motor arms after the player's landing settles, not
        // while a downward step merely reaches the top plane.
        motor.step((rider && actor.vertical.speed == 0.0) || side_rider);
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
            if quiet && up && to.left == from.left && current.vertical.speed == 0. {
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
            if tagged == Some(i)
                && matches!(motor.leg, Leg::Outward(_))
                && !*crouched
                && up
                && to.left == from.left
                && local_actor(current, origin).is_some_and(|(x, y)| to.supports(x, y))
            {
                lift.city_carry = true;
            }
            carried = true;
        }
        if side_rider {
            let delta = to.left - from.left;
            let mut current = actor.horizontal;
            let next_x = carry_solid_rider(&mut current, x, delta, |p| {
                collision.blocks_posture(CollisionProbe::Horizontal, p, y, false)
            })
            .ok_or(BAD)?;
            if next_x == x.checked_add(delta).ok_or(BAD)? {
                actor.horizontal = current;
                lift.renew(before, motor.world_position(origin), false);
                carried |= delta != 0;
            }
        }
        collision.zip_solids[i] = Some(to);
    }
    if mounted_zip {
        if let Some(spikes) = spikes {
            spikes.position_zip(&collision.zip_solids);
        }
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
    fn city_departure_needs_fresh_unique_complete_carry_and_left_tangent() {
        use crate::{
            locomotion::NormalLocomotion,
            map::{Node, Value},
            movement::PixelAxis,
            room_collision::RoomCollision,
            vertical::NormalVertical,
        };
        let collisions = |floor| {
            RoomCollision::from_room(&Node {
                name: "level",
                attributes: vec![("width", Value::Byte(32)), ("height", Value::Byte(32))],
                children: vec![Node {
                    name: "solids",
                    attributes: vec![("innerText", Value::Text(floor))],
                    children: vec![],
                }],
            })
            .unwrap()
        };
        let mut empty = collisions("0000\n0000\n0000\n0000".into());
        let mut floor = collisions("0000\n0000\n1111\n0000".into());
        let actor = |x| NormalLocomotion {
            horizontal: PixelAxis::new(x),
            horizontal_speed: -50.0,
            vertical: NormalVertical::new(PixelAxis::new(16), 0.0),
        };
        let origin = [0, 0];
        let mut tagged = ZipMotor::new(ZipTrack {
            start: [12, 24],
            end: [12, 8],
            size: [8, 8],
        });
        tagged.city_up_track = true;
        tagged.leg = Leg::Outward(0.5);
        tagged.position = [12.0, 16.0];
        let unique = [tagged];
        let duplicate = [tagged, tagged];
        empty.zip_solids.push(Some(tagged.solid()));
        floor.zip_solids.push(Some(tagged.solid()));
        let mut lift = ZipLift::default();
        lift.renew([12.0, 19.0], [12.0, 16.0], true);
        lift.age();
        assert_eq!(
            lift.city_departure_support(Some(&unique), actor(9), origin, &mut empty),
            None
        );
        lift.city_carry = true;
        assert_eq!(
            lift.city_departure_support(Some(&duplicate), actor(9), origin, &mut empty),
            None
        );
        assert_eq!(
            lift.city_departure_support(Some(&unique), actor(9), origin, &mut floor),
            None
        );
        let mut weaker = lift;
        weaker.speed[1] = -60.0;
        assert_eq!(
            weaker.city_departure_support(Some(&unique), actor(9), origin, &mut empty),
            None
        );
        let edge = lift
            .city_departure_support(Some(&unique), actor(9), origin, &mut empty)
            .unwrap();
        for x in [9, 7, 24] {
            lift.record_city_left(edge, actor(x), origin, &empty);
            assert_eq!(lift.take_city_left(), None);
        }
        lift.record_city_left(edge, actor(8), origin, &floor);
        assert_eq!(lift.take_city_left(), None);
        lift.record_city_left(edge, actor(8), origin, &empty);
        lift.age();
        let pending = lift.take_city_left().unwrap();
        assert_eq!(lift.take_city_left(), None);
        assert_eq!(
            lift.city_left_speed(pending, Some(&unique), actor(8), origin),
            Some(-130.0)
        );
        assert_eq!(
            lift.city_left_speed(pending, Some(&duplicate), actor(8), origin),
            None
        );
        lift.age();
        assert_eq!(
            lift.city_left_speed(pending, Some(&unique), actor(8), origin),
            None
        );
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
