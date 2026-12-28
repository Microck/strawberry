//! Scalar and vector arithmetic shared by the game and its protocol driver.
//!
//! Mono evaluates an expression in `f64` and rounds at the IL's actual casts,
//! call arguments, returns, and stores. These helpers spell out those boundaries
//! instead of rounding every operation or evaluating everything in `f32`.

use crate::dialog::Color;
use crate::player::{Vec2, vec2};

const PI: f32 = std::f32::consts::PI;
const TAU: f32 = std::f32::consts::TAU;

fn wide(value: f32) -> f64 {
    f64::from(value)
}

/// `Math.Min(float, float)`, including its first-NaN and signed-zero rules.
pub fn math_min(a: f32, b: f32) -> f32 {
    if a < b || a.is_nan() { a } else { b }
}

/// `Math.Max(float, float)`, including its first-NaN and signed-zero rules.
pub fn math_max(a: f32, b: f32) -> f32 {
    if a > b || a.is_nan() { a } else { b }
}

/// FNA's `MathHelper.Clamp`: max first, then min, with ordered comparisons.
pub fn helper_clamp(value: f32, min: f32, max: f32) -> f32 {
    let value = if value > max { max } else { value };
    if value < min { min } else { value }
}

/// `Calc.Clamp`, which uses `System.Math` rather than `MathHelper`.
pub fn clamp(value: f32, min: f32, max: f32) -> f32 {
    math_min(math_max(value, min), max)
}

/// `Calc.Approach(float, float, float)`.
pub fn approach(value: f32, target: f32, max_move: f32) -> f32 {
    if value > target {
        math_max((wide(value) - wide(max_move)) as f32, target)
    } else {
        math_min((wide(value) + wide(max_move)) as f32, target)
    }
}

/// `Calc.Percent`: the quotient rounds for the `MathHelper.Clamp` call.
pub fn percent(value: f32, zero_at: f32, one_at: f32) -> f32 {
    let part = ((wide(value) - wide(zero_at)) / (wide(one_at) - wide(zero_at))) as f32;
    helper_clamp(part, 0.0, 1.0)
}

/// `Calc.YoYo`, with no local between its expression and return.
pub fn yo_yo(value: f32) -> f32 {
    if value <= 0.5 {
        (wide(value) * 2.0) as f32
    } else {
        (1.0 - (wide(value) - 0.5) * 2.0) as f32
    }
}

/// `Calc.Map`, evaluated in `f64` until its `float32` return.
pub fn map(value: f32, min: f32, max: f32, new_min: f32, new_max: f32) -> f32 {
    ((wide(value) - wide(min)) / (wide(max) - wide(min)) * (wide(new_max) - wide(new_min))
        + wide(new_min)) as f32
}

/// `Calc.ClampedMap`: only the quotient rounds before the clamp call.
pub fn clamped_map(value: f32, min: f32, max: f32, new_min: f32, new_max: f32) -> f32 {
    let part = ((wide(value) - wide(min)) / (wide(max) - wide(min))) as f32;
    let part = wide(helper_clamp(part, 0.0, 1.0));
    (part * (wide(new_max) - wide(new_min)) + wide(new_min)) as f32
}

/// `Calc.SineMap`: `Math.Sin` returns `f64`, then `conv.r4` precedes `Map`.
pub fn sine_map(counter: f32, new_min: f32, new_max: f32) -> f32 {
    map(wide(counter).sin() as f32, -1.0, 1.0, new_min, new_max)
}

/// FNA's `MathHelper.Lerp`, evaluated in `f64` until its return.
pub fn lerp(from: f32, to: f32, amount: f32) -> f32 {
    (wide(from) + (wide(to) - wide(from)) * wide(amount)) as f32
}

/// `Calc.LerpSnap(float, ...)`; the default threshold is part of the original call.
pub fn lerp_snap(from: f32, to: f32, amount: f32) -> f32 {
    lerp_snap_threshold(from, to, amount, 0.1)
}

pub fn lerp_snap_threshold(from: f32, to: f32, amount: f32, threshold: f32) -> f32 {
    let result = lerp(from, to, amount);
    // `Math.Abs` takes float32, so the subtraction rounds at that call argument.
    let difference = (wide(result) - wide(to)) as f32;
    if difference.abs() < threshold {
        to
    } else {
        result
    }
}

