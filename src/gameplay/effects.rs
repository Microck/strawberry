//! Purely visual gameplay effects that the original keeps in the level scene:
//! speed rings, bursts that warp the screen, slashes, particles, trails of
//! afterimages, death bursts and the Summit's open-from-white wipes.
//!
//! AscendManager constructs chapter wipes on the level stream, even without
//! rendering. Drawing and the other visual effects use no level randomness.

use std::f32::consts::{FRAC_PI_2, FRAC_PI_3, FRAC_PI_4, FRAC_PI_6, PI, TAU};

use std::ops::RangeBounds;

use crate::motion::Tour;
use crate::atlas::{Atlas, Image, Sprite};
use crate::player::{Player, State, Vec2, vec2};
use crate::player_render::{PlayerArt, PlayerRenderer};
use crate::runtime::calc::{
    angle as vector_angle, angle_to_vector, approach, length_squared, on_interval,
};
use crate::runtime::ease::{cube_out, quad_out};
use crate::runtime::{DELTA, Frame, HEIGHT, Random, WIDTH, blend};
use crate::solids::Rect;
use crate::summit::Opening;

const WHITE: [u8; 4] = [255, 255, 255, 255];
pub const NORMAL_HAIR: [u8; 4] = [0xac, 0x32, 0x32, 255];
const USED_HAIR: [u8; 4] = [0x44, 0xb7, 0xff, 255];
pub const TWO_DASHES_HAIR: [u8; 4] = [0xff, 0x6d, 0xef, 255];
pub const BADELINE_HAIR: [u8; 4] = [0x9b, 0x3f, 0xb5, 255];
const SLASH_TIME: f32 = 0.4;
/// How long the coroutine of a dash waits before its last afterimage.
const DASH_TIME: f32 = 0.15;
const SUPER_DASH_TIME: f32 = 0.3;
const DEATH_TIME: f32 = 0.834;
const MAX_TRAILS: usize = 64;

/// The colour of the player's hair, as the sprite renderer keeps it.
pub fn hair_color(dashes: i32, inventory_dashes: i32, badeline: bool) -> [u8; 4] {
    if badeline {
        if dashes == 2 {
            TWO_DASHES_HAIR
        } else {
            BADELINE_HAIR
        }
    } else if dashes == 0 && dashes < inventory_dashes {
        USED_HAIR
    } else if dashes == 2 {
        TWO_DASHES_HAIR
    } else {
        NORMAL_HAIR
    }
}

const fn rgb(hex: u32) -> [u8; 4] {
    [
        ((hex >> 16) & 0xff) as u8,
        ((hex >> 8) & 0xff) as u8,
        (hex & 0xff) as u8,
        255,
    ]
}

