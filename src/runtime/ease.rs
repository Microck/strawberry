//! The original `Monocle.Ease` delegates and their `Invert`/`Follow` wrappers.
//!
//! Every delegate call returns `float32`. Expressions remain `f64` until the IL
//! stores a local/parameter, passes a call argument, casts, or returns.

fn wide(value: f32) -> f64 {
    f64::from(value)
}

/// `Ease.Invert`: the argument and outer expression round at their IL boundaries.
pub fn invert(easer: fn(f32) -> f32, t: f32) -> f32 {
    (1.0 - wide(easer((1.0 - wide(t)) as f32))) as f32
}

/// `Ease.Follow`: each half rounds its delegate argument and final expression.
pub fn follow(first: fn(f32) -> f32, second: fn(f32) -> f32, t: f32) -> f32 {
    if t <= 0.5 {
        (wide(first((wide(t) * 2.0) as f32)) / 2.0) as f32
    } else {
        (wide(second((wide(t) * 2.0 - 1.0) as f32)) / 2.0 + 0.5) as f32
    }
}

pub fn linear(t: f32) -> f32 {
    t
}

pub fn sine_in(t: f32) -> f32 {
    let cosine = (wide(std::f32::consts::FRAC_PI_2) * wide(t)).cos() as f32;
    (1.0 - wide(cosine)) as f32
}

pub fn sine_out(t: f32) -> f32 {
    (wide(std::f32::consts::FRAC_PI_2) * wide(t)).sin() as f32
}

pub fn sine_in_out(t: f32) -> f32 {
    let cosine = (wide(std::f32::consts::PI) * wide(t)).cos() as f32;
    (-wide(cosine) / 2.0 + 0.5) as f32
}

pub fn quad_in(t: f32) -> f32 {
    (wide(t) * wide(t)) as f32
}

pub fn quad_out(t: f32) -> f32 {
    invert(quad_in as fn(f32) -> f32, t)
}

pub fn quad_in_out(t: f32) -> f32 {
    follow(quad_in as fn(f32) -> f32, quad_out as fn(f32) -> f32, t)
}

pub fn cube_in(t: f32) -> f32 {
    (wide(t) * wide(t) * wide(t)) as f32
}

pub fn cube_out(t: f32) -> f32 {
    invert(cube_in as fn(f32) -> f32, t)
}

pub fn cube_in_out(t: f32) -> f32 {
    follow(cube_in as fn(f32) -> f32, cube_out as fn(f32) -> f32, t)
}

pub fn quint_in(t: f32) -> f32 {
    (wide(t) * wide(t) * wide(t) * wide(t) * wide(t)) as f32
}

pub fn quint_out(t: f32) -> f32 {
    invert(quint_in as fn(f32) -> f32, t)
}

pub fn quint_in_out(t: f32) -> f32 {
    follow(quint_in as fn(f32) -> f32, quint_out as fn(f32) -> f32, t)
}

pub fn expo_in(t: f32) -> f32 {
    // The subtraction and multiplication stay in f64 until `Math.Pow`.
    2.0_f64.powf(10.0 * (wide(t) - 1.0)) as f32
}

pub fn expo_out(t: f32) -> f32 {
    invert(expo_in as fn(f32) -> f32, t)
}

pub fn expo_in_out(t: f32) -> f32 {
    follow(expo_in as fn(f32) -> f32, expo_out as fn(f32) -> f32, t)
}

pub fn back_in(t: f32) -> f32 {
    (wide(t) * wide(t) * (wide(2.70158_f32) * wide(t) - wide(1.70158_f32))) as f32
}

pub fn back_out(t: f32) -> f32 {
    invert(back_in as fn(f32) -> f32, t)
}

pub fn back_in_out(t: f32) -> f32 {
    follow(back_in as fn(f32) -> f32, back_out as fn(f32) -> f32, t)
}

pub fn big_back_in(t: f32) -> f32 {
    (wide(t) * wide(t) * (4.0 * wide(t) - 3.0)) as f32
}

pub fn big_back_out(t: f32) -> f32 {
    invert(big_back_in as fn(f32) -> f32, t)
}

pub fn big_back_in_out(t: f32) -> f32 {
    follow(big_back_in as fn(f32) -> f32, big_back_out as fn(f32) -> f32, t)
}

pub fn elastic_in(t: f32) -> f32 {
    // These are real float32 locals in the IL, not decompiler-invented dup names.
    let square = (wide(t) * wide(t)) as f32;
    let cube = (wide(square) * wide(t)) as f32;
    (33.0 * wide(cube) * wide(square) - 59.0 * wide(square) * wide(square)
        + 32.0 * wide(cube)
        - 5.0 * wide(square)) as f32
}

pub fn elastic_out(t: f32) -> f32 {
    let square = (wide(t) * wide(t)) as f32;
    let cube = (wide(square) * wide(t)) as f32;
    (33.0 * wide(cube) * wide(square) - 106.0 * wide(square) * wide(square)
        + 126.0 * wide(cube)
        - 67.0 * wide(square)
        + 15.0 * wide(t)) as f32
}

pub fn elastic_in_out(t: f32) -> f32 {
    follow(elastic_in as fn(f32) -> f32, elastic_out as fn(f32) -> f32, t)
}

const B1: f32 = 0.363_636_37;
const B2: f32 = 0.727_272_75;
const B3: f32 = 0.545_454_56;
const B4: f32 = 0.909_090_94;
const B5: f32 = 0.818_181_8;
const B6: f32 = 0.954_545_44;

