//! Two-axis normal movement against stationary terrain without corner correction.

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
        mut blocked: impl FnMut(CollisionProbe, i32, i32) -> bool,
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
        let (blocked_x, blocked_y) = next.integrate_velocity(dt, &mut blocked)?;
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
        mut blocked: impl FnMut(CollisionProbe, i32, i32) -> bool,
    ) -> Option<(bool, bool)> {
        let mut next = *self;
        let y = next.vertical.axis.position();
        let blocked_x = next
            .horizontal
            .advance_until_blocked(next.horizontal_speed * dt, |x| {
                blocked(CollisionProbe::Horizontal, x, y)
            })?
            .blocked;
        if blocked_x {
            next.horizontal_speed = 0.0;
        }
        let x = next.horizontal.position();
        let vertical_probe = if next.vertical.speed < 0.0 {
            CollisionProbe::Up
        } else {
            CollisionProbe::Down
        };
        let blocked_y = next
            .vertical
            .move_axis(dt, |y| blocked(vertical_probe, x, y))?;
        *self = next;
        Some((blocked_x, blocked_y))
    }
}