/// `Calc.LerpClamp`: the amount rounds for the clamp call, then for `Lerp`.
pub fn lerp_clamp(from: f32, to: f32, amount: f32) -> f32 {
    lerp(from, to, helper_clamp(amount, 0.0, 1.0))
}

/// Mono's `Math.Round(double)`: ties to even, preserving a rounded zero's sign.
pub fn round(value: f64) -> f64 {
    if !value.is_finite() {
        return value;
    }
    let rounded = value.round_ties_even();
    if rounded == 0.0 {
        0.0_f64.copysign(value)
    } else {
        rounded
    }
}

/// `Calc.Snap`: the quotient stays `f64` until `Math.Round`; `conv.r4` follows it.
pub fn snap(value: f32, increment: f32) -> f32 {
    let quotient = wide(value) / wide(increment);
    (wide(round(quotient) as f32) * wide(increment)) as f32
}

/// `Calc.Snap(value, increment, offset)` with the same conversion boundaries.
pub fn snap_offset(value: f32, increment: f32, offset: f32) -> f32 {
    let quotient = (wide(value) - wide(offset)) / wide(increment);
    (wide(round(quotient) as f32) * wide(increment) + wide(offset)) as f32
}

/// The shipped Mono's unchecked `conv.i4`: NaN and out-of-range become `i32::MIN`.
pub fn conv_i32(value: f64) -> i32 {
    if value > -2_147_483_649.0 && value < 2_147_483_648.0 {
        value as i32
    } else {
        i32::MIN
    }
}

/// unchecked `conv.u1`, used by FNA's color constructors after clamping.
fn conv_u8(value: f64) -> u8 {
    (conv_i32(value) as u32) as u8
}

/// `Calc.Round(Vector2)`: each component takes `Math.Round`, then `conv.r4`.
pub fn round_vector(vector: Vec2) -> Vec2 {
    vec2(round(wide(vector.x)) as f32, round(wide(vector.y)) as f32)
}

/// `Calc.Floor(Vector2)`: unlike `Round`, this also has `conv.i4` per component.
pub fn floor_vector(vector: Vec2) -> Vec2 {
    vec2(
        conv_i32(wide(vector.x).floor()) as f32,
        conv_i32(wide(vector.y).floor()) as f32,
    )
}

