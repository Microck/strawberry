//! Neutral horizontal-input, normal-state vertical motion on stationary terrain.

use crate::movement::PixelAxis;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct JumpInput {
    pub pressed: bool,
    pub held: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VerticalTick {
    pub before_move_grounded: bool,
    pub jumped: bool,
    pub blocked: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NormalVertical {
    pub axis: PixelAxis,
    pub speed: f32,
    grace: f32,
    hold: f32,
}

impl NormalVertical {
    /// Start with no pending jump or coyote time.
    pub fn new(axis: PixelAxis, speed: f32) -> Self {
        Self {
            axis,
            speed,
            grace: 0.0,
            hold: 0.0,
        }
    }

    /// Step the neutral normal state. Terrain is tested at the proposed
    /// integer Y position. Includes ordinary gravity, jump hold and ground
    /// grace, but not ceilings' state-specific responses, lifts, assisted or
    /// buffered inputs, water, dashes, ducks, wall slides or fast falls.
    /// A failed step preserves the previous state.
    pub fn step(
        &mut self,
        input: JumpInput,
        dt: f32,
        mut terrain_at_y: impl FnMut(i32) -> bool,
    ) -> Option<VerticalTick> {
        if dt <= 0.0 || !dt.is_finite() || !self.speed.is_finite() {
            return None;
        }
        let mut next = *self;
        let grounded = next.speed >= 0.0 && terrain_at_y(next.axis.position().checked_add(1)?);
        if grounded {
            next.grace = 0.1;
        } else if next.grace > 0.0 {
            next.grace -= dt;
        }
        if next.hold > 0.0 {
            next.hold -= dt;
        }
        if !grounded {
            let scale = if next.speed.abs() < 40.0 && input.held {
                0.5
            } else {
                1.0
            };
            let change = 900.0 * scale * dt;
            next.speed = if next.speed > 160.0 {
                (next.speed - change).max(160.0)
            } else {
                (next.speed + change).min(160.0)
            };
        }
        if next.hold > 0.0 {
            if input.held {
                next.speed = next.speed.min(-105.0);
            } else {
                next.hold = 0.0;
            }
        }
        let jumped = input.pressed && next.grace > 0.0;
        if jumped {
            next.grace = 0.0;
            next.hold = 0.2;
            next.speed = -105.0;
        }
        let moved = next
            .axis
            .advance_until_blocked(next.speed * dt, terrain_at_y)?;
        if moved.blocked {
            next.speed = 0.0;
        }
        *self = next;
        Some(VerticalTick {
            before_move_grounded: grounded,
            jumped,
            blocked: moved.blocked,
        })
    }
}