/// `Ease.BounceOut`, with each branch evaluated directly as in the IL.
pub fn bounce_out(t: f32) -> f32 {
    if t < B1 {
        (7.5625 * wide(t) * wide(t)) as f32
    } else if t < B2 {
        let shifted = wide(t) - wide(B3);
        (7.5625 * shifted * shifted + 0.75) as f32
    } else if t < B4 {
        let shifted = wide(t) - wide(B5);
        (7.5625 * shifted * shifted + 0.9375) as f32
    } else {
        let shifted = wide(t) - wide(B6);
        (7.5625 * shifted * shifted + 0.984375) as f32
    }
}

/// `Ease.BounceIn` has its own body; it does not call `BounceOut`.
pub fn bounce_in(t: f32) -> f32 {
    // `starg.s t` rounds this parameter assignment to float32.
    let t = (1.0 - wide(t)) as f32;
    if t < B1 {
        (1.0 - 7.5625 * wide(t) * wide(t)) as f32
    } else if t < B2 {
        let shifted = wide(t) - wide(B3);
        (1.0 - (7.5625 * shifted * shifted + 0.75)) as f32
    } else if t < B4 {
        let shifted = wide(t) - wide(B5);
        (1.0 - (7.5625 * shifted * shifted + 0.9375)) as f32
    } else {
        let shifted = wide(t) - wide(B6);
        (1.0 - (7.5625 * shifted * shifted + 0.984375)) as f32
    }
}

/// `Ease.BounceInOut` also has independent branches and parameter stores.
pub fn bounce_in_out(t: f32) -> f32 {
    if t < 0.5 {
        let t = (1.0 - wide(t) * 2.0) as f32;
        if t < B1 {
            ((1.0 - 7.5625 * wide(t) * wide(t)) / 2.0) as f32
        } else if t < B2 {
            let shifted = wide(t) - wide(B3);
            ((1.0 - (7.5625 * shifted * shifted + 0.75)) / 2.0) as f32
        } else if t < B4 {
            let shifted = wide(t) - wide(B5);
            ((1.0 - (7.5625 * shifted * shifted + 0.9375)) / 2.0) as f32
        } else {
            let shifted = wide(t) - wide(B6);
            ((1.0 - (7.5625 * shifted * shifted + 0.984375)) / 2.0) as f32
        }
    } else {
        let t = (wide(t) * 2.0 - 1.0) as f32;
        if t < B1 {
            (7.5625 * wide(t) * wide(t) / 2.0 + 0.5) as f32
        } else if t < B2 {
            let shifted = wide(t) - wide(B3);
            ((7.5625 * shifted * shifted + 0.75) / 2.0 + 0.5) as f32
        } else if t < B4 {
            let shifted = wide(t) - wide(B5);
            ((7.5625 * shifted * shifted + 0.9375) / 2.0 + 0.5) as f32
        } else {
            let shifted = wide(t) - wide(B6);
            ((7.5625 * shifted * shifted + 0.984375) / 2.0 + 0.5) as f32
        }
    }
}

/// Looks up a public easer by its original field name for the protocol driver.
pub fn by_name(name: &str) -> Option<fn(f32) -> f32> {
    Some(match name {
        "Linear" => linear,
        "SineIn" => sine_in,
        "SineOut" => sine_out,
        "SineInOut" => sine_in_out,
        "QuadIn" => quad_in,
        "QuadOut" => quad_out,
        "QuadInOut" => quad_in_out,
        "CubeIn" => cube_in,
        "CubeOut" => cube_out,
        "CubeInOut" => cube_in_out,
        "QuintIn" => quint_in,
        "QuintOut" => quint_out,
        "QuintInOut" => quint_in_out,
        "ExpoIn" => expo_in,
        "ExpoOut" => expo_out,
        "ExpoInOut" => expo_in_out,
        "BackIn" => back_in,
        "BackOut" => back_out,
        "BackInOut" => back_in_out,
        "BigBackIn" => big_back_in,
        "BigBackOut" => big_back_out,
        "BigBackInOut" => big_back_in_out,
        "ElasticIn" => elastic_in,
        "ElasticOut" => elastic_out,
        "ElasticInOut" => elastic_in_out,
        "BounceIn" => bounce_in,
        "BounceOut" => bounce_out,
        "BounceInOut" => bounce_in_out,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bits(value: f32) -> u32 {
        value.to_bits()
    }

    #[test]
    fn ease_wrappers_keep_delegate_call_boundaries() {
        assert_eq!(bits(cube_in(f32::from_bits(0x3e3b_bbbc))), 0x3bc9_eaeb);
        assert_eq!(bits(quint_in(f32::from_bits(0x3c88_8889))), 0x30b0_bf67);
        assert_eq!(bits(expo_in(f32::from_bits(0x3c88_8889))), 0x3a8f_acd6);
        assert_eq!(bits(back_in(f32::from_bits(0x3d4c_cccd))), 0xbb80_53e9);
        assert_eq!(bits(cube_out(0.25)), bits(invert(cube_in, 0.25)));
        assert_eq!(bits(cube_in_out(0.75)), bits(follow(cube_in, cube_out, 0.75)));
        assert_eq!(by_name("Linear").unwrap()(0.25), 0.25);
        assert!(by_name("NotAnEaser").is_none());
    }

    #[test]
    fn ease_elastic_locals_and_bounce_branches_match_il() {
        for (name, input, expected) in [
            ("ElasticIn", 0x3e3b_bbbc, 0xbcfb_661f),
            ("ElasticOut", 0x3e3b_bbbc, 0x3f94_adef),
            ("BounceIn", 0x0000_0000, 0xb240_0002),
            ("BounceOut", 0x3f80_0000, 0x3f80_0000),
            ("BounceInOut", 0x0000_0000, 0xb1c0_0002),
        ] {
            let actual = by_name(name).unwrap()(f32::from_bits(input));
            assert_eq!(bits(actual), expected, "{name}");
        }
    }
}