/// `Math.Sign(float)`, which rejects NaN instead of treating it as zero.
pub fn sign(value: f32) -> Result<i32, ArithmeticError> {
    if value < 0.0 {
        Ok(-1)
    } else if value > 0.0 {
        Ok(1)
    } else if value == 0.0 {
        Ok(0)
    } else {
        Err(ArithmeticError)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ArithmeticError;

/// `Calc.WrapAngle`, with no local stores in its expression.
pub fn wrap_angle(angle: f32) -> Result<f32, ArithmeticError> {
    let sign = wide(sign(angle)? as f32);
    let angle = wide(angle);
    Ok((((angle * sign + wide(PI)) % wide(TAU) - wide(PI)) * sign) as f32)
}

/// `Calc.WrapAngleDeg`, likewise without intermediate `float32` stores.
pub fn wrap_angle_degrees(angle: f32) -> Result<f32, ArithmeticError> {
    let sign = wide(sign(angle)? as f32);
    let angle = wide(angle);
    Ok((((angle * sign + 180.0) % 360.0 - 180.0) * sign) as f32)
}

/// `Calc.AngleDiff`: `diff` is a real `float32` local, including in both loops.
pub fn angle_diff(from: f32, to: f32) -> f32 {
    let mut difference = (wide(to) - wide(from)) as f32;
    while difference > PI {
        difference = (wide(difference) - wide(TAU)) as f32;
    }
    while difference <= -PI {
        difference = (wide(difference) + wide(TAU)) as f32;
    }
    difference
}

/// `Calc.AngleApproach`, using `MathHelper.Clamp` for the final move.
pub fn angle_approach(value: f32, target: f32, max_move: f32) -> f32 {
    let difference = angle_diff(value, target);
    if difference.abs() < max_move {
        target
    } else {
        (wide(value) + wide(helper_clamp(difference, -max_move, max_move))) as f32
    }
}

/// `Calc.AngleLerp`, with the call to `AngleDiff` returning `float32`.
pub fn angle_lerp(start: f32, end: f32, percent: f32) -> f32 {
    (wide(start) + wide(angle_diff(start, end)) * wide(percent)) as f32
}

/// The shipped Mono's `Math.Atan2`, including its signed-zero and infinity rules.
pub fn atan2(y: f32, x: f32) -> f32 {
    if y == 0.0 && x > 0.0 {
        return 0.0;
    }
    if x.is_infinite() && y.is_infinite() {
        return f32::NAN;
    }
    wide(y).atan2(wide(x)) as f32
}

/// `Calc.Angle(Vector2)`.
pub fn angle(vector: Vec2) -> f32 {
    atan2(vector.y, vector.x)
}

/// FNA's `Vector2.Length`: products and sum are one expression before `Math.Sqrt`.
pub fn length(vector: Vec2) -> f32 {
    (wide(vector.x) * wide(vector.x) + wide(vector.y) * wide(vector.y)).sqrt() as f32
}

/// FNA's `Vector2.LengthSquared`, returned as `float32`.
pub fn length_squared(vector: Vec2) -> f32 {
    (wide(vector.x) * wide(vector.x) + wide(vector.y) * wide(vector.y)) as f32
}

/// FNA's `Vector2.Dot`: the product sum rounds at the method return.
pub fn dot(a: Vec2, b: Vec2) -> f32 {
    (wide(a.x) * wide(b.x) + wide(a.y) * wide(b.y)) as f32
}

/// FNA's `Vector2.Normalize`, including the reciprocal local's `float32` store.
pub fn normalize(vector: Vec2) -> Vec2 {
    let reciprocal = (1.0 / wide(length(vector))) as f32;
    vec2(
        (wide(vector.x) * wide(reciprocal)) as f32,
        (wide(vector.y) * wide(reciprocal)) as f32,
    )
}

/// `Calc.SafeNormalize(Vector2)`; equality with zero includes either zero sign.
pub fn safe_normalize(vector: Vec2) -> Vec2 {
    safe_normalize_or(vector, Vec2::ZERO)
}

pub fn safe_normalize_or(vector: Vec2, if_zero: Vec2) -> Vec2 {
    if vector == Vec2::ZERO {
        if_zero
    } else {
        normalize(vector)
    }
}

/// `Calc.SafeNormalize(Vector2, float)`; zero remains zero for every length.
pub fn safe_normalize_len(vector: Vec2, length: f32) -> Vec2 {
    safe_normalize_or_len(vector, Vec2::ZERO, length)
}

pub fn safe_normalize_or_len(vector: Vec2, if_zero: Vec2, length: f32) -> Vec2 {
    if vector == Vec2::ZERO {
        vec2(
            (wide(if_zero.x) * wide(length)) as f32,
            (wide(if_zero.y) * wide(length)) as f32,
        )
    } else {
        let unit = normalize(vector);
        vec2(
            (wide(unit.x) * wide(length)) as f32,
            (wide(unit.y) * wide(length)) as f32,
        )
    }
}

/// `Calc.Approach(Vector2, Vector2, float)`, including its zero-step early return.
pub fn approach_vector(value: Vec2, target: Vec2, max_move: f32) -> Vec2 {
    if max_move == 0.0 || value == target {
        return value;
    }
    let difference = vec2(
        (wide(target.x) - wide(value.x)) as f32,
        (wide(target.y) - wide(value.y)) as f32,
    );
    if length(difference) < max_move {
        return target;
    }
    let direction = normalize(difference);
    // FNA's vector multiply and addition each return a new float32 Vector2.
    let scaled = vec2(
        (wide(direction.x) * wide(max_move)) as f32,
        (wide(direction.y) * wide(max_move)) as f32,
    );
    vec2(
        (wide(value.x) + wide(scaled.x)) as f32,
        (wide(value.y) + wide(scaled.y)) as f32,
    )
}

/// `Calc.AngleToVector`: trig results round before multiplication by length.
pub fn angle_to_vector(angle: f32, length: f32) -> Vec2 {
    let angle = wide(angle);
    vec2(
        (wide(angle.cos() as f32) * wide(length)) as f32,
        (wide(angle.sin() as f32) * wide(length)) as f32,
    )
}

/// `Calc.Rotate(Vector2, float)`; both called methods return `float32`.
pub fn rotate(vector: Vec2, radians: f32) -> Vec2 {
    // `Calc.Angle` and `Vector2.Length` each return before the addition/call.
    let angle = angle(vector);
    let length = length(vector);
    angle_to_vector((wide(angle) + wide(radians)) as f32, length)
}

/// `Calc.RotateTowards(Vector2, float, float)`.
pub fn rotate_towards(vector: Vec2, target: f32, max_move: f32) -> Vec2 {
    let angle = angle_approach(angle(vector), target, max_move);
    angle_to_vector(angle, length(vector))
}

/// `Calc.ClosestPointOnLine`, with vector calls and dot returns rounded as in FNA.
pub fn closest_point_on_line(line_a: Vec2, line_b: Vec2, closest_to: Vec2) -> Vec2 {
    let way = vec2(
        (wide(line_b.x) - wide(line_a.x)) as f32,
        (wide(line_b.y) - wide(line_a.y)) as f32,
    );
    let gone = vec2(
        (wide(closest_to.x) - wide(line_a.x)) as f32,
        (wide(closest_to.y) - wide(line_a.y)) as f32,
    );
    let amount = (wide(dot(gone, way)) / wide(dot(way, way))) as f32;
    let amount = helper_clamp(amount, 0.0, 1.0);
    let scaled = vec2(
        (wide(way.x) * wide(amount)) as f32,
        (wide(way.y) * wide(amount)) as f32,
    );
    vec2(
        (wide(line_a.x) + wide(scaled.x)) as f32,
        (wide(line_a.y) + wide(scaled.y)) as f32,
    )
}

/// Shared implementation of the direction snapping methods. `offset` and
/// `divider` are evaluated by the caller at that method's IL boundaries.
fn snapped_vector(vector: Vec2, offset: f64, divider: f32) -> Vec2 {
    let quotient = (wide(angle(vector)) + offset) / wide(divider);
    // `Math.Floor` returns f64, `conv.r4` rounds it, then the product rounds for
    // the `AngleToVector` call argument.
    let angle = (wide(quotient.floor() as f32) * wide(divider)) as f32;
    angle_to_vector(angle, 1.0)
}

/// `Calc.FourWayNormal`.
pub fn four_way_normal(vector: Vec2) -> Result<Vec2, ArithmeticError> {
    if vector == Vec2::ZERO {
        return Ok(Vec2::ZERO);
    }
    let mut result = snapped_vector(vector, wide(PI / 4.0), PI / 2.0);
    result.x = if result.x.abs() < 0.5 {
        0.0
    } else {
        sign(result.x)? as f32
    };
    result.y = if result.y.abs() < 0.5 {
        0.0
    } else {
        sign(result.y)? as f32
    };
    Ok(result)
}

/// `Calc.EightWayNormal`, used by the player-steered seeker's dash.
pub fn eight_way_normal(vector: Vec2) -> Vec2 {
    if vector == Vec2::ZERO {
        return Vec2::ZERO;
    }
    let mut result = snapped_vector(vector, wide(PI / 8.0), PI / 4.0);
    if result.x.abs() < 0.5 {
        result.x = 0.0;
    } else if result.y.abs() < 0.5 {
        result.y = 0.0;
    }
    result
}

/// `Calc.SnappedNormal`: `divider` is a real `float32` local.
pub fn snapped_normal(vector: Vec2, slices: f32) -> Vec2 {
    let divider = (wide(TAU) / wide(slices)) as f32;
    // `divider / 2f` is an expression, not another local store.
    snapped_vector(vector, wide(divider) / 2.0, divider)
}

/// `Calc.BetweenInterval`.
pub fn between_interval(value: f32, interval: f32) -> bool {
    (wide(value) % (wide(interval) * 2.0)) > wide(interval)
}

/// Scene.OnInterval and OnRawInterval keep the subtraction and both
/// divisions in Mono's double precision until the integer conversions.
pub(crate) fn scene_interval(clock: f32, delta: f32, period: f32) -> bool {
    let beat = |time: f64| conv_i32(time / wide(period));
    beat(wide(clock) - wide(delta)) < beat(wide(clock))
}

/// The offset overload uses Math.Floor, including before the first offset.
pub(crate) fn scene_interval_from(clock: f32, delta: f32, period: f32, offset: f32) -> bool {
    let since = wide(clock) - wide(offset);
    let beat = |time: f64| (time / wide(period)).floor();
    beat(since - wide(delta)) < beat(since)
}

/// `Calc.OnInterval(val, prevVal, interval)`, with unchecked conversions.
pub fn on_interval(value: f32, previous: f32, interval: f32) -> bool {
    conv_i32(wide(previous) / wide(interval)) != conv_i32(wide(value) / wide(interval))
}

/// FNA's three-float color constructor: multiply, max-then-min clamp, truncate.
fn color_from_floats(r: f32, g: f32, b: f32) -> Color {
    let channel = |value: f32| conv_u8(wide(helper_clamp((wide(value) * 255.0) as f32, 0.0, 255.0)));
    Color::rgb(channel(r), channel(g), channel(b))
}

/// `Calc.HsvToColor`, including its integer hue local and float local stores.
pub fn hsv_to_color(hue: f32, saturation: f32, value: f32) -> Color {
    let h = conv_i32(wide(hue) * 360.0);
    let c = (wide(saturation) * wide(value)) as f32;
    let sector = wide(h as f32) / 60.0;
    // `h / 60f` is not stored before `% 2f`; only the remainder/subtraction
    // rounds for `Math.Abs(float32)`. The outer expression then continues in f64.
    let absolute = ((sector % 2.0 - 1.0) as f32).abs();
    let x = (wide(c) * (1.0 - wide(absolute))) as f32;
    let m = (wide(value) - wide(c)) as f32;
    // Each channel addition rounds for the color constructor's float32 argument.
    let (r, g, b) = if h < 60 {
        ((m + c) as f32, (m + x) as f32, m)
    } else if h < 120 {
        ((m + x) as f32, (m + c) as f32, m)
    } else if h < 180 {
        (m, (m + c) as f32, (m + x) as f32)
    } else if h < 240 {
        (m, (m + x) as f32, (m + c) as f32)
    } else if h < 300 {
        ((m + x) as f32, m, (m + c) as f32)
    } else {
        ((m + c) as f32, m, (m + x) as f32)
    };
    color_from_floats(r, g, b)
}

/// `Calc.HexToColor(string)`, shared with dialog's hex parser but without its
/// named-color extension.
pub fn hex_to_color(hex: &str) -> Color {
    Color::parse_hex(hex)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bits(value: f32) -> u32 {
        value.to_bits()
    }

    #[test]
    fn scene_intervals_distinguish_offsets_from_elapsed_time() {
        let delta = crate::runtime::DELTA;
        assert!(!scene_interval(0.0, delta, 0.05));
        assert!(scene_interval_from(0.25, delta, 0.05, 0.25));
        assert!(!scene_interval_from(3.75, delta, 0.05, 0.25));
        assert!(scene_interval_from(3.75 + delta, delta, 0.05, 0.25));
        assert!(!scene_interval(3.5, delta, 0.05));
        assert!(scene_interval(3.5 + delta, delta, 0.05));
    }

    #[test]
    fn calc_preserves_expression_and_call_rounding_boundaries() {
        // These cases distinguish expression f64 from rounding every IL operation.
        assert_eq!(
            bits(map(f32::from_bits(0xf149_f2ca), 328.0, -266.743_16, -233.125, 164.151_25)),
            0x7106_e5bb
        );
        assert_eq!(
            bits(clamped_map(
                1.0,
                f32::from_bits(0x421a_df12),
                -151.25,
                35.875,
                -234.5,
            )),
            0xc18e_75e7
        );
        assert_eq!(
            bits(lerp_clamp(
                f32::from_bits(0xc3c4_7eee),
                223.0,
                f32::from_bits(0x3f79_b8a3),
            )),
            0x434f_e456
        );
        assert_eq!(bits(snap(16_777_216.0, 11.0)), 0x4b7f_fffb);
        assert_eq!(bits(snap(-1.0, 16.0)), 0x8000_0000);
        assert_eq!(
            bits(angle_diff(
                f32::from_bits(0xc102_cf36),
                f32::from_bits(0xbfb5_9649),
            )),
            0x3ef2_8ff0
        );
        assert_eq!(
            bits(angle_lerp(
                f32::from_bits(0xc0b5_109c),
                f32::from_bits(0x4133_55d0),
                f32::from_bits(0x3ec1_f98c),
            )),
            0xc0cd_1a83
        );
    }

    #[test]
    fn calc_preserves_nan_zero_clamp_and_conversion_contracts() {
        assert!(percent(f32::NAN, 0.0, 1.0).is_nan());
        assert_eq!(bits(clamp(-0.0, 0.0, 1.0)), 0x0000_0000);
        assert_eq!(bits(clamp(0.0, -0.0, 1.0)), 0x8000_0000);
        assert_eq!(conv_i32(f64::NAN), i32::MIN);
        assert_eq!(conv_i32(f64::INFINITY), i32::MIN);
        assert_eq!(conv_i32(2_147_483_648.0), i32::MIN);
        assert_eq!(bits(floor_vector(vec2(f32::INFINITY, f32::NAN)).x), 0xcf00_0000);
        assert_eq!(bits(round_vector(vec2(0.0, -0.5)).y), 0x8000_0000);
        assert_eq!(bits(round_vector(vec2(1.5, 2.5)).x), bits(2.0));
        assert_eq!(bits(round_vector(vec2(1.5, 2.5)).y), bits(2.0));
        assert_eq!(sign(f32::NAN), Err(ArithmeticError));
        assert_eq!(wrap_angle(f32::NAN), Err(ArithmeticError));
        assert_eq!(bits(atan2(-0.0, 0.5)), 0x0000_0000);
        assert!(atan2(f32::INFINITY, f32::INFINITY).is_nan());
    }

    #[test]
    fn calc_vector_helpers_match_fna_call_boundaries() {
        let unit = safe_normalize(vec2(3.0, 4.0));
        assert_eq!(unit, vec2(0.6, 0.8));
        assert_eq!(safe_normalize_len(Vec2::ZERO, 7.0), Vec2::ZERO);
        assert_eq!(approach_vector(Vec2::ZERO, vec2(3.0, 4.0), 0.0), Vec2::ZERO);
        assert_eq!(approach_vector(Vec2::ZERO, vec2(3.0, 4.0), 10.0), vec2(3.0, 4.0));
        assert_eq!(approach_vector(Vec2::ZERO, vec2(3.0, 4.0), 1.0), vec2(0.6, 0.8));

        let diagonal = eight_way_normal(vec2(f32::from_bits(0xc2e1_565f), 201.0));
        assert_eq!(bits(diagonal.x), 0xbf35_04f3);
        assert_eq!(bits(diagonal.y), 0x3f35_04f3);
        let snapped = snapped_normal(
            vec2(f32::from_bits(0xc2a4_4431), f32::from_bits(0xc2f2_5c6b)),
            32.0,
        );
        assert_eq!(bits(snapped.x), 0xbf0e_39dc);
        assert_eq!(bits(snapped.y), 0xbf54_db30);

        let closest = closest_point_on_line(
            vec2(f32::from_bits(0xc37a_be8d), -98.0),
            vec2(-40.0, f32::from_bits(0xc38d_7f11)),
            vec2(f32::from_bits(0x4218_7150), f32::from_bits(0x42b5_adcc)),
        );
        assert_eq!(bits(closest.x), 0xc335_3918);
        assert_eq!(bits(closest.y), 0xc31f_06b8);
    }

    #[test]
    fn calc_colors_keep_packed_channel_order_and_alpha() {
        let color = hsv_to_color(
            f32::from_bits(0x3f40_9f4c),
            f32::from_bits(0x3ed6_846e),
            f32::from_bits(0x3ec3_fff8),
        );
        assert_eq!((color.r, color.g, color.b), (0x4d, 0x38, 0x61));
        let hex = hex_to_color("4DcFfC");
        assert_eq!((hex.r, hex.g, hex.b), (0x4d, 0xcf, 0xfc));
        assert_eq!(hex_to_color("255"), Color::rgb(0, 0, 255));
        assert_eq!(hex_to_color("not-a-color"), Color::rgb(255, 255, 255));
        assert_eq!(hex_to_color("red"), Color::rgb(255, 255, 255));
    }
}
