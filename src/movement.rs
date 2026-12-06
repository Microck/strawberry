//! Scalar reference-derived subset: horizontal speed only during NormalUpdate.
//! No collision, state dispatch, input polling or timing behavior is implied.

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RunContext {
    pub grounded: bool,
    pub ducking: bool,
    pub cold_core: bool,
    pub holding: bool,
    pub in_space: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Left,
    Neutral,
    Right,
}

impl Direction {
    fn number(self) -> f32 {
        match self {
            Self::Left => -1.0,
            Self::Neutral => 0.0,
            Self::Right => 1.0,
        }
    }

    fn follows(self, speed: f32) -> bool {
        match self {
            Self::Left => speed < 0.0,
            Self::Right => speed > 0.0,
            Self::Neutral => speed == 0.0,
        }
    }
}

/// One horizontal velocity update in pixels/second with a finite positive
/// elapsed time in seconds. Other states do not use this function.
pub fn normal_horizontal_speed(speed: f32, direction: Direction, ctx: RunContext, dt: f32) -> f32 {
    if ctx.ducking && ctx.grounded {
        return toward(speed, 0.0, 500.0 * dt);
    }
    let grip = match (ctx.grounded, ctx.cold_core) {
        (true, true) => 0.3,
        (true, false) => 1.0,
        (false, _) => 0.65,
    };
    let top = if ctx.holding { 70.0 } else { 90.0 } * if ctx.in_space { 0.6 } else { 1.0 };
    let acceleration = if speed.abs() > top && direction.follows(speed) {
        400.0
    } else {
        1000.0
    };
    toward(speed, top * direction.number(), acceleration * grip * dt)
}

fn toward(current: f32, target: f32, step: f32) -> f32 {
    if current > target {
        let v = current - step;
        if v > target {
            v
        } else {
            target
        }
    } else {
        let v = current + step;
        if v < target {
            v
        } else {
            target
        }
    }
}

/// A whole-pixel axis with the fractional movement carried to the next tick.
///
/// This only integrates movement. It does not test terrain, resolve a
/// collision, or implement an actor's response to a blocked move.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PixelAxis {
    position: i32,
    remainder: f32,
}

impl PixelAxis {
    pub fn new(position: i32) -> Self {
        Self {
            position,
            remainder: 0.0,
        }
    }

    /// Restore the fractional part of a captured or saved position. A
    /// nearest-pixel integrator can carry up to half a pixel on either side.
    pub fn from_snapshot(position: i32, remainder: f32) -> Option<Self> {
        (-0.5..=0.5).contains(&remainder).then_some(Self {
            position,
            remainder,
        })
    }

    pub fn position(self) -> i32 {
        self.position
    }

    pub fn remainder(self) -> f32 {
        self.remainder
    }

    /// Apply a finite movement in pixels. Returns the signed number of
    /// pixels moved, or `None` if it cannot be represented. On failure,
    /// neither the position nor its fractional carry changes.
    pub fn advance(&mut self, movement: f32) -> Option<i32> {
        let pending = self.remainder + movement;
        let rounded = pending.round_ties_even();
        if !(-2_147_483_648.0..2_147_483_648.0).contains(&rounded) {
            return None;
        }
        let whole = rounded as i32;
        let position = self.position.checked_add(whole)?;
        self.remainder = pending - rounded;
        self.position = position;
        Some(whole)
    }
}