fn premul(color: [u8; 4], alpha: f32) -> [u8; 4] {
    let alpha = alpha.clamp(0.0, 1.0);
    if alpha <= 0.0 {
        return [0; 4];
    }
    [
        (f32::from(color[0]) * alpha) as u8,
        (f32::from(color[1]) * alpha) as u8,
        (f32::from(color[2]) * alpha) as u8,
        (f32::from(color[3]) * alpha) as u8,
    ]
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Layer {
    Back,
    Mid,
    Front,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ColorMode {
    Static,
    Choose,
    Blink,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FadeMode {
    None,
    Linear,
    Late,
    InAndOut,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Shape {
    Dot,
    Blob,
    Rect,
    Shard,
    Feather,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Dust,
    DustInFront,
    Vanish,
    Split,
    BoostGlow,
    BoostMove,
    BoosterBurst,
    RedBooster,
    DashA,
    DashB,
    DashBadB,
    SummitLandA,
    SummitLandB,
    RefillShatter,
    RefillShatterTwo,
    StrawberryGlow,
    StrawberryGoldGlow,
    StrawberryGhostGlow,
    StrawberryMoonGlow,
    WingsBurst,
    Feather,
    FlingFeather,
    KeyShimmer,
    KeyInsert,
    KeyCollect,
    LockAppear,
    MirrorShatter,
    OshiroSpark,
    DustMove,
    StarTrail,
    BladeTrail,
    VentDust,
    SwitchPressed,
    ClutterFly,
    CurtainDrop,
    SeekerBreakOut,
    SeekerAttack,
    SeekerHitWall,
    SeekerStomp,
    SeekerRegen,
    Snow,
    SnowB,
    BossBurst,
    BossMoves,
    ShotTrail,
    BeamDissipates,
    BlockStops,
    BlockBreaks,
    TheoWakes,
    FireTrail,
    IceTrail,
    IceBreak,
    Shimmer,
    GliderGlow,
    GliderExpand,
    GliderGlide,
    GliderGlideUp,
    GliderPlatform,
    TheoImpact,
    LightningShatter,
    LightningSmash,
    LightningSparks,
    BumperAmbience,
    BumperFireAmbience,
    BumperLaunch,
    BumperFireHit,
    CrushActivate,
    CrushImpact,
    CrushCrushing,
    LavaDeactivate,
    SummitGemShatter,
}

#[derive(Clone, Copy, Debug)]
struct Spec {
    layer: Layer,
    color: [u8; 4],
    color2: [u8; 4],
    color_mode: ColorMode,
    fade: FadeMode,
    life: (f32, f32),
    size: f32,
    size_range: f32,
    speed: (f32, f32),
    speed_mul: f32,
    accel: Vec2,
    direction: f32,
    direction_range: f32,
    shape: Shape,
    scale_out: bool,
    spin: (f32, f32),
    spin_flip: bool,
}

impl Default for Spec {
    fn default() -> Self {
        Spec {
            layer: Layer::Mid,
            color: WHITE,
            color2: WHITE,
            color_mode: ColorMode::Static,
            fade: FadeMode::None,
            life: (0.0, 0.0),
            size: 2.0,
            size_range: 0.0,
            speed: (0.0, 0.0),
            speed_mul: 1.0,
            accel: Vec2::ZERO,
            direction: 0.0,
            direction_range: 0.0,
            shape: Shape::Dot,
            scale_out: false,
            spin: (0.0, 0.0),
            spin_flip: false,
        }
    }
}

fn spec(kind: Kind) -> Spec {
    let dust = Spec {
        layer: Layer::Mid,
        color: WHITE,
        life: (0.3, 0.5),
        size: 0.7,
        size_range: 0.2,
        speed: (5.0, 15.0),
        direction: FRAC_PI_2,
        direction_range: 0.5,
        accel: vec2(0.0, 4.0),
        scale_out: true,
        ..Spec::default()
    };
    match kind {
        Kind::Dust => dust,
        Kind::DustInFront => Spec {
            layer: Layer::Front,
            ..dust
        },
        Kind::Vanish => Spec {
            color: rgb(0x6f2399),
            color2: rgb(0xec76f7),
            color_mode: ColorMode::Blink,
            fade: FadeMode::Late,
            life: (0.6, 1.2),
            size: 1.0,
            speed: (5.0, 10.0),
            speed_mul: 0.3,
            direction_range: TAU,
            ..Spec::default()
        },
        Kind::Split => Spec {
            color: TWO_DASHES_HAIR,
            color2: rgb(0xe256d3),
            color_mode: ColorMode::Choose,
            fade: FadeMode::Late,
            life: (0.6, 0.9),
            size: 1.0,
            speed: (60.0, 80.0),
            speed_mul: 0.1,
            direction_range: TAU,
            ..Spec::default()
        },
        Kind::BoostGlow => Spec {
            layer: Layer::Back,
            color: rgb(0xf78ae7),
            color2: rgb(0xffccf7),
            color_mode: ColorMode::Blink,
            fade: FadeMode::Late,
            life: (0.6, 1.0),
            size: 1.0,
            speed: (20.0, 40.0),
            speed_mul: 0.2,
            direction_range: TAU,
            ..Spec::default()
        },
        Kind::BoostMove => Spec {
            layer: Layer::Front,
            color: WHITE,
            color2: rgb(0xe0a8d8),
            color_mode: ColorMode::Blink,
            fade: FadeMode::Late,
            life: (0.4, 0.6),
            size: 0.8,
            size_range: 0.4,
            speed: (20.0, 40.0),
            speed_mul: 0.2,
            direction_range: TAU,
            shape: Shape::Shard,
            spin: (1.5, 4.7),
            spin_flip: true,
            ..Spec::default()
        },
        Kind::BoosterBurst => Spec {
            color: rgb(0x2c956e),
            life: (0.5, 0.8),
            size: 0.7,
            size_range: 0.25,
            speed: (10.0, 20.0),
            speed_mul: 0.01,
            direction: 4.712_389,
            direction_range: 0.174_533,
            accel: vec2(0.0, 90.0),
            scale_out: true,
            ..Spec::default()
        },
        Kind::RedBooster => Spec {
            layer: Layer::Back,
            color: rgb(0x942c3e),
            shape: Shape::Blob,
            ..spec(Kind::BoosterBurst)
        },
        Kind::DashA => Spec {
            layer: Layer::Front,
            color: rgb(0x44b7ff),
            color2: rgb(0x75c9ff),
            color_mode: ColorMode::Blink,
            fade: FadeMode::Late,
            life: (1.0, 1.8),
            size: 1.0,
            speed: (10.0, 20.0),
            direction_range: FRAC_PI_3,
            accel: vec2(0.0, 8.0),
            ..Spec::default()
        },
        Kind::DashB => Spec {
            color: rgb(0xac3232),
            color2: rgb(0xe05959),
            ..spec(Kind::DashA)
        },
        Kind::DashBadB => Spec {
            color: rgb(0x9b3fb5),
            color2: rgb(0xcc8ee2),
            ..spec(Kind::DashA)
        },
        Kind::SummitLandA => Spec {
            direction_range: 1.396_263_4,
            speed: (5.0, 10.0),
            life: (0.4, 0.8),
            ..dust
        },
        Kind::SummitLandB => Spec {
            color: WHITE,
            fade: FadeMode::Late,
            life: (0.8, 1.2),
            size: 0.8,
            size_range: 0.4,
            speed: (20.0, 60.0),
            speed_mul: 0.1,
            direction_range: FRAC_PI_6,
            accel: vec2(0.0, -60.0),
            ..Spec::default()
        },
        Kind::RefillShatter => Spec {
            layer: Layer::Front,
            color: rgb(0xd3ffd4),
            color2: rgb(0x85fc87),
            fade: FadeMode::Late,
            life: (0.25, 0.4),
            size: 1.0,
            speed: (140.0, 210.0),
            speed_mul: 0.005,
            direction: 4.712_389,
            direction_range: 0.872_664_63,
            shape: Shape::Shard,
            spin: (FRAC_PI_2, 4.712_389),
            spin_flip: true,
            ..Spec::default()
        },
        Kind::RefillShatterTwo => Spec {
            color: rgb(0xffd3f9),
            color2: rgb(0xef94e3),
            ..spec(Kind::RefillShatter)
        },
        Kind::StrawberryGlow => Spec {
            layer: Layer::Front,
            color: rgb(0xff8563),
            color2: rgb(0xfff4a8),
            color_mode: ColorMode::Blink,
            fade: FadeMode::Late,
            life: (1.0, 1.5),
            size: 1.0,
            speed: (2.0, 8.0),
            direction_range: TAU,
            ..Spec::default()
        },
        Kind::StrawberryGoldGlow => Spec {
            color: rgb(0xffdd62),
            color2: rgb(0xfff7c4),
            ..spec(Kind::StrawberryGlow)
        },
        Kind::StrawberryGhostGlow => Spec {
            color: rgb(0x6385ff),
            color2: rgb(0x72f0ff),
            ..spec(Kind::StrawberryGlow)
        },
        Kind::StrawberryMoonGlow => Spec {
            color: rgb(0x5cff6f),
            color2: rgb(0xe1ff6b),
            ..spec(Kind::StrawberryGlow)
        },
        Kind::WingsBurst => Spec {
            color: WHITE,
            fade: FadeMode::Late,
            accel: vec2(0.0, 1.2),
            size: 0.5,
            size_range: 1.0 / 3.0,
            speed: (12.0, 36.0),
            speed_mul: 0.98,
            direction: -FRAC_PI_2,
            direction_range: 2.792_526_7,
            shape: Shape::Feather,
            spin: (0.5, 2.0),
            ..Spec::default()
        },
        Kind::Feather => Spec {
            color: rgb(0x639bff),
            life: (1.0, 2.0),
            ..spec(Kind::WingsBurst)
        },
        Kind::FlingFeather => Spec {
            layer: Layer::Back,
            ..spec(Kind::Feather)
        },
        Kind::KeyShimmer => Spec {
            color: rgb(0xe2d926),
            color2: rgb(0xfffeef),
            color_mode: ColorMode::Blink,
            fade: FadeMode::Late,
            life: (0.5, 0.8),
            size: 1.0,
            speed: (1.0, 2.0),
            direction_range: TAU,
            ..Spec::default()
        },
        Kind::KeyInsert | Kind::KeyCollect => Spec {
            speed: (40.0, 60.0),
            speed_mul: 0.05,
            ..spec(Kind::KeyShimmer)
        },
        Kind::LockAppear => Spec {
            color: rgb(0xff3d63),
            color2: rgb(0xff75de),
            color_mode: ColorMode::Blink,
            life: (0.4, 1.2),
            size: 1.0,
            speed: (30.0, 70.0),
            speed_mul: 0.6,
            direction_range: 0.436_332_32,
            ..Spec::default()
        },
        Kind::MirrorShatter => Spec {
            color: rgb(0xbdeff9),
            fade: FadeMode::Late,
            life: (0.4, 0.8),
            size: 1.0,
            speed: (110.0, 130.0),
            speed_mul: 0.05,
            direction: 4.712_389,
            direction_range: 0.872_664_63,
            accel: vec2(0.0, 40.0),
            shape: Shape::Shard,
            spin: (FRAC_PI_2, 4.712_389),
            spin_flip: true,
            ..Spec::default()
        },
        Kind::OshiroSpark => Spec {
            color: rgb(0x5fcde4),
            color2: WHITE,
            color_mode: ColorMode::Blink,
            fade: FadeMode::Late,
            life: (0.4, 0.8),
            size: 1.0,
            speed: (40.0, 60.0),
            speed_mul: 0.1,
            accel: vec2(0.0, 10.0),
            ..Spec::default()
        },
        Kind::DustMove => Spec {
            layer: Layer::Back,
            color: [0, 0, 0, 255],
            fade: FadeMode::Late,
            life: (0.4, 0.8),
            size: 0.5,
            size_range: 0.2,
            speed: (5.0, 10.0),
            direction_range: TAU,
            ..Spec::default()
        },
        Kind::StarTrail => Spec {
            color: rgb(0xea64b7),
            color2: rgb(0x3ee852),
            color_mode: ColorMode::Blink,
            fade: FadeMode::Late,
            life: (0.4, 0.8),
            size: 0.5,
            size_range: 0.2,
            speed: (10.0, 20.0),
            speed_mul: 0.8,
            direction_range: TAU,
            shape: Shape::Rect,
            spin: (FRAC_PI_2, 4.712_389),
            spin_flip: true,
            ..Spec::default()
        },
        Kind::BladeTrail => Spec {
            color: rgb(0x696a6a),
            color2: rgb(0x700808),
            color_mode: ColorMode::Choose,
            fade: FadeMode::Late,
            life: (0.3, 0.6),
            size: 1.0,
            speed: (4.0, 8.0),
            speed_mul: 0.8,
            direction_range: TAU,
            ..Spec::default()
        },
        Kind::VentDust => Spec {
            layer: Layer::Front,
            color: [211, 211, 211, 255],
            fade: FadeMode::Linear,
            life: (0.4, 0.8),
            size: 1.0,
            speed: (20.0, 40.0),
            direction: FRAC_PI_2,
            direction_range: 0.05,
            accel: vec2(0.0, 20.0),
            ..Spec::default()
        },
        Kind::SwitchPressed => Spec {
            color: WHITE,
            color2: [0, 255, 255, 255],
            color_mode: ColorMode::Blink,
            fade: FadeMode::Late,
            life: (0.8, 1.2),
            size: 1.0,
            speed: (30.0, 60.0),
            speed_mul: 0.2,
            direction: -FRAC_PI_2,
            direction_range: FRAC_PI_4,
            ..Spec::default()
        },
        Kind::ClutterFly => Spec {
            layer: Layer::Front,
            color: WHITE,
            color2: [0, 255, 255, 255],
            color_mode: ColorMode::Blink,
            fade: FadeMode::Late,
            life: (0.8, 1.2),
            size: 1.0,
            speed: (10.0, 20.0),
            speed_mul: 0.1,
            direction: -FRAC_PI_2,
            direction_range: FRAC_PI_4,
            ..Spec::default()
        },
        Kind::CurtainDrop => Spec {
            color: [255, 0, 0, 255],
            fade: FadeMode::Late,
            life: (0.6, 2.0),
            size: 1.0,
            speed: (5.0, 10.0),
            direction: -FRAC_PI_2,
            direction_range: FRAC_PI_4,
            ..Spec::default()
        },
        Kind::SeekerBreakOut => Spec {
            color: rgb(0x643e73),
            color2: rgb(0x3e2854),
            color_mode: ColorMode::Choose,
            fade: FadeMode::Late,
            life: (0.3, 0.6),
            size: 1.0,
            speed: (10.0, 30.0),
            direction_range: 1.396_263_4,
            ..Spec::default()
        },
        Kind::SeekerAttack => Spec {
            color: rgb(0x99e550),
            color2: rgb(0xddffbc),
            color_mode: ColorMode::Blink,
            fade: FadeMode::Late,
            life: (0.6, 1.2),
            size: 1.0,
            speed: (20.0, 40.0),
            speed_mul: 0.4,
            direction_range: 1.745_329_3,
            ..Spec::default()
        },
        Kind::SeekerHitWall => Spec {
            color: rgb(0x99e550),
            color2: rgb(0xddffbc),
            color_mode: ColorMode::Blink,
            fade: FadeMode::Late,
            life: (0.6, 1.2),
            size: 1.0,
            speed: (30.0, 60.0),
            speed_mul: 0.4,
            direction_range: 1.745_329_3,
            ..Spec::default()
        },
        Kind::SeekerStomp => Spec {
            direction: -FRAC_PI_2,
            ..spec(Kind::SeekerAttack)
        },
        Kind::SeekerRegen => Spec {
            color: rgb(0xcbdbfc),
            color2: rgb(0x575fd9),
            color_mode: ColorMode::Blink,
            fade: FadeMode::Late,
            life: (0.4, 1.2),
            size: 1.0,
            speed: (20.0, 100.0),
            speed_mul: 0.4,
            direction_range: FRAC_PI_3,
            ..Spec::default()
        },
        Kind::Snow => Spec {
            layer: Layer::Front,
            color: WHITE,
            life: (1.0, 1.6),
            size: 0.7,
            size_range: 0.2,
            speed: (20.0, 36.0),
            direction: -FRAC_PI_2,
            direction_range: 0.5,
            accel: vec2(0.0, 12.0),
            scale_out: true,
            ..Spec::default()
        },
        Kind::SnowB => Spec {
            speed: (8.0, 18.0),
            ..spec(Kind::Snow)
        },
        Kind::BossBurst => Spec {
            color: rgb(0xff00b0),
            color2: rgb(0xff84d9),
            color_mode: ColorMode::Blink,
            fade: FadeMode::Late,
            life: (0.4, 0.8),
            size: 1.0,
            speed: (40.0, 100.0),
            speed_mul: 0.2,
            direction_range: FRAC_PI_3,
            ..Spec::default()
        },
        Kind::BossMoves => Spec {
            color: rgb(0xac3232),
            color2: rgb(0xe05959),
            color_mode: ColorMode::Blink,
            fade: FadeMode::Late,
            life: (1.0, 1.8),
            size: 1.0,
            speed: (10.0, 20.0),
            direction_range: FRAC_PI_3,
            accel: vec2(0.0, 8.0),
            ..Spec::default()
        },
        Kind::ShotTrail => Spec {
            layer: Layer::Front,
            color: rgb(0xffced5),
            color2: rgb(0xff4f7d),
            color_mode: ColorMode::Blink,
            fade: FadeMode::Late,
            life: (0.3, 0.6),
            size: 1.0,
            speed: (10.0, 30.0),
            direction_range: 0.698_131_7,
            ..Spec::default()
        },
        Kind::BeamDissipates => Spec {
            layer: Layer::Front,
            color: rgb(0xe60022),
            fade: FadeMode::Late,
            life: (0.3, 0.6),
            size: 1.0,
            speed: (15.0, 30.0),
            direction_range: FRAC_PI_3,
            ..Spec::default()
        },
        Kind::BlockStops => Spec {
            color: rgb(0xffe0d3),
            fade: FadeMode::Late,
            life: (0.5, 1.2),
            size: 1.0,
            speed: (40.0, 100.0),
            speed_mul: 0.1,
            direction_range: 0.698_131_7,
            ..Spec::default()
        },
        Kind::BlockBreaks => Spec {
            color: rgb(0xffe0d3),
            fade: FadeMode::Late,
            life: (0.4, 0.8),
            size: 1.0,
            speed: (20.0, 40.0),
            speed_mul: 0.1,
            direction_range: 0.698_131_7,
            ..Spec::default()
        },
        Kind::TheoWakes => Spec {
            color: rgb(0x8eed80),
            color2: rgb(0x37946e),
            color_mode: ColorMode::Blink,
            fade: FadeMode::Late,
            life: (0.4, 0.8),
            size: 1.0,
            speed: (10.0, 20.0),
            direction: -FRAC_PI_2,
            direction_range: FRAC_PI_4,
            ..Spec::default()
        },
        Kind::FireTrail => Spec {
            layer: Layer::Back,
            color: rgb(0xff6b2c),
            color2: rgb(0xffd03a),
            color_mode: ColorMode::Blink,
            fade: FadeMode::Late,
            life: (0.6, 1.2),
            size: 1.0,
            speed: (4.0, 8.0),
            direction_range: TAU,
            accel: vec2(0.0, -5.0),
            ..Spec::default()
        },
        Kind::IceTrail => Spec {
            layer: Layer::Back,
            color: rgb(0x6bcbff),
            color2: rgb(0xd6f4ff),
            color_mode: ColorMode::Blink,
            fade: FadeMode::Late,
            life: (0.6, 1.2),
            size: 1.0,
            speed: (4.0, 8.0),
            direction_range: TAU,
            accel: vec2(0.0, 5.0),
            ..Spec::default()
        },
        Kind::IceBreak => Spec {
            color: rgb(0x6bcbff),
            color2: rgb(0xd6f4ff),
            color_mode: ColorMode::Blink,
            fade: FadeMode::Late,
            life: (0.3, 0.8),
            size: 1.0,
            speed: (20.0, 50.0),
            speed_mul: 0.2,
            direction_range: TAU,
            accel: vec2(0.0, 15.0),
            ..Spec::default()
        },
        Kind::Shimmer => Spec {
            layer: Layer::Back,
            color: rgb(0xbaffff),
            color2: rgb(0x5abce2),
            color_mode: ColorMode::Blink,
            fade: FadeMode::Late,
            life: (1.4, 2.0),
            size: 1.0,
            speed: (2.0, 5.0),
            direction_range: FRAC_PI_3,
            ..Spec::default()
        },
        Kind::GliderGlow => Spec {
            layer: Layer::Front,
            color: rgb(0xb7f3ff),
            color2: rgb(0xf4fdff),
            color_mode: ColorMode::Blink,
            fade: FadeMode::Late,
            life: (0.4, 0.8),
            size: 1.0,
            speed: (8.0, 16.0),
            direction_range: TAU,
            ..Spec::default()
        },
        Kind::GliderExpand => Spec {
            life: (0.6, 1.2),
            speed: (40.0, 80.0),
            speed_mul: 0.2,
            direction_range: 3.0 * FRAC_PI_4,
            ..spec(Kind::GliderGlow)
        },
        Kind::GliderGlide => Spec {
            layer: Layer::Back,
            color: rgb(0x4ffff3),
            color2: rgb(0xfff899),
            color_mode: ColorMode::Blink,
            fade: FadeMode::Late,
            life: (0.6, 1.2),
            size: 0.5,
            size_range: 0.2,
            speed: (30.0, 40.0),
            direction: -FRAC_PI_2,
            direction_range: FRAC_PI_2,
            accel: vec2(0.0, 60.0),
            shape: Shape::Rect,
            ..Spec::default()
        },
        Kind::GliderGlideUp => Spec {
            speed: (50.0, 60.0),
            accel: vec2(0.0, -10.0),
            ..spec(Kind::GliderGlide)
        },
        Kind::GliderPlatform => Spec {
            layer: Layer::Front,
            color: WHITE,
            fade: FadeMode::Late,
            life: (0.6, 1.4),
            size: 1.0,
            speed: (5.0, 20.0),
            direction: -FRAC_PI_2,
            accel: vec2(0.0, 60.0),
            ..Spec::default()
        },
        Kind::TheoImpact => Spec {
            color: rgb(0xcbdbfc),
            fade: FadeMode::Late,
            life: (0.3, 0.8),
            size: 1.0,
            speed: (10.0, 20.0),
            speed_mul: 0.1,
            direction_range: 1.745_329_3,
            ..Spec::default()
        },
        Kind::LightningShatter => Spec {
            color: rgb(0xb9fefe),
            color2: rgb(0xfff263),
            color_mode: ColorMode::Blink,
            fade: FadeMode::Late,
            life: (0.8, 2.0),
            size: 1.0,
            speed: (5.0, 30.0),
            direction: -FRAC_PI_2,
            direction_range: FRAC_PI_2,
            accel: vec2(0.0, 20.0),
            ..Spec::default()
        },
        Kind::LightningSmash => Spec {
            layer: Layer::Front,
            color: rgb(0xfffc75),
            color2: rgb(0x6bffff),
            color_mode: ColorMode::Blink,
            fade: FadeMode::Late,
            life: (0.6, 1.2),
            size: 0.5,
            size_range: 0.2,
            speed: (50.0, 150.0),
            speed_mul: 0.2,
            direction_range: 0.698_131_7,
            shape: Shape::Rect,
            ..Spec::default()
        },
        Kind::LightningSparks => Spec {
            layer: Layer::Front,
            color: rgb(0xfffc75),
            color2: rgb(0x6bffff),
            color_mode: ColorMode::Blink,
            fade: FadeMode::Late,
            life: (0.1, 0.2),
            size: 0.4,
            size_range: 0.1,
            speed: (30.0, 40.0),
            speed_mul: 0.8,
            direction_range: TAU,
            shape: Shape::Rect,
            ..Spec::default()
        },
        Kind::BumperAmbience => Spec {
            layer: Layer::Back,
            color: rgb(0x47b5cc),
            color2: rgb(0xc4f4ff),
            color_mode: ColorMode::Blink,
            fade: FadeMode::InAndOut,
            life: (0.2, 0.4),
            size: 0.5,
            size_range: 0.2,
            speed: (10.0, 20.0),
            direction_range: FRAC_PI_6,
            shape: Shape::Rect,
            ..Spec::default()
        },
        Kind::BumperFireAmbience => Spec {
            color: rgb(0xffa808),
            color_mode: ColorMode::Static,
            direction_range: 0.872_664_63,
            life: (0.3, 0.6),
            ..spec(Kind::BumperAmbience)
        },
        Kind::BumperLaunch => Spec {
            layer: Layer::Mid,
            color: rgb(0x47b5cc),
            color2: rgb(0xc4f4ff),
            color_mode: ColorMode::Blink,
            fade: FadeMode::Late,
            life: (0.6, 1.2),
            size: 0.5,
            size_range: 0.2,
            speed: (40.0, 140.0),
            speed_mul: 0.1,
            direction_range: 0.698_131_7,
            accel: vec2(0.0, 10.0),
            shape: Shape::Rect,
            ..Spec::default()
        },
        Kind::BumperFireHit => Spec {
            color: rgb(0xffa808),
            color_mode: ColorMode::Static,
            accel: vec2(0.0, -40.0),
            direction_range: 1.396_263_4,
            speed: (30.0, 100.0),
            life: (0.8, 1.6),
            ..spec(Kind::BumperLaunch)
        },
        Kind::CrushActivate => Spec {
            color: rgb(0x5fcde4),
            color2: WHITE,
            color_mode: ColorMode::Blink,
            fade: FadeMode::Late,
            life: (0.5, 1.1),
            size: 0.5,
            size_range: 0.2,
            speed: (60.0, 100.0),
            speed_mul: 0.2,
            direction_range: FRAC_PI_6,
            shape: Shape::Rect,
            ..Spec::default()
        },
        Kind::CrushImpact => Spec {
            life: (0.8, 1.6),
            speed: (8.0, 12.0),
            size: 1.2,
            size_range: 0.5,
            ..dust
        },
        Kind::CrushCrushing => Spec {
            color: rgb(0xff66e2),
            color2: rgb(0x68fcff),
            color_mode: ColorMode::Blink,
            fade: FadeMode::Late,
            life: (0.5, 1.2),
            size: 0.5,
            size_range: 0.2,
            speed: (30.0, 50.0),
            speed_mul: 0.4,
            direction_range: FRAC_PI_6,
            accel: vec2(0.0, 10.0),
            shape: Shape::Rect,
            ..Spec::default()
        },
        Kind::LavaDeactivate => Spec {
            color: rgb(0xff6b2c),
            color2: rgb(0xffd03a),
            color_mode: ColorMode::Blink,
            fade: FadeMode::Late,
            life: (0.3, 0.8),
            size: 1.0,
            speed: (5.0, 25.0),
            direction_range: FRAC_PI_6,
            accel: vec2(0.0, -20.0),
            ..Spec::default()
        },
        Kind::SummitGemShatter => Spec {
            layer: Layer::Front,
            color: WHITE,
            fade: FadeMode::Late,
            life: (0.25, 0.4),
            size: 1.0,
            speed: (140.0, 210.0),
            speed_mul: 0.005,
            shape: Shape::Shard,
            spin: (FRAC_PI_2, 4.712_389),
            spin_flip: true,
            ..Spec::default()
        },
    }
}

impl From<crate::old_site::Particle> for Kind {
    fn from(value: crate::old_site::Particle) -> Self {
        use crate::old_site::Particle::*;
        match value {
            Vanish => Kind::Vanish,
            Snow => Kind::Snow,
            SnowB => Kind::SnowB,
        }
    }
}

impl From<crate::resort::Particle> for Kind {
    fn from(value: crate::resort::Particle) -> Self {
        use crate::resort::Particle::*;
        match value {
            Spark => Kind::OshiroSpark,
            Vanish => Kind::Vanish,
            Shatter => Kind::MirrorShatter,
            DustMove => Kind::DustMove,
            VentDust => Kind::VentDust,
            SwitchPressed => Kind::SwitchPressed,
            ClutterFly => Kind::ClutterFly,
            Dust => Kind::Dust,
        }
    }
}

impl From<crate::temple::Particle> for Kind {
    fn from(value: crate::temple::Particle) -> Self {
        use crate::temple::Particle::*;
        match value {
            CurtainDrop => Kind::CurtainDrop,
            BreakOut => Kind::SeekerBreakOut,
            Attack => Kind::SeekerAttack,
            HitWall => Kind::SeekerHitWall,
            Vanish => Kind::Vanish,
            LandA => Kind::SummitLandA,
            LandB => Kind::SummitLandB,
        }
    }
}

impl From<crate::reflection::Particle> for Kind {
    fn from(value: crate::reflection::Particle) -> Self {
        use crate::reflection::Particle::*;
        match value {
            BossBurst => Kind::BossBurst,
            BossMoves => Kind::BossMoves,
            ShotTrail => Kind::ShotTrail,
            BeamDissipates => Kind::BeamDissipates,
            BlockStops => Kind::BlockStops,
            BlockBreaks => Kind::BlockBreaks,
            Snow => Kind::Snow,
            SnowB => Kind::SnowB,
            TheoWakes => Kind::TheoWakes,
            Vanish => Kind::Vanish,
            Split => Kind::Split,
        }
    }
}

impl From<crate::ridge::Particle> for Kind {
    fn from(_: crate::ridge::Particle) -> Self {
        Kind::Vanish
    }
}

impl From<crate::core::Particle> for Kind {
    fn from(value: crate::core::Particle) -> Self {
        use crate::core::Particle::*;
        match value {
            FireTrail => Kind::FireTrail,
            IceTrail => Kind::IceTrail,
            IceBreak => Kind::IceBreak,
            Shimmer => Kind::Shimmer,
        }
    }
}

impl From<crate::farewell::Particle> for Kind {
    fn from(value: crate::farewell::Particle) -> Self {
        use crate::farewell::Particle::*;
        match value {
            Vanish => Kind::Vanish,
            Split => Kind::Split,
            Dust => Kind::Dust,
            DustInFront => Kind::DustInFront,
            Feather => Kind::Feather,
            FlingFeather => Kind::FlingFeather,
            BoostGlow => Kind::BoostGlow,
            BoostMove => Kind::BoostMove,
        }
    }
}

impl From<crate::summit::Particle> for Kind {
    fn from(value: crate::summit::Particle) -> Self {
        use crate::summit::Particle::*;
        match value {
            Vanish => Kind::Vanish,
            Split => Kind::Split,
            BoostGlow => Kind::BoostGlow,
            BoostMove => Kind::BoostMove,
        }
    }
}

impl From<crate::locks::Particle> for Kind {
    fn from(value: crate::locks::Particle) -> Self {
        use crate::locks::Particle::*;
        match value {
            Shimmer => Kind::KeyShimmer,
            Collect => Kind::KeyCollect,
            Insert => Kind::KeyInsert,
            Appear => Kind::LockAppear,
        }
    }
}

impl From<crate::lightning::Particle> for Kind {
    fn from(value: crate::lightning::Particle) -> Self {
        use crate::lightning::Particle::*;
        match value {
            Shatter => Kind::LightningShatter,
            Smash => Kind::LightningSmash,
            Sparks => Kind::LightningSparks,
        }
    }
}

impl From<crate::movers::Particle> for Kind {
    fn from(value: crate::movers::Particle) -> Self {
        use crate::movers::Particle::*;
        match value {
            Ambience => Kind::BumperAmbience,
            FireAmbience => Kind::BumperFireAmbience,
            Launch => Kind::BumperLaunch,
            FireHit => Kind::BumperFireHit,
        }
    }
}

impl From<crate::seekers::ParticleKind> for Kind {
    fn from(value: crate::seekers::ParticleKind) -> Self {
        use crate::seekers::ParticleKind::*;
        match value {
            Attack => Kind::SeekerAttack,
            HitWall => Kind::SeekerHitWall,
            Stomp => Kind::SeekerStomp,
            Regenerate => Kind::SeekerRegen,
            BreakOut => Kind::SeekerBreakOut,
        }
    }
}

impl From<crate::hazards::ParticleKind> for Kind {
    fn from(value: crate::hazards::ParticleKind) -> Self {
        use crate::hazards::ParticleKind::*;
        match value {
            DustMove => Kind::DustMove,
            BladeTrail => Kind::BladeTrail,
            StarTrail => Kind::StarTrail,
            CrushActivate => Kind::CrushActivate,
            CrushImpact => Kind::CrushImpact,
            CrushCrushing => Kind::CrushCrushing,
            LavaDeactivate => Kind::LavaDeactivate,
        }
    }
}

impl From<crate::holdables::ParticleKind> for Kind {
    fn from(value: crate::holdables::ParticleKind) -> Self {
        use crate::holdables::ParticleKind::*;
        match value {
            TheoImpact => Kind::TheoImpact,
            GliderGlow => Kind::GliderGlow,
            GliderExpand => Kind::GliderExpand,
            GliderGlide => Kind::GliderGlide,
            GliderGlideUp => Kind::GliderGlideUp,
            GliderPlatform { .. } => Kind::GliderPlatform,
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct SpeedRing {
    position: Vec2,
    normal: Vec2,
    lerp: f32,
    color: [u8; 4],
}

/// A ring that grows and warps what is under it, ever less.
#[derive(Clone, Copy, Debug)]
struct Burst {
    position: Vec2,
    seconds: f32,
    radius: (f32, f32),
    strength: f32,
    /// The player's own weaken fast at first. The others do so evenly.
    eased: bool,
    /// It warps nothing outside of this.
    clip: Option<Rect>,
    age: f32,
}

#[derive(Clone, Copy, Debug)]
struct Slash {
    position: Vec2,
    direction: Vec2,
    angle: f32,
    age: f32,
}

#[derive(Clone, Copy, Debug)]
struct Particle {
    /// Tells it apart from the others: see [`crate::motion`].
    id: u32,
    position: Vec2,
    velocity: Vec2,
    accel: Vec2,
    speed_mul: f32,
    age: f32,
    life: f32,
    size: f32,
    start_size: f32,
    scale_out: bool,
    start_color: [u8; 4],
    color2: [u8; 4],
    color_mode: ColorMode,
    fade: FadeMode,
    layer: Layer,
    shape: Shape,
    rotation: f32,
    spin: f32,
}

/// Whose shape an afterimage keeps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Caster {
    Player,
    /// Badeline, by her number among the level's figures.
    Badeline(usize),
    Oshiro,
    /// Badeline's orb.
    Orb,
    /// By its number.
    Seeker(u32),
    /// The one in the Temple's scenes.
    StagedSeeker,
}

/// The shape of a sprite at one moment, as opacities around its position.
#[derive(Clone, Debug)]
pub(super) struct Snapshot(Vec<(i8, i8, u8)>);

impl Snapshot {
    /// Each fits in a square cell. What sticks out of that is cut off.
    pub(super) const SIZE: usize = 64;
    /// Where in the cell the position is, on both axes.
    pub(super) const MIDDLE: i32 = Self::SIZE as i32 / 2;

    /// `paint` draws on a cell that starts out empty.
    pub(super) fn capture(paint: impl FnOnce(&mut [[u8; 4]])) -> Self {
        let mut cell = vec![[0; 4]; Self::SIZE * Self::SIZE];
        paint(&mut cell);
        let offset = |at: usize| (at as i32 - Self::MIDDLE) as i8;
        let shown = cell.iter().enumerate().filter(|(_, pixel)| pixel[3] > 0);
        let place = |(index, pixel): (usize, &[u8; 4])| {
            let (x, y) = (index % Self::SIZE, index / Self::SIZE);
            (offset(x), offset(y), pixel[3])
        };
        Snapshot(shown.map(place).collect())
    }

    /// A body with its hair, whose feet are at `at`.
    pub(super) fn of_pose(
        body: &PlayerRenderer,
        art: &PlayerArt,
        (atlas, textures): (&Atlas, &[Image]),
        at: Vec2,
    ) -> Result<Self, String> {
        let corner = |at: f32| at.floor() as i32 - Self::MIDDLE;
        let view = (corner(at.x), corner(at.y));
        let mut result = Ok(());
        let shape = Self::capture(|cell| {
            result = body.draw_pose(art, atlas, textures, view, &mut |x, y, color| {
                Self::plot(cell, x, y, color)
            });
        });
        result.map(|()| shape)
    }

    /// For painters that go pixel by pixel.
    fn plot(cell: &mut [[u8; 4]], x: i32, y: i32, color: [u8; 4]) {
        let size = Self::SIZE as i32;
        if (0..size).contains(&x) && (0..size).contains(&y) {
            blend(&mut cell[(y * size + x) as usize], color);
        }
    }

    /// Fills the shape with a premultiplied colour of this opacity.
    pub(super) fn draw(
        &self,
        at: Vec2,
        color: [u8; 4],
        opacity: f32,
        mut paint: impl FnMut(i32, i32, [u8; 4]),
    ) {
        // The pixel whose middle is over the shape's.
        let left = (at.x - 0.5).ceil() as i32;
        let top = (at.y - 0.5).ceil() as i32;
        for &(x, y, alpha) in &self.0 {
            let part = opacity * f32::from(alpha) / 255.0;
            let color = color.map(|channel| (f32::from(channel) * part) as u8);
            paint(left + i32::from(x), top + i32::from(y), color);
        }
    }

    /// The opacity of an afterimage that has gone through this much of its time.
    pub(super) fn opacity(progress: f32) -> f32 {
        0.75 * (1.0 - cube_out(progress.clamp(0.0, 1.0)))
    }
}

#[derive(Clone, Debug)]
struct Trail {
    caster: Caster,
    position: Vec2,
    /// Premultiplied.
    color: [u8; 4],
    /// Right behind that of its caster.
    depth: i32,
    age: f32,
    duration: f32,
    /// Taken at the end of the tick that leaves it, once its caster has moved.
    snapshot: Option<Snapshot>,
}

#[derive(Clone, Copy, Debug)]
struct DeathEffect {
    position: Vec2,
    color: [u8; 4],
    age: f32,
}

#[derive(Clone, Copy, Debug)]
struct DreamCircle {
    position: Vec2,
    delay: f32,
}

#[derive(Clone, Debug)]
struct OpeningWipe {
    kind: Opening,
    circles: Vec<DreamCircle>,
    meetings: [f32; 10],
}

/// The renderer-owned visual state of one level.
#[derive(Clone)]
pub struct Effects {
    random: Random,
    speed_rings: Vec<SpeedRing>,
    bursts: Vec<Burst>,
    slashes: Vec<Slash>,
    particles: Vec<Particle>,
    next_particle: u32,
    trails: Vec<Trail>,
    death: Vec<DeathEffect>,
    opening: Option<OpeningWipe>,
    dash_kind: Kind,
    dash_trail_color: [u8; 4],
    dash_particle_timer: f32,
    dash_trail_timer: f32,
    dash_trail_left: u32,
    /// Seconds until the dash in progress leaves its last afterimage.
    dash_left: f32,
    was_flying: bool,
    /// Opacity of the glow around a player who flies.
    flight_glow: f32,
    previous_state: State,
    summit_particle_timer: f32,
    summit_particle_clock: f32,
    summit_ring_clock: f32,
    launch_time: Option<f32>,
}

impl Default for Effects {
    fn default() -> Self {
        Effects {
            random: Random::new(0x5eed_1a5f),
            speed_rings: Vec::new(),
            bursts: Vec::new(),
            slashes: Vec::new(),
            particles: Vec::new(),
            next_particle: 0,
            trails: Vec::new(),
            death: Vec::new(),
            opening: None,
            dash_kind: Kind::DashA,
            dash_trail_color: USED_HAIR,
            dash_particle_timer: 0.0,
            dash_trail_timer: 0.0,
            dash_trail_left: 0,
            dash_left: 0.0,
            was_flying: false,
            flight_glow: 0.0,
            previous_state: State::Normal,
            summit_particle_timer: 0.0,
            summit_particle_clock: 0.0,
            summit_ring_clock: 0.0,
            launch_time: None,
        }
    }
}

#[cfg(test)]
impl Effects {
    pub(super) fn open_from_white(&mut self, opening: Opening) {
        self.opening = Some(OpeningWipe::new(opening, &mut self.random));
    }

    pub fn speed_ring_count(&self) -> usize {
        self.speed_rings.len()
    }

    pub fn burst_count(&self) -> usize {
        self.bursts.len()
    }

    pub fn slash_count(&self) -> usize {
        self.slashes.len()
    }

    pub fn particle_count(&self) -> usize {
        self.particles.len()
    }

    pub fn trail_count(&self) -> usize {
        self.trails.len()
    }

    pub fn retain_only_speed_rings(&mut self) {
        self.bursts.clear();
        self.slashes.clear();
        self.particles.clear();
        self.trails.clear();
        self.death.clear();
    }

    pub fn retain_only_trails(&mut self) {
        self.speed_rings.clear();
        self.bursts.clear();
        self.slashes.clear();
        self.particles.clear();
        self.death.clear();
    }

    pub fn retain_only_bursts(&mut self) {
        self.speed_rings.clear();
        self.slashes.clear();
        self.particles.clear();
        self.trails.clear();
        self.death.clear();
    }
}

impl OpeningWipe {
    fn new(opening: Opening, random: &mut Random) -> Self {
        let mut circles = Vec::new();
        let mut meetings = [0.5; 10];
        match opening {
            Opening::Chapter(2) => {
                let (columns, rows) = (15, 8);
                let (tile_x, tile_y) = (1920.0 / columns as f32, 1080.0 / rows as f32);
                for x in 0..columns + 2 {
                    for y in 0..rows + 2 {
                        let position = vec2(
                            ((x as f32 - 1.0) + 0.2 + random.next_f32() * 0.6) * tile_x,
                            ((y as f32 - 1.0) + 0.2 + random.next_f32() * 0.6) * tile_y,
                        );
                        let delay = random.next_f32() * 0.05 + (columns as f32 - x as f32) * 0.018;
                        circles.push(DreamCircle { position, delay });
                    }
                }
            }
            Opening::Chapter(5) => {
                for meeting in &mut meetings {
                    *meeting = 0.05 + random.next_f32() * 0.9;
                }
            }
            _ => {}
        }
        Self {
            kind: opening,
            circles,
            meetings,
        }
    }
}

impl Effects {
    pub(super) fn start_opening(&mut self, opening: Opening, random: &mut Random) {
        self.opening = Some(OpeningWipe::new(opening, random));
    }

    pub fn slash(&mut self, at: Vec2, angle: f32) {
        self.slashes.push(Slash {
            position: at,
            direction: angle_to_vector(angle, 1.0),
            angle,
            age: 0.0,
        });
    }

    pub fn burst(&mut self, at: Vec2, seconds: f32, radius: (f32, f32), strength: f32) {
        self.bursts.push(Burst {
            position: at,
            seconds: seconds.max(0.001),
            radius,
            strength,
            eased: false,
            clip: None,
            // The renderers have their turn after everything in the room, so
            // it has grown for a tick when it first shows.
            age: DELTA,
        });
    }

    fn eased_burst(&mut self, at: Vec2, seconds: f32, radius: (f32, f32), strength: f32) {
        self.burst(at, seconds, radius, strength);
        self.bursts.last_mut().expect("just added").eased = true;
    }

    /// What a dream block shows around the player in it. It warps no more than
    /// `block` and a rim of two pixels.
    pub fn dream_burst(&mut self, at: Vec2, block: Rect) {
        self.burst(at, 0.3, (0.0, 40.0), 1.0);
        self.bursts.last_mut().expect("just added").clip = Some(Rect::new(
            block.x - 3,
            block.y - 3,
            block.width + 5,
            block.height + 5,
        ));
    }

    pub fn launch(&mut self) {
        self.launch_time = Some(0.0);
    }

    pub fn speed_ring(&mut self, at: Vec2, angle: f32, color: [u8; 4]) {
        self.speed_rings.push(SpeedRing {
            position: at,
            normal: angle_to_vector(angle, 1.0),
            lerp: 0.0,
            color,
        });
    }

    pub fn dash(
        &mut self,
        center: Vec2,
        feet: Vec2,
        direction: Vec2,
        was_dash_b: bool,
        badeline: bool,
        super_dashing: bool,
    ) {
        let angle = if direction == Vec2::ZERO {
            0.0
        } else {
            vector_angle(direction)
        };
        self.slash(center, angle);
        self.eased_burst(center, 0.4, (8.0, 64.0), 0.5);
        self.dash_trail_color = match (was_dash_b, badeline) {
            (false, _) => USED_HAIR,
            (true, false) => NORMAL_HAIR,
            (true, true) => BADELINE_HAIR,
        };
        self.dash_kind = if !was_dash_b {
            Kind::DashA
        } else if badeline {
            Kind::DashBadB
        } else {
            Kind::DashB
        };
        self.start_dash_trail(feet, super_dashing);
    }

    fn start_dash_trail(&mut self, feet: Vec2, super_dashing: bool) {
        self.player_trail(feet);
        self.dash_particle_timer = 0.02;
        self.dash_trail_timer = if super_dashing { 0.1 } else { 0.08 };
        self.dash_trail_left = if super_dashing { 2 } else { 1 };
        self.dash_left = if super_dashing { SUPER_DASH_TIME } else { DASH_TIME };
    }

    pub fn refill(&mut self, at: Vec2, angle: f32, two_dashes: bool) {
        let shatter = if two_dashes {
            Kind::RefillShatterTwo
        } else {
            Kind::RefillShatter
        };
        self.particles(
            shatter,
            5,
            at,
            vec2(4.0, 4.0),
            Some(angle - FRAC_PI_2),
        );
        self.particles(shatter, 5, at, vec2(4.0, 4.0), Some(angle + FRAC_PI_2));
        self.slash(at, angle);
    }

    pub fn strawberry_collect(&mut self, at: Vec2, golden: bool, moon: bool, ghost: bool) {
        self.burst(at, 0.3, (16.0, 24.0), 0.3);
        let glow = if moon {
            Kind::StrawberryMoonGlow
        } else if ghost {
            Kind::StrawberryGhostGlow
        } else if golden {
            Kind::StrawberryGoldGlow
        } else {
            Kind::StrawberryGlow
        };
        self.particles(glow, 18, at, vec2(8.0, 4.0), None);
    }

    pub fn death(&mut self, at: Vec2, color: [u8; 4]) {
        self.burst(at, 0.3, (0.0, 80.0), 1.0);
        self.death.push(DeathEffect {
            position: at,
            color,
            age: 0.0,
        });
    }

    pub fn switch_burst(&mut self, center: Vec2) {
        let spark = Spec {
            color: WHITE,
            fade: FadeMode::Late,
            accel: vec2(0.0, -40.0),
            life: (0.8, 1.2),
            size: 0.5,
            size_range: 0.4,
            speed: (12.0, 10.0),
            speed_mul: 0.2,
            scale_out: true,
            direction_range: FRAC_PI_6,
            shape: Shape::Blob,
            ..Spec::default()
        };
        for _ in 0..32 {
            let angle = self.random.next_angle();
            self.emit_one(&spark, center + angle_to_vector(angle, 6.0), angle, None);
        }
    }

    pub fn particles(
        &mut self,
        kind: Kind,
        count: u32,
        at: Vec2,
        spread: Vec2,
        angle: Option<f32>,
    ) {
        let spec = spec(kind);
        let direction = angle.unwrap_or(spec.direction);
        for _ in 0..count {
            let position = vec2(
                at.x + self.random.range_f32(-spread.x.abs(), spread.x.abs()),
                at.y + self.random.range_f32(-spread.y.abs(), spread.y.abs()),
            );
            self.emit_one(&spec, position, direction, None);
        }
    }

    /// `Dust.Burst`: particles scattered around `at` opposite the direction.
    pub fn dust(&mut self, kind: Kind, at: Vec2, direction: f32, count: u32) {
        let reach = angle_to_vector(direction - FRAC_PI_2, 4.0);
        let spread = vec2(reach.x.abs(), reach.y.abs());
        self.particles(kind, count, at, spread, Some(direction));
    }

    pub fn shards(&mut self, color: [u8; 3], shards: &[(Vec2, f32)]) {
        let mut spec = spec(Kind::SummitGemShatter);
        spec.color = [color[0], color[1], color[2], 255];
        for &(at, angle) in shards {
            let position = vec2(
                at.x + self.random.range_f32(-4.0, 4.0),
                at.y + self.random.range_f32(-4.0, 4.0),
            );
            self.emit_one(&spec, position, angle, Some(spec.color));
        }
    }

    pub fn orbs(&mut self, at: Vec2) {
        self.burst(at, 0.25, (4.0, 24.0), 0.4);
        self.particles(Kind::Split, 8, at, vec2(4.0, 4.0), None);
    }

    /// Leaves an afterimage of `caster`, who is at `at` and this deep. The level
    /// has to give it a shape before the tick is over: see
    /// [`Effects::catch_trails`].
    pub fn trail(
        &mut self,
        caster: Caster,
        at: Vec2,
        depth: i32,
        color: [u8; 4],
        duration: f32,
    ) {
        if self.trails.len() >= MAX_TRAILS {
            return;
        }
        self.trails.push(Trail {
            caster,
            position: at,
            color,
            depth: depth + 1,
            age: 0.0,
            duration: duration.max(0.001),
            snapshot: None,
        });
    }

    /// An afterimage in the colour of the last dash.
    pub fn player_trail(&mut self, feet: Vec2) {
        self.trail(Caster::Player, feet, 0, self.dash_trail_color, 1.0);
    }

    pub fn has_new_trails(&self) -> bool {
        self.trails.iter().any(|trail| trail.snapshot.is_none())
    }

    /// Gives the new afterimages their shapes. Those of casters that are gone
    /// go too.
    pub(super) fn catch_trails(&mut self, shape: impl Fn(Caster, Vec2) -> Option<Snapshot>) {
        self.trails.retain_mut(|trail| {
            if trail.snapshot.is_none() {
                trail.snapshot = shape(trail.caster, trail.position);
            }
            trail.snapshot.is_some()
        });
    }

    /// A reload of the room takes them away.
    pub fn clear_trails(&mut self) {
        self.trails.clear();
    }

    pub fn clear_particles(&mut self, front_only: bool) {
        if front_only {
            self.particles.retain(|particle| particle.layer != Layer::Mid);
        } else {
            self.particles.clear();
        }
    }

    pub fn advance(&mut self, delta: f32) {
        for ring in &mut self.speed_rings {
            ring.lerp += 3.0 * delta;
            ring.position += ring.normal * (10.0 * delta);
        }
        self.speed_rings.retain(|ring| ring.lerp < 1.0);

        for burst in &mut self.bursts {
            burst.age += delta;
        }
        self.bursts.retain(|burst| burst.age < burst.seconds);

        for slash in &mut self.slashes {
            slash.age += delta;
            slash.position += slash.direction * (8.0 * delta);
        }
        self.slashes.retain(|slash| slash.age < SLASH_TIME);

        self.particles.retain_mut(|particle| {
            particle.age += delta;
            if particle.age >= particle.life {
                return false;
            }
            particle.position += particle.velocity * delta;
            particle.velocity += particle.accel * delta;
            if particle.speed_mul != 1.0 {
                particle.velocity = particle.velocity * particle.speed_mul.powf(delta);
            }
            particle.rotation += particle.spin * delta;
            if particle.scale_out {
                let ratio = (1.0 - particle.age / particle.life).clamp(0.0, 1.0);
                particle.size = particle.start_size * cube_out(ratio);
            }
            true
        });

        for trail in &mut self.trails {
            trail.age += delta;
        }
        self.trails.retain(|trail| trail.age < trail.duration);

        for effect in &mut self.death {
            effect.age += delta;
        }
        self.death.retain(|effect| effect.age < DEATH_TIME);
    }

    /// Advances the effects and emits the continuous ones the player owns.
    pub fn update(&mut self, delta: f32, player: &Player) {
        self.advance(delta);
        let state = player.state();
        let center = player.center();
        let (px, py) = player.position();
        let feet = vec2(px as f32, py as f32);

        if state == State::Dash && player.speed != Vec2::ZERO {
            self.dash_particle_timer -= delta;
            if self.dash_particle_timer <= 0.0 {
                self.dash_particle_timer += 0.02;
                let position = vec2(
                    center.x + self.random.range_f32(-2.0, 2.0),
                    center.y + self.random.range_f32(-2.0, 2.0),
                );
                let direction = player.dash_direction();
                let angle = if direction == Vec2::ZERO {
                    0.0
                } else {
                    vector_angle(direction)
                };
                let spec = spec(self.dash_kind);
                self.emit_one(&spec, position, angle, None);
            }
        } else if state != State::RedDash {
            self.dash_particle_timer = 0.0;
        }

        // Booster dashes don't announce a normal dash to the level.
        if state == State::Dash && self.previous_state == State::Boost {
            self.dash_trail_color = USED_HAIR;
            self.dash_kind = Kind::DashA;
            self.start_dash_trail(feet, false);
        }
        if state == State::Dash && self.dash_trail_left > 0 {
            self.dash_trail_timer -= delta;
            if self.dash_trail_timer <= 0.0 {
                self.player_trail(feet);
                self.dash_trail_left -= 1;
                if self.dash_trail_left > 0 {
                    self.dash_trail_timer = 0.1;
                }
            }
        }

        let previous = std::mem::replace(&mut self.previous_state, state);
        if state == State::Dash {
            self.dash_left -= delta;
        } else if previous == State::Dash && self.dash_left <= delta {
            // It ran its whole length, and nothing cut it short.
            self.player_trail(feet);
        }
        if state == State::SummitLaunch {
            if previous != State::SummitLaunch {
                self.summit_particle_timer = 0.4;
                self.summit_particle_clock = 0.0;
                self.summit_ring_clock = 0.0;
            }
            if self.summit_particle_timer > 0.0 {
                self.summit_particle_timer -= delta;
                self.summit_particle_clock -= delta;
                if self.summit_particle_clock <= 0.0 {
                    self.summit_particle_clock += 0.03;
                    let spec = spec(Kind::BoostMove);
                    self.emit_one(&spec, center, 0.0, None);
                }
            }
            self.summit_ring_clock -= delta;
            if self.summit_ring_clock <= 0.0 {
                self.summit_ring_clock += 0.2;
                self.speed_ring(center, FRAC_PI_2, WHITE);
            }
        }

        // Player.DashBegin clears launched. Speed alone does not start or
        // restart the half-second interval for rings after a launch.
        if (state == State::Launch && previous != State::Launch)
            || (previous == State::BirdFling && state == State::Normal)
        {
            self.launch();
        }
        if let Some(before) = self.launch_time {
            let time = before + delta;
            if matches!(state, State::Dash | State::Dead | State::SummitLaunch)
                || length_squared(player.speed) < 19600.0
                || time >= 0.5
            {
                self.launch_time = None;
            } else {
                self.launch_time = Some(time);
                if on_interval(time, before, 0.15) {
                    self.speed_ring(center, vector_angle(player.speed), WHITE);
                }
            }
        }

        if state == State::RedDash {
            if previous != State::RedDash {
                self.eased_burst(center, 0.5, (0.0, 80.0), 0.666);
                self.dash_trail_timer = 0.0;
            }
            if player.speed != Vec2::ZERO {
                self.dash_particle_timer -= delta;
                self.dash_trail_timer -= delta;
                if self.dash_particle_timer <= 0.0 {
                    self.dash_particle_timer += 0.02;
                    let dir = player.dash_direction();
                    let at = center - dir * 3.0 - vec2(0.0, 2.0);
                    self.particles(Kind::RedBooster, 2, at, vec2(3.0, 3.0), Some(vector_angle(dir) + PI));
                }
                if self.dash_trail_timer <= 0.0 {
                    self.dash_trail_timer += 0.08;
                    self.trail(Caster::Player, feet, 0, rgb(0x942c3e), 0.5);
                }
            }
        }
        if state == State::Squash && previous == State::RedDash {
            self.eased_burst(center, 0.5, (8.0, 48.0), 0.4);
        }
        // Once the feather has turned the player golden, and once it wears off.
        let flies = player.flight_time().is_some();
        let landed = previous == State::Fly && !matches!(state, State::Fly | State::Dead);
        if flies && !self.was_flying || landed {
            self.burst(center, 0.25, (8.0, 32.0), 1.0);
        }
        self.was_flying = flies;
        self.flight_glow = match state {
            State::Fly => approach(self.flight_glow, 0.7, 2.0 * delta),
            _ => 0.0,
        };

        if state == State::Boost && previous != State::Boost {
            self.particles(Kind::BoosterBurst, 12, center, vec2(6.0, 6.0), None);
        }
    }

    pub fn flight_glow(&self) -> f32 {
        self.flight_glow
    }

    fn emit_one(
        &mut self,
        spec: &Spec,
        position: Vec2,
        direction: f32,
        color_override: Option<[u8; 4]>,
    ) {
        let base = color_override.unwrap_or(spec.color);
        let start_color = match spec.color_mode {
            ColorMode::Choose => {
                if self.random.chance(0.5) {
                    base
                } else {
                    spec.color2
                }
            }
            _ => base,
        };
        let move_direction =
            direction - spec.direction_range / 2.0 + self.random.next_f32() * spec.direction_range;
        let speed = self.random.range_f32(spec.speed.0, spec.speed.1);
        let velocity = angle_to_vector(move_direction, speed);
        let life = self.random.range_f32(spec.life.0, spec.life.1).max(0.01);
        let size = if spec.size_range != 0.0 {
            spec.size - spec.size_range * 0.5 + self.random.next_f32() * spec.size_range
        } else {
            spec.size
        };
        let rotation = match spec.shape {
            Shape::Shard | Shape::Feather => self.random.next_angle(),
            Shape::Rect => move_direction,
            Shape::Dot | Shape::Blob => 0.0,
        };
        let mut spin = self.random.range_f32(spec.spin.0, spec.spin.1);
        if spec.spin_flip && self.random.chance(0.5) {
            spin = -spin;
        }
        self.next_particle = self.next_particle.wrapping_add(1);
        self.particles.push(Particle {
            id: self.next_particle,
            position,
            velocity,
            accel: spec.accel,
            speed_mul: spec.speed_mul,
            age: 0.0,
            life,
            size,
            start_size: size,
            scale_out: spec.scale_out,
            start_color,
            color2: spec.color2,
            color_mode: spec.color_mode,
            fade: spec.fade,
            layer: spec.layer,
            shape: spec.shape,
            rotation,
            spin,
        });
    }

    pub(super) fn moves(&mut self, tour: &mut Tour) {
        for particle in &mut self.particles {
            tour.with_id("particle", particle.id as usize, &mut particle.position);
        }
    }

    pub fn draw_back(&self, frame: &mut Frame, view: (i32, i32)) {
        for particle in &self.particles {
            if particle.layer == Layer::Back {
                draw_particle(frame, view, particle);
            }
        }
    }

    pub fn draw_front(&self, frame: &mut Frame, view: (i32, i32)) {
        for ring in &self.speed_rings {
            draw_speed_ring(frame, view, ring);
        }
        for particle in &self.particles {
            if particle.layer != Layer::Back {
                draw_particle(frame, view, particle);
            }
        }
        for effect in &self.death {
            draw_death(frame, view, effect);
        }
    }

    /// The afterimages whose depths are in the range.
    pub fn draw_trails(&self, frame: &mut Frame, view: (i32, i32), depths: impl RangeBounds<i32>) {
        // A scene takes in what a tick adds only on the next.
        let shown = self.trails.iter().filter(|trail| trail.age > 0.0);
        for trail in shown.filter(|trail| depths.contains(&trail.depth)) {
            if let Some(snapshot) = &trail.snapshot {
                let at = vec2(
                    trail.position.x - view.0 as f32,
                    trail.position.y - view.1 as f32,
                );
                let opacity = Snapshot::opacity(trail.age / trail.duration);
                snapshot.draw(at, trail.color, opacity, |x, y, color| {
                    frame.blend(x, y, color)
                });
            }
        }
    }

    /// The slashes to draw: where the middle of each goes, how far it is
    /// turned, and its frame of `effects/slash`.
    pub fn slashes(&self) -> impl Iterator<Item = (Vec2, f32, usize)> + '_ {
        let shown = self.slashes.iter().filter(|slash| slash.age > 0.0);
        shown.map(|slash| {
            // Straight to the left it stays as it is, which looks the same but
            // for which side is up.
            let is_left = (slash.angle - PI).abs() <= 0.01;
            let angle = if is_left { 0.0 } else { slash.angle };
            (slash.position, angle, ((slash.age / 0.1) as usize).min(3))
        })
    }

    /// Warps the room under the bursts. `still` is what covers them.
    pub fn displace(
        &self,
        frame: &mut Frame,
        view: (i32, i32),
        (atlas, textures): (&Atlas, &[Image]),
        still: impl Iterator<Item = Rect>,
    ) {
        if self.bursts.is_empty() {
            return;
        }
        let Some(circle) = atlas.sprite("util/displacementcircle") else {
            return;
        };
        let mut map = DisplacementMap::default();
        for burst in &self.bursts {
            map.stamp(&textures[circle.source], circle, burst, view);
        }
        for area in still {
            map.clear(area, view);
        }
        map.warp(&mut frame.pixels);
    }

    pub fn draw_opening(&self, frame: &mut Frame, progress: f32) {
        let Some(opening) = &self.opening else {
            return;
        };
        let progress = progress.clamp(0.0, 1.0);
        match opening.kind {
            Opening::Mountain => draw_mountain_wipe(frame, progress),
            Opening::Chapter(1) => draw_angled_wipe(frame, progress),
            Opening::Chapter(2) => draw_dream_wipe(frame, opening, progress),
            Opening::Chapter(3) => draw_key_door_wipe(frame, progress),
            Opening::Chapter(4) => draw_wind_wipe(frame, progress),
            Opening::Chapter(5) => draw_drop_wipe(frame, opening, progress),
            Opening::Chapter(7) => draw_mountain_wipe(frame, progress),
            _ => draw_fade_wipe(frame, progress),
        }
    }
}

/// How far to shift each pixel of the view, as a picture: red is across and
/// green down, both around the middle of their range.
struct DisplacementMap(Vec<[u8; 3]>);

impl Default for DisplacementMap {
    fn default() -> Self {
        DisplacementMap(vec![Self::STILL; WIDTH * HEIGHT])
    }
}

impl DisplacementMap {
    /// The middle, as a byte. Half a level short of it, which moves no pixel.
    const STILL: [u8; 3] = [127, 127, 0];
    /// The largest shift on each axis, as a part of the view.
    const REACH: (f32, f32) = (0.044, 0.078);

    /// Lays the picture of a ripple over it, as large and as faint as the burst
    /// is now, with the texture's pixels smoothed.
    fn stamp(&mut self, texture: &Image, circle: &Sprite, burst: &Burst, view: (i32, i32)) {
        let progress = burst.age / burst.seconds;
        let faded = if burst.eased { quad_out(progress) } else { progress };
        let alpha = burst.strength * (1.0 - faded);
        let radius = burst.radius.0 + (burst.radius.1 - burst.radius.0) * progress;
        let scale = radius / (circle.width / 2) as f32;
        if alpha <= 0.0 || scale <= 0.0 {
            return;
        }
        let texels = texture.rgba.as_chunks::<4>().0;
        let clip = circle.clip;
        // Where a pixel's middle falls in the stored picture.
        let from = |at: f32, middle: u32, offset: i32| {
            at / scale + middle as f32 / 2.0 - offset as f32
        };
        let covered = |at: f32, middle: u32, limit: usize| {
            let half = middle as f32 / 2.0 * scale;
            // Casts of negative numbers give zero.
            (at - half).floor() as usize..((at + half).ceil() as usize).min(limit)
        };
        let at = (
            burst.position.x - view.0 as f32,
            burst.position.y - view.1 as f32,
        );
        for y in covered(at.1, circle.height, HEIGHT) {
            let v = from(y as f32 + 0.5 - at.1, circle.height, circle.draw_offset.1);
            if !(0.0..clip.height as f32).contains(&v) {
                continue;
            }
            for x in covered(at.0, circle.width, WIDTH) {
                let u = from(x as f32 + 0.5 - at.0, circle.width, circle.draw_offset.0);
                let world = (view.0 + x as i32, view.1 + y as i32);
                if !(0.0..clip.width as f32).contains(&u)
                    || burst.clip.is_some_and(|clip| {
                        !(clip.x..clip.right()).contains(&world.0)
                            || !(clip.y..clip.bottom()).contains(&world.1)
                    })
                {
                    continue;
                }
                let color = smooth(u, v, (clip.width, clip.height), |x, y| {
                    let row = (clip.y + y) as usize * texture.width as usize;
                    texels[row + (clip.x + x) as usize]
                });
                let keep = 1.0 - color[3] * alpha / 255.0;
                let pixel = &mut self.0[y * WIDTH + x];
                for (under, over) in pixel.iter_mut().zip(color) {
                    *under = (over * alpha + f32::from(*under) * keep).round() as u8;
                }
            }
        }
    }

    fn clear(&mut self, area: Rect, view: (i32, i32)) {
        // Casts of negative numbers give zero.
        let columns = (area.x - view.0).max(0) as usize..(area.right() - view.0).max(0) as usize;
        let rows = (area.y - view.1).max(0) as usize..(area.bottom() - view.1).max(0) as usize;
        let columns = columns.start.min(WIDTH)..columns.end.min(WIDTH);
        for row in rows.start..rows.end.min(HEIGHT) {
            self.0[row * WIDTH..][columns.clone()].fill(Self::STILL);
        }
    }

    /// Shows at each pixel the one that it is shifted to, or that at the edge.
    fn warp(&self, pixels: &mut [[u8; 4]]) {
        let still = pixels.to_vec();
        let shifted = |at: usize, level: u8, reach: f32, size: usize| {
            let shift = (f32::from(level) / 255.0 * 2.0 - 1.0) * reach * size as f32;
            let from = (at as f32 + 0.5 + shift).floor();
            from.clamp(0.0, (size - 1) as f32) as usize
        };
        for (index, (pixel, &shift)) in pixels.iter_mut().zip(&self.0).enumerate() {
            if shift != Self::STILL {
                let x = shifted(index % WIDTH, shift[0], Self::REACH.0, WIDTH);
                let y = shifted(index / WIDTH, shift[1], Self::REACH.1, HEIGHT);
                *pixel = still[y * WIDTH + x];
            }
        }
    }
}

/// A point of a picture between the middles of its four nearest pixels.
fn smooth(
    x: f32,
    y: f32,
    (width, height): (u32, u32),
    pixel: impl Fn(u32, u32) -> [u8; 4],
) -> [f32; 4] {
    let (x, y) = (x - 0.5, y - 0.5);
    let (across, down) = (x - x.floor(), y - y.floor());
    let near = |at: f32, size: u32| {
        let last = (size - 1) as f32;
        let place = |at: f32| at.clamp(0.0, last) as u32;
        (place(at.floor()), place(at.floor() + 1.0))
    };
    let ((left, right), (top, bottom)) = (near(x, width), near(y, height));
    let corners = [
        (pixel(left, top), (1.0 - across) * (1.0 - down)),
        (pixel(right, top), across * (1.0 - down)),
        (pixel(left, bottom), (1.0 - across) * down),
        (pixel(right, bottom), across * down),
    ];
    std::array::from_fn(|channel| {
        let parts = corners.iter();
        parts.map(|(color, part)| f32::from(color[channel]) * part).sum()
    })
}

fn plot(frame: &mut Frame, x: i32, y: i32, color: [u8; 4]) {
    frame.blend(x, y, color);
}

fn draw_line(frame: &mut Frame, from: (f32, f32), to: (f32, f32), color: [u8; 4]) {
    line_pixels(from, to, |x, y| plot(frame, x, y, color));
}

fn line_pixels(from: (f32, f32), to: (f32, f32), mut visit: impl FnMut(i32, i32)) {
    let (dx, dy) = (to.0 - from.0, to.1 - from.1);
    let steps = (dx.abs().max(dy.abs()).ceil() as i32 * 2).max(1);
    for step in 0..=steps {
        let t = step as f32 / steps as f32;
        let x = (from.0 + dx * t).round() as i32;
        let y = (from.1 + dy * t).round() as i32;
        visit(x, y);
    }
}

fn fill_rect(frame: &mut Frame, x0: f32, y0: f32, x1: f32, y1: f32, color: [u8; 4]) {
    let left = x0.min(x1).floor() as i32;
    let right = x0.max(x1).ceil() as i32;
    let top = y0.min(y1).floor() as i32;
    let bottom = y0.max(y1).ceil() as i32;
    for y in top.max(0)..bottom.min(HEIGHT as i32) {
        for x in left.max(0)..right.min(WIDTH as i32) {
            let px = x as f32 + 0.5;
            let py = y as f32 + 0.5;
            if px >= x0.min(x1) && px <= x0.max(x1) && py >= y0.min(y1) && py <= y0.max(y1) {
                plot(frame, x, y, color);
            }
        }
    }
}

fn fill_circle(frame: &mut Frame, cx: f32, cy: f32, radius: f32, color: [u8; 4]) {
    if radius <= 0.0 {
        return;
    }
    let left = ((cx - radius).floor() as i32).max(0);
    let right = ((cx + radius).ceil() as i32).min(WIDTH as i32 - 1);
    let top = ((cy - radius).floor() as i32).max(0);
    let bottom = ((cy + radius).ceil() as i32).min(HEIGHT as i32 - 1);
    let r2 = radius * radius;
    for y in top..=bottom {
        for x in left..=right {
            let dx = x as f32 + 0.5 - cx;
            let dy = y as f32 + 0.5 - cy;
            if dx * dx + dy * dy <= r2 {
                plot(frame, x, y, color);
            }
        }
    }
}

fn edge(a: (f32, f32), b: (f32, f32), p: (f32, f32)) -> f32 {
    (p.0 - a.0) * (b.1 - a.1) - (p.1 - a.1) * (b.0 - a.0)
}

fn fill_triangle(
    frame: &mut Frame,
    a: (f32, f32),
    b: (f32, f32),
    c: (f32, f32),
    color: [u8; 4],
) {
    let min_x = a.0.min(b.0).min(c.0).floor() as i32;
    let max_x = a.0.max(b.0).max(c.0).ceil() as i32;
    let min_y = a.1.min(b.1).min(c.1).floor() as i32;
    let max_y = a.1.max(b.1).max(c.1).ceil() as i32;
    let area = edge(a, b, c);
    if area == 0.0 {
        return;
    }
    for y in min_y.max(0)..max_y.min(HEIGHT as i32) {
        for x in min_x.max(0)..max_x.min(WIDTH as i32) {
            let p = (x as f32 + 0.5, y as f32 + 0.5);
            let e0 = edge(a, b, p);
            let e1 = edge(b, c, p);
            let e2 = edge(c, a, p);
            let inside = if area > 0.0 {
                e0 >= -0.0001 && e1 >= -0.0001 && e2 >= -0.0001
            } else {
                e0 <= 0.0001 && e1 <= 0.0001 && e2 <= 0.0001
            };
            if inside {
                plot(frame, x, y, color);
            }
        }
    }
}

fn particle_color(particle: &Particle) -> [u8; 4] {
    let ratio = (1.0 - particle.age / particle.life).clamp(0.0, 1.0);
    let alpha = match particle.fade {
        FadeMode::None => 1.0,
        FadeMode::Linear => ratio,
        FadeMode::Late => (ratio / 0.25).min(1.0),
        FadeMode::InAndOut => {
            if ratio > 0.75 {
                1.0 - (ratio - 0.75) / 0.25
            } else if ratio < 0.25 {
                ratio / 0.25
            } else {
                1.0
            }
        }
    };
    if alpha <= 0.0 {
        return [0; 4];
    }
    let base = match particle.color_mode {
        ColorMode::Static | ColorMode::Choose => particle.start_color,
        ColorMode::Blink => {
            if ((particle.life - particle.age) / 0.1) as i32 % 2 == 0 {
                particle.start_color
            } else {
                particle.color2
            }
        }
    };
    premul(base, alpha)
}

fn draw_particle(frame: &mut Frame, view: (i32, i32), particle: &Particle) {
    let color = particle_color(particle);
    if color[3] == 0 {
        return;
    }
    let x = particle.position.x - view.0 as f32;
    let y = particle.position.y - view.1 as f32;
    match particle.shape {
        Shape::Blob => fill_circle(frame, x, y, particle.size * 4.0, color),
        Shape::Dot => {
            let radius = (particle.size * 1.5).max(0.7);
            fill_circle(frame, x, y, radius, color);
        }
        Shape::Rect => {
            let half = (particle.size * 1.5).max(0.8);
            fill_rect(frame, x - half, y - half, x + half, y + half, color);
        }
        Shape::Shard => {
            let r = (particle.size * 2.5).max(1.2);
            let (s, c) = (particle.rotation.sin(), particle.rotation.cos());
            let point = |ox: f32, oy: f32| (x + ox * c - oy * s, y + ox * s + oy * c);
            let a = point(r, 0.0);
            let b = point(0.0, r * 0.6);
            let c2 = point(-r, 0.0);
            let d = point(0.0, -r * 0.6);
            fill_triangle(frame, a, b, c2, color);
            fill_triangle(frame, a, c2, d, color);
        }
        Shape::Feather => {
            let (s, c) = (particle.rotation.sin(), particle.rotation.cos());
            let len = (particle.size * 4.0).max(1.5);
            let from = (x - c * len, y - s * len);
            let to = (x + c * len, y + s * len);
            draw_line(frame, from, to, color);
        }
    }
}

fn draw_speed_ring(frame: &mut Frame, view: (i32, i32), ring: &SpeedRing) {
    let lerp = ring.lerp.clamp(0.0, 1.0);
    let color = premul(ring.color, 0.6 * (1.0 - lerp));
    if color[3] == 0 {
        return;
    }
    let radius = 4.0 + (14.0 - 4.0) * lerp;
    let cx = ring.position.x.round() as i32 - view.0;
    let cy = ring.position.y.round() as i32 - view.1;
    // SpeedRing.DrawToBuffer draws white lines, then tints the whole ring
    // once. Shared endpoints must not accumulate alpha. Radius is at most 14.
    let mut covered = [[false; 29]; 29];
    let mut last = None;
    for index in 0..=16 {
        let angle = index as f32 * (PI / 8.0);
        let v = vec2(angle.cos(), angle.sin());
        let dot = (v.x * ring.normal.x + v.y * ring.normal.y).abs();
        let length = radius + (radius * 0.5 - radius) * dot;
        let at = (v.x * length, v.y * length);
        if let Some(previous) = last {
            line_pixels(previous, at, |x, y| {
                let pixel = &mut covered[(y + 14) as usize][(x + 14) as usize];
                if !*pixel {
                    *pixel = true;
                    plot(frame, cx + x, cy + y, color);
                }
            });
        }
        last = Some(at);
    }
}

fn draw_death(frame: &mut Frame, view: (i32, i32), effect: &DeathEffect) {
    let ease = (effect.age / DEATH_TIME).clamp(0.0, 1.0);
    let color = if ((ease * 10.0).floor() as i32) % 2 == 0 {
        effect.color
    } else {
        WHITE
    };
    let scale = if ease < 0.5 {
        0.5 + ease
    } else {
        cube_out(1.0 - (ease - 0.5) * 2.0)
    };
    let reach = cube_out(ease) * 24.0;
    let cx = effect.position.x - view.0 as f32;
    let cy = effect.position.y - view.1 as f32;
    let radius = (3.5 * scale).max(1.0);
    for index in 0..8 {
        let angle = (index as f32 / 8.0 + ease * 0.25) * TAU;
        let at = (
            cx + angle.cos() * reach,
            cy + angle.sin() * reach,
        );
        for (ox, oy) in [(0.0, -1.0), (0.0, 1.0), (-1.0, 0.0), (1.0, 0.0)] {
            fill_circle(frame, at.0 + ox, at.1 + oy, radius + 1.0, [0, 0, 0, 255]);
        }
    }
    let orb = premul(color, 1.0);
    for index in 0..8 {
        let angle = (index as f32 / 8.0 + ease * 0.25) * TAU;
        let at = (
            cx + angle.cos() * reach,
            cy + angle.sin() * reach,
        );
        fill_circle(frame, at.0, at.1, radius, orb);
    }
}

fn screen_point(x: f32, y: f32) -> (f32, f32) {
    (x / 6.0, y / 6.0)
}

fn draw_fade_wipe(frame: &mut Frame, progress: f32) {
    let alpha = (1.0 - progress).clamp(0.0, 1.0);
    if alpha <= 0.0 {
        return;
    }
    let color = premul(WHITE, alpha);
    for pixel in &mut frame.pixels {
        crate::runtime::blend(pixel, color);
    }
}

fn draw_mountain_wipe(frame: &mut Frame, progress: f32) {
    let ease = progress;
    let height = 1080.0_f32;
    let tip = (960.0, height - height * 2.0 * ease);
    let left = (-10.0, height * 2.0 * (1.0 - ease));
    let right = (1930.0, height * 2.0 * (1.0 - ease));
    let v0 = screen_point(left.0, tip.1 - height - 10.0);
    let v1 = screen_point(right.0, tip.1 - height - 10.0);
    let v2 = screen_point(tip.0, tip.1);
    let v5 = screen_point(left.0, left.1);
    let v7 = screen_point(right.0, right.1);
    fill_triangle(frame, v0, v1, v2, WHITE);
    fill_triangle(frame, v0, v2, v5, WHITE);
    fill_triangle(frame, v1, v7, v2, WHITE);
}

fn draw_angled_wipe(frame: &mut Frame, progress: f32) {
    let row_height = 183.333_33_f32;
    let left = -64.0_f32;
    let width = 1984.0_f32;
    for row in 0..6 {
        let y = -10.0 + row as f32 * row_height;
        let across = row as f32 / 6.0;
        let delay = (1.0 - across) * 0.3;
        let mut e = 0.0;
        if progress > delay {
            e = ((progress - delay) / 0.7).min(1.0);
        }
        e = 1.0 - e;
        let w = width * e;
        let raw = [
            (left, y),
            (left + w, y),
            (left, y + row_height),
            (left + w, y),
            (left + w + 64.0, y + row_height),
            (left, y + row_height),
        ];
        let flip = |(x, y): (f32, f32)| screen_point(1920.0 - x, 1080.0 - y);
        let p: Vec<_> = raw.into_iter().map(flip).collect();
        fill_triangle(frame, p[0], p[1], p[2], WHITE);
        fill_triangle(frame, p[3], p[4], p[5], WHITE);
    }
}

fn draw_dream_wipe(frame: &mut Frame, opening: &OpeningWipe, progress: f32) {
    let elapsed = progress * 0.5;
    for circle in &opening.circles {
        let radius = (400.0 * (0.5 - circle.delay) - elapsed * 400.0).max(0.0);
        if radius <= 0.0 {
            continue;
        }
        let (cx, cy) = screen_point(circle.position.x, circle.position.y);
        fill_circle(frame, cx, cy, radius / 6.0, WHITE);
    }
}

fn draw_key_door_wipe(frame: &mut Frame, progress: f32) {
    let bot = 1090.0_f32;
    let h = 540.0_f32;
    let p = 1.0 - progress;
    let center_ease = crate::runtime::ease::sine_in_out((p / 0.5).min(1.0));
    let key_scale =
        crate::runtime::ease::sine_in_out(1.0 - ((p - 0.5) / 0.3).clamp(0.0, 1.0));
    let x_scale = center_ease;
    let y_scale = 1.0 + (1.0 - center_ease) * 0.5;
    let center_x = 960.0 * center_ease;
    let circle_rad_x = 128.0 * key_scale * x_scale;
    let circle_rad_y = 128.0 * key_scale * y_scale;
    let circle_y = h - h * 0.3 * key_scale * y_scale;
    let key_bottom = h + h * 0.5 * key_scale * y_scale;
    let center = (center_x, circle_y);
    let radius = (circle_rad_x, circle_rad_y);
    let mut triangles = Vec::new();
    let mut push = |a: (f32, f32), b: (f32, f32), c: (f32, f32)| {
        triangles.push((screen_point(a.0, a.1), screen_point(b.0, b.1), screen_point(c.0, c.1)));
    };
    push((-10.0, -10.0), (center_x, -10.0), (center_x, circle_y - circle_rad_y));
    let mut rad_from;
    let mut rad_to = 0.0_f32;
    for r in 1..=8 {
        rad_from = -FRAC_PI_2 - (r as f32 - 1.0) / 8.0 * FRAC_PI_2;
        rad_to = -FRAC_PI_2 - r as f32 / 8.0 * FRAC_PI_2;
        let a = (-10.0, -10.0);
        let b = {
            let v = angle_to_vector(rad_from, 1.0);
            (center.0 + v.x * radius.0, center.1 + v.y * radius.1)
        };
        let c = {
            let v = angle_to_vector(rad_to, 1.0);
            (center.0 + v.x * radius.0, center.1 + v.y * radius.1)
        };
        push(a, b, c);
    }
    push(
        (-10.0, -10.0),
        (center_x - circle_rad_x, circle_y),
        (-10.0, bot),
    );
    for j in 1..=6 {
        rad_from = PI - (j as f32 - 1.0) / 8.0 * FRAC_PI_2;
        rad_to = PI - j as f32 / 8.0 * FRAC_PI_2;
        let a = (-10.0, bot);
        let b = {
            let v = angle_to_vector(rad_from, 1.0);
            (center.0 + v.x * radius.0, center.1 + v.y * radius.1)
        };
        let c = {
            let v = angle_to_vector(rad_to, 1.0);
            (center.0 + v.x * radius.0, center.1 + v.y * radius.1)
        };
        push(a, b, c);
    }
    let last_arc = {
        let v = angle_to_vector(rad_to, 1.0);
        (center.0 + v.x * radius.0, center.1 + v.y * radius.1)
    };
    push((-10.0, bot), last_arc, (center_x - circle_rad_x * 0.8, key_bottom));
    push(
        (-10.0, bot),
        (center_x - circle_rad_x * 0.8, key_bottom),
        (center_x, key_bottom),
    );
    push((-10.0, bot), (center_x, key_bottom), (center_x, bot));
    drop(push);
    for &(a, b, c) in &triangles {
        fill_triangle(frame, a, b, c, WHITE);
        let mirror = |(x, y): (f32, f32)| (WIDTH as f32 - x, y);
        fill_triangle(frame, mirror(a), mirror(b), mirror(c), WHITE);
    }
}

fn draw_wind_wipe(frame: &mut Frame, progress: f32) {
    let t = 40.0_f32;
    let columns = 1920 / 40 + 1;
    let rows = 1080 / 40 + 1;
    let total = (columns * rows) as f32;
    let q = 1.0 - progress;
    for x in 0..columns {
        for y in 0..rows {
            let tx = columns - x - 1;
            let parity = (y + tx % 2) % 2;
            let min = ((parity * (rows + y / 2) + (1 - parity) * (y / 2) + tx * rows) as f32
                / total)
                * 0.5;
            let max = min + 300.0 / total;
            let v = (q.clamp(min, max) - min) / (max - min);
            let left = (x as f32 - 0.5) * t;
            let top = (y as f32 - 0.5) * t - t * 0.5 * v;
            let right = left + t;
            let bottom = top + t * v;
            let a = screen_point(left, top);
            let b = screen_point(right, top);
            let c = screen_point(left, bottom);
            let d = screen_point(right, bottom);
            fill_triangle(frame, a, b, c, WHITE);
            fill_triangle(frame, b, d, c, WHITE);
        }
    }
}

fn draw_drop_wipe(frame: &mut Frame, opening: &OpeningWipe, progress: f32) {
    let p = 1.0 - progress;
    if p >= 0.995 {
        fill_rect(frame, 0.0, 0.0, WIDTH as f32, HEIGHT as f32, WHITE);
        return;
    }
    let size = 192.0_f32;
    for (index, meeting) in opening.meetings.iter().enumerate() {
        let across = index as f32 / 10.0;
        let delay = (1.0 - across) * 0.3;
        if p > delay {
            let ease = crate::runtime::ease::cube_in(((p - delay) / 0.7).min(1.0));
            let top_size = 1080.0 * *meeting * ease;
            let bot_size = 1080.0 * (1.0 - *meeting) * ease;
            let left = (index as f32 * size - 1.0) / 6.0;
            let right = (index as f32 * size + size + 1.0) / 6.0;
            fill_rect(frame, left, -10.0 / 6.0, right, top_size / 6.0, WHITE);
            let bottom_top = (1080.0 - bot_size) / 6.0;
            let bottom_bottom = (1080.0 + 10.0) / 6.0;
            fill_rect(frame, left, bottom_top, right, bottom_bottom, WHITE);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ring_alpha(lerp: f32) -> f32 {
        0.6 * (1.0 - lerp.clamp(0.0, 1.0))
    }

    /// The opacity of the only pixel that a trail of one pixel draws.
    fn shown(effects: &Effects, at: (i32, i32)) -> [u8; 4] {
        let mut frame = Frame::default();
        frame.clear([0; 4]);
        effects.draw_trails(&mut frame, (0, 0), ..);
        let others = frame.pixels.iter().enumerate();
        let index = (at.1 * WIDTH as i32 + at.0) as usize;
        assert!(others.into_iter().all(|(i, pixel)| i == index || *pixel == [0; 4]));
        frame.pixels[index]
    }

    /// A shape of one pixel, this far from its caster.
    fn dot(x: i32, y: i32, alpha: u8) -> Snapshot {
        let middle = Snapshot::MIDDLE;
        Snapshot::capture(|cell| {
            Snapshot::plot(cell, middle + x, middle + y, [9, 9, 9, alpha]);
        })
    }

    /// A picture of 16 by 16 pixels, whose trimmed rim of 2 is not stored.
    fn picture(color: impl Fn(u32, u32) -> [u8; 4]) -> (Image, Sprite) {
        let mut image = Image {
            width: 12,
            height: 12,
            rgba: Vec::new(),
        };
        for y in 0..12 {
            for x in 0..12 {
                image.rgba.extend(color(x, y));
            }
        }
        let sprite = Sprite {
            name: "circle".into(),
            source: 0,
            clip: crate::atlas::Rect {
                x: 0,
                y: 0,
                width: 12,
                height: 12,
            },
            draw_offset: (2, 2),
            width: 16,
            height: 16,
        };
        (image, sprite)
    }

    fn numbered() -> Vec<[u8; 4]> {
        (0..WIDTH * HEIGHT)
            .map(|index| [(index % WIDTH % 256) as u8, (index / WIDTH) as u8, 7, 255])
            .collect()
    }

    #[test]
    fn speed_ring_expands_fades_and_expires() {
        let mut effects = Effects::default();
        effects.speed_ring(vec2(10.0, 20.0), 0.0, WHITE);
        assert_eq!(effects.speed_ring_count(), 1);
        let ring = effects.speed_rings[0];
        assert_eq!(ring.lerp, 0.0);
        assert_eq!(ring.position, vec2(10.0, 20.0));
        assert_eq!(ring.normal, vec2(1.0, 0.0));
        let before = ring_alpha(ring.lerp);
        effects.advance(DELTA);
        let ring = effects.speed_rings[0];
        assert!(ring.lerp > 0.0);
        assert!((ring.lerp - 3.0 * DELTA).abs() < 1e-4);
        assert!(ring.position.x > 10.0);
        assert_eq!(ring.position.y, 20.0);
        assert!(ring_alpha(ring.lerp) < before);
        let mut ticks = 0;
        while effects.speed_ring_count() > 0 && ticks < 100 {
            effects.advance(DELTA);
            ticks += 1;
        }
        assert_eq!(effects.speed_ring_count(), 0);
        assert!(ticks < 100);
    }

    #[test]
    fn switch_contact_lights_a_ring_and_the_sparks_expire() {
        let mut effects = Effects::default();
        effects.switch_burst(vec2(32.0, 32.0));
        let mut frame = Frame::default();
        frame.clear([0; 4]);
        effects.draw_front(&mut frame, (0, 0));
        assert_eq!(frame.pixels[32 * WIDTH + 32], [0; 4]);
        assert!(frame.pixels.iter().filter(|p| **p == WHITE).count() > 40);
        effects.advance(1.3);
        assert_eq!(effects.particle_count(), 0);
    }

    #[test]
    fn particles_move_fade_and_expire_after_their_lifetime() {
        let mut effects = Effects::default();
        effects.particles(
            Kind::Dust,
            3,
            vec2(50.0, 60.0),
            vec2(0.0, 0.0),
            Some(0.0),
        );
        assert_eq!(effects.particle_count(), 3);
        let first = effects.particles[0];
        assert_eq!(first.position, vec2(50.0, 60.0));
        assert!(first.life >= 0.3 && first.life <= 0.5);
        assert_eq!(first.age, 0.0);
        assert_eq!(particle_color(&first), premul(first.start_color, 1.0));
        let start = first.position;
        effects.advance(DELTA);
        let after = effects.particles[0];
        assert!(after.age > 0.0);
        assert!(after.position != start);
        let max_life = effects
            .particles
            .iter()
            .map(|particle| particle.life)
            .fold(0.0_f32, f32::max);
        let mut ticks = 0;
        while effects.particle_count() > 0 && ticks < 200 {
            effects.advance(DELTA);
            ticks += 1;
        }
        assert_eq!(effects.particle_count(), 0);
        assert!(ticks as f32 * DELTA >= max_life - 2.0 * DELTA);
    }

    #[test]
    fn a_trail_keeps_its_casters_shape_fades_and_caps_at_sixty_four_slots() {
        let mut effects = Effects::default();
        let red = [255, 0, 0, 255];
        effects.trail(Caster::Player, vec2(40.0, 50.0), 0, red, 1.0);
        assert!(effects.has_new_trails());
        effects.catch_trails(|caster, at| {
            assert_eq!((caster, at), (Caster::Player, vec2(40.0, 50.0)));
            Some(dot(-3, -7, 255))
        });
        assert!(!effects.has_new_trails());
        // It joins the scene on the next tick, and never changes its shape.
        assert_eq!(shown(&effects, (37, 43)), [0; 4]);
        effects.advance(0.001);
        effects.catch_trails(|_, _| unreachable!("it has a shape"));
        let first = shown(&effects, (37, 43));
        assert_eq!(first, [190, 0, 0, 190]);
        effects.advance(0.499);
        // Three quarters of an eighth.
        assert_eq!(shown(&effects, (37, 43)), [23, 0, 0, 23]);
        effects.advance(0.6);
        assert_eq!(effects.trail_count(), 0);

        // Someone who has left casts nothing.
        effects.trail(Caster::Orb, vec2(0.0, 0.0), 0, red, 1.0);
        effects.catch_trails(|_, _| None);
        assert_eq!(effects.trail_count(), 0);

        for index in 0..70 {
            effects.trail(Caster::Orb, vec2(index as f32, 0.0), 0, WHITE, 5.0);
        }
        assert_eq!(MAX_TRAILS, 64);
        assert_eq!(effects.trail_count(), MAX_TRAILS);
        for _ in 0..400 {
            effects.advance(DELTA);
        }
        assert_eq!(effects.trail_count(), 0);
    }

    #[test]
    fn a_snapshot_is_one_flat_colour_with_the_sprites_opacity() {
        let shape = Snapshot::capture(|cell| {
            Snapshot::plot(cell, 0, 0, [200, 10, 30, 255]);
            Snapshot::plot(cell, 63, 63, [10, 20, 30, 128]);
            // Out of the cell.
            Snapshot::plot(cell, 64, 0, WHITE);
            Snapshot::plot(cell, 0, -1, WHITE);
        });
        let mut painted = Vec::new();
        shape.draw(vec2(100.0, 100.0), [100, 50, 0, 100], 1.0, |x, y, color| {
            painted.push((x, y, color));
        });
        assert_eq!(
            painted,
            [
                (68, 68, [100, 50, 0, 100]),
                (131, 131, [50, 25, 0, 50]),
            ]
        );
    }

    #[test]
    fn trails_draw_right_behind_their_casters() {
        let mut effects = Effects::default();
        for (caster, depth) in [(Caster::Player, 0), (Caster::Oshiro, -12500)] {
            effects.trail(caster, vec2(40.0, 40.0), depth, WHITE, 1.0);
        }
        effects.catch_trails(|caster, _| Some(dot(i32::from(caster == Caster::Player), 0, 255)));
        effects.advance(DELTA);
        let mut frame = Frame::default();
        frame.clear([0; 4]);
        effects.draw_trails(&mut frame, (0, 0), 1..);
        assert_ne!(frame.pixels[40 * WIDTH + 41], [0; 4]);
        assert_eq!(frame.pixels[40 * WIDTH + 40], [0; 4]);
        effects.draw_trails(&mut frame, (0, 0), ..=-12499);
        assert_ne!(frame.pixels[40 * WIDTH + 40], [0; 4]);
    }

    #[test]
    fn a_slash_plays_four_frames_turned_to_its_direction() {
        let mut effects = Effects::default();
        effects.slash(vec2(10.0, 20.0), FRAC_PI_2);
        effects.slash(vec2(10.0, 20.0), PI);
        assert_eq!(effects.slashes().count(), 0, "shown a tick early");
        let mut frames = Vec::new();
        while effects.slash_count() > 0 {
            effects.advance(DELTA);
            let mut shown = effects.slashes();
            if let (Some(down), Some(left)) = (shown.next(), shown.next()) {
                assert_eq!((down.1, left.1), (FRAC_PI_2, 0.0));
                assert!(down.0.y > 20.0 && left.0.x < 10.0);
                frames.push(down.2);
            }
        }
        assert_eq!(frames.len(), 23);
        frames.dedup();
        assert_eq!(frames, [0, 1, 2, 3]);
    }

    #[test]
    fn a_burst_grows_evenly_and_the_players_own_weaken_fast() {
        // Fully to the right, so that how far pixels move tells the opacity.
        let (texture, circle) = picture(|_, _| [255, 128, 0, 255]);
        let map = |eased, age| {
            let mut effects = Effects::default();
            effects.burst(vec2(100.0, 90.0), 0.4, (8.0, 24.0), 1.0);
            let burst = &mut effects.bursts[0];
            assert_eq!(burst.age, DELTA);
            (burst.eased, burst.age) = (eased, age);
            let mut map = DisplacementMap::default();
            map.stamp(&texture, &circle, burst, (0, 0));
            map
        };
        let width = |map: &DisplacementMap| {
            let row = &map.0[90 * WIDTH..91 * WIDTH];
            row.iter().filter(|pixel| pixel[0] != 127).count()
        };
        // Three quarters of the picture are stored.
        assert_eq!(width(&map(false, 0.0)), 12);
        assert_eq!(width(&map(false, 0.2)), 24);
        assert_eq!(width(&map(true, 0.2)), 24);
        let middle = |map: DisplacementMap| map.0[90 * WIDTH + 100][0];
        assert_eq!(middle(map(false, 0.0)), 255);
        assert_eq!(middle(map(false, 0.2)), 191);
        assert_eq!(middle(map(true, 0.2)), 159);
        assert_eq!(width(&map(false, 0.4)), 0);
    }

    #[test]
    fn a_ripple_shifts_pixels_apart_and_stops_at_the_edges() {
        // Its left half looks to the right and its right half to the left.
        let (texture, circle) = picture(|x, _| match x < 6 {
            true => [255, 127, 0, 255],
            false => [0, 127, 0, 255],
        });
        let mut effects = Effects::default();
        effects.burst(vec2(100.0, 90.0), 1.0, (8.0, 8.0), 1.0);
        effects.bursts[0].age = 0.0;
        let warped = |effects: &Effects, view, still: Option<Rect>| {
            let mut map = DisplacementMap::default();
            map.stamp(&texture, &circle, &effects.bursts[0], view);
            if let Some(area) = still {
                map.clear(area, view);
            }
            let mut pixels = numbered();
            map.warp(&mut pixels);
            pixels
        };
        let pixels = warped(&effects, (0, 0), None);
        let from = |pixels: &[[u8; 4]], x: usize, y: usize| {
            let [column, row, ..] = pixels[y * WIDTH + x];
            (i32::from(column) - x as i32, i32::from(row) - y as i32)
        };
        // The furthest shift is 14 pixels, 4.4 % of the view.
        assert_eq!(from(&pixels, 95, 90), (14, 0));
        assert_eq!(from(&pixels, 105, 90), (-14, 0));
        let moved = |pixels: &[[u8; 4]]| {
            let all = numbered();
            all.iter().zip(pixels).filter(|(a, b)| a != b).count()
        };
        assert!(moved(&pixels) <= 12 * 12);
        // The view's left edge is where it stops.
        let pixels = warped(&effects, (95, 0), None);
        assert_eq!(from(&pixels, 8, 90), (-8, 0));

        // A fake wall covers it, and a dream block's edge cuts it off.
        let wall = Rect::new(0, 0, 100, 180);
        let covered = warped(&effects, (0, 0), Some(wall));
        assert_eq!(from(&covered, 95, 90), (0, 0));
        assert_eq!(from(&covered, 105, 90), (-14, 0));
        effects.bursts.clear();
        effects.dream_burst(vec2(100.0, 90.0), Rect::new(60, 60, 40, 60));
        effects.bursts[0].age = 0.06;
        let mut map = DisplacementMap::default();
        map.stamp(&texture, &circle, &effects.bursts[0], (0, 0));
        assert_ne!(map.0[90 * WIDTH + 101], DisplacementMap::STILL);
        assert_eq!(map.0[90 * WIDTH + 102], DisplacementMap::STILL);
    }

    #[test]
    fn dream_wipe_samples_each_circle_from_the_live_level_stream() {
        let mut effects = Effects::default();
        let mut level = Random::new(37);
        level.next();
        let mut expected = level.clone();
        effects.start_opening(Opening::Chapter(2), &mut level);
        let circles = &effects.opening.as_ref().unwrap().circles;
        assert_eq!(circles.len(), 17 * 10);
        for (i, circle) in circles.iter().enumerate() {
            let column = (i / 10) as f32;
            let row = (i % 10) as f32;
            let x = (column - 1.0 + 0.2 + expected.next_f32() * 0.6) * 128.0;
            let y = (row - 1.0 + 0.2 + expected.next_f32() * 0.6) * 135.0;
            let delay = expected.next_f32() * 0.05 + (15.0 - column) * 0.018;
            assert_eq!(circle.position, vec2(x, y));
            assert_eq!(circle.delay, delay);
        }
        assert_eq!(level.next(), expected.next());
    }

    #[test]
    fn drop_wipe_samples_only_its_ten_meetings() {
        let mut effects = Effects::default();
        let mut level = Random::new(19);
        let mut expected = level.clone();
        effects.start_opening(Opening::Chapter(5), &mut level);
        let meetings: [f32; 10] = std::array::from_fn(|_| 0.05 + expected.next_f32() * 0.9);
        assert_eq!(effects.opening.as_ref().unwrap().meetings, meetings);
        assert_eq!(level.next(), expected.next());
    }

    #[test]
    fn fixed_summit_openings_leave_the_level_stream_alone() {
        let mut effects = Effects::default();
        let mut level = Random::new(7);
        let mut expected = level.clone();
        effects.start_opening(Opening::Mountain, &mut level);
        for chapter in [1, 3, 4, 7] {
            effects.start_opening(Opening::Chapter(chapter), &mut level);
        }
        assert_eq!(level.next(), expected.next());
    }

    #[test]
    fn effects_randomness_never_consumes_an_external_stream() {
        let level_random = Random::new(1);
        let before = format!("{level_random:?}");
        let mut effects = Effects::default();
        let own_before = format!("{:?}", effects.random);
        effects.open_from_white(Opening::Chapter(2));
        effects.open_from_white(Opening::Chapter(5));
        effects.dash(
            vec2(10.0, 10.0),
            vec2(10.0, 10.0),
            vec2(1.0, 0.0),
            false,
            false,
            false,
        );
        effects.particles(
            Kind::Dust,
            12,
            vec2(0.0, 0.0),
            vec2(4.0, 4.0),
            None,
        );
        effects.shards([1, 2, 3], &[(vec2(0.0, 0.0), 0.5)]);
        effects.advance(DELTA);
        let mut frame = Frame::default();
        effects.draw_back(&mut frame, (0, 0));
        effects.draw_front(&mut frame, (0, 0));
        effects.draw_opening(&mut frame, 0.25);
        assert_eq!(format!("{level_random:?}"), before);
        assert_ne!(format!("{:?}", effects.random), own_before);
    }

    #[test]
    fn opening_wipe_is_a_shape_and_clears_by_the_end() {
        let mut effects = Effects::default();
        effects.open_from_white(Opening::Mountain);
        let mut frame = Frame::default();
        effects.draw_opening(&mut frame, 0.0);
        assert!(frame.pixels.iter().all(|pixel| *pixel == WHITE));
        // Level.Render redraws the room underneath the wipe every frame.
        frame.clear([0, 0, 0, 255]);
        effects.draw_opening(&mut frame, 0.25);
        assert_eq!(frame.pixels[135 * WIDTH + WIDTH / 2], [0, 0, 0, 255]);
        assert_eq!(frame.pixels[135 * WIDTH], WHITE);
        let white = frame.pixels.iter().filter(|pixel| **pixel == WHITE).count();
        assert!(white > 0 && white < WIDTH * HEIGHT);
        frame.clear([0, 0, 0, 255]);
        effects.draw_opening(&mut frame, 1.0);
        assert!(frame.pixels.iter().all(|pixel| *pixel == [0, 0, 0, 255]));
        effects.open_from_white(Opening::Chapter(1));
        let mut frame = Frame::default();
        effects.draw_opening(&mut frame, 0.5);
        let white = frame.pixels.iter().filter(|pixel| **pixel == WHITE).count();
        assert!(white > 0 && white < WIDTH * HEIGHT);
        effects.open_from_white(Opening::Chapter(2));
        let mut a = Frame::default();
        effects.draw_opening(&mut a, 0.25);
        let mut again = Effects::default();
        again.open_from_white(Opening::Chapter(2));
        let mut b = Frame::default();
        again.draw_opening(&mut b, 0.25);
        assert_eq!(a.hash(), b.hash());
    }
}
