//! Two-axis normal movement against stationary terrain.

use crate::{
    movement::{linux_140_horizontal_speed, Direction, PixelAxis, RunContext},
    vertical::{JumpInput, NormalVertical},
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NormalLocomotion {
    pub horizontal: PixelAxis,
    pub horizontal_speed: f32,
    pub vertical: NormalVertical,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LocomotionTick {
    pub before_move_grounded: bool,
    pub jumped: bool,
    pub blocked_x: bool,
    pub blocked_y: bool,
}

/// A query for an adjacent pixel. Down and Ground may check one-way platforms;
/// horizontal and upward queries must ignore them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CollisionProbe {
    Ground,
    Horizontal,
    Up,
    Down,
    /// Current standing overlap with a one-way platform eligible for assist.
    OverlappingOneWay,
}

#[derive(Clone, Copy, Default)]
pub(crate) struct NormalPosture {
    pub(crate) fast_fall: bool,
    pub(crate) crouched: bool,
    pub(crate) dash_floor_snap: bool,
    pub(crate) upward_corner: bool,
    pub(crate) slide_cap: Option<f32>,
    pub(crate) jump_lift: [f32; 2],
}

impl NormalLocomotion {
    /// Resolve Linux 1.4.0.0-style normal motion in X then Y. The caller tests its standing
    /// hitbox at each candidate position. Applies jump boost, but does not
    /// handle wall retention/correction, special run contexts or states.
    /// On invalid motion the original state is not modified.
    pub fn step(
        &mut self,
        direction: Direction,
        jump: JumpInput,
        dt: f32,
        mut blocked: impl FnMut(i32, i32) -> bool,
    ) -> Option<LocomotionTick> {
        self.step_with_collision(direction, jump, dt, |probe, x, y| {
            probe != CollisionProbe::OverlappingOneWay && blocked(x, y)
        })
    }

    /// Like `step`, but distinguishes ground and downward one-way queries.
    pub fn step_with_collision(
        &mut self,
        direction: Direction,
        jump: JumpInput,
        dt: f32,
        blocked: impl FnMut(CollisionProbe, i32, i32) -> bool,
    ) -> Option<LocomotionTick> {
        self.step_with_posture(direction, jump, NormalPosture::default(), dt, blocked)
    }

    pub(crate) fn step_with_posture(
        &mut self,
        direction: Direction,
        jump: JumpInput,
        posture: NormalPosture,
        dt: f32,
        blocked: impl FnMut(CollisionProbe, i32, i32) -> bool,
    ) -> Option<LocomotionTick> {
        self.step_with_posture_sampled(direction, jump, posture, dt, blocked)
            .map(|(row, _)| row)
    }

    pub(crate) fn step_with_posture_sampled(
        &mut self,
        direction: Direction,
        jump: JumpInput,
        posture: NormalPosture,
        dt: f32,
        blocked: impl FnMut(CollisionProbe, i32, i32) -> bool,
    ) -> Option<(LocomotionTick, f32)> {
        self.step_with_horizontal_contact(direction, jump, posture, dt, blocked, |_, _| {})
    }

    pub(crate) fn step_with_horizontal_contact(
        &mut self,
        direction: Direction,
        jump: JumpInput,
        posture: NormalPosture,
        dt: f32,
        mut blocked: impl FnMut(CollisionProbe, i32, i32) -> bool,
        on_horizontal_contact: impl FnOnce(&mut Self, i32),
    ) -> Option<(LocomotionTick, f32)> {
        if dt <= 0.0
            || !dt.is_finite()
            || !self.horizontal_speed.is_finite()
            || !self.vertical.speed.is_finite()
        {
            return None;
        }
        let mut next = *self;
        let x = next.horizontal.position();
        let y = next.vertical.axis.position();
        let grounded = next
            .vertical
            .is_grounded(|y| blocked(CollisionProbe::Ground, x, y))?;
        if grounded && posture.crouched {
            let stop = 500.0 * dt;
            next.horizontal_speed = if next.horizontal_speed >= 0.0 {
                (next.horizontal_speed - stop).max(0.0)
            } else {
                (next.horizontal_speed + stop).min(0.0)
            };
        } else {
            next.horizontal_speed = linux_140_horizontal_speed(
                next.horizontal_speed,
                direction,
                RunContext {
                    grounded,
                    ..RunContext::default()
                },
                dt,
            );
        }
        let jumped = next.vertical.update_velocity(
            jump,
            dt,
            grounded,
            posture.fast_fall,
            posture.slide_cap,
        )?;
        if jumped {
            next.horizontal_speed += match direction {
                Direction::Left => -40.0,
                Direction::Neutral => 0.0,
                Direction::Right => 40.0,
            };
            if posture.jump_lift[0] != 0.0 {
                next.horizontal_speed += posture.jump_lift[0];
            }
            if posture.jump_lift[1] != 0.0 {
                next.vertical
                    .start_held_rise(next.vertical.speed + posture.jump_lift[1]);
            }
        }
        if !grounded
            && next.vertical.speed <= 0.0
            && blocked(CollisionProbe::OverlappingOneWay, x, y)
        {
            // Moving up through an eligible one-way platform adds a small
            // pre-sweep displacement without changing the actor's velocity.
            next.vertical
                .axis
                .advance_until_blocked(-40.0 * dt, |y| blocked(CollisionProbe::Up, x, y))?;
        }
        if posture.dash_floor_snap && !grounded && !jumped && next.vertical.speed >= 0.0 {
            for distance in 1..=3 {
                let below = y.checked_add(distance)?;
                if blocked(CollisionProbe::Down, x, below) {
                    // Snap to the last clear whole-pixel foot position, then
                    // let this normal update integrate velocity as usual.
                    next.vertical.axis = PixelAxis::new(below.checked_sub(1)?);
                    break;
                }
            }
        }
        let attempted_x = next.horizontal_speed;
        let (blocked_x, blocked_y) = next.integrate_with_horizontal_contact(
            dt,
            posture.upward_corner || next.vertical.holding_super_wall_rise(),
            &mut blocked,
            on_horizontal_contact,
        )?;
        *self = next;
        Some((
            LocomotionTick {
                before_move_grounded: grounded,
                jumped,
                blocked_x,
                blocked_y,
            },
            attempted_x,
        ))
    }

    pub(crate) fn integrate_velocity(
        &mut self,
        dt: f32,
        blocked: impl FnMut(CollisionProbe, i32, i32) -> bool,
    ) -> Option<(bool, bool)> {
        self.integrate_with_upward_corner(dt, false, blocked)
    }

    pub(crate) fn integrate_with_upward_corner(
        &mut self,
        dt: f32,
        upward_corner: bool,
        blocked: impl FnMut(CollisionProbe, i32, i32) -> bool,
    ) -> Option<(bool, bool)> {
        self.integrate_with_horizontal_contact(dt, upward_corner, blocked, |_, _| {})
    }

    fn integrate_with_horizontal_contact(
        &mut self,
        dt: f32,
        upward_corner: bool,
        mut blocked: impl FnMut(CollisionProbe, i32, i32) -> bool,
        on_horizontal_contact: impl FnOnce(&mut Self, i32),
    ) -> Option<(bool, bool)> {
        let mut next = *self;
        let y = next.vertical.axis.position();
        let travel_x = next.horizontal_speed;
        let blocked_x = next
            .horizontal
            .advance_until_blocked(next.horizontal_speed * dt, |x| {
                blocked(CollisionProbe::Horizontal, x, y)
            })?
            .blocked;
        if blocked_x {
            next.horizontal_speed = 0.0;
            // A room-specific collision reply may start a rebound. Its
            // vertical speed must be used on this same update.
            on_horizontal_contact(&mut next, if travel_x > 0.0 { 1 } else { -1 });
        }
        let x = next.horizontal.position();
        let vertical_probe = if next.vertical.speed < 0.0 {
            CollisionProbe::Up
        } else {
            CollisionProbe::Down
        };
        let speed_y = next.vertical.speed;
        let mut blocked_y = next
            .vertical
            .move_axis(dt, |y| blocked(vertical_probe, x, y))?;
        if upward_corner && blocked_y && speed_y < 0.0 {
            let up = next.vertical.axis.position().checked_sub(1)?;
            // Probe in the travel direction; at near-zero speed try
            // the complete left search before the right search.
            let vx = next.horizontal_speed;
            let target = [(-1, vx <= 0.01), (1, vx >= -0.01)]
                .into_iter()
                .filter(|&(_, enabled)| enabled)
                .flat_map(|(side, _)| (1..=4).map(move |d| side * d))
                .filter_map(|offset| x.checked_add(offset))
                .find(|&x| !blocked(CollisionProbe::Up, x, up));
            if let Some(target) = target {
                next.horizontal = PixelAxis::from_snapshot(target, next.horizontal.remainder())?;
                next.vertical.axis = PixelAxis::new(up);
                next.vertical.speed = speed_y;
                blocked_y = false;
            }
        }
        *self = next;
        Some((blocked_x, blocked_y))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn horizontal_reply_updates_vertical_displacement_on_the_same_tick() {
        let mut actor = NormalLocomotion {
            horizontal: PixelAxis::new(0),
            horizontal_speed: 90.0,
            vertical: NormalVertical::new(PixelAxis::new(0), 0.0),
        };
        let mut control = actor;
        let input = JumpInput {
            held: false,
            pressed: false,
        };
        let wall = |probe, x, _| probe == CollisionProbe::Horizontal && x > 0;
        let (hit, _) = actor
            .step_with_horizontal_contact(
                Direction::Right,
                input,
                NormalPosture::default(),
                0.0166667,
                wall,
                |actor, side| {
                    assert_eq!(side, 1);
                    assert_eq!(actor.horizontal.position(), 0);
                    assert_eq!(actor.vertical.axis.position(), 0);
                    actor.horizontal_speed = -120.0;
                    actor.vertical.start_rebound();
                },
            )
            .unwrap();
        assert!(hit.blocked_x && !hit.blocked_y);
        assert_eq!(actor.horizontal_speed, -120.0);
        assert_eq!(actor.vertical.speed, -120.0);
        assert_eq!(actor.vertical.axis.position(), -2);
        let (normal, _) = control
            .step_with_posture_sampled(
                Direction::Right,
                input,
                NormalPosture::default(),
                0.0166667,
                wall,
            )
            .unwrap();
        assert!(normal.blocked_x && !normal.blocked_y);
        assert_eq!(control.horizontal_speed, 0.0);
        assert_eq!(control.vertical.axis.position(), 0);
    }

    #[test]
    fn ordinary_rise_only_corrects_this_corner_when_requested() {
        for (requested, clears) in [(false, true), (true, false), (true, true)] {
            let mut actor = NormalLocomotion {
                horizontal: PixelAxis::new(0),
                horizontal_speed: 0.0,
                vertical: NormalVertical::new(PixelAxis::new(0), 0.0),
            };
            actor.vertical.start_wall_jump();
            let (tick, _) = actor
                .step_with_posture_sampled(
                    Direction::Neutral,
                    JumpInput {
                        held: true,
                        pressed: false,
                    },
                    NormalPosture {
                        upward_corner: requested,
                        ..NormalPosture::default()
                    },
                    0.0166667,
                    |probe, x, y| probe == CollisionProbe::Up && y <= -2 && (!clears || x >= 0),
                )
                .unwrap();
            let corrected = requested && clears;
            assert_eq!(tick.blocked_y, !corrected);
            assert_eq!(actor.horizontal.position(), if corrected { -1 } else { 0 });
            assert_eq!(
                actor.vertical.axis.position(),
                if corrected { -2 } else { -1 }
            );
            assert_eq!(actor.vertical.speed, if corrected { -105.0 } else { 0.0 });
        }
    }

    #[test]
    fn held_wall_bounce_uses_a_four_pixel_ceiling_correction() {
        for (x, speed_x, expected_x, clears) in [
            (0, 0.0, -4, true),
            (8, 0.0, 12, true),
            (1, 0.0, 1, false),
            (0, 30.0, 0, false),
            (8, -30.0, 8, false),
        ] {
            let mut a = NormalLocomotion {
                horizontal: PixelAxis::from_snapshot(x, 0.0).unwrap(),
                horizontal_speed: speed_x,
                vertical: NormalVertical::new(PixelAxis::new(115), 0.0),
            };
            a.vertical.start_super_wall_rise();
            let step = a
                .step(
                    Direction::Neutral,
                    JumpInput {
                        held: true,
                        pressed: false,
                    },
                    0.0166667,
                    |x, y| y < 115 && x > -4 && x < 12,
                )
                .unwrap();
            assert_eq!(step.blocked_y, !clears, "x={x}, vx={speed_x}");
            assert_eq!(a.horizontal.position(), expected_x);
            assert_eq!(a.vertical.axis.position(), if clears { 114 } else { 115 });
            assert_eq!(a.vertical.speed, if clears { -160.0 } else { 0.0 });
        }
    }
}
