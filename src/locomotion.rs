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
        let grounded = next.vertical.is_grounded(|y| blocked(x, y))?;
        next.horizontal_speed = linux_140_horizontal_speed(
            next.horizontal_speed,
            direction,
            RunContext {
                grounded,
                ..RunContext::default()
            },
            dt,
        );
        let jumped = next.vertical.update_velocity(jump, dt, grounded)?;
        if jumped {
            next.horizontal_speed += match direction {
                Direction::Left => -40.0,
                Direction::Neutral => 0.0,
                Direction::Right => 40.0,
            };
        }
        let blocked_x = next
            .horizontal
            .advance_until_blocked(next.horizontal_speed * dt, |x| blocked(x, y))?
            .blocked;
        if blocked_x {
            next.horizontal_speed = 0.0;
        }
        let x = next.horizontal.position();
        let blocked_y = next.vertical.move_axis(dt, |y| blocked(x, y))?;
        *self = next;
        Some(LocomotionTick {
            before_move_grounded: grounded,
            jumped,
            blocked_x,
            blocked_y,
        })
    }
}
