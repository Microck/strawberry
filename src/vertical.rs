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
    hold_speed: f32,
    super_wall_hold: bool,
    fall_cap: f32,
}

impl NormalVertical {
    /// Start with no pending jump or coyote time.
    pub fn new(axis: PixelAxis, speed: f32) -> Self {
        Self {
            axis,
            speed,
            grace: 0.0,
            hold: 0.0,
            hold_speed: -105.0,
            super_wall_hold: false,
            fall_cap: 160.0,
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
        let grounded = next.is_grounded(&mut terrain_at_y)?;
        let jumped = next.update_velocity(input, dt, grounded, false, None)?;
        let blocked = next.move_axis(dt, terrain_at_y)?;
        *self = next;
        Some(VerticalTick {
            before_move_grounded: grounded,
            jumped,
            blocked,
        })
    }

    pub(crate) fn finish_side_transition(&mut self, y: i32) {
        self.axis = PixelAxis::new(y);
        self.speed = self.speed.round_ties_even();
        self.super_wall_hold = false;
        self.grace = 0.0;
    }

    pub(crate) fn is_grounded(self, terrain_at_y: impl FnOnce(i32) -> bool) -> Option<bool> {
        Some(self.speed >= 0.0 && terrain_at_y(self.axis.position().checked_add(1)?))
    }

    pub(crate) fn can_ground_jump(self, grounded: bool, dt: f32) -> bool {
        grounded || self.grace - dt > 0.0
    }

    pub(crate) fn start_wall_jump(&mut self) {
        self.start_held_rise(-105.0);
    }

    pub(crate) fn start_super_wall_rise(&mut self) {
        self.start_rise(-160.0, 0.25);
        self.super_wall_hold = true;
    }

    pub(crate) fn holding_super_wall_rise(self) -> bool {
        self.super_wall_hold && self.hold > 0.0 && self.speed < 0.0
    }

    pub(crate) fn start_held_rise(&mut self, speed: f32) {
        self.start_rise(speed, 0.2);
    }

    pub(crate) fn start_rebound(&mut self) {
        self.start_rise(-120.0, 0.15);
    }

    fn start_rise(&mut self, speed: f32, duration: f32) {
        self.grace = 0.0;
        self.hold = duration;
        self.hold_speed = speed;
        self.super_wall_hold = false;
        self.speed = speed;
    }

    pub(crate) fn start_grip(&mut self, speed: f32) {
        self.grace = 0.0;
        self.hold = 0.0;
        self.speed = speed;
    }

    pub(crate) fn update_fall_cap(&mut self, down: bool, dt: f32) {
        let target = if down && self.speed >= 160.0 {
            240.0
        } else {
            160.0
        };
        let delta = 300.0 * dt;
        self.fall_cap = if self.fall_cap < target {
            (self.fall_cap + delta).min(target)
        } else {
            (self.fall_cap - delta).max(target)
        };
    }

    pub(crate) fn advance_ground_grace(&mut self, grounded: bool, dt: f32) {
        if grounded {
            self.grace = 0.1;
        } else if self.grace > 0.0 {
            self.grace -= dt;
        }
    }

    pub(crate) fn update_velocity(
        &mut self,
        input: JumpInput,
        dt: f32,
        grounded: bool,
        fast_fall_held: bool,
        slide_cap: Option<f32>,
    ) -> Option<bool> {
        if dt <= 0.0 || !dt.is_finite() || !self.speed.is_finite() {
            return None;
        }
        self.advance_ground_grace(grounded, dt);
        if self.hold > 0.0 {
            self.hold -= dt;
        }
        self.update_fall_cap(fast_fall_held, dt);
        if !grounded {
            let scale = if self.speed.abs() < 40.0 && input.held {
                0.5
            } else {
                1.0
            };
            let change = 900.0 * scale * dt;
            let cap = slide_cap.unwrap_or(self.fall_cap);
            self.speed = if self.speed > cap {
                (self.speed - change).max(cap)
            } else {
                (self.speed + change).min(cap)
            };
        }
        if self.hold > 0.0 {
            if input.held {
                self.speed = self.speed.min(self.hold_speed);
            } else {
                self.hold = 0.0;
            }
        }
        let jumped = input.pressed && self.grace > 0.0;
        if jumped {
            self.start_held_rise(-105.0);
        }
        Some(jumped)
    }

    pub(crate) fn move_axis(
        &mut self,
        dt: f32,
        terrain_at_y: impl FnMut(i32) -> bool,
    ) -> Option<bool> {
        let moved = self
            .axis
            .advance_until_blocked(self.speed * dt, terrain_at_y)?;
        if moved.blocked {
            self.speed = 0.0;
        }
        Some(moved.blocked)
    }
}
