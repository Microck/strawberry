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
