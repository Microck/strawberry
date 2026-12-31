//! Reflection's story: Granny at the lake, the campfire and the climb through
//! the dream, the breathing with the feather, the long fall, the chase after
//! Badeline and her attacks, the hug that gives the second dash, and the end.
//!
//! [`Reflection`] is the story of one room. Make a new one with
//! [`Reflection::load`] whenever a room loads, after the room's terrain is in
//! its [`World`] and before anything asks what is solid there. Call
//! [`Reflection::before_player`] and [`Reflection::update`] around the player
//! turn, except on the ticks that [`Effect::Freeze`] takes away.
//!
//! The level keeps the player, camera, sound and save, and does what each
//! [`Action`] says, in order. It also asks, every tick:
//!
//! - [`Reflection::directs_player`]: while true, do not call `Player::update`
//!   or apply room edges. [`Action::PosePlayer`] places the player instead.
//! - [`Reflection::follows_camera`]: while the player is directed, the camera
//!   follows them only when this is true.
//! - [`Reflection::skipping`]: while true, nothing else in the level moves.
//! - [`Reflection::time_rate`]: how fast the next tick runs.
//! - [`Reflection::camera_lock`]: Badeline holds the camera back in a fight.
//! - [`Reflection::in_cutscene`]: the pause menu offers a skip, not a retry.
//! - [`Reflection::can_talk`]: a press of Talk must not also dash or jump.
//!
//! Badeline's attacks are not only in this chapter's own rooms: load this for
//! its B-Side and C-Side too. This module owns the solids of `starJumpBlock`,
//! `finalBossFallingBlock`, `finalBossMovingBlock` and `plateau`, and the
//! `badelineBoost` that throws the player up without a further stop.
//!
//! As in Old Site, `async` functions that [`resume`] steps once a tick stand in
//! for the original's coroutines, so that each takes as many frames. Entities
//! update in the original's order: what is deeper than the player first, then
//! the player, then the rest. After a respawn Badeline comes before the player;
//! after a walk from one room to the next she comes after.

use std::cell::{Cell, RefCell, RefMut};
use std::collections::HashSet;
use std::f32::consts::{FRAC_PI_2, PI, TAU};
use std::future::{Future, poll_fn};
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context, Poll, Waker};

use crate::motion::Tour;
use crate::dialog::{
    self, Color, Host, Language, Layout, Metrics, Portrait, SaveField, Text, Textbox,
};
use crate::entities::Effect;
use crate::maps::{self, Entity, Map, Point, Room};
use crate::player::{Facing, Player, State, Vec2, vec2};
use crate::prologue::{Portraits, Pose, Zoom};
use crate::runtime::{Routine, DELTA, calc};
use crate::save::{AreaMode, SaveData};
use crate::solids::{Actor, Axis, PlatformId, Rect, World};
use crate::triggers::{Event, Prompt};

/// The player has seen their reflection in the lake.
pub const REFLECTION_FLAG: &str = "reflection";
/// The talk at the campfire is over. The dream begins.
pub const CAMPFIRE_FLAG: &str = "campfire_chat";
/// The plateau has broken off.
pub const PLATEAU_FLAG: &str = "plateau_2";
pub const BOSS_INTRO_FLAG: &str = "boss_intro";
pub const BOSS_MID_FLAG: &str = "boss_mid";
/// Madeline and Badeline are one. The player has two dashes.
pub const CONNECTION_FLAG: &str = "badeline_connection";
/// Backgrounds of the campfire scene, before and after the fire is lit.
const DUSK_FLAG: &str = "duskbg";
const STARS_FLAG: &str = "starsbg";
const GRANNY_FLAG: &str = "granny_";

/// Where the fall from the sky ends, below the clouds.
pub const FALL_ROOM: &str = "04";
/// Where the fall ends when it is skipped: the lake.
pub const LAKE_ROOM: &str = "00";

const MAIN_MUSIC: &str = "event:/music/lvl6/main";
const FIGHT_MUSIC: &str = "event:/music/lvl6/badeline_fight";
const GLITCH_MUSIC: &str = "event:/music/lvl6/badeline_glitch";
const HUG_MUSIC: &str = "event:/music/lvl6/badeline_acoustic";

const WALK_SPEED: f32 = 64.0;

// ---------------------------------------------------------------------------
// What goes in and out
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq)]
enum Line {
    Lake,
    Granny,
    GrannyB,
    GrannyC,
    Campfire,
    Dreaming,
    WatchOut,
    BossStart,
    BossMiddle,
    BossEnding,
    Ending,
}

/// Dialog keys, in the order of [`Line`].
const LINES: [&str; 11] = [
    "CH6_REFLECT_AFTER",
    "ch6_oldlady",
    "ch6_oldlady_b",
    "ch6_oldlady_c",
    "ch6_theo_intro",
    "ch6_dreaming",
    "ch6_theo_watchout",
    "ch6_boss_start",
    "ch6_boss_middle",
    "ch6_boss_ending",
    "ch6_ending",
];

/// What the player can say to Theo at the campfire.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Question {
    OutFor,
    Temple,
    Explain,
    ThankYou,
    Why,
    Depression,
    Defense,
    Vacation,
    Trust,
    Family,
    Grandpa,
    Tips,
    Selfie,
    Sleep,
    SleepConfirm,
    SleepCancel,
}

/// The ends of dialog keys, in the order of [`Question`].
const QUESTIONS: [&str; 16] = [
    "outfor",
    "temple",
    "explain",
    "thankyou",
    "why",
    "depression",
    "defense",
    "vacation",
    "trust",
    "family",
    "grandpa",
    "tips",
    "selfie",
    "sleep",
    "sleep_confirm",
    "sleep_cancel",
];

/// The chapter's words in the player's language, laid out once.
pub struct Texts {
    lines: Vec<Text>,
    asks: Vec<Text>,
    answers: Vec<Text>,
}

impl Texts {
    /// `metrics` and `line_height` are those of the language's font.
    pub fn new(
        language: &Language,
        metrics: &dyn Metrics,
        line_height: i32,
        save: Option<SaveField<'_>>,
    ) -> dialog::Result<Texts> {
        let parse = |key: &str, max_line_width, lines_per_page, start_fade| {
            let layout = Layout {
                language,
                metrics,
                max_line_width,
                lines_per_page,
                start_fade,
                color: Color::LIGHT_GRAY,
                save,
                // Only `{%}` text draws from this, and the chapter has none.
                random: &mut |_| 0,
            };
            Text::parse(language.get(key), layout)
        };
        let (lines, width) = Textbox::page_size(line_height);
        let say = |key: &str| parse(key, width, Some(lines), 0.0);
        Ok(Texts {
            lines: LINES
                .iter()
                .map(|key| say(key))
                .collect::<dialog::Result<_>>()?,
            asks: QUESTIONS
                .iter()
                .map(|id| parse(&format!("ch6_theo_ask_{id}"), 1828, None, 1.0))
                .collect::<dialog::Result<_>>()?,
            answers: QUESTIONS
                .iter()
                .map(|id| say(&format!("ch6_theo_say_{id}")))
                .collect::<dialog::Result<_>>()?,
        })
    }

    /// What the player says at the campfire. Draw it at 0.7 of its size, beside
    /// the portrait that it starts with.
    pub fn ask(&self, question: Question) -> &Text {
        &self.asks[question as usize]
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Input<'a> {
    /// Confirm or cancel went down this tick.
    pub confirm: bool,
    pub cancel: bool,
    /// Talk went down this tick.
    pub talk: bool,
    /// Up or down in a menu went down this tick.
    pub up: bool,
    pub down: bool,
    /// Jump or dash is held, or the stick points up: the feather rises.
    pub pull_up: bool,
    /// Top left of the view, after this tick's move.
    pub camera: Point,
    /// The level's own camera offset.
    pub camera_offset: Point,
    /// Seconds that the level has run, across rooms, counting this tick.
    pub clock: f32,
    /// The assist that keeps Badeline's attacks from killing.
    pub invincible: bool,
    /// The event of the session's music.
    pub music: &'a str,
    /// Opacity of the `finalBossStarfield` background.
    pub starfield: f32,
    /// Opacity of the `northernLights` background.
    pub northern_lights: f32,
}

/// How the player comes into the room.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Arrival {
    /// The room loads by itself: the chapter starts here, or the player comes
    /// back from a death.
    Load { at: (i32, i32), respawning: bool },
    /// Falls out of the sky, as after [`Action::FallFromSky`]. `at` is where
    /// the level puts the player, just above the room.
    Fall { at: (i32, i32) },
    /// Goes on with a fall from the room above. The state is what
    /// [`Reflection::falling`] last said there.
    Falling { at: (i32, i32), fall: Falling },
    /// Walks over from another room, and is here as this one loads.
    Walk { at: (i32, i32) },
}

/// A fall that passes from room to room.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Falling {
    speed: Vec2,
    phase: FallPhase,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum FallPhase {
    /// Hangs in the air for two seconds.
    Hangs(f32),
    Drops,
    /// In the water, for this long.
    Lands(f32),
}

/// A sound that something later changes or stops. One of each plays. Stop them
/// all when the room goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Voice {
    BossCharge,
    BossLaser,
    BadelineCries,
    Campfire,
    PlateauRumble,
    HugPicture,
}

/// The original's particle types.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Particle {
    /// `FinalBoss.P_Burst`
    BossBurst,
    /// `Player.P_DashB`
    BossMoves,
    /// `FinalBossShot.P_Trail`, in front of everything.
    ShotTrail,
    /// `FinalBossBeam.P_Dissipate`, in front of everything.
    BeamDissipates,
    /// `FinalBossMovingBlock.P_Stop` and `P_Break`
    BlockStops,
    BlockBreaks,
    /// `Payphone.P_Snow` and `P_SnowB`, in front of everything.
    Snow,
    SnowB,
    /// `NPC01_Theo.P_YOLO`
    TheoWakes,
    /// `BadelineOldsite.P_Vanish`
    Vanish,
    /// `Player.P_Split`
    Split,
}

/// Something for the level to do.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// Sounds, screen shake, freezes, flags, moved solids and deaths, as for
    /// entities.
    Effect(Effect),
    /// The scene has the player here. `Reflection::player_place` adds a part of
    /// a pixel for drawing.
    PosePlayer(Pose),
    /// The part of a pixel that the player has yet to move, as a scene lets go of
    /// them.
    SetRemainder(Vec2),
    /// The long fall has let the player go: `Player::update_swim_state`.
    FeelWater,
    StartDummy,
    EndDummy,
    PlacePlayer((i32, i32)),
    FacePlayer(Facing),
    PlayerAnimation(Option<&'static str>),
    MoveNaively(Vec2),
    WalkPlayer(Facing, f32),
    EndDummyWalk(Facing, Option<i32>),
    WakePlayer,
    StartAttract(Vec2),
    PushPlayer(Facing),
    /// `Player::summit_launch`
    LaunchPlayer {
        x: f32,
    },
    SetDashes(i32),
    /// `Player::use_refill` without its dash count: full stamina.
    RefillStamina,
    /// Give the session's inventory this many dashes.
    SetInventoryDashes(i32),
    /// Show frame `0` of the player's `spin` as this one, while it plays.
    SetPlayerFrame(i32),
    /// Put the view's top left corner here.
    MoveCamera(Point),
    /// Put the view at once where it would follow the player to, camera
    /// triggers included.
    CenterCamera,
    SetCameraOffset(Point),
    StartSound {
        voice: Voice,
        event: &'static str,
        at: Point,
    },
    SetSoundParameter {
        voice: Voice,
        name: &'static str,
        value: f32,
    },
    /// Let the shot go: set `end` to 1. If the sound has ended, start this
    /// event over with `end` at 1.
    FinishSound {
        voice: Voice,
        event: &'static str,
        at: Point,
    },
    /// Harmless if it has ended.
    StopSound(Voice),
    /// Badeline breaks the first dash block within `radius`, as a dash would.
    SmashDashBlock {
        center: Point,
        radius: f32,
    },
    /// Change the music, or stop it, without telling the session.
    PlayMusic(Option<&'static str>),
    /// Give the session this music, or none, and play what the session says.
    SetMusic(Option<&'static str>),
    /// Set a parameter of the session's music, and apply it.
    SetMusicParameter(&'static str, f32),
    /// Set a parameter of the music that plays, without telling the session.
    SetPlayingMusicParameter(&'static str, f32),
    SetAmbienceParameter(&'static str, f32),
    /// Badeline speaks in a small textbox, which does not stop the game.
    Remark(&'static str),
    ClearFlag(&'static str),
    /// Whether the session is `dreaming`.
    SetDreaming(bool),
    /// Bloom on top of the chapter's own, which the session keeps.
    SetBloom(f32),
    /// Set the bloom itself, for the moment.
    SnapBloom(f32),
    SetColorGrade(Option<&'static str>),
    /// Opacity of the `finalBossStarfield` background.
    SetStarfield(f32),
    /// Opacity of the `northernLights` background, and how far down it is.
    SetNorthernLights {
        alpha: f32,
        offset: f32,
    },
    /// A flash over the whole screen at this opacity, and the player in front
    /// of it or not.
    Flash {
        alpha: f32,
        player_over: bool,
    },
    /// A ring that distorts the view, growing over `seconds`.
    Burst {
        at: Point,
        seconds: f32,
        radius: (f32, f32),
        strength: f32,
    },
    /// Emit `count` particles within `spread` of `at`, on both sides. Without
    /// an `angle` they take their type's own.
    Particles {
        kind: Particle,
        count: u32,
        at: Point,
        spread: Point,
        angle: Option<f32>,
    },
    /// Leave an afterimage in the colour of the player's hair.
    Trail(Trail),
    /// This solid is gone from the world. Remove what sticks to it. With
    /// `debris`, it falls apart, away from that point.
    BlockGone {
        id: PlatformId,
        area: Rect,
        debris: Option<Point>,
    },
    /// Destroy the crystal spinners that touch this box, or all of them. If
    /// `shakes`, any that breaks also shakes the screen, and freezes the game
    /// for 0.01 seconds.
    DestroySpinners {
        within: Option<Rect>,
        shakes: bool,
    },
    /// Put a feather that comes back after use here.
    AddFeather(Point),
    RemoveFeathers,
    /// Remove every one-way platform.
    RemoveOneWays,
    /// Call `SaveData::complete_area`. The chapter goes on for now.
    CompleteArea,
    /// Load [`LAKE_ROOM`] with [`Arrival::Load`] at the spawn point nearest its
    /// bottom left corner, and its music `event:/music/lvl6/main`. The player
    /// is up at once.
    LoadLake,
    /// Show the fall from the mountain in the overworld. After it, stop the
    /// ambience, load [`FALL_ROOM`] with [`Arrival::Fall`] at the spawn point
    /// nearest the middle of its top, and fade in from black over two seconds.
    FallFromSky,
    /// The chapter is over. Close in on the player, 20 pixels above their
    /// middle, and show the chapter's end. After a skip the screen is black
    /// already, so go at once.
    LeaveChapter {
        skipped: bool,
    },
}

/// What leaves an afterimage.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trail {
    Boss,
    Double,
    Player,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cutscene {
    Lake,
    Granny,
    Campfire,
    StarJump,
    Fall,
    BossIntro,
    BossMiddle,
    Hug,
    Ending,
}

// ---------------------------------------------------------------------------
// Coroutines
// ---------------------------------------------------------------------------

type Script = Pin<Box<dyn Routine>>;

/// Runs a script up to its next [`frame`]. Returns true once it has ended.
/// Nothing ever wakes a script; being stepped each tick is all it waits for.
fn resume(script: &mut Script) -> bool {
    let mut context = Context::from_waker(Waker::noop());
    script.as_mut().poll(&mut context).is_ready()
}

/// `yield return null`: gives up the rest of this tick.
fn frame() -> impl Future<Output = ()> {
    let mut yielded = false;
    poll_fn(move |_| {
        if std::mem::replace(&mut yielded, true) {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    })
}

/// `yield return routine`: entering and leaving it cost a frame each.
async fn nested(routine: impl Future<Output = ()>) {
    frame().await;
    routine.await;
    frame().await;
}

fn approach(value: f32, target: f32, step: f32) -> f32 {
    if value > target {
        (value - step).max(target)
    } else {
        (value + step).min(target)
    }
}

/// Moves `from` straight towards `to` by at most `step`.
fn approach_point(from: Point, to: Point, step: f32) -> Point {
    let away = sub(to, from);
    if step == 0.0 || from == to {
        from
    } else if length(away) < step {
        to
    } else {
        add(from, scale(normal(away), step))
    }
}

fn point(x: f32, y: f32) -> Point {
    Point { x, y }
}

fn add(a: Point, b: Point) -> Point {
    point(a.x + b.x, a.y + b.y)
}

fn sub(a: Point, b: Point) -> Point {
    point(a.x - b.x, a.y - b.y)
}

fn scale(a: Point, by: f32) -> Point {
    point(a.x * by, a.y * by)
}

fn dot(a: Point, b: Point) -> f32 {
    a.x * b.x + a.y * b.y
}

fn length(a: Point) -> f32 {
    f64::from(dot(a, a)).sqrt() as f32
}

/// The game's `SafeNormalize`: nothing has no direction.
fn normal(a: Point) -> Point {
    if a == Point::default() {
        a
    } else {
        scale(a, 1.0 / length(a))
    }
}

/// A quarter turn clockwise on the screen.
fn across(a: Point) -> Point {
    point(-a.y, a.x)
}

fn angle_of(a: Point) -> f32 {
    f64::from(a.y).atan2(f64::from(a.x)) as f32
}

fn sin(angle: f32) -> f32 {
    f64::from(angle).sin() as f32
}

fn towards(angle: f32, distance: f32) -> Point {
    let angle = f64::from(angle);
    scale(point(angle.cos() as f32, angle.sin() as f32), distance)
}

fn lerp(from: f32, to: f32, amount: f32) -> f32 {
    from + (to - from) * amount
}

fn lerp_point(from: Point, to: Point, amount: f32) -> Point {
    point(lerp(from.x, to.x, amount), lerp(from.y, to.y, amount))
}

/// Where `value` lies between `from` and `to`, moved to between `a` and `b`.
fn clamped_map(value: f32, from: f32, to: f32, a: f32, b: f32) -> f32 {
    ((value - from) / (to - from)).clamp(0.0, 1.0) * (b - a) + a
}

fn cube_in(t: f32) -> f32 {
    t * t * t
}

fn cube_out(t: f32) -> f32 {
    1.0 - cube_in(1.0 - t)
}

fn cube_in_out(t: f32) -> f32 {
    if t <= 0.5 {
        cube_in(t * 2.0) / 2.0
    } else {
        cube_out(t * 2.0 - 1.0) / 2.0 + 0.5
    }
}

fn quad_out(t: f32) -> f32 {
    1.0 - (1.0 - t) * (1.0 - t)
}

fn sine_in_out(t: f32) -> f32 {
    -(f64::from(PI * t).cos() as f32) / 2.0 + 0.5
}

/// The game's `Math.Sign`, which unlike `signum` has a zero.
fn sign(value: f32) -> i32 {
    i32::from(value > 0.0) - i32::from(value < 0.0)
}

fn facing(side: i32) -> Facing {
    if side < 0 {
        Facing::Left
    } else {
        Facing::Right
    }
}

/// Jitter that the original draws from a generator seeded by the clock. A
/// fixed seed keeps replays exact. This is xorshift.
#[derive(Clone)]
struct Random(u32);

impl Random {
    /// From 0 to 1.
    fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        (self.0 >> 8) as f32 / (1 << 24) as f32
    }

    fn range(&mut self, from: f32, to: f32) -> f32 {
        lerp(from, to, self.next())
    }
}

/// The game's `SineWave`, in radians.
#[derive(Clone, Copy, Default)]
struct Sine {
    counter: f32,
}

impl Sine {
    fn update(&mut self, frequency: f32, delta: f32) {
        // Mono works in doubles between one stored float and the next, and over
        // minutes that shows.
        let step = f64::from(TAU) * f64::from(frequency) * f64::from(delta);
        let next = (f64::from(self.counter) + step) as f32;
        let turns = f64::from(PI) * 8.0;
        self.counter = ((f64::from(next) + turns) % turns) as f32;
    }

    fn value(self) -> f32 {
        sin(self.counter)
    }

    fn over_two(self) -> f32 {
        sin(self.counter / 2.0)
    }
}

/// The game's `Wiggler`: a wave that dies down over `seconds`.
#[derive(Clone, Copy)]
struct Wiggle {
    seconds: f32,
    frequency: f32,
    left: f32,
    angle: f32,
    value: f32,
}

impl Wiggle {
    fn new(seconds: f32, frequency: f32) -> Wiggle {
        Wiggle {
            seconds,
            frequency,
            left: 0.0,
            angle: 0.0,
            value: 0.0,
        }
    }

    fn start(&mut self) {
        (self.left, self.angle, self.value) = (1.0, 0.0, 1.0);
    }

    fn update(&mut self, delta: f32) {
        if self.left <= 0.0 {
            return;
        }
        self.angle += TAU * self.frequency * delta;
        self.left = (self.left - delta / self.seconds).max(0.0);
        self.value = f64::from(self.angle).cos() as f32 * self.left;
    }
}

// ---------------------------------------------------------------------------
// Sprites
// ---------------------------------------------------------------------------

/// One animation from `Sprites.xml`.
struct Clip {
    /// Atlas images, without the frame number.
    path: &'static str,
    delay: f32,
    frames: &'static [usize],
    /// What follows. Without it, the last image stays.
    next: Option<&'static Clip>,
}

/// `N` frame numbers in a row.
const fn run<const N: usize>(first: usize) -> [usize; N] {
    let mut frames = [first; N];
    let mut index = 0;
    while index < N {
        frames[index] += index;
        index += 1;
    }
    frames
}

macro_rules! clips {
    ($($name:ident: $path:literal, $delay:literal, $frames:expr $(=> $next:ident)?;)*) => {
        $(static $name: Clip = Clip {
            path: $path,
            delay: $delay,
            frames: &$frames,
            next: clips!(@next $($next)?),
        };)*
    };
    (@next) => { None };
    (@next $next:ident) => { Some(&$next) };
}

clips! {
    BOSS_IDLE: "characters/badelineBoss/boss", 0.06, run::<24>(0) => BOSS_IDLE;
    BOSS_CHARGE: "characters/badelineBoss/boss", 0.06, run::<6>(24) => BOSS_CHARGED;
    BOSS_CHARGED: "characters/badelineBoss/boss", 0.06, run::<7>(30) => BOSS_CHARGED;
    BOSS_SHOOT: "characters/badelineBoss/boss", 0.06, run::<6>(40) => BOSS_IDLE;
    BOSS_BEAM_BEGIN: "characters/badelineBoss/charge", 0.06, run::<18>(0) => BOSS_BEAM_AIM;
    BOSS_BEAM_AIM: "characters/badelineBoss/charge", 0.06, run::<11>(18) => BOSS_BEAM_AIM;
    BOSS_BEAM_LOCK: "characters/badelineBoss/charge", 0.06, run::<11>(29) => BOSS_BEAM_LOCK;
    BOSS_BEAM_FIRE: "characters/badelineBoss/charge", 0.06, run::<6>(40) => BOSS_IDLE;
    BOSS_HIT: "characters/badelineBoss/hit", 0.06, run::<10>(0) => BOSS_STAR;
    BOSS_STAR: "characters/badelineBoss/hit", 0.06, run::<6>(10) => BOSS_STAR;
    BOSS_RECOVER: "characters/badelineBoss/hit", 0.06, run::<4>(16) => BOSS_IDLE;
    BOSS_SCARED: "characters/badelineBoss/scared", 0.06, run::<20>(0) => BOSS_SCARED;
    BOSS_CALMING: "characters/badelineBoss/scared", 0.1, run::<10>(20) => BOSS_CALM;
    BOSS_CALM: "characters/badelineBoss/scared", 0.06, [30] => BOSS_CALM;

    SHOT_CHARGE: "characters/badelineBoss/projectile", 0.06, run::<4>(0) => SHOT_LOOP;
    SHOT_LOOP: "characters/badelineBoss/projectile", 0.06, run::<9>(4) => SHOT_LOOP;
    BEAM_CHARGE: "characters/badelineBoss/beam", 0.06, run::<14>(0) => BEAM_CHARGE;
    BEAM_LOCK: "characters/badelineBoss/beam", 0.03, run::<12>(14);
    BEAM_SHOOT: "characters/badelineBoss/beam", 0.04, run::<11>(26);

    THEO_IDLE: "characters/theo/theo", 0.1, run::<10>(0) => THEO_IDLE;
    THEO_SLEEP: "characters/theo/theo", 0.1, run::<6>(183);
    THEO_WAKE: "characters/theo/theo", 0.1, [188, 187, 186, 185, 184, 183, 182];
    THEO_SELFIE: "characters/theo/theo", 0.1, run::<16>(124) => THEO_IDLE;
    THEO_RUN: "characters/theo/run", 0.08, run::<8>(0) => THEO_RUN;
    THEO_TIRED: "characters/theo/tired", 0.15, run::<6>(0) => THEO_TIRED;
    THEO_ALERT: "characters/theo/alert", 0.08, run::<9>(0);
    THEO_YOLO: "characters/theo/theo", 0.1, run::<4>(10);
    THEO_YOLO_END: "characters/theo/theo", 0.1, run::<5>(13) => THEO_IDLE;

    GRANNY_IDLE: "characters/oldlady/idle", 0.15, run::<12>(0) => GRANNY_IDLE;
    GRANNY_WALK: "characters/oldlady/walk", 0.1, run::<8>(0) => GRANNY_WALK;
    GRANNY_LAUGH: "characters/oldlady/laugh", 0.1, run::<4>(0) => GRANNY_LAUGH;
    HA: "characters/oldlady/ha", 0.15, [0, 1, 0, 1, 0, 1, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9];

    FIRE_IDLE: "objects/campfire/fire", 0.1, [0];
    FIRE_BURN: "objects/campfire/fire", 0.09, run::<9>(7) => FIRE_BURN;
    FIRE_DREAM: "objects/campfire/dream", 0.09, run::<9>(0) => FIRE_DREAM;

    LEVEL_UP: "characters/player/levelup", 0.06, run::<27>(0);
}

/// A [`Clip`] being played.
#[derive(Clone)]
struct Animation {
    clip: &'static Clip,
    frame: usize,
    timer: f32,
    done: bool,
}

impl Animation {
    fn new(clip: &'static Clip) -> Animation {
        Animation {
            clip,
            frame: 0,
            timer: 0.0,
            done: false,
        }
    }

    /// Lies on the last image of a clip.
    fn ended(clip: &'static Clip) -> Animation {
        Animation {
            frame: clip.frames.len() - 1,
            done: true,
            ..Animation::new(clip)
        }
    }

    fn plays(&self, clip: &'static Clip) -> bool {
        std::ptr::eq(self.clip, clip) && !self.done
    }

    /// Goes on if the clip already plays.
    fn play(&mut self, clip: &'static Clip) {
        if !self.plays(clip) {
            *self = Animation::new(clip);
        }
    }

    /// Returns whether the image changed.
    fn update(&mut self, delta: f32) -> bool {
        if self.done {
            return false;
        }
        self.timer += delta;
        if self.timer < self.clip.delay {
            return false;
        }
        self.timer -= self.clip.delay;
        self.frame += 1;
        if self.frame == self.clip.frames.len() {
            if let Some(next) = self.clip.next {
                self.clip = next;
                self.frame = 0;
            } else {
                self.frame -= 1;
                self.done = true;
            }
        }
        true
    }

    fn image(&self) -> (&'static str, usize) {
        (self.clip.path, self.clip.frames[self.frame])
    }
}

/// What a sprite of the player's kind plays. The level animates and draws it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Moves {
    /// An animation of the `badeline` sprite in `Sprites.xml`.
    pub animation: &'static str,
    /// Goes up whenever the animation starts over.
    pub starts: u32,
}

impl Moves {
    fn new(animation: &'static str) -> Moves {
        Moves {
            animation,
            starts: 0,
        }
    }

    fn play(&mut self, animation: &'static str) {
        if self.animation != animation {
            *self = Moves {
                animation,
                starts: self.starts + 1,
            };
        }
    }
}

// ---------------------------------------------------------------------------
// The player as a puppet
// ---------------------------------------------------------------------------

/// The player while a scene moves them.
#[derive(Clone)]
struct Puppet {
    actor: Actor,
    /// Part of a pixel that a scene places the player at, on top of the whole
    /// ones that the actor stands on.
    fraction: Point,
    speed: Vec2,
    facing: Facing,
    /// None before its first move, while the player's own sprite goes on.
    animation: Option<&'static str>,
    /// Walking somewhere, which turns friction off.
    walking: bool,
    /// Picks animations by itself.
    animates: bool,
    falls: bool,
    moves: Mover,
}

/// What moves a puppet each tick.
#[derive(Clone, Copy, PartialEq)]
enum Mover {
    /// `StDummy`: walks, falls and stops.
    Dummy,
    /// `StReflectionFall`: falls at this speed, once it has one.
    Fall,
}

impl Puppet {
    fn new(body: &Body) -> Puppet {
        // The original stands a ducking player up.
        let mut actor = Actor::new(standing((body.x as i32, body.y as i32)));
        actor.remainder = [body.remainder.x, body.remainder.y];
        Puppet {
            actor,
            fraction: Point::default(),
            speed: body.speed,
            facing: body.facing,
            animation: None,
            walking: false,
            animates: true,
            falls: true,
            moves: Mover::Dummy,
        }
    }

    fn position(&self) -> (i32, i32) {
        (self.actor.rect.x + 4, self.actor.rect.bottom())
    }

    fn exact(&self) -> Point {
        let (x, y) = self.position();
        let [dx, dy] = self.actor.remainder;
        point(x as f32 + dx, y as f32 + dy)
    }

    /// Where the player is drawn.
    fn place(&self) -> Point {
        let (x, y) = self.position();
        add(point(x as f32, y as f32), self.fraction)
    }

    /// Sets the position itself, and leaves what was still owed.
    fn put(&mut self, to: Point) {
        let whole = (to.x.floor(), to.y.floor());
        self.actor.rect = standing((whole.0 as i32, whole.1 as i32));
        self.fraction = point(to.x - whole.0, to.y - whole.1);
    }

    fn set_x(&mut self, x: i32) {
        self.actor.rect.x = x - 4;
        self.fraction.x = 0.0;
    }

    /// Where the scene leaves the player.
    fn last_actions(&self) -> impl Iterator<Item = Action> {
        let [x, y] = self.actor.remainder;
        let pose = self.pose().map(Action::PosePlayer);
        pose.into_iter().chain([Action::SetRemainder(vec2(x, y))])
    }

    fn pose(&self) -> Option<Pose> {
        Some(Pose {
            position: self.position(),
            speed: self.speed,
            facing: self.facing,
            animation: self.animation?,
        })
    }

    fn update(&mut self, world: &World, on_ground: bool, delta: f32) {
        match self.moves {
            Mover::Dummy => self.move_dummy(on_ground, delta),
            Mover::Fall => {}
        }
        // A fall passes one-way platforms, and passes through nothing else.
        self.actor.ignores_one_ways = self.moves == Mover::Fall;
        let (x, y) = (self.speed.x * delta, self.speed.y * delta);
        if self.actor.move_by(world, Axis::X, x).is_some() {
            self.speed.x = 0.0;
        }
        if self.actor.move_by(world, Axis::Y, y).is_some() {
            self.speed.y = 0.0;
        }
    }

    fn move_dummy(&mut self, on_ground: bool, delta: f32) {
        if !on_ground && self.falls {
            self.speed.y = approach(self.speed.y, 160.0, 900.0 * delta);
        }
        if !self.walking {
            if self.speed.x.abs() > 90.0 {
                let limit = 90.0 * self.speed.x.signum();
                self.speed.x = approach(self.speed.x, limit, 2500.0 * delta);
            }
            self.speed.x = approach(self.speed.x, 0.0, 1000.0 * delta);
        }
        if self.animates {
            self.animation = Some(match (on_ground, self.speed.x == 0.0) {
                (true, true) => "idle",
                (true, false) => "walk",
                (false, _) if self.speed.y < 0.0 => "jumpSlow",
                (false, _) => "fallSlow",
            });
        }
    }
}

/// The standing player's hitbox, from the middle of the feet.
fn standing((x, y): (i32, i32)) -> Rect {
    Rect::new(x - 4, y - 11, 8, 11)
}

/// The player as the scripts see them, whoever moves them.
#[derive(Clone, Copy)]
struct Body {
    x: f32,
    y: f32,
    center: Point,
    hitbox: Rect,
    /// What Badeline can touch.
    hurtbox: Rect,
    facing: Facing,
    speed: Vec2,
    /// The part of a pixel not moved yet.
    remainder: Vec2,
    on_ground: bool,
    wall_left: bool,
    wall_right: bool,
    /// Free to walk, jump and talk.
    in_control: bool,
    flies: bool,
    at_attract_target: bool,
    dead: bool,
}

impl Body {
    fn wall(&self, side: i32) -> bool {
        if side < 0 {
            self.wall_left
        } else {
            self.wall_right
        }
    }

    fn position(&self) -> Point {
        point(self.x, self.y)
    }
}
// ---------------------------------------------------------------------------
// The cast
// ---------------------------------------------------------------------------

/// Badeline where a scene places her.
#[derive(Clone)]
pub struct Double {
    /// The middle of her feet.
    pub position: Point,
    /// How far to draw her from there, as she floats.
    pub offset: Point,
    /// Negative widths mirror her: she then faces left.
    pub scale: Point,
    pub moves: Moves,
    /// While she spins, which image of it to show.
    pub frame: Option<i32>,
    /// Opacity of the light she gives off.
    pub light: f32,
    /// Her fastest flight, and how quickly she gets there.
    speed: f32,
    accel: f32,
    floatness: f32,
    float_across: Point,
    wave: Sine,
    mood: Mood,
    /// Came this tick, so she starts to move on the next.
    fresh: bool,
}

impl Double {
    fn new(position: Point) -> Double {
        Double {
            position,
            offset: Point::default(),
            scale: point(-1.0, 1.0),
            moves: Moves::new("fallSlow"),
            frame: None,
            light: 1.0,
            speed: 120.0,
            accel: 240.0,
            floatness: 2.0,
            float_across: point(0.0, 1.0),
            wave: Sine::default(),
            mood: Mood::default(),
            fresh: true,
        }
    }

    /// The middle of her collider.
    fn center(&self) -> Point {
        point(self.position.x, self.position.y - 4.0)
    }

    fn update(&mut self, speaker: Option<&Portrait>, delta: f32) {
        self.mood.update(&mut self.moves, speaker, delta);
        self.scale.y = self.mood.swell();
        self.scale.x = self.scale.x.signum() * self.scale.y;
        self.wave.update(0.25, delta);
        self.offset = scale(self.float_across, self.wave.value() * self.floatness);
    }
}

/// Her face follows the textbox's strong moods, and then goes back.
#[derive(Clone, Default)]
struct Mood {
    before: Option<&'static str>,
    swell: Option<Wiggle>,
    is_off: bool,
}

impl Mood {
    fn update(&mut self, moves: &mut Moves, speaker: Option<&Portrait>, delta: f32) {
        let mood = speaker
            .filter(|it| {
                let name = it.sprite.as_deref().unwrap_or_default();
                !self.is_off && name.eq_ignore_ascii_case("badeline")
            })
            .and_then(|it| it.animation.as_deref())
            .and_then(|mood| match mood.to_ascii_lowercase().as_str() {
                "scoff" => Some("laugh"),
                "yell" | "freaka" | "freakb" | "freakc" => Some("angry"),
                _ => None,
            });
        if let Some(mood) = mood {
            if self.before.is_none() {
                self.before = Some(moves.animation);
                if mood == "angry" {
                    self.start_swell();
                }
            }
            moves.play(mood);
        } else if let Some(before) = self.before.take() {
            if moves.animation == "angry" {
                self.start_swell();
            }
            moves.play(if before == "spin" { "fallSlow" } else { before });
        }
        if let Some(swell) = &mut self.swell {
            swell.update(delta);
        }
    }

    fn start_swell(&mut self) {
        self.swell.insert(Wiggle::new(0.5, 4.0)).start();
    }

    fn swell(&self) -> f32 {
        1.0 + self.swell.map_or(0.0, |swell| swell.value) * 0.25
    }
}

/// Theo or Granny.
#[derive(Clone)]
pub struct Npc {
    pub position: Point,
    /// Negative widths mirror them: they then face left.
    pub scale: Point,
    pub visible: bool,
    animation: Animation,
    /// How fast they fall when nothing holds them up.
    fall_speed: f32,
    wiggle: Option<Wiggle>,
    /// Opacity of the white light that they give off.
    pub light: f32,
    /// Where that light is. The Granny who talks by the lake has none.
    pub glow: Option<Glow>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Glow {
    /// Pixels above their feet.
    pub above: f32,
    /// The radii between which it fades.
    pub fades: (f32, f32),
}

/// Theo's by the campfire.
const PLATEAU_GLOW: Glow = Glow {
    above: 6.0,
    fades: (16.0, 48.0),
};
/// Theo's and Granny's as they say farewell.
const FAREWELL_GLOW: Glow = Glow {
    above: 8.0,
    fades: (16.0, 32.0),
};

impl Npc {
    fn new(position: Point, clip: &'static Clip, scale_x: f32, visible: bool) -> Npc {
        Npc {
            position,
            scale: point(scale_x, 1.0),
            visible,
            animation: Animation::new(clip),
            fall_speed: 0.0,
            wiggle: None,
            light: 1.0,
            glow: None,
        }
    }

    fn glowing(self, glow: Glow) -> Npc {
        Npc {
            glow: Some(glow),
            ..self
        }
    }

    /// Their light goes out as they leave the room. This follows their moves.
    fn shine(&mut self, room: maps::Rect, delta: f32) {
        let at = self.position;
        let is_here = at.x > (room.x - 16) as f32
            && at.y > (room.y - 16) as f32
            && at.x < (room.x + room.width + 16) as f32
            && at.y < (room.y + room.height + 16) as f32;
        self.light = approach(self.light, f32::from(u8::from(is_here)), delta * 2.0);
    }

    /// Their atlas image and frame. The image's bottom centre goes on
    /// `position`.
    pub fn image(&self) -> (&'static str, usize) {
        self.animation.image()
    }

    /// Only Theo falls: Granny floats where the map has her.
    fn fall(&mut self, world: &World, delta: f32) {
        // His hitbox, 8 pixels square above his feet, a pixel further down. The
        // terrain only counts pixels that it covers wholly.
        let (left, right) = (self.position.x - 4.0, self.position.x + 4.0);
        let bottom = (self.position.y + 1.0).floor() as i32;
        let (left, right) = (left.floor() as i32, right.floor() as i32);
        let below = Rect::new(left, bottom - 8, right - left, 8);
        if world.solid_at(below).is_some() {
            self.fall_speed = 0.0;
        } else {
            self.fall_speed += 400.0 * delta;
            self.position.y += self.fall_speed * delta;
        }
    }
}

/// Where the player can talk to Granny.
#[derive(Clone)]
struct Talker {
    hover_time: f32,
    cooldown: f32,
    hovered: bool,
    lit: bool,
}

/// "Ha", rising from Granny as she laughs.
#[derive(Clone)]
pub struct Ha {
    age: f32,
    animation: Animation,
    /// Where she stands, less the way that the word has gone.
    origin: Point,
}

impl Ha {
    /// Where to centre the image.
    pub fn position(&self) -> Point {
        add(
            self.origin,
            point(
                self.age * 60.0,
                -10.0 - sin(self.age * 13.0) * 4.0 - self.age * 16.0,
            ),
        )
    }

    pub fn image(&self) -> (&'static str, usize) {
        self.animation.image()
    }
}

#[derive(Clone)]
struct Granny {
    npc: Npc,
    /// How many talks she has had.
    talks: usize,
    talker: Talker,
    ha_timer: f32,
    ha_count: u32,
    laughs: bool,
    laughed_before: bool,
    has: Vec<Ha>,
}

/// The campfire by the plateau.
#[derive(Clone)]
pub struct Fire {
    pub position: Point,
    /// Brightness of its light and bloom, 6 pixels up.
    pub glow: f32,
    pub smoking: bool,
    lit: bool,
    animation: Animation,
    smoke: f32,
    brightness: f32,
    multiplier: f32,
    wiggle: Wiggle,
}

impl Fire {
    /// Its atlas image and frame. The image's bottom centre goes on `position`.
    pub fn image(&self) -> (&'static str, usize) {
        if self.smoking {
            ("objects/campfire/smoking", (self.smoke / 0.09) as usize % 8)
        } else {
            self.animation.image()
        }
    }

    fn update(&mut self, clock: f32, delta: f32, random: &mut Random) {
        if self.lit && !self.smoking {
            self.multiplier = approach(self.multiplier, 1.0, delta * 2.0);
            if calc::scene_interval(clock, delta, 0.25) {
                self.brightness = random.range(0.5, 1.0);
                self.wiggle.start();
            }
        }
        self.animation.update(delta);
        self.smoke += delta;
        if self.wiggle.left > 0.0 {
            self.wiggle.update(delta);
            self.glow = (self.brightness + self.wiggle.value * 0.25).min(1.0) * self.multiplier;
        }
    }
}

/// The rock that Theo and the player camp on, until it breaks off.
#[derive(Clone)]
struct Plateau {
    position: Point,
    platform: PlatformId,
}

/// `starJumpBlock`, which shows the sky's light inside.
#[derive(Clone)]
pub struct StarBlock {
    pub area: Rect,
    platform: PlatformId,
    /// Sinks under the player.
    pub sinks: bool,
    start_y: f32,
    timer: f32,
    /// How far it has sunk, from 0 to 1.
    pub sunk: f32,
}

/// A photo on the 1920x1080 screen that text is laid out on.
#[derive(Clone, Default)]
pub struct Selfie {
    /// Middle of the photo, `selfieCampfire` of the portraits' atlas.
    pub position: Point,
    pub rotation: f32,
    /// It waits for a button.
    pub waiting: bool,
}

/// The campfire's choice of words, on the same screen as [`Selfie`].
#[derive(Clone, Default)]
pub struct Chat {
    /// What the player can say now, and how far each is lit, from 0 to 1.
    pub options: Vec<(Question, f32)>,
    /// How far they have come in, from 0 to 1.
    pub ease: f32,
    chosen: usize,
}

/// The picture of the hug, on the same screen as [`Selfie`].
#[derive(Clone, Default)]
pub struct Embrace {
    /// How far the world has gone dark, to 0.8 black at most.
    pub fade: f32,
    /// `hug1` or `hug2` of the portraits' atlas, once there is one.
    pub picture: Option<&'static str>,
    pub picture_fade: f32,
    /// How far the lights `hug-light2a`, `b` and `c` shine over it.
    pub glow: f32,
    pub waiting: bool,
}

/// Badeline after her defeat.
#[derive(Clone)]
pub struct Crying {
    pub position: Point,
    /// Her sprite shows until she has turned white.
    pub visible: bool,
    animation: Animation,
    /// Opacity and size of `characters/badelineBoss/calm_white`.
    pub white: f32,
    pub white_scale: f32,
    pub light: f32,
    pub orbs: Vec<Orb>,
    started: bool,
    gone: bool,
}

impl Crying {
    pub fn image(&self) -> (&'static str, usize) {
        self.animation.image()
    }

    /// The middle of the 8 pixel box that every such figure has.
    fn center(&self) -> Point {
        add(self.position, point(0.0, -4.0))
    }
}

/// One of the eight lights that she becomes.
#[derive(Clone)]
pub struct Orb {
    pub position: Point,
    /// Size of `characters/badeline/orb`, and opacity of its bloom.
    pub ease: f32,
    /// What it flies around at first.
    home: Point,
    phase: OrbPhase,
    /// Came this tick, so it starts to move on the next.
    fresh: bool,
}

#[derive(Clone)]
enum OrbPhase {
    Floats {
        speed: Point,
        target: Option<Point>,
        time: f32,
    },
    /// Flies around the player, from where it was.
    Circles {
        from: Option<Point>,
        ease: f32,
        angle: f32,
    },
    Joins {
        path: Option<(Point, Point)>,
        progress: f32,
    },
}

/// "Level up", over the player who has two dashes.
#[derive(Clone)]
pub struct LevelUp {
    pub position: Point,
    animation: Animation,
    fresh: bool,
}

impl LevelUp {
    pub fn image(&self) -> (&'static str, usize) {
        self.animation.image()
    }
}

/// Badeline's orb that throws the player up into the last room.
#[derive(Clone)]
pub struct Boost {
    pub position: Point,
    /// How far to draw it from there: it leans to the player.
    pub offset: Point,
    pub visible: bool,
    touchable: bool,
    holds: bool,
    gone: bool,
    scripts: Vec<Script>,
}

/// Badeline as the chapter's boss.
#[derive(Clone)]
pub struct Boss {
    /// Between her feet and her middle: her circle is centred 6 pixels higher.
    pub position: Point,
    /// How far to draw her from there, as she floats and shies away.
    pub offset: Point,
    pub look: Look,
    /// -1 when she faces left, 1 right.
    pub facing: i32,
    /// How much larger than normal to draw her.
    pub swell: f32,
    /// She is out of the room, and does nothing more.
    pub gone: bool,
    nodes: Vec<Point>,
    node: usize,
    pattern: i32,
    camera_y: f32,
    locks_y: bool,
    speaks: bool,
    starts_hit: bool,
    moving: bool,
    sitting: bool,
    touchable: bool,
    saw_move: bool,
    avoid: Point,
    float: Sine,
    wiggle: Wiggle,
    charge_plays: bool,
    laser_charges: bool,
    attack: Option<Script>,
    scripts: Vec<Script>,
}

/// How Badeline looks in a fight.
#[derive(Clone)]
pub enum Look {
    /// Like the player, before the first hit. `mirrored` faces left.
    Normal { moves: Moves, mirrored: bool },
    /// The boss, in images centred on 0.64 of their height.
    Fighting(BossImage),
}

#[derive(Clone)]
pub struct BossImage {
    animation: Animation,
    /// The scale assigned by the last actual fighting-boss draw. A fresh sprite
    /// starts at one until that draw, independently of its logical facing.
    rendered_scale: Cell<Point>,
}

impl BossImage {
    fn new(clip: &'static Clip) -> BossImage {
        BossImage {
            animation: Animation::new(clip),
            rendered_scale: Cell::new(point(1.0, 1.0)),
        }
    }

    pub fn image(&self) -> (&'static str, usize) {
        self.animation.image()
    }

    fn rendered_scale(&self) -> Point {
        self.rendered_scale.get()
    }

    /// Reads the retained production scale for the real-`Level` integration control.
    #[cfg(test)]
    pub(crate) fn rendered_scale_for_level_test(&self) -> Point {
        self.rendered_scale()
    }

    /// Records the scale used by this actual draw, in the original's operation
    /// order: facing and one, then multiplication by the wiggle swell.
    pub(crate) fn record_draw(&self, facing: i32, swell: f32) -> Point {
        let swell = 1.0 + swell * 0.2;
        let scale = point(facing as f32 * swell, swell);
        self.rendered_scale.set(scale);
        scale
    }
}

impl Boost {
    const RADIUS: f32 = 16.0;
}

/// Whether any of a box is nearer to `center` than `radius`.
fn circle_meets(center: Point, radius: f32, rect: Rect) -> bool {
    let near = point(
        center.x.clamp(rect.x as f32, rect.right() as f32),
        center.y.clamp(rect.y as f32, rect.bottom() as f32),
    );
    length(sub(near, center)) < radius
}

impl Boss {
    const RADIUS: f32 = 14.0;

    fn center(&self) -> Point {
        point(self.position.x, self.position.y - 6.0)
    }

    fn beam_origin(&self) -> Point {
        add(add(self.center(), self.offset), point(0.0, -14.0))
    }

    /// The hand, which the last picture mirrored and scaled.
    fn shot_origin(&self) -> Point {
        let side = match &self.look {
            Look::Normal { .. } => 1.0,
            Look::Fighting(image) => image.rendered_scale().x,
        };
        add(add(self.center(), self.offset), point(6.0 * side, 2.0))
    }

    fn play(&mut self, clip: &'static Clip) {
        if let Look::Fighting(BossImage { animation, .. }) = &mut self.look {
            animation.play(clip);
        }
    }

    fn replay(&mut self, clip: &'static Clip) {
        if let Look::Fighting(BossImage { animation, .. }) = &mut self.look {
            *animation = Animation::new(clip);
        }
    }

    fn touches(&self, hurtbox: Rect) -> bool {
        self.touchable && circle_meets(self.center(), Self::RADIUS, hurtbox)
    }
}

/// A bullet of hers.
#[derive(Clone)]
pub struct Shot {
    pub position: Point,
    animation: Animation,
    anchor: Point,
    velocity: Point,
    appear: f32,
    harmless: f32,
    wave: Sine,
    spread: f32,
    was_seen: bool,
    dead: bool,
}

impl Shot {
    /// Its atlas image and frame, to centre on `position` with a black outline.
    pub fn image(&self) -> (&'static str, usize) {
        self.animation.image()
    }
}

/// A beam of hers, which first aims and then burns for a moment.
#[derive(Clone)]
pub struct Beam {
    /// Where it starts, and its angle.
    pub from: Point,
    pub angle: f32,
    pub alpha: f32,
    /// How dark the sides of it are, 0.35 black at most.
    pub side_fade: f32,
    animation: Animation,
    charge: f32,
    follow: f32,
    active: f32,
    fires: bool,
    gone: bool,
}

impl Beam {
    const LENGTH: f32 = 2000.0;

    pub fn image(&self) -> (&'static str, usize) {
        self.animation.image()
    }

    /// The beam has let go. Draw it 8 pixels further out, and `beamStart` too.
    pub fn fires(&self) -> bool {
        self.fires
    }
}

/// A solid that takes part in a fight.
#[derive(Clone)]
pub struct Block {
    pub area: Rect,
    /// How far it glows, from 0 to 1: tileset `G` over `g`.
    pub highlight: f32,
    pub shaking: bool,
    /// Whether it shows. One that fell out of the room does not.
    pub visible: bool,
    platform: PlatformId,
    /// Stops the shaking when it runs out, if it was above zero.
    shake_left: f32,
    kind: BlockKind,
    scripts: Vec<Script>,
    gone: bool,
}

impl Block {
    /// Its solid in the world.
    pub fn platform(&self) -> PlatformId {
        self.platform
    }
}

#[derive(Clone)]
enum BlockKind {
    /// Falls once Badeline is hit to the right of it.
    Falls {
        triggered: bool,
        delay: f32,
        fell: bool,
    },
    /// Goes around its path while Badeline is at this node.
    Moves {
        boss_node: usize,
        path: Vec<Point>,
        breaks: bool,
    },
}

/// The hair that fills the way back. Four of these lie over one another.
#[derive(Clone)]
pub struct Tentacles {
    /// 0 is in front of everything, and 3 far behind.
    pub layer: usize,
    nodes: Vec<Point>,
    node: usize,
    out: Point,
    last_out: Point,
    ease: f32,
    fear: f32,
    slide_until: usize,
    sound_delay: f32,
    arms: Vec<Arm>,
    fresh: bool,
}

#[derive(Clone)]
struct Arm {
    position: Point,
    width: f32,
    length: f32,
    approach: f32,
    wave: f32,
    image: usize,
    filler: usize,
    from: Point,
    percent: f32,
    seconds: f32,
}

/// A piece of [`Tentacles`]: corners in the order top left, top right, bottom
/// right and bottom left of its image.
#[derive(Clone, Copy, Debug)]
pub struct TentaclePiece {
    pub corners: [Point; 4],
    pub image: TentacleImage,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TentacleImage {
    /// `scenery/tentacles/filler`, this frame.
    Filler(usize),
    /// `scenery/tentacles/arms`, this frame, cut into ten equal pieces from
    /// left to right.
    Arm { frame: usize, piece: usize },
}

/// Badeline holds the camera back while she fights.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CameraLock {
    /// The furthest that the view's left edge goes, and its top if it is held
    /// too.
    pub max: Point,
    pub locks_y: bool,
}

impl CameraLock {
    /// Where the camera heads for, when without her it would be `target`.
    pub fn limit(&self, camera: Point, target: Point) -> Point {
        let x = target.x.max(camera.x).min(self.max.x);
        let y = if self.locks_y {
            target.y.max(camera.y).min(self.max.y)
        } else {
            target.y
        };
        point(x, y)
    }
}

/// Black over the screen.
#[derive(Clone, Copy)]
struct Wipe {
    percent: f32,
    seconds: f32,
    /// To black, not from it.
    closing: bool,
    /// Came this tick, so it first moves on the next.
    fresh: bool,
}

impl Wipe {
    fn opacity(self) -> f32 {
        if self.closing {
            cube_out(self.percent)
        } else {
            1.0 - cube_in(self.percent)
        }
    }

    fn update(&mut self) {
        if std::mem::take(&mut self.fresh) {
            return;
        }
        self.percent = approach(self.percent, 1.0, DELTA / self.seconds);
    }
}

fn sound(event: &'static str, position: Point) -> Action {
    Action::Effect(Effect::Sound {
        event,
        position,
        parameters: Vec::new(),
    })
}

fn shake(direction: (f32, f32), seconds: f32) -> Action {
    Action::Effect(Effect::Shake { direction, seconds })
}

const SHAKE: ((f32, f32), f32) = ((0.0, 0.0), 0.3);

fn flash(alpha: f32) -> Action {
    Action::Flash {
        alpha,
        player_over: false,
    }
}

fn in_world(place: Point, room: &Room) -> Point {
    point(
        room.bounds.x as f32 + place.x,
        room.bounds.y as f32 + place.y,
    )
}

fn area(entity: &Entity, room: &Room) -> Rect {
    let at = in_world(entity.position, room);
    Rect::new(at.x as i32, at.y as i32, entity.width, entity.height)
}

fn middle(rect: Rect) -> Point {
    point(
        rect.x as f32 + rect.width as f32 / 2.0,
        rect.y as f32 + rect.height as f32 / 2.0,
    )
}

// ---------------------------------------------------------------------------
// The stage
// ---------------------------------------------------------------------------

/// What a `{trigger}` in a text stands for.
#[derive(Clone, Copy)]
enum Cue {
    Wait(f32),
    ZoomIn,
    Laugh,
    StopLaughing,
    WalkLeft,
    WalkRight,
    TurnRight,
    TakeSelfie,
    TentaclesAppear,
    TentaclesGrab,
    Feather,
    EndFeather,
    CirclePlayer,
    BossRises,
    StepForward,
    StartHugMusic,
    Hug,
    CalmDown,
    GrannyEnters,
    TheoEnters,
    TurnRightTogether,
    DoubleRight,
    DoubleLeft,
    TurnLeftTogether,
    RaiseFist,
    StopTired,
}

/// The climb through the dream, from the campfire to the plateau's end.
#[derive(Clone)]
struct StarEnd {
    waiting: bool,
    /// Where the player slept, and where the camera was.
    player_start: Point,
    camera_start: Point,
    shaking: bool,
    lights_sink: bool,
    spinning: bool,
    circling: bool,
    grabs: usize,
    /// How far the held player bobs, and around where.
    bob: f32,
    bob_target: f32,
    bob_y: f32,
    anxiety: f32,
    wave: Sine,
    jitter: f32,
}

/// The feather that the player keeps in the air with their breath.
#[derive(Clone)]
pub struct Breathing {
    /// Opacity of the black behind everything.
    pub darkness: f32,
    pub feather_alpha: f32,
    pub box_alpha: f32,
    /// Opacity of the flying specks.
    pub speck_alpha: f32,
    /// Middle of the feather on the 1920x1080 screen.
    pub feather_position: Point,
    pub feather_rotation: f32,
    /// It hovers in the box, or flutters out of it.
    pub flutters: bool,
    /// Middle of the box, from the middle of the screen, and half its height.
    pub box_y: f32,
    pub box_half_height: f32,
    /// How fast the specks fly: 120 down to -1600 up.
    pub speck_speed: f32,
    /// How far the feather has started to shake, from 0 to 1.
    pub losing: f32,
    /// The cut across it: position and size.
    pub slice: Option<(Point, Point)>,
    /// The two halves fall apart.
    pub halves: Option<[Point; 2]>,
    /// How much the pad rumbles.
    pub rumble: Option<f32>,
    feather: f32,
    speed: f32,
    multiplier: f32,
    held: f32,
    inside: f32,
    boxed: bool,
    loses: bool,
    pausing: bool,
    completed: bool,
    box_wave: Sine,
    wave: Sine,
    scripts: Vec<Script>,
}

/// Everything the scripts share.
#[derive(Clone)]
struct Stage {
    texts: Rc<Texts>,
    room: String,
    bounds: maps::Rect,
    /// Whether a room of the map lies below this one, for falling blocks.
    rooms: Vec<maps::Rect>,
    /// The chapter's own side. Only that has music for the fight.
    a_side: bool,
    /// Seconds that this tick lasts, and how fast the next one goes.
    delta: f32,
    rate: f32,
    confirm: bool,
    cancel: bool,
    talk: bool,
    up: bool,
    down: bool,
    pull_up: bool,
    camera: Point,
    camera_offset: Point,
    clock: f32,
    invincible: bool,
    music: String,
    starfield: f32,
    northern_lights: f32,
    dreaming: bool,
    /// The solids, here while a tick runs.
    world: World,

    body: Option<Body>,
    puppet: Option<Puppet>,
    light: f32,
    follows_camera: bool,
    fall: Option<FallPhase>,
    /// The scene hands the player back at the end of this tick.
    let_go: bool,
    fall_lines: Option<f32>,
    water: Vec<Rect>,

    boss: Option<Boss>,
    /// Her face as she gets up for the fight.
    boss_mood: Option<Mood>,
    shots: Vec<Shot>,
    beams: Vec<Beam>,
    /// Fired in this tick. They come into the room at the start of the next.
    new_shots: Vec<Shot>,
    new_beams: Vec<Beam>,
    blocks: Vec<Block>,
    tentacles: Vec<Tentacles>,
    star_blocks: Vec<StarBlock>,
    /// The music follows the climb, and how long the camera has waited to
    /// change its offset.
    star_music: Option<f32>,
    /// The dream's music and view start with the next tick.
    star_joins: bool,
    /// How far down the northern lights have gone.
    lights_down: f32,
    /// How hard the pad shakes.
    rumble: Option<f32>,
    star_end: Option<StarEnd>,
    breathing: Option<Breathing>,
    granny: Option<Granny>,
    heard_laugh: bool,
    theo: Option<Npc>,
    /// Theo and Granny of the last room.
    farewell: bool,
    fire: Option<Fire>,
    plateau: Option<Plateau>,
    double: Option<Double>,
    crying: Option<Crying>,
    embrace: Option<Embrace>,
    level_up: Option<LevelUp>,
    boost: Option<Boost>,
    chat: Option<Chat>,
    selfie: Option<Selfie>,

    cutscene: Option<Cutscene>,
    /// The scene whose script starts with the next tick.
    coming: Option<Cutscene>,
    textbox: Option<Textbox>,
    cues: &'static [Cue],
    /// The textbox opened this tick, so it starts on the next.
    fresh_textbox: bool,
    zoom: Zoom,
    wipe: Option<Wipe>,
    /// Zooms back out while the wipe opens.
    wipe_zoom: Option<Script>,
    leaving: bool,
    anxiety: f32,
    glitch: f32,

    random: Random,
    actions: Vec<Action>,
    /// Scripts that start on the next tick, before or after the player moves.
    early: Vec<Script>,
    late: Vec<Script>,
}

/// A script's way to the stage. Never hold a borrow over an `await`.
#[derive(Clone)]
struct Shared(Rc<RefCell<Stage>>);

/// What a script may run as a part of.
#[derive(Clone, Copy, PartialEq)]
enum Turn {
    /// Before the player.
    Early,
    /// After.
    Late,
}

impl Shared {
    /// Another stage like this one, not another way to it as a clone is.
    fn copy(&self) -> Shared {
        Shared(Rc::new(RefCell::new(Stage::clone(&self.0.borrow()))))
    }

    fn get(&self) -> RefMut<'_, Stage> {
        self.0.borrow_mut()
    }

    fn spawn(&self, turn: Turn, script: impl Future<Output = ()> + 'static) {
        let mut stage = self.get();
        match turn {
            Turn::Early => stage.early.push(Box::pin(script)),
            Turn::Late => stage.late.push(Box::pin(script)),
        }
    }

    fn act(&self, action: Action) {
        self.get().actions.push(action);
    }

    fn sound(&self, event: &'static str, at: Point) {
        self.act(sound(event, at));
    }

    fn shake(&self) {
        self.act(shake(SHAKE.0, SHAKE.1));
    }

    fn set_flag(&self, flag: &str) {
        self.act(Action::Effect(Effect::SetFlag(flag.into())));
    }

    fn delta(&self) -> f32 {
        self.get().delta
    }

    /// `yield return seconds`
    async fn wait(&self, seconds: f32) {
        let mut left = seconds;
        frame().await;
        while left > 0.0 {
            left -= self.delta();
            frame().await;
        }
    }

    /// `for (p = 0; p < 1; p += delta * speed) { step(p); yield return null; }`
    async fn sweep(&self, speed: f32, mut step: impl FnMut(&mut Stage, f32)) {
        let mut progress = 0.0;
        while progress < 1.0 {
            step(&mut self.get(), progress);
            frame().await;
            progress += self.delta() * speed;
        }
    }

    /// The game's `Tween`, for an entity that has just added it: what this is
    /// pushed onto decides the tick of its first step. `raw` ignores the time
    /// rate.
    async fn tween(&self, seconds: f32, raw: bool, mut step: impl FnMut(&mut Stage, f32)) {
        let seconds = if seconds <= 0.0 { 1e-6 } else { seconds };
        let mut left = seconds;
        loop {
            left -= if raw { DELTA } else { self.delta() };
            step(&mut self.get(), 1.0 - left.max(0.0) / seconds);
            if left <= 0.0 {
                break;
            }
            frame().await;
        }
    }

    // The cast

    fn body(&self) -> Body {
        self.get().body.expect("scripts run after the first look")
    }

    /// Runs `change` on the puppet, taking over the player if need be.
    fn puppet<T>(&self, change: impl FnOnce(&mut Puppet) -> T) -> T {
        let stage = &mut *self.get();
        change(stage.seize())
    }

    fn face(&self, facing: Facing) {
        self.puppet(|puppet| puppet.facing = facing);
    }

    fn pose(&self, animation: &'static str) {
        self.puppet(|puppet| puppet.animation = Some(animation));
    }

    fn boss<T>(&self, change: impl FnOnce(&mut Boss) -> T) -> T {
        change(self.get().boss.as_mut().expect("the script has a boss"))
    }

    fn block<T>(&self, index: usize, change: impl FnOnce(&mut Block) -> T) -> T {
        change(&mut self.get().blocks[index])
    }

    fn double<T>(&self, change: impl FnOnce(&mut Double) -> T) -> T {
        change(self.get().double.as_mut().expect("she is here"))
    }

    fn turn_double(&self, side: f32) {
        self.double(|double| double.scale.x = side);
    }

    fn theo<T>(&self, change: impl FnOnce(&mut Npc) -> T) -> T {
        change(self.get().theo.as_mut().expect("the script has Theo"))
    }

    fn granny<T>(&self, change: impl FnOnce(&mut Granny) -> T) -> T {
        change(self.get().granny.as_mut().expect("the script has Granny"))
    }

    fn crying<T>(&self, change: impl FnOnce(&mut Crying) -> T) -> T {
        change(self.get().crying.as_mut().expect("she is here"))
    }

    fn embrace<T>(&self, change: impl FnOnce(&mut Embrace) -> T) -> T {
        change(self.get().embrace.get_or_insert_default())
    }

    fn star_end<T>(&self, change: impl FnOnce(&mut StarEnd) -> T) -> T {
        change(self.get().star_end.as_mut().expect("the climb goes on"))
    }

    // The player

    /// Walks to within four pixels of `x`, or to a wall.
    async fn walk_to(&self, x: f32) {
        let offset = move || x - self.body().x;
        self.puppet(|_| ());
        if offset().abs() <= 4.0 {
            return;
        }
        self.start_walking(sign(offset()));
        while offset().abs() > 4.0 && !self.body().wall(sign(offset())) {
            self.speed_up(offset(), WALK_SPEED);
            frame().await;
        }
        self.puppet(|puppet| {
            puppet.animation = Some("idle");
            puppet.walking = false;
        });
    }

    /// Walks to `x` itself, or to a wall.
    async fn walk_to_exactly(&self, x: i32) {
        self.walk(x, false, 1.0).await;
    }

    async fn walk(&self, x: i32, backwards: bool, speed: f32) {
        let offset = move || x as f32 - self.body().x;
        self.puppet(|_| ());
        let side = sign(offset());
        if side == 0 {
            return;
        }
        let looks = if backwards { -side } else { side };
        self.start_walking(looks);
        // The original looks for a wall ahead of the face, not of the feet.
        while offset() != 0.0 && !self.body().wall(looks) {
            self.speed_up(offset(), WALK_SPEED * speed);
            if sign(offset()) != side {
                self.puppet(|puppet| puppet.set_x(x));
                break;
            }
            frame().await;
        }
        self.puppet(|puppet| {
            puppet.speed.x = 0.0;
            puppet.animation = Some("idle");
            puppet.walking = false;
        });
    }

    fn start_walking(&self, side: i32) {
        self.puppet(|puppet| {
            puppet.walking = true;
            puppet.facing = facing(side);
        });
    }

    fn speed_up(&self, offset: f32, speed: f32) {
        let target = sign(offset) as f32 * speed;
        let step = 1000.0 * self.delta();
        self.puppet(|puppet| puppet.speed.x = approach(puppet.speed.x, target, step));
    }

    /// DummyWalkToExact observes whole pixels. Preserve the player's remainder
    /// on arrival, including when a step crossed the target.
    async fn walk_player_to(&self, x: i32, speed: f32) {
        let side = sign(x as f32 - self.body().x);
        if side == 0 {
            return;
        }
        let facing = facing(side);
        let mut snap = None;
        loop {
            let body = self.body();
            let direction = sign(x as f32 - body.x);
            if body.dead || direction == 0 || body.wall(side) {
                break;
            }
            if direction != side {
                snap = Some(x);
                break;
            }
            self.act(Action::WalkPlayer(facing, WALK_SPEED * speed));
            frame().await;
        }
        self.act(Action::EndDummyWalk(facing, snap));
    }

    async fn land(&self) {
        while !self.body().on_ground {
            frame().await;
        }
    }

    /// Hands the player back, where the scene leaves them.
    fn release(&self) {
        let mut stage = self.get();
        stage.follows_camera = false;
        if let Some(puppet) = stage.puppet.take() {
            stage.actions.extend(puppet.last_actions());
        }
    }

    /// Puts the player down on the ground below, as a skip does.
    fn drop_to_ground(&self) {
        let stage = &mut *self.get();
        let bottom = stage.bounds.y + stage.bounds.height;
        let body = stage.body.expect("the scene has a player");
        let mut rect = stage.puppet.as_ref().map_or(body.hitbox, |p| p.actor.rect);
        while stage.world.ground_below(rect, 1, true).is_none() && rect.bottom() < bottom {
            rect.y += 1;
        }
        if let Some(puppet) = &mut stage.puppet {
            puppet.actor.rect = rect;
        } else {
            stage.actions.push(Action::PlacePlayer((body.x as i32, rect.bottom())));
        }
    }

    // The view

    /// The focus jumps, which does not show while nothing is zoomed.
    async fn zoom_to(&self, focus: Point, factor: f32, seconds: f32) {
        self.get().zoom.focus = focus;
        self.ease_zoom(factor, seconds).await;
    }

    async fn zoom_back(&self, seconds: f32) {
        self.ease_zoom(1.0, seconds).await;
        self.get().zoom = Zoom::default();
    }

    async fn ease_zoom(&self, to: f32, seconds: f32) {
        let from = self.get().zoom.factor;
        self.sweep(1.0 / seconds, |stage, p| {
            stage.zoom.factor = lerp(from, to, sine_in_out(p));
        })
        .await;
        self.get().zoom.factor = to;
    }

    async fn pan_camera(&self, to: Point, seconds: f32, ease: fn(f32) -> f32, delay: f32) {
        if delay > 0.0 {
            self.wait(delay).await;
        }
        let from = self.get().camera;
        self.sweep(1.0 / seconds, |stage, p| {
            stage.move_camera(lerp_point(from, to, ease(p)));
        })
        .await;
        self.get().move_camera(to);
    }

    fn start_fade(&self, seconds: f32, closing: bool) {
        let mut stage = self.get();
        stage.wipe_zoom = None;
        stage.wipe = Some(Wipe {
            percent: 0.0,
            seconds,
            closing,
            fresh: true,
        });
    }

    fn open_after_skip(&self) {
        self.start_fade(0.25, false);
        // The original adds this one to the screen by hand, so it moves at once.
        if let Some(wipe) = &mut self.get().wipe {
            wipe.fresh = false;
        }
    }

    async fn wipe_done(&self) {
        while self.get().wipe.is_some_and(|wipe| wipe.percent < 1.0) {
            frame().await;
        }
    }

    // Words

    /// Shows a text, and runs `cues` at its triggers.
    async fn say(&self, line: Line, cues: &'static [Cue]) {
        let text = self.get().texts.lines[line as usize].clone();
        self.read(text, cues).await;
    }

    async fn read(&self, text: Text, cues: &'static [Cue]) {
        {
            let mut stage = self.get();
            stage.textbox = Some(Textbox::new(text));
            stage.cues = cues;
            stage.fresh_textbox = true;
        }
        while self.get().textbox.as_ref().is_some_and(Textbox::is_open) {
            frame().await;
        }
        self.get().textbox = None;
    }

    async fn confirmed(&self) {
        while !self.get().confirm {
            frame().await;
        }
    }

    // Effects

    fn burst(&self, at: Point, seconds: f32, radius: (f32, f32), strength: f32) {
        self.act(Action::Burst {
            at,
            seconds,
            radius,
            strength,
        });
    }

    /// Badeline comes or goes in a puff.
    fn puff(&self, center: Point) {
        self.burst(center, 0.5, (24.0, 96.0), 0.4);
        self.act(Action::Particles {
            kind: Particle::Vanish,
            count: 12,
            at: center,
            spread: point(6.0, 6.0),
            angle: None,
        });
    }

    /// Badeline flies to a point.
    async fn float_to(&self, to: Point, turn: Option<f32>, faces: bool, fades: bool) {
        let across = self.double(|double| {
            double.moves.play("fallSlow");
            let away = sub(to, double.position);
            if faces && away.x != 0.0 {
                double.scale.x = away.x.signum();
            }
            across(normal(away))
        });
        let mut speed = 0.0;
        while self.double(|double| double.position != to) {
            let delta = self.delta();
            self.double(|double| {
                speed = approach(speed, double.speed, double.accel * delta);
                double.position = approach_point(double.position, to, speed * delta);
                double.floatness = approach(double.floatness, 4.0, 8.0 * delta);
                double.float_across = approach_point(double.float_across, across, delta * 12.0);
                if fades {
                    double.light = approach(double.light, 0.0, delta * 2.0);
                }
            });
            frame().await;
        }
        while self.double(|double| double.floatness != 2.0) {
            let step = 8.0 * self.delta();
            self.double(|double| double.floatness = approach(double.floatness, 2.0, step));
            frame().await;
        }
        if let Some(side) = turn {
            self.turn_double(side);
        }
    }
}

impl Stage {
    fn queue_scene(&mut self, before_player: bool, scene: impl Future<Output = ()> + 'static) {
        let scripts = if before_player { &mut self.early } else { &mut self.late };
        scripts.push(Box::pin(scene));
    }

    fn seize(&mut self) -> &mut Puppet {
        let body = self.body.expect("the player has been seen");
        self.puppet.get_or_insert_with(|| Puppet::new(&body))
    }

    /// The player, unless they are dead.
    fn living(&self) -> Option<Body> {
        self.body.filter(|body| !body.dead)
    }

    fn move_camera(&mut self, to: Point) {
        self.camera = to;
        self.actions.push(Action::MoveCamera(to));
    }

    fn set_camera_offset(&mut self, y: f32) {
        self.camera_offset.y = y;
        let offset = self.camera_offset;
        self.actions.push(Action::SetCameraOffset(offset));
    }

    fn set_starfield(&mut self, alpha: f32) {
        self.starfield = alpha;
        self.actions.push(Action::SetStarfield(alpha));
    }

    fn set_music(&mut self, event: Option<&'static str>) {
        self.music = event.unwrap_or_default().into();
        self.actions.push(Action::SetMusic(event));
    }

    /// Moves a solid by `amount`, with the puppet on it or in its way. Returns
    /// whether something stopped it, if anything can.
    fn move_solid(&mut self, id: PlatformId, axis: Axis, amount: f32, stops: bool) -> bool {
        let Some(from) = self.world.platform(id).map(|platform| platform.rect) else {
            return false;
        };
        let lift = amount / self.delta;
        let mut riders: Vec<&mut Actor> = Vec::new();
        riders.extend(self.puppet.as_mut().map(|puppet| &mut puppet.actor));
        let world = &mut self.world;
        // Scenes never leave the player between a solid and a wall.
        let blocked = if stops {
            let (_, hit) = world.move_platform_until_blocked(id, axis, amount, lift, &mut riders);
            hit.is_some()
        } else {
            let _ = world.move_platform(id, axis, amount, lift, &mut riders);
            false
        };
        let platform = world.platform(id).expect("it stays");
        let to = platform.rect;
        if (to != from || blocked) && self.puppet.is_none() {
            // MoveTo sets X before Y, even when X did not round to a pixel.
            let lift_speed = match axis {
                Axis::X => (lift, 0.0),
                Axis::Y => (platform.lift_speed[0], lift),
            };
            self.actions.push(Action::Effect(Effect::BlockMoved {
                id,
                from,
                to,
                lift_speed,
            }));
        }
        blocked
    }

    fn move_solid_to(&mut self, id: PlatformId, to: Point) {
        for (axis, goal) in [(Axis::X, to.x), (Axis::Y, to.y)] {
            let Some(platform) = self.world.platform(id) else {
                return;
            };
            let at = match axis {
                Axis::X => platform.rect.x,
                Axis::Y => platform.rect.y,
            };
            let amount = goal - (at as f32 + platform.remainder[axis as usize]);
            self.move_solid(id, axis, amount, false);
        }
    }
}

// ---------------------------------------------------------------------------
// Badeline as the boss
// ---------------------------------------------------------------------------

/// Steps the scripts of one part of the cast. What they add to it starts on the
/// next tick, and what something else adds starts with this call.
fn step_scripts(stage: &Shared, of: impl Fn(&mut Stage) -> Option<&mut Vec<Script>>) {
    let taken = of(&mut stage.get()).map(std::mem::take);
    let Some(mut scripts) = taken else {
        return;
    };
    scripts.retain_mut(|script| !resume(script));
    if let Some(added) = of(&mut stage.get()) {
        scripts.append(added);
        *added = scripts;
    }
}

fn update_boss(shared: &Shared) {
    let taken = {
        let mut stage = shared.get();
        let Some(boss) = stage.boss.as_mut().filter(|boss| !boss.gone) else {
            return;
        };
        boss.attack.take()
    };
    if let Some(mut attack) = taken {
        let done = resume(&mut attack);
        if !done {
            shared.boss(|boss| boss.attack = Some(attack));
        }
    }
    {
        let stage = &mut *shared.get();
        let (delta, boss) = (stage.delta, stage.boss.as_mut().expect("she is here"));
        boss.float.update(0.6, delta);
        boss.wiggle.update(delta);
        let mut hums = false;
        if let Look::Fighting(BossImage { animation, .. }) = &mut boss.look {
            hums = animation.update(delta) && animation.plays(&BOSS_IDLE) && animation.frame == 18;
        }
        if hums {
            let at = boss.position;
            let event = "event:/char/badeline/boss_idle_air";
            stage.actions.push(sound(event, at));
        }
    }
    step_scripts(shared, |stage| Some(&mut stage.boss.as_mut()?.scripts));
    let starts = shared.get().move_boss();
    if starts {
        let attacks = shared.boss(|boss| boss.pattern != 0);
        if attacks {
            start_attack(shared);
        }
        trigger_moving_blocks(shared, 0);
    }
    shared.get().settle_boss();
}

impl Stage {
    /// She looks at the player. Returns whether they moved for the first time.
    fn move_boss(&mut self) -> bool {
        let player = self.living();
        let boss = self.boss.as_mut().expect("she is here");
        if boss.sitting {
            return false;
        }
        let Some(body) = player else {
            return false;
        };
        if !boss.moving {
            let turned = (boss.facing == -1 && body.x > boss.position.x + 20.0)
                || (boss.facing == 1 && body.x < boss.position.x - 20.0);
            if turned {
                boss.facing = -boss.facing;
                boss.wiggle.start();
            }
        }
        let moved = !boss.saw_move && body.speed != Vec2::ZERO;
        boss.saw_move |= moved;
        moved
    }

    /// She floats, and shies away from the player.
    fn settle_boss(&mut self) {
        let player = self.living();
        let (delta, bounds) = (self.delta, self.bounds);
        let boss = self.boss.as_mut().expect("she is here");
        boss.swell = boss.wiggle.value;
        if boss.sitting {
            return;
        }
        boss.offset = if boss.moving {
            approach_point(boss.offset, Point::default(), 12.0 * delta)
        } else {
            let sway = point(boss.float.value() * 3.0, boss.float.over_two() * 4.0);
            add(boss.avoid, sway)
        };
        self.actions.push(Action::SmashDashBlock {
            center: boss.center(),
            radius: 6.0,
        });
        let Point { x, y } = boss.position;
        let (left, top) = (bounds.x as f32, bounds.y as f32);
        let inside = x >= left - 24.0
            && y >= top - 24.0
            && x < left + bounds.width as f32 + 24.0
            && y < top + bounds.height as f32 + 24.0;
        if !inside {
            boss.gone = true;
            boss.touchable = false;
            return;
        }
        let away = match player {
            Some(body) if !boss.moving => {
                let away = sub(boss.center(), body.center);
                let reach = clamped_map(length(away), 32.0, 88.0, 12.0, 0.0);
                scale(normal(away), reach)
            }
            _ => Point::default(),
        };
        boss.avoid = approach_point(boss.avoid, away, 40.0 * delta);
    }
}

/// The player touched her, or a scene makes her go on without that.
fn hit_boss(stage: &Shared, by_player: bool) {
    let room_ends;
    {
        let stage = &mut *stage.get();
        let boss = stage.boss.as_mut().expect("she is here");
        if let Look::Normal { .. } = boss.look {
            boss.look = Look::Fighting(BossImage::new(&BOSS_HIT));
            boss.facing = -1;
        }
        boss.play(&BOSS_HIT);
        let out = &mut stage.actions;
        out.push(sound("event:/char/badeline/boss_hug", boss.position));
        out.push(Action::StopSound(Voice::BossCharge));
        boss.charge_plays = false;
        if std::mem::take(&mut boss.laser_charges) {
            out.push(Action::StopSound(Voice::BossLaser));
        }
        boss.touchable = false;
        boss.avoid = Point::default();
        boss.node += 1;
        if boss.speaks {
            let remark = match boss.node {
                1 => Some("ch6_boss_tired_a"),
                2 => Some("ch6_boss_tired_b"),
                3 => Some("ch6_boss_tired_c"),
                _ => None,
            };
            out.extend(remark.map(Action::Remark));
        }
        for shot in &mut stage.shots {
            shot.dead = true;
        }
        for beam in &mut stage.beams {
            beam.gone = true;
        }
        room_ends = stage.room == "boss-19";
    }
    trigger_falling_blocks(&mut stage.get());
    let node = stage.boss(|boss| boss.node);
    trigger_moving_blocks(stage, node);
    let last = stage.boss(|boss| {
        boss.attack = None;
        boss.moving = true;
        boss.node + 1 == boss.nodes.len()
    });
    if stage.get().a_side {
        let (starts_hit, music) = {
            let stage = stage.get();
            let boss = stage.boss.as_ref();
            (
                boss.is_some_and(|boss| boss.starts_hit),
                stage.music.clone(),
            )
        };
        if last && room_ends {
            let burst = stage.clone();
            let clear = async move {
                burst.tween(0.25, false, |_, _| ()).await;
                let event = "event:/game/06_reflection/boss_spikes_burst";
                burst.sound(event, Point::default());
                burst.act(Action::DestroySpinners {
                    within: None,
                    shakes: false,
                });
            };
            stage.boss(|boss| boss.scripts.push(Box::pin(clear)));
            stage.act(Action::SetAmbienceParameter("postboss", 1.0));
            stage.act(Action::PlayMusic(None));
        } else if starts_hit && music != GLITCH_MUSIC {
            stage.get().set_music(Some(GLITCH_MUSIC));
        } else if music != FIGHT_MUSIC && music != GLITCH_MUSIC {
            stage.get().set_music(Some(FIGHT_MUSIC));
        }
    }
    let script = Box::pin(move_boss_on(stage.clone(), by_player, last));
    stage.boss(|boss| boss.scripts.push(script));
}

/// She pulls the player in, throws them off and flies to her next place.
async fn move_boss_on(stage: Shared, with_player: bool, last: bool) {
    let add_tween = |script: Script| stage.boss(|boss| boss.scripts.push(script));
    if last {
        stage.act(Action::SetPlayingMusicParameter("boss_pitch", 1.0));
    }
    let shared = stage.clone();
    add_tween(Box::pin(async move {
        let warp = |stage: &mut Stage, p: f32| {
            stage.glitch = if last { 0.6 * p } else { 0.5 * (1.0 - p) };
        };
        shared.tween(0.3, false, warp).await;
    }));
    let is_living = || with_player && stage.get().living().is_some();
    if is_living() {
        let center = stage.boss(|boss| boss.center());
        stage.act(Action::StartAttract(vec2(center.x, center.y + 4.0)));
    }
    let mut left = 0.15;
    while is_living() && !stage.body().at_attract_target {
        frame().await;
        left -= stage.delta();
    }
    if left > 0.0 {
        stage.wait(left).await;
    }
    stage.get().retreat_all();
    if with_player {
        stage.act(Action::Effect(Effect::Freeze(0.1)));
        stage.get().rate = if last { 0.5 } else { 0.75 };
    }
    let (at, next) = stage.boss(|boss| (boss.position, boss.nodes[boss.node]));
    if is_living() {
        let side = if at.x > next.x { 1 } else { -1 };
        stage.act(Action::PushPlayer(facing(side)));
    }
    for radius in [(12.0, 36.0), (24.0, 48.0), (36.0, 60.0)] {
        stage.burst(at, 0.4, radius, 0.5);
    }
    stage.shake();
    stage.wait(0.05).await;
    {
        let stage = &mut *stage.get();
        let boss = stage.boss.as_ref().expect("she is here");
        let from = add(boss.center(), boss.offset);
        for step in 0..36 {
            let angle = step as f32 * TAU / 36.0;
            let jitter = stage.random.range(-PI / 90.0, PI / 90.0);
            let distance = stage.random.range(16.0, 20.0).floor();
            stage.actions.push(Action::Particles {
                kind: Particle::BossBurst,
                count: 1,
                at: add(from, towards(angle + jitter, distance)),
                spread: Point::default(),
                angle: Some(angle),
            });
        }
    }
    stage.wait(0.05).await;
    stage.act(Action::SetPlayingMusicParameter("boss_pitch", 0.0));
    let from = stage.get().rate;
    let shared = stage.clone();
    stage.boss(|boss| {
        boss.scripts.push(Box::pin(async move {
            let speed_up = |stage: &mut Stage, p: f32| {
                if stage.starfield < p {
                    stage.set_starfield(p);
                }
                stage.rate = lerp(from, 1.0, p);
                if last {
                    stage.glitch = 0.6 * (1.0 - p);
                }
            };
            shared.tween(0.35, true, speed_up).await;
        }));
    });
    stage.wait(0.2).await;
    let shared = stage.clone();
    let from = at;
    stage.boss(|boss| {
        boss.scripts.push(Box::pin(async move {
            let away = sub(next, from);
            let angle = angle_of(away);
            let fly = |stage: &mut Stage, p: f32| {
                let eased = sine_in_out(p);
                let boss = stage.boss.as_mut().expect("she is here");
                boss.position = lerp_point(from, next, eased);
                let trails = (0.1..=0.9).contains(&eased);
                if trails && calc::scene_interval(stage.clock, stage.delta, 0.02) {
                    let at = boss.center();
                    stage.actions.push(Action::Trail(Trail::Boss));
                    stage.actions.push(Action::Particles {
                        kind: Particle::BossMoves,
                        count: 2,
                        at,
                        spread: point(3.0, 3.0),
                        angle: Some(angle),
                    });
                }
            };
            shared.tween(length(away) / 600.0, false, fly).await;
            {
                let stage = &mut *shared.get();
                let player = stage.living();
                let boss = stage.boss.as_mut().expect("she is here");
                boss.play(&BOSS_RECOVER);
                boss.moving = false;
                boss.touchable = true;
                if let Some(body) = player {
                    boss.facing = if body.x > boss.position.x { 1 } else { -1 };
                }
                boss.float = Sine::default();
            }
            start_attack(&shared);
        }));
    });
}

/// Starts the attacks of her pattern over, on the next tick.
fn start_attack(stage: &Shared) {
    let (pattern, node) = stage.boss(|boss| (boss.pattern, boss.node));
    let shared = stage.clone();
    let script: Script = match pattern {
        0 | 1 => Box::pin(async move { attack_01(&shared).await }),
        2 => Box::pin(async move {
            loop {
                shared.wait(0.5).await;
                nested(fire_beam(&shared)).await;
                shared.wait(0.4).await;
                charge_shot(&shared);
                shared.wait(0.3).await;
                shoot(&shared);
                shared.wait(0.5).await;
                shared.wait(0.3).await;
            }
        }),
        3 => Box::pin(async move {
            charge_shot(&shared);
            shared.wait(0.1).await;
            loop {
                shoot_volleys(&shared, 5).await;
                shared.wait(2.0).await;
                charge_shot(&shared);
                shared.wait(0.7).await;
            }
        }),
        4 => Box::pin(async move {
            charge_shot(&shared);
            shared.wait(0.1).await;
            loop {
                shoot_volleys(&shared, 5).await;
                shared.wait(1.5).await;
                nested(fire_beam(&shared)).await;
                shared.wait(1.5).await;
                charge_shot(&shared);
            }
        }),
        5 => Box::pin(async move {
            shared.wait(0.2).await;
            loop {
                nested(fire_beam(&shared)).await;
                shared.wait(0.6).await;
                charge_shot(&shared);
                shared.wait(0.3).await;
                shoot_volleys(&shared, 3).await;
                shared.wait(0.8).await;
            }
        }),
        7 => Box::pin(async move {
            loop {
                shoot(&shared);
                shared.wait(0.8).await;
                charge_shot(&shared);
                shared.wait(0.8).await;
            }
        }),
        6 | 8 | 14 | 15 => {
            let (before, after) = match pattern {
                6 => (None, 0.7),
                8 => (Some(0.1), 0.8),
                14 => (Some(0.2), 0.3),
                _ => (Some(0.2), 1.2),
            };
            Box::pin(async move {
                loop {
                    if let Some(seconds) = before {
                        shared.wait(seconds).await;
                    }
                    nested(fire_beam(&shared)).await;
                    shared.wait(after).await;
                }
            })
        }
        9 => Box::pin(async move {
            charge_shot(&shared);
            loop {
                shared.wait(0.5).await;
                shoot(&shared);
                shared.wait(0.15).await;
                charge_shot(&shared);
                shoot(&shared);
                shared.wait(0.4).await;
                charge_shot(&shared);
                shared.wait(0.1).await;
            }
        }),
        11 => Box::pin(async move {
            if node == 0 {
                charge_shot(&shared);
                shared.wait(0.6).await;
            }
            loop {
                shoot(&shared);
                shared.wait(1.9).await;
                charge_shot(&shared);
                shared.wait(0.6).await;
            }
        }),
        13 if node != 0 => Box::pin(async move { nested(attack_01(&shared)).await }),
        // 10 and 12 have none, and 13 waits for the first hit.
        _ => return,
    };
    stage.boss(|boss| boss.attack = Some(script));
}

async fn attack_01(stage: &Shared) {
    charge_shot(stage);
    loop {
        stage.wait(0.5).await;
        shoot(stage);
        stage.wait(1.0).await;
        charge_shot(stage);
        stage.wait(0.15).await;
        stage.wait(0.3).await;
    }
}

/// Pairs of shots at where the player is as each pair starts.
async fn shoot_volleys(stage: &Shared, count: usize) {
    for volley in 0..count {
        let player = stage.get().living();
        if let Some(body) = player {
            for _ in 0..2 {
                shoot_at(stage, body.center);
                stage.wait(0.15).await;
            }
        }
        if volley + 1 < count {
            charge_shot(stage);
            stage.wait(0.5).await;
        }
    }
}

const BULLET_SOUND: &str = "event:/char/badeline/boss_bullet";

fn charge_shot(stage: &Shared) {
    let at = stage.boss(|boss| {
        boss.play(&BOSS_CHARGE);
        boss.charge_plays = true;
        boss.position
    });
    stage.act(Action::StartSound {
        voice: Voice::BossCharge,
        event: BULLET_SOUND,
        at,
    });
}

fn shoot(stage: &Shared) {
    let player = stage.get().living();
    throw(stage);
    if let Some(body) = player {
        add_shot(stage, body.center);
    }
}

fn shoot_at(stage: &Shared, target: Point) {
    throw(stage);
    add_shot(stage, target);
}

fn throw(stage: &Shared) {
    let at = stage.boss(|boss| {
        boss.replay(&BOSS_SHOOT);
        boss.position
    });
    stage.act(Action::FinishSound {
        voice: Voice::BossCharge,
        event: BULLET_SOUND,
        at,
    });
}

fn add_shot(stage: &Shared, target: Point) {
    let stage = &mut *stage.get();
    let center = stage.boss.as_ref().expect("she is here").center();
    stage.new_shots.push(Shot {
        position: center,
        animation: Animation::new(&SHOT_CHARGE),
        anchor: center,
        velocity: scale(normal(sub(target, center)), 100.0),
        appear: 0.1,
        harmless: 0.15,
        wave: Sine::default(),
        spread: 0.0,
        was_seen: false,
        dead: false,
    });
}

async fn fire_beam(stage: &Shared) {
    let at = stage.boss(|boss| {
        boss.replay(&BOSS_BEAM_BEGIN);
        boss.laser_charges = true;
        boss.position
    });
    stage.act(Action::StartSound {
        voice: Voice::BossLaser,
        event: "event:/char/badeline/boss_laser_charge",
        at,
    });
    stage.wait(0.1).await;
    let player = stage.get().living();
    if let Some(body) = player {
        let mut stage = stage.get();
        let beam = Beam::aim(stage.boss.as_ref().expect("she is here"), &body);
        stage.new_beams.push(beam);
    }
    stage.wait(0.9).await;
    stage.boss(|boss| boss.replay(&BOSS_BEAM_LOCK));
    stage.wait(0.5).await;
    let at = stage.boss(|boss| {
        boss.laser_charges = false;
        boss.play(&BOSS_BEAM_FIRE);
        boss.position
    });
    stage.act(Action::StopSound(Voice::BossLaser));
    stage.sound("event:/char/badeline/boss_laser_fire", at);
}

/// The point of the line from `a` to `b` that is nearest to `to`.
fn nearest_on_line(a: Point, b: Point, to: Point) -> Point {
    let line = sub(b, a);
    let along = dot(sub(to, a), line) / dot(line, line);
    add(a, scale(line, along.clamp(0.0, 1.0)))
}

impl Beam {
    /// Points far beside the player, to swing in on them.
    fn aim(boss: &Boss, body: &Body) -> Beam {
        let mut side = if body.y <= boss.position.y + 16.0 {
            1.0
        } else {
            -1.0
        };
        if body.x >= boss.position.x {
            side = -side;
        }
        let from = boss.beam_origin();
        let away = sub(body.center, from);
        let near = nearest_on_line(
            from,
            add(from, towards(angle_of(away), Beam::LENGTH)),
            body.center,
        );
        let start = add(near, scale(normal(across(away)), 100.0 * side));
        Beam {
            from,
            angle: angle_of(sub(start, from)),
            alpha: 0.0,
            side_fade: 0.0,
            animation: Animation::new(&BEAM_CHARGE),
            charge: 1.4,
            follow: 0.9,
            active: 0.12,
            fires: false,
            gone: false,
        }
    }

    fn burns(&self, hitbox: Rect) -> bool {
        let start = add(self.from, towards(self.angle, 12.0));
        let end = add(self.from, towards(self.angle, Beam::LENGTH));
        let side = scale(normal(across(sub(end, start))), 2.0);
        [side, scale(side, -1.0), Point::default()]
            .into_iter()
            .any(|by| line_crosses(hitbox, add(start, by), add(end, by)))
    }
}

/// Whether a line touches a box: it ends in there, or crosses an edge.
fn line_crosses(rect: Rect, from: Point, to: Point) -> bool {
    let (left, top) = (rect.x as f32, rect.y as f32);
    let (right, bottom) = (rect.right() as f32, rect.bottom() as f32);
    let inside = |at: Point| at.x >= left && at.x < right && at.y >= top && at.y < bottom;
    if inside(from) || inside(to) {
        return true;
    }
    let crosses = |a: Point, b: Point| {
        let (edge, line) = (sub(b, a), sub(to, from));
        let turn = edge.x * line.y - edge.y * line.x;
        if turn == 0.0 {
            return false;
        }
        let gap = sub(from, a);
        let t = (gap.x * line.y - gap.y * line.x) / turn;
        let u = (gap.x * edge.y - gap.y * edge.x) / turn;
        (0.0..=1.0).contains(&t) && (0.0..=1.0).contains(&u)
    };
    let corners = [
        point(left, top),
        point(right, top),
        point(right, bottom),
        point(left, bottom),
    ];
    (0..4).any(|index| crosses(corners[index], corners[(index + 1) % 4]))
}

impl Stage {
    /// What the player runs into while they move. Badeline's shots are where
    /// the last tick left them. Returns whether they have run into her.
    fn touch_attacks(&mut self) -> bool {
        let Some(body) = self.living() else {
            return false;
        };
        let hit = self
            .boss
            .as_ref()
            .is_some_and(|boss| boss.touches(body.hurtbox));
        // She was in the room before her shots, and takes them all with her.
        if hit {
            return true;
        }
        for index in 0..self.shots.len() {
            let shot = &mut self.shots[index];
            let Point { x, y } = shot.position;
            let touches = x + 2.0 > body.hurtbox.x as f32
                && x - 2.0 < body.hurtbox.right() as f32
                && y + 2.0 > body.hurtbox.y as f32
                && y - 2.0 < body.hurtbox.bottom() as f32;
            if shot.dead || !touches {
                continue;
            }
            if shot.harmless > 0.0 {
                shot.dead = true;
            } else {
                let away = normal(sub(body.center, shot.position));
                self.kill(away);
            }
        }
        false
    }

    fn kill(&mut self, away: Point) {
        if self.invincible {
            return;
        }
        let direction = (away.x, away.y);
        if let Some(body) = self.body.as_mut().filter(|body| !body.dead) {
            body.dead = true;
            self.actions
                .push(Action::Effect(Effect::Kill { direction }));
        }
    }

    /// Shots and beams that were fired in the last tick come into the room now,
    /// unless Badeline was hit meanwhile.
    fn admit_attacks(&mut self) {
        self.shots.retain(|shot| !shot.dead);
        self.beams.retain(|beam| !beam.gone);
        let (shots, beams) = (
            std::mem::take(&mut self.new_shots),
            std::mem::take(&mut self.new_beams),
        );
        if self.boss.as_ref().is_some_and(|boss| !boss.moving) {
            self.shots.extend(shots);
            self.beams.extend(beams);
        }
    }

    fn update_shots(&mut self) {
        let delta = self.delta;
        // The original asks a view of whole pixels.
        let camera = point(self.camera.x.trunc(), self.camera.y.trunc());
        let trails = calc::scene_interval(self.clock, delta, 0.04);
        let Some(boss) = &self.boss else {
            return;
        };
        let hand = boss.shot_origin();
        for shot in &mut self.shots {
            shot.animation.update(delta);
            shot.wave.update(1.4, delta);
            if shot.appear > 0.0 {
                shot.position = hand;
                shot.anchor = hand;
                shot.appear -= delta;
                continue;
            }
            if shot.harmless > 0.0 {
                shot.harmless -= delta;
            }
            shot.anchor = add(shot.anchor, scale(shot.velocity, delta));
            let side = normal(across(shot.velocity));
            let sway = shot.spread * shot.wave.value() * 3.0;
            shot.position = add(shot.anchor, scale(side, sway));
            shot.spread = approach(shot.spread, 1.0, 2.0 * delta);
            if shot.dead {
                continue;
            }
            let at = sub(shot.position, camera);
            let seen = at.x >= -8.0 && at.y >= -8.0 && at.x < 328.0 && at.y < 188.0;
            shot.dead = !seen && shot.was_seen;
            shot.was_seen |= seen;
            if trails {
                self.actions.push(Action::Particles {
                    kind: Particle::ShotTrail,
                    count: 1,
                    at: shot.position,
                    spread: point(2.0, 2.0),
                    angle: Some(angle_of(scale(shot.velocity, -1.0))),
                });
            }
        }
    }

    fn update_beams(&mut self) {
        let delta = self.delta;
        let Some(from) = self.boss.as_ref().map(Boss::beam_origin) else {
            return;
        };
        for index in 0..self.beams.len() {
            let player = self.living();
            let beam = &mut self.beams[index];
            beam.from = from;
            beam.animation.update(delta);
            beam.gone |= beam.fires && beam.animation.done;
            beam.alpha = approach(beam.alpha, 1.0, 2.0 * delta);
            if beam.charge > 0.0 {
                beam.side_fade = approach(beam.side_fade, 1.0, delta);
                let Some(body) = player else {
                    continue;
                };
                beam.follow -= delta;
                beam.charge -= delta;
                if beam.follow > 0.0 && body.center != from {
                    let end = add(from, towards(beam.angle, Beam::LENGTH));
                    let near = nearest_on_line(from, end, body.center);
                    let next = approach_point(near, body.center, 200.0 * delta);
                    beam.angle = angle_of(sub(next, from));
                } else if beam.animation.plays(&BEAM_CHARGE) {
                    beam.animation = Animation::new(&BEAM_LOCK);
                }
                if beam.charge <= 0.0 {
                    let angle = beam.angle;
                    let Point { x, y } = towards(angle, 1.0);
                    self.actions.push(shake((x, y), 0.15));
                    self.scatter_beam(from, angle);
                }
            } else if beam.active > 0.0 {
                beam.side_fade = approach(beam.side_fade, 0.0, delta * 8.0);
                if !beam.fires {
                    beam.fires = true;
                    beam.animation = Animation::new(&BEAM_SHOOT);
                }
                beam.active -= delta;
                if beam.active > 0.0
                    && let Some(body) = player
                    && beam.burns(body.hitbox)
                {
                    self.kill(normal(sub(body.center, from)));
                }
            }
        }
    }

    /// Sparks along the part of a beam that shows.
    fn scatter_beam(&mut self, origin: Point, angle: f32) {
        let start = add(origin, towards(angle, 12.0));
        let end = add(origin, towards(angle, Beam::LENGTH));
        let along = normal(sub(end, start));
        let side = across(along);
        let middle = add(self.camera, point(160.0, 90.0));
        let reach = length(sub(middle, start)) - 12.0;
        let middle = nearest_on_line(start, end, middle);
        for step in (0..200).step_by(12) {
            let step = step as f32;
            for by in [-1.0, 1.0] {
                for (distance, to, back) in [
                    (step, by, false),
                    (step, -by, false),
                    (-step, by, true),
                    (-step, -by, true),
                ] {
                    // Back towards her it stops where the beam starts.
                    if back && (step == 0.0 || step >= reach) {
                        continue;
                    }
                    let off = 2.0 * to + self.random.range(-1.0, 1.0);
                    let flies = if to == by { side } else { scale(side, -1.0) };
                    self.actions.push(Action::Particles {
                        kind: Particle::BeamDissipates,
                        count: 1,
                        at: add(add(middle, scale(along, distance)), scale(side, off)),
                        spread: Point::default(),
                        angle: Some(angle_of(flies)),
                    });
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// The blocks of a fight
// ---------------------------------------------------------------------------

/// Every falling block left of Badeline comes down, one after another.
fn trigger_falling_blocks(stage: &mut Stage) {
    let left_of = stage.boss.as_ref().expect("she is here").position.x;
    let mut count = 0;
    // They are sorted by x.
    for block in &mut stage.blocks {
        let BlockKind::Falls {
            triggered, delay, ..
        } = &mut block.kind
        else {
            continue;
        };
        if !*triggered && (block.area.x as f32) < left_of {
            *triggered = true;
            *delay = 0.4 * count as f32;
            count += 1;
            block.shaking = true;
            block.shake_left = 0.0;
        }
    }
}

/// The blocks of Badeline's last place break, and those of this one start.
fn trigger_moving_blocks(stage: &Shared, node: usize) {
    let of_node = |wanted: usize| -> Vec<usize> {
        let stage = stage.get();
        let blocks = stage.blocks.iter().enumerate();
        blocks
            .filter(|(_, block)| match &block.kind {
                BlockKind::Moves { boss_node, .. } => *boss_node == wanted && !block.gone,
                BlockKind::Falls { .. } => false,
            })
            .map(|(index, _)| index)
            .collect()
    };
    if node > 0 {
        for (order, index) in of_node(node - 1).into_iter().enumerate() {
            let delay = 0.05 * order as f32;
            stage.block(index, |block| {
                if let BlockKind::Moves { breaks, .. } = &mut block.kind {
                    *breaks = true;
                }
            });
            if delay <= 0.0 {
                break_block(&mut stage.get(), index);
                continue;
            }
            let shared = stage.clone();
            stage.block(index, |block| {
                block.shaking = true;
                block.shake_left = delay;
                block.scripts.push(Box::pin(async move {
                    shared.tween(delay, false, |_, _| ()).await;
                    break_block(&mut shared.get(), index);
                }));
            });
        }
    }
    for (order, index) in of_node(node).into_iter().enumerate() {
        let script = Box::pin(move_block(stage.clone(), index, 0.15 * order as f32));
        stage.block(index, |block| block.scripts.push(script));
    }
}

fn break_block(stage: &mut Stage, index: usize) {
    let block = &mut stage.blocks[index];
    block.gone = true;
    block.visible = false;
    let area = block.area;
    stage.world.remove(block.platform);
    let center = middle(area);
    stage.actions.push(Action::BlockGone {
        id: block.platform,
        area,
        debris: Some(point(area.right() as f32 + 10.0, center.y)),
    });
    for x in (0..area.width).step_by(4) {
        for y in (0..area.height).step_by(4) {
            let at = point((area.x + 2 + x) as f32, (area.y + 2 + y) as f32);
            stage.actions.push(Action::Particles {
                kind: Particle::BlockBreaks,
                count: 1,
                at,
                spread: point(2.0, 2.0),
                angle: Some(angle_of(sub(at, center))),
            });
        }
    }
}

/// Goes from place to place until it breaks.
async fn move_block(stage: Shared, index: usize, delay: f32) {
    let mut delay = delay;
    let mut place = 0;
    let mut lit = false;
    // Only this script stops then: a move that has begun still ends.
    let breaks = || {
        stage.block(index, |block| {
            matches!(block.kind, BlockKind::Moves { breaks: true, .. })
        })
    };
    loop {
        let warning = 0.2 + delay + 0.2;
        stage.block(index, |block| {
            block.shaking = true;
            block.shake_left = 0.2 + delay;
        });
        if lit {
            stage.wait(warning).await;
        } else {
            let mut progress = 0.0;
            while progress < 1.0 {
                stage.block(index, |block| block.highlight = cube_in(progress));
                frame().await;
                if breaks() {
                    return;
                }
                progress += stage.delta() / warning;
            }
            stage.block(index, |block| block.highlight = 1.0);
            lit = true;
        }
        if breaks() {
            return;
        }
        delay = 0.0;
        let (id, from, to) = stage.block(index, |block| {
            let BlockKind::Moves { path, .. } = &block.kind else {
                unreachable!("only blocks with a path move");
            };
            place = (place + 1) % path.len();
            let at = point(block.area.x as f32, block.area.y as f32);
            (block.platform, at, path[place])
        });
        let shared = stage.clone();
        stage.block(index, |block| {
            block.scripts.push(Box::pin(async move {
                let push = |stage: &mut Stage, p: f32| {
                    stage.move_solid_to(id, lerp_point(from, to, cube_in(p)));
                    stage.look_at_block(index);
                };
                shared.tween(0.8, false, push).await;
                stop_block(&mut shared.get(), index, sub(to, from));
            }));
        });
        stage.wait(0.8).await;
        if breaks() {
            return;
        }
    }
}

fn stop_block(stage: &mut Stage, index: usize, moved: Point) {
    let area = stage.blocks[index].area;
    let ahead = scale(normal(moved), 2.0);
    let ahead = area.offset(
        ahead.x.round_ties_even() as i32,
        ahead.y.round_ties_even() as i32,
    );
    if stage.world.terrain().overlaps(ahead) {
        let event = "event:/game/06_reflection/fallblock_boss_impact";
        stage.actions.push(sound(event, middle(area)));
        return;
    }
    let (x, y) = (area.x as f32, area.y as f32);
    let angle = angle_of(moved);
    let mut puff = |at: Point| {
        stage.actions.push(Action::Particles {
            kind: Particle::BlockStops,
            count: 1,
            at,
            spread: Point::default(),
            angle: Some(angle),
        });
    };
    if moved.x != 0.0 {
        let side = if moved.x > 0.0 {
            x + area.width as f32 - 1.0
        } else {
            x
        };
        for step in (0..area.height).step_by(4) {
            puff(point(side, y + 2.0 + step as f32));
        }
    }
    if moved.y != 0.0 {
        let side = if moved.y > 0.0 {
            y + area.height as f32 - 1.0
        } else {
            y
        };
        for step in (0..area.width).step_by(4) {
            puff(point(x + 2.0 + step as f32, side));
        }
    }
}

/// Waits, shakes, falls and lands, for as long as nothing solid is below.
async fn drop_block(stage: Shared, index: usize) {
    let shake_sound = "event:/game/06_reflection/fallblock_boss_shake";
    let land_sound = "event:/game/06_reflection/fallblock_boss_impact";
    let is_triggered = |block: &mut Block| {
        matches!(
            block.kind,
            BlockKind::Falls {
                triggered: true,
                ..
            }
        )
    };
    while !stage.block(index, is_triggered) {
        frame().await;
    }
    let delay = |by: f32| {
        stage.block(index, |block| match &mut block.kind {
            BlockKind::Falls { delay, .. } => {
                *delay -= by;
                *delay
            }
            BlockKind::Moves { .. } => 0.0,
        })
    };
    while delay(0.0) > 0.0 {
        delay(stage.delta());
        frame().await;
    }
    let shakes = |on: bool| {
        stage.block(index, |block| {
            block.shaking = on;
            block.shake_left = 0.0;
        });
    };
    let glow = |to: f32| {
        let shared = stage.clone();
        stage.block(index, |block| {
            block.scripts.push(Box::pin(async move {
                let from = shared.block(index, |block| block.highlight);
                let fade = |stage: &mut Stage, p: f32| {
                    stage.blocks[index].highlight = lerp(from, to, cube_in_out(p));
                };
                shared.sweep(1.0 / 0.5, fade).await;
                shared.block(index, |block| block.highlight = to);
            }));
        });
    };
    stage.block(index, |block| {
        if let BlockKind::Falls { fell, .. } = &mut block.kind {
            *fell = true;
        }
    });
    let id = stage.block(index, |block| block.platform);
    loop {
        let area = stage.block(index, |block| block.area);
        stage.sound(shake_sound, middle(area));
        shakes(true);
        glow(1.0);
        stage.wait(0.2).await;
        let mut left = 0.2;
        while left > 0.0 {
            frame().await;
            left -= stage.delta();
        }
        shakes(false);
        let mut speed = 0.0;
        loop {
            let delta = stage.delta();
            speed = approach(speed, 130.0, 500.0 * delta);
            let landed = {
                let mut stage = stage.get();
                let landed = stage.move_solid(id, Axis::Y, speed * delta, true);
                stage.look_at_block(index);
                landed
            };
            if landed {
                break;
            }
            let area = stage.block(index, |block| block.area);
            let bounds = stage.get().bounds;
            let bottom = bounds.y + bounds.height;
            let rests = || stage.get().is_supported(id, area, false);
            if area.y > bottom + 16 || area.y > bottom - 1 && rests() {
                return lose_block(&stage, index).await;
            }
            frame().await;
        }
        let area = stage.block(index, |block| block.area);
        let foot = point(middle(area).x, area.bottom() as f32);
        stage.sound(land_sound, foot);
        stage.act(shake((0.0, 1.0), 0.2));
        glow(0.0);
        shakes(true);
        stage.wait(0.2).await;
        shakes(false);
        if stage.get().world.terrain().overlaps(area.offset(0, 1)) {
            return;
        }
        while stage.get().is_supported(id, area, true) {
            stage.wait(0.1).await;
        }
    }
}

/// The block left the room. It still shakes the one below.
async fn lose_block(stage: &Shared, index: usize) {
    let (id, area) = stage.block(index, |block| {
        block.visible = false;
        (block.platform, block.area)
    });
    if let Some(platform) = stage.get().world.platform_mut(id) {
        platform.collidable = false;
    }
    stage.wait(0.2).await;
    let (x, y) = (middle(area).x as i32, area.bottom() + 12);
    let lies_below = stage.get().rooms.iter().any(|room| {
        (room.x..room.x + room.width).contains(&x) && (room.y..room.y + room.height).contains(&y)
    });
    if lies_below {
        stage.wait(0.2).await;
        stage.shake();
    }
    stage.block(index, |block| block.gone = true);
    stage.get().world.remove(id);
    stage.act(Action::BlockGone {
        id,
        area,
        debris: None,
    });
}

impl Stage {
    /// Whether another platform is right below this one.
    fn is_supported(&mut self, id: PlatformId, area: Rect, one_ways: bool) -> bool {
        let below = area.offset(0, 1);
        let world = &mut self.world;
        // It must not count itself.
        let hide = |world: &mut World, on: bool| {
            world
                .platform_mut(id)
                .is_some_and(|platform| std::mem::replace(&mut platform.collidable, on))
        };
        let was = hide(world, false);
        let supported = world.solid_at(below).is_some()
            || one_ways && world.one_ways_at(below).next().is_some();
        hide(world, was);
        supported
    }

    fn look_at_block(&mut self, index: usize) {
        let block = &mut self.blocks[index];
        if let Some(platform) = self.world.platform(block.platform) {
            block.area = platform.rect;
        }
    }
}

fn update_blocks(stage: &Shared) {
    let count = stage.get().blocks.len();
    for index in 0..count {
        if stage.block(index, |block| block.gone) {
            continue;
        }
        step_scripts(stage, |stage| Some(&mut stage.blocks[index].scripts));
        // Then `Platform.Update` counts the shaking down.
        let mut stage = stage.get();
        let delta = stage.delta;
        let block = &mut stage.blocks[index];
        if block.shaking && block.shake_left > 0.0 {
            block.shake_left -= delta;
            block.shaking = block.shake_left > 0.0;
        }
    }
}

// ---------------------------------------------------------------------------
// The lake, Granny, and the first words of the fight
// ---------------------------------------------------------------------------

async fn look_into_lake(stage: Shared, x: i32) {
    stage.get().cutscene = Some(Cutscene::Lake);
    stage.puppet(|_| ());
    stage.get().follows_camera = true;
    nested(stage.walk_to_exactly(x)).await;
    stage.wait(0.1).await;
    stage.face(Facing::Right);
    stage.wait(0.1).await;
    nested(stage.zoom_to(point(200.0, 90.0), 2.0, 1.0)).await;
    nested(stage.say(Line::Lake, &[])).await;
    nested(stage.zoom_back(0.5)).await;
    end_lake(&stage);
    stage.get().cutscene = None;
}

fn end_lake(stage: &Shared) {
    stage.release();
    stage.set_flag(REFLECTION_FLAG);
}

/// `talk` counts from 0. The first starts by itself.
async fn talk_to_granny(stage: Shared, talk: usize) {
    stage.get().cutscene = Some(Cutscene::Granny);
    stage.puppet(|_| ());
    stage.get().follows_camera = true;
    let x = stage.granny(|granny| granny.npc.position.x);
    if talk == 0 {
        nested(stage.walk_to(x - 40.0)).await;
        stage.face(Facing::Right);
        let cues = &[
            Cue::ZoomIn,
            Cue::Laugh,
            Cue::StopLaughing,
            Cue::WalkRight,
            Cue::WalkLeft,
            Cue::Wait(0.8),
            Cue::TurnRight,
        ];
        nested(stage.say(Line::Granny, cues)).await;
    } else {
        nested(zoom_in_on_granny(&stage)).await;
        nested(stage.walk_to(x - 20.0)).await;
        stage.face(Facing::Right);
        let line = if talk == 1 {
            Line::GrannyB
        } else {
            Line::GrannyC
        };
        nested(stage.say(line, &[])).await;
    }
    nested(stage.zoom_back(0.5)).await;
    end_granny(&stage);
    stage.get().cutscene = None;
}

fn end_granny(stage: &Shared) {
    stage.release();
    let talk = stage.granny(|granny| {
        granny.npc.animation.play(&GRANNY_IDLE);
        granny.talks - 1
    });
    stage.set_flag(&format!("{GRANNY_FLAG}{talk}"));
}

async fn zoom_in_on_granny(stage: &Shared) {
    let granny = stage.granny(|granny| granny.npc.position);
    let middle = lerp_point(granny, stage.body().position(), 0.5);
    let focus = add(sub(middle, stage.get().camera), point(0.0, -20.0));
    nested(stage.zoom_to(focus, 2.0, 0.5)).await;
}

async fn step_aside(stage: &Shared, side: i32) {
    stage.wait(0.1).await;
    stage.face(facing(side));
    let x = stage.body().x as i32 + 8 * side;
    nested(stage.walk_to_exactly(x)).await;
    stage.wait(0.1).await;
}

/// Badeline lies as if dead until the player comes near.
async fn wake_boss(stage: Shared, x: f32) {
    stage.get().cutscene = Some(Cutscene::BossIntro);
    stage.puppet(|_| ());
    stage.land().await;
    stage.face(Facing::Right);
    let to = {
        let stage = stage.get();
        let boss = stage.boss.as_ref().expect("the room has her");
        let player = stage.body.expect("the player has been seen");
        let bottom = (stage.bounds.y + stage.bounds.height) as f32;
        point((player.x + boss.position.x) / 2.0 - 160.0, bottom - 180.0)
    };
    let shared = stage.clone();
    stage.spawn(Turn::Late, async move {
        shared.pan_camera(to, 1.0, cube_in_out, 0.0).await;
    });
    stage.wait(0.5).await;
    nested(stage.walk_to_exactly((x - 8.0) as i32)).await;
    stage.face(Facing::Right);
    nested(stage.say(Line::BossStart, &[Cue::BossRises, Cue::StepForward])).await;
    nested(stage.zoom_back(0.5)).await;
    end_boss_intro(&stage);
    stage.get().cutscene = None;
}

async fn raise_boss(stage: &Shared) {
    let shared = stage.clone();
    stage.spawn(Turn::Late, async move {
        shared.zoom_to(point(170.0, 110.0), 2.0, 1.0).await;
    });
    let (at, end) = stage.boss(|boss| {
        boss.sitting = false;
        boss.look = Look::Normal {
            moves: Moves::new("fallSlow"),
            mirrored: true,
        };
        (boss.position, boss.nodes[0])
    });
    stage.sound("event:/char/badeline/boss_prefight_getup", at);
    stage.get().boss_mood = Some(Mood::default());
    let rise = |stage: &mut Stage, p: f32| {
        if let Some(boss) = &mut stage.boss {
            boss.position.y = lerp(at.y, end.y, cube_in_out(p));
        }
    };
    stage.sweep(4.0, rise).await;
}

fn end_boss_intro(stage: &Shared) {
    stage.release();
    stage.boss(|boss| {
        boss.position = boss.nodes[0];
        boss.sitting = false;
        if let Look::Normal { moves, mirrored } = &mut boss.look {
            *mirrored = true;
            moves.play("laugh");
        }
    });
    stage.get().boss_mood = None;
    stage.set_flag(BOSS_INTRO_FLAG);
}

/// Halfway through the fight, both stop for a breath.
async fn pause_fight(stage: Shared) {
    // It looks for the player, and even once it has them waits a frame.
    stage.get().cutscene = Some(Cutscene::BossMiddle);
    frame().await;
    stage.act(Action::StartDummy);
    stage.land().await;
    let x = stage.body().x as i32 + 20;
    nested(stage.walk_player_to(x, 1.0)).await;
    nested(stage.zoom_to(point(80.0, 110.0), 2.0, 0.5)).await;
    nested(stage.say(Line::BossMiddle, &[])).await;
    stage.wait(0.1).await;
    nested(stage.zoom_back(0.4)).await;
    end_pause(&stage);
    stage.get().cutscene = None;
}

fn end_pause(stage: &Shared) {
    stage.act(Action::EndDummy);
    hit_boss(stage, false);
    stage.set_flag(BOSS_MID_FLAG);
}

// ---------------------------------------------------------------------------
// The campfire
// ---------------------------------------------------------------------------

/// One thing to say, where it leads, and what must have been said before.
struct Choice {
    question: Question,
    next: Topic,
    needs: &'static [Question],
    /// It goes once all of these were asked.
    until: &'static [Question],
    repeats: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Topic {
    Talk,
    Sleep,
    End,
}

const fn choice(
    question: Question,
    next: Topic,
    needs: &'static [Question],
    until: &'static [Question],
    repeats: bool,
) -> Choice {
    Choice {
        question,
        next,
        needs,
        until,
        repeats,
    }
}

const TALK_CHOICES: [Choice; 14] = {
    use Question::*;
    use Topic::{End, Sleep as ToSleep, Talk};
    [
        choice(OutFor, Talk, &[], &[Why], false),
        choice(Temple, Talk, &[Trust], &[], false),
        choice(Trust, Talk, &[Explain], &[], false),
        choice(Family, Talk, &[Trust, Why], &[], false),
        choice(Grandpa, Talk, &[Family, Defense], &[], false),
        choice(Tips, Talk, &[Grandpa], &[], false),
        choice(Explain, Talk, &[], &[], false),
        choice(ThankYou, Talk, &[Explain], &[], false),
        choice(Why, Talk, &[Explain, Trust], &[], false),
        choice(Depression, Talk, &[Why], &[], false),
        choice(Defense, Talk, &[Depression], &[], false),
        choice(Vacation, Talk, &[Depression], &[], false),
        choice(Selfie, End, &[Defense, Grandpa], &[], false),
        choice(Sleep, ToSleep, &[Why], &[Defense, Grandpa], true),
    ]
};

const SLEEP_CHOICES: [Choice; 2] = [
    choice(Question::SleepCancel, Topic::Talk, &[], &[], true),
    choice(Question::SleepConfirm, Topic::End, &[], &[], false),
];

impl Choice {
    fn is_open(&self, asked: &HashSet<Question>) -> bool {
        let was_asked = |question: &Question| asked.contains(question);
        (self.repeats || !was_asked(&self.question))
            && self.needs.iter().all(was_asked)
            && (self.until.is_empty() || !self.until.iter().all(was_asked))
    }
}

/// Sets the stage before the room shows.
fn begin_campfire(stage: &mut Stage) {
    stage.cutscene = Some(Cutscene::Campfire);
    stage.actions.push(Action::PlayMusic(None));
    stage.actions.push(Action::SetColorGrade(None));
    stage.actions.push(Action::SnapBloom(0.0));
    let flag = Effect::SetFlag(DUSK_FLAG.into());
    stage.actions.push(Action::Effect(flag));
    let left = stage.bounds.x as f32;
    let fire = stage
        .fire
        .as_ref()
        .expect("the plateau has a fire")
        .position;
    stage.move_camera(point(left, fire.y - 144.0));
    stage.zoom = Zoom {
        factor: 2.0,
        focus: point(80.0, 120.0),
    };
    if let Some(theo) = &mut stage.theo {
        theo.position.x = left - 48.0;
    }
    stage.light = 0.0;
    let y = stage.body.expect("the player has arrived").y as i32;
    stage.actions.push(Action::PlacePlayer((stage.bounds.x - 40, y)));
    stage.actions.push(Action::StartDummy);
}

async fn camp(stage: Shared) {
    begin_campfire(&mut stage.get());
    stage.wait(0.1).await;
    let shared = stage.clone();
    stage.spawn(Turn::Late, async move {
        while shared.get().light < 1.0 {
            {
                let stage = &mut *shared.get();
                stage.light = approach(stage.light, 1.0, stage.delta * 2.0);
            }
            frame().await;
        }
    });
    let start = stage.get().camera;
    let shared = stage.clone();
    stage.spawn(Turn::Late, async move {
        let to = point(start.x + 90.0, start.y);
        shared.pan_camera(to, 6.0, crate::runtime::ease::cube_in, 0.0).await;
    });
    stage.act(Action::PlayerAnimation(Some("carryTheoWalk")));
    let mut seconds = 0.0;
    while seconds < 3.5 {
        let step = 32.0 * stage.delta();
        stage.act(Action::MoveNaively(vec2(step, 0.0)));
        frame().await;
        seconds += stage.delta();
    }
    stage.act(Action::PlayerAnimation(Some("carryTheoCollapse")));
    let at = stage.body().position();
    stage.sound("event:/char/madeline/theo_collapse", at);
    stage.wait(0.3).await;
    let at = add(stage.body().position(), point(16.0, 1.0));
    for (kind, count, width) in [(Particle::Snow, 2, 4.0), (Particle::SnowB, 12, 10.0)] {
        stage.act(Action::Particles {
            kind,
            count,
            at,
            spread: point(width, 0.0),
            angle: None,
        });
    }
    stage.wait(0.7).await;
    stage.start_fade(1.5, true);
    nested(stage.wipe_done()).await;
    stage.get().light_fire();
    stage.wait(2.45).await;
    let fire = {
        let stage = &mut *stage.get();
        let fire = stage.fire.as_ref().expect("it burns").position;
        stage.theo = Some(Npc {
            animation: Animation::ended(&THEO_SLEEP),
            glow: Some(PLATEAU_GLOW),
            ..Npc::new(point(fire.x - 16.0, fire.y), &THEO_SLEEP, 1.0, true)
        });
        fire
    };
    stage.act(Action::PlacePlayer((fire.x as i32 + 20, fire.y as i32)));
    stage.act(Action::FacePlayer(Facing::Left));
    stage.act(Action::PlayerAnimation(Some("asleep")));
    stage.set_flag(STARS_FLAG);
    stage.act(Action::ClearFlag(DUSK_FLAG));
    stage.start_fade(0.5, false);
    frame().await;
    {
        let mut stage = stage.get();
        stage.zoom = Zoom::default();
        stage.move_camera(point(fire.x - 160.0, fire.y - 140.0));
    }
    stage.wait(3.0).await;
    let event = "event:/music/lvl6/madeline_and_theo";
    stage.act(Action::PlayMusic(Some(event)));
    stage.wait(1.5).await;
    let at = stage.theo(|theo| {
        theo.wiggle.insert(Wiggle::new(0.6, 3.0)).start();
        theo.scale = point(1.1, 1.1);
        theo.position
    });
    stage.act(Action::Particles {
        kind: Particle::TheoWakes,
        count: 4,
        at: add(at, point(-4.0, -14.0)),
        spread: point(3.0, 3.0),
        angle: None,
    });
    stage.wait(0.5).await;
    stage.theo(|theo| theo.animation.play(&THEO_WAKE));
    stage.wait(1.0).await;
    stage.act(Action::PlayerAnimation(Some("halfWakeUp")));
    stage.wait(0.25).await;
    nested(stage.say(Line::Campfire, &[])).await;
    chat_at_fire(&stage).await;
    stage.start_fade(3.0, true);
    nested(stage.wipe_done()).await;
    end_campfire(&stage, false);
    stage.get().cutscene = None;
}

async fn chat_at_fire(stage: &Shared) {
    let mut asked = HashSet::new();
    let mut topic = Topic::Talk;
    let mut ease = 0.0;
    while topic != Topic::End {
        let choices: &[Choice] = match topic {
            Topic::Talk => &TALK_CHOICES,
            _ => &SLEEP_CHOICES,
        };
        let open: Vec<&Choice> = choices.iter().filter(|it| it.is_open(&asked)).collect();
        if open.is_empty() {
            break;
        }
        stage.get().chat = Some(Chat {
            options: open.iter().map(|it| (it.question, 0.0)).collect(),
            ease,
            chosen: 0,
        });
        let click = |event| stage.sound(event, Point::default());
        let show = |ease: f32| {
            if let Some(chat) = &mut stage.get().chat {
                chat.ease = ease;
            }
        };
        click("event:/ui/game/chatoptions_appear");
        loop {
            ease += stage.delta() * 4.0;
            show(ease);
            if ease >= 1.0 {
                break;
            }
            frame().await;
        }
        ease = 1.0;
        show(ease);
        stage.wait(0.25).await;
        let mut chosen = 0;
        while !stage.get().confirm {
            let (up, down) = {
                let stage = stage.get();
                (stage.up, stage.down)
            };
            if up && chosen > 0 {
                click("event:/ui/game/chatoptions_roll_up");
                chosen -= 1;
            } else if down && chosen + 1 < open.len() {
                click("event:/ui/game/chatoptions_roll_down");
                chosen += 1;
            }
            if let Some(chat) = &mut stage.get().chat {
                chat.chosen = chosen;
            }
            frame().await;
        }
        click("event:/ui/game/chatoptions_select");
        loop {
            ease -= stage.delta() * 4.0;
            show(ease);
            if ease <= 0.0 {
                break;
            }
            frame().await;
        }
        let picked = open[chosen];
        asked.insert(picked.question);
        stage.get().chat = None;
        let answer = stage.get().texts.answers[picked.question as usize].clone();
        let cues = &[Cue::Wait(0.8), Cue::TakeSelfie, Cue::Wait(0.5)];
        nested(stage.read(answer, cues)).await;
        topic = picked.next;
    }
}

/// Both sit up for a photo, and lie down again.
async fn take_selfie(stage: &Shared) {
    let shared = stage.clone();
    stage.spawn(Turn::Late, async move {
        shared.zoom_to(point(160.0, 105.0), 2.0, 0.5).await;
    });
    stage.wait(0.1).await;
    let at = stage.theo(|theo| {
        theo.animation.play(&THEO_IDLE);
        theo.position
    });
    let shared = stage.clone();
    stage.spawn(Turn::Late, async move {
        shared.tween(0.25, false, |_, _| ()).await;
        shared.theo(|theo| theo.scale.x = -1.0);
    });
    stage.act(Action::PlayerAnimation(None));
    nested(stage.walk_player_to((at.x + 5.0) as i32, 0.7)).await;
    stage.wait(0.2).await;
    stage.sound("event:/game/02_old_site/theoselfie_foley", at);
    stage.theo(|theo| theo.animation.play(&THEO_SELFIE));
    stage.wait(1.0).await;
    nested(show_photo(stage)).await;
    stage.wait(0.5).await;
    nested(stage.zoom_back(0.5)).await;
    stage.wait(0.2).await;
    stage.theo(|theo| theo.scale.x = 1.0);
    let bed = stage
        .get()
        .fire
        .as_ref()
        .map_or(0.0, |fire| fire.position.x + 20.0);
    nested(stage.walk_player_to(bed as i32, 0.7)).await;
    stage.theo(|theo| theo.animation.play(&THEO_WAKE));
    // The original waits for a double here, which its coroutines ignore.
    frame().await;
    stage.act(Action::FacePlayer(Facing::Left));
    stage.act(Action::PlayerAnimation(Some("sleep")));
    stage.wait(2.0).await;
    stage.act(Action::PlayerAnimation(Some("halfWakeUp")));
}

async fn show_photo(stage: &Shared) {
    let hear = |event| stage.sound(event, Point::default());
    let place = |from: Point, to: Point, turn: (f32, f32), move_by: f32, turn_by: f32| {
        if let Some(selfie) = &mut stage.get().selfie {
            selfie.position = lerp_point(from, to, move_by);
            selfie.rotation = lerp(turn.0, turn.1, turn_by);
        }
    };
    /// The picture is square.
    const SIZE: f32 = 800.0;
    let middle = point(960.0, 540.0);
    let back_in = |t: f32| t * t * (2.70158 * t - 1.70158);
    stage.act(flash(1.0));
    stage.wait(0.5).await;
    nested(async {
        hear("event:/game/02_old_site/theoselfie_photo_in");
        stage.get().selfie = Some(Selfie::default());
        let from = point(992.0, 1080.0 + SIZE / 2.0);
        let mut percent = 0.0;
        while percent < 1.0 {
            percent += stage.delta();
            let turn = 1.0 - back_in(1.0 - percent);
            place(from, middle, (0.5, 0.0), cube_out(percent), turn);
            frame().await;
        }
    })
    .await;
    let set_waiting = |waiting| {
        if let Some(selfie) = &mut stage.get().selfie {
            selfie.waiting = waiting;
        }
    };
    nested(async {
        set_waiting(true);
        let pressed = || {
            let stage = stage.get();
            stage.confirm || stage.cancel
        };
        while !pressed() {
            frame().await;
        }
        hear("event:/ui/main/button_lowkey");
        set_waiting(false);
    })
    .await;
    nested(async {
        hear("event:/game/02_old_site/theoselfie_photo_out");
        let to = point(928.0, -SIZE / 2.0);
        let mut percent = 0.0;
        while percent < 1.0 {
            percent += stage.delta() * 2.0;
            let ease = back_in(percent);
            place(middle, to, (0.0, -0.15), ease, ease);
            frame().await;
        }
        frame().await;
        stage.get().selfie = None;
    })
    .await;
}

/// The player falls asleep, or already has if this was `skipped`.
fn end_campfire(shared: &Shared, skipped: bool) {
    if !skipped {
        shared.get().zoom = Zoom {
            factor: 2.0,
            focus: point(160.0, 120.0),
        };
        shared.start_fade(3.0, false);
        let zoomed = shared.clone();
        let zoom = Box::pin(async move { zoomed.zoom_back(3.0).await });
        shared.get().wipe_zoom = Some(zoom);
    }
    shared.set_flag(CAMPFIRE_FLAG);
    let stage = &mut *shared.get();
    stage.selfie = None;
    stage.chat = None;
    stage.dreaming = true;
    let fire = stage.fire.as_ref().expect("it burns").position;
    let feather = point(
        stage.bounds.x as f32 + 272.0,
        stage.bounds.y as f32 + 2616.0,
    );
    stage.actions.extend([
        Action::ClearFlag(STARS_FLAG),
        Action::ClearFlag(DUSK_FLAG),
        Action::SetDreaming(true),
        Action::AddFeather(feather),
        Action::SetBloom(1.0),
    ]);
    if let Some(fire) = &mut stage.fire {
        fire.animation.play(&FIRE_DREAM);
        fire.lit = true;
    }
    stage.actions.push(Action::StartSound {
        voice: Voice::Campfire,
        event: "event:/env/local/campfire_loop",
        at: fire,
    });
    stage.theo = Some(Npc {
        animation: Animation::ended(&THEO_SLEEP),
        glow: Some(PLATEAU_GLOW),
        ..Npc::new(point(fire.x - 16.0, fire.y), &THEO_SLEEP, 1.0, true)
    });
    let bed = point(fire.x + 20.0, fire.y);
    stage.actions.extend([
        Action::PlayerAnimation(Some("asleep")),
        Action::PlacePlayer((bed.x as i32, bed.y as i32)),
        Action::WakePlayer,
        Action::FacePlayer(Facing::Left),
        Action::CenterCamera,
    ]);
    if skipped {
        stage.actions.push(Action::EndDummy);
    }
    let camera_start = point(stage.bounds.x as f32, fire.y - 144.0);
    stage.star_joins = true;
    stage.star_end = Some(StarEnd {
        waiting: true,
        player_start: bed,
        camera_start,
        shaking: false,
        lights_sink: false,
        spinning: false,
        circling: false,
        grabs: 0,
        bob: 0.0,
        bob_target: 0.0,
        bob_y: 0.0,
        anxiety: 0.0,
        wave: Sine::default(),
        jitter: 0.0,
    });
}

// ---------------------------------------------------------------------------
// The climb through the dream
// ---------------------------------------------------------------------------

impl Stage {
    fn light_fire(&mut self) {
        let Some(fire) = &mut self.fire else {
            return;
        };
        fire.lit = true;
        fire.animation.play(&FIRE_BURN);
        let at = fire.position;
        // It was here before the scene lit it, so it starts with a crackle.
        self.actions
            .push(sound("event:/env/local/campfire_start", at));
        self.actions.push(Action::StartSound {
            voice: Voice::Campfire,
            event: "event:/env/local/campfire_loop",
            at,
        });
    }

    /// The music and the view follow how high the player has come.
    fn update_star_music(&mut self) {
        let Some(mut waited) = self.star_music else {
            return;
        };
        let top = self.bounds.y as f32;
        let mut low = 1.0;
        if let Some(body) = self.living() {
            low = clamped_map(body.center.y, top + 1800.0, top + 80.0, 1.0, 0.0);
            let is_up = self.camera_offset.y == -38.4;
            if is_up == body.flies {
                waited = 0.0;
            } else {
                waited += self.delta;
                if waited >= if is_up { 0.5 } else { 0.1 } {
                    waited = 0.0;
                    self.set_camera_offset(if is_up { -12.8 } else { -38.4 });
                }
            }
        }
        self.actions.extend([
            Action::SetMusicParameter("layer1", low),
            Action::SetMusicParameter("layer2", 1.0 - low),
        ]);
        self.star_music = Some(waited);
    }

    /// Only one of the first three layers of the music plays.
    fn set_music_layer(&mut self, layer: usize) {
        for (index, name) in ["layer1", "layer2", "layer3"].into_iter().enumerate() {
            let value = f32::from(u8::from(index + 1 == layer));
            self.actions.push(Action::SetMusicParameter(name, value));
        }
    }

    /// What closes the scene's tick, before the player moves. Returns whether
    /// the scene starts.
    fn update_star_end(&mut self) -> bool {
        let (delta, clock) = (self.delta, self.clock);
        let body = self.living();
        let Some(end) = &mut self.star_end else {
            return false;
        };
        let line = (self.bounds.y + 160) as f32;
        let starts = end.waiting && body.is_some_and(|body| body.y <= line);
        if starts {
            end.waiting = false;
        }
        end.wave.update(0.3, delta);
        if end.shaking {
            self.actions.push(shake((0.0, 0.0), 0.2));
        }
        if calc::scene_interval(clock, delta, 0.1) {
            end.jitter = self.random.range(-0.1, 0.1);
        }
        let wave = end.jitter + end.wave.value() * 0.6;
        self.anxiety = end.anxiety * wave.max(0.0);
        end.bob = approach(end.bob, end.bob_target, 12.0 * delta);
        if end.bob > 0.0
            && let Some(puppet) = &mut self.puppet
        {
            let y = end.bob_y + sin(clock * 2.0) * 3.0 * end.bob;
            puppet.put(point(puppet.place().x, y));
        }
        starts
    }

    fn put_player(&mut self, at: Point) {
        if let Some(puppet) = &mut self.puppet {
            puppet.put(at);
        }
    }

    /// The hair chases the falling player from below.
    fn lead_tentacles(&mut self, below: [f32; 2]) {
        let Some(at) = self.puppet.as_ref().map(Puppet::place) else {
            return;
        };
        // `Rectangle.Center`, in whole pixels.
        let x = (self.bounds.x + self.bounds.width / 2) as f32;
        for layer in &mut self.tentacles {
            layer.nodes = below.map(|down| point(x, at.y + down)).to_vec();
        }
    }
}

async fn end_climb(stage: Shared) {
    let (center, x) = {
        let stage = &mut *stage.get();
        stage.star_music = None;
        for block in &stage.star_blocks {
            if let Some(platform) = stage.world.platform_mut(block.platform) {
                platform.collidable = false;
            }
        }
        stage.set_camera_offset(-30.0);
        let x = (stage.bounds.x + 160) as f32;
        (point(x, (stage.bounds.y + 150) as f32), x)
    };
    let pans: [(f32, f32, fn(f32) -> f32, f32); 2] =
        [(70.0, 1.5, cube_out, 0.0), (120.0, 2.0, cube_in_out, 1.5)];
    for (up, seconds, ease, delay) in pans {
        let shared = stage.clone();
        stage.spawn(Turn::Early, async move {
            let to = add(center, point(-160.0, -up));
            shared.pan_camera(to, seconds, ease, delay).await;
        });
    }
    let shared = stage.clone();
    stage.spawn(Turn::Early, async move {
        let sink = |stage: &mut Stage, p: f32| {
            stage.lights_down = cube_in_out(p) * 32.0;
            stage.show_lights();
        };
        shared.tween(3.0, false, sink).await;
    });
    stage.puppet(|puppet| {
        puppet.falls = false;
        puppet.animates = false;
        puppet.animation = Some("fallSlow");
        puppet.speed = vec2(0.0, -80.0);
        puppet.facing = Facing::Right;
    });
    stage.act(Action::SetDashes(1));
    loop {
        let delta = stage.delta();
        let arrived = stage.puppet(|puppet| {
            if puppet.speed == Vec2::ZERO && puppet.place() == center {
                return true;
            }
            let speed = point(puppet.speed.x, puppet.speed.y);
            let speed = approach_point(speed, Point::default(), 200.0 * delta);
            puppet.speed = vec2(speed.x, speed.y);
            puppet.put(approach_point(puppet.place(), center, 64.0 * delta));
            false
        });
        if arrived {
            break;
        }
        frame().await;
    }
    stage.pose("spin");
    stage.wait(3.5).await;
    stage.face(Facing::Right);
    let start = stage.puppet(|puppet| puppet.place());
    stage.get().double = Some(Double::new(start));
    stage.burst(start, 0.5, (8.0, 48.0), 0.5);
    stage.act(Action::Particles {
        kind: Particle::Split,
        count: 16,
        at: stage.body().center,
        spread: point(6.0, 6.0),
        angle: None,
    });
    stage.sound("event:/char/badeline/maddy_split", Point::default());
    stage.star_end(|end| end.bob_y = center.y);
    let target = point(center.x - 30.0, center.y);
    let mut progress: f32 = 0.0;
    while progress <= 1.0 {
        frame().await;
        let at = lerp_point(start, target, cube_out(progress.min(1.0)));
        stage.get().put_player(at);
        stage.double(|double| double.position = point(x + (x - at.x), at.y));
        progress += 2.0 * stage.delta();
    }
    stage.star_end(|end| end.spinning = true);
    stage.spawn(Turn::Early, spin_together(stage.clone()));
    stage.get().set_music_layer(2);
    stage.wait(1.0).await;
    let cues = &[
        Cue::TentaclesAppear,
        Cue::TentaclesGrab,
        Cue::Feather,
        Cue::EndFeather,
        Cue::CirclePlayer,
    ];
    nested(stage.say(Line::Dreaming, cues)).await;
    pull_down(&stage).await;
    break_plateau(&stage).await;
    // A wipe tells that it is over two ticks after it has closed.
    frame().await;
    leave_plateau(&mut stage.get(), false);
}

/// The two of them turn around each other, until the hair comes.
async fn spin_together(stage: Shared) {
    let start = stage.puppet(|puppet| {
        puppet.animation = Some("spin");
        puppet.place()
    });
    let other = stage.double(|double| {
        double.moves.play("spin");
        double.scale.x = 1.0;
        double.position
    });
    let center = scale(add(start, other), 0.5);
    let reach = (start.x - center.x).abs();
    let mut angle = FRAC_PI_2;
    while stage.star_end(|end| end.spinning) {
        let frame_now = (angle / TAU * 14.0 + 10.0) as i32;
        stage.act(Action::SetPlayerFrame(frame_now));
        let away = point(sin(angle) * reach, f64::from(angle).cos() as f32 * 8.0);
        stage.get().put_player(sub(center, away));
        stage.double(|double| {
            double.frame = Some(frame_now + 7);
            double.position = add(center, away);
        });
        angle += stage.delta() * 2.0;
        frame().await;
    }
    let from = stage.puppet(|puppet| {
        puppet.facing = Facing::Right;
        puppet.animation = Some("fallSlow");
        puppet.place()
    });
    let other_from = stage.double(|double| {
        double.frame = None;
        double.scale.x = -1.0;
        double.moves.play("angry");
        double.mood.is_off = true;
        double.position
    });
    let part = |stage: &mut Stage, p: f32| {
        stage.put_player(lerp_point(from, start, cube_out(p)));
        if let Some(double) = &mut stage.double {
            double.position = lerp_point(other_from, other, cube_out(p));
        }
    };
    stage.sweep(3.0, part).await;
}

/// A layer of hair comes up from below.
async fn show_tentacles(stage: &Shared) {
    let grabs = stage.star_end(|end| {
        end.grabs += 1;
        end.anxiety += 0.1;
        end.grabs
    });
    let event = match grabs {
        1 => "event:/game/06_reflection/badeline_freakout_1",
        2 => "event:/game/06_reflection/badeline_freakout_2",
        3 => "event:/game/06_reflection/badeline_freakout_3",
        _ => "event:/game/06_reflection/badeline_freakout_4",
    };
    stage.sound(event, Point::default());
    if !stage.star_end(|end| std::mem::replace(&mut end.lights_sink, true)) {
        let shared = stage.clone();
        stage.spawn(Turn::Early, async move {
            while shared.get().northern_lights > 0.0 {
                {
                    let stage = &mut *shared.get();
                    stage.northern_lights -= stage.delta * 0.5;
                    stage.show_lights();
                }
                frame().await;
            }
        });
    }
    stage.shake();
    {
        let stage = &mut *stage.get();
        if grabs == 1 {
            stage.set_music_layer(3);
        }
        let below = |down: f32| add(stage.camera, point(160.0, down));
        let nodes = [below(400.0), below(600.0)];
        let layer = stage.tentacles.len();
        let mut hair = Tentacles::new(&nodes, 0.0, 0, layer, &mut stage.random);
        hair.nodes[0].y = stage.camera.y + 140.0;
        // The room is running already, so it starts on the next tick.
        hair.fresh = true;
        stage.tentacles.push(hair);
    }
    stage.star_end(|end| {
        end.spinning = false;
        end.bob_target = 1.0;
    });
    stage.double(|double| double.moves.play("angry"));
    frame().await;
}

async fn grab_player(stage: &Shared) {
    stage.star_end(|end| end.bob_target = 0.0);
    let event = "event:/game/06_reflection/badeline_freakout_5";
    stage.sound(event, Point::default());
    stage.pose("tentacle_grab");
    stage.wait(0.1).await;
    stage.shake();
    stage.get().rumble = Some(0.2);
}

/// She flies around the player, who comes to the middle.
async fn circle_player(stage: &Shared) {
    stage.spawn(Turn::Early, fly_around(stage.clone()));
    let from = stage.puppet(|puppet| puppet.place());
    let shared = stage.clone();
    stage.spawn(Turn::Early, async move {
        let x = {
            let bounds = shared.get().bounds;
            (bounds.x + bounds.width / 2) as f32
        };
        let slide = |stage: &mut Stage, p: f32| {
            stage.put_player(lerp_point(from, point(x, from.y), cube_out(p)));
        };
        shared.tween(0.5, false, slide).await;
    });
    frame().await;
}

async fn fly_around(stage: Shared) {
    let place = || stage.puppet(|puppet| puppet.place());
    let mut angle = 0.0;
    let mut reach = length(sub(stage.double(|double| double.position), place()));
    stage.star_end(|end| end.circling = true);
    while stage.star_end(|end| end.circling) {
        let delta = stage.delta();
        angle -= delta * 4.0;
        reach = approach(reach, 24.0, delta * 32.0);
        let center = place();
        let at = add(center, towards(angle, reach));
        stage.double(|double| {
            double.position = at;
            if at.x != center.x {
                double.scale.x = (center.x - at.x).signum();
            }
        });
        let clock = stage.get().clock;
        if calc::scene_interval(clock, delta, 0.1) {
            stage.act(Action::Trail(Trail::Double));
        }
        frame().await;
    }
    stage.turn_double(-1.0);
    let to = add(place(), point(40.0, -16.0));
    nested(stage.float_to(to, Some(-1.0), false, false)).await;
}

/// She flies down, and pulls the player after her to where they sleep.
async fn pull_down(stage: &Shared) {
    let event = "event:/game/06_reflection/badeline_pull_whooshdown";
    stage.sound(event, Point::default());
    let shared = stage.clone();
    stage.spawn(Turn::Early, async move {
        let x = shared.double(|double| {
            double.moves.play("fallFast");
            (double.speed, double.accel) = (600.0, 1200.0);
            double.position.x
        });
        let y = shared.get().camera.y + 200.0;
        nested(shared.float_to(point(x, y), None, true, true)).await;
        shared.get().double = None;
    });
    stage.wait(0.7).await;
    stage.act(Action::RemoveFeathers);
    stage.act(Action::RemoveOneWays);
    {
        let stage = &mut *stage.get();
        for block in stage.star_blocks.drain(..) {
            stage.world.remove(block.platform);
        }
    }
    stage.shake();
    stage.get().set_camera_offset(0.0);
    stage.puppet(|puppet| {
        puppet.animation = Some("tentacle_pull");
        puppet.speed.y = 160.0;
    });
    stage.get().fall_lines = Some(1.0);
    let fall = |stage: &mut Stage, p: f32| {
        let (delta, bounds) = (stage.delta, stage.bounds);
        if let Some(puppet) = &mut stage.puppet {
            puppet.speed.y += delta * 100.0;
            let (left, right) = (bounds.x as f32, (bounds.x + bounds.width) as f32);
            let at = puppet.place();
            let x = at.x.max(left + 32.0).min(right - 32.0);
            if x != at.x {
                puppet.put(point(x, at.y));
            }
        }
        if p > 0.7 {
            let y = stage.camera_offset.y - 100.0 * delta;
            stage.set_camera_offset(y);
        }
        stage.lead_tentacles([300.0, 600.0]);
        if let Some(speed) = &mut stage.fall_lines {
            *speed += delta * 0.75;
        }
    };
    stage.sweep(1.0 / 3.0, fall).await;
}

impl Stage {
    fn drop_plateau(&mut self) {
        self.fire = None;
        if let Some(plateau) = self.plateau.take()
            && let Some(platform) = self.world.remove(plateau.platform)
        {
            let center = middle(platform.rect);
            self.actions.push(Action::BlockGone {
                id: plateau.platform,
                area: platform.rect,
                debris: Some(add(center, point(0.0, 8.0))),
            });
        }
    }
}

/// They wake, but the hair is real, and takes the ledge with it.
async fn break_plateau(stage: &Shared) {
    let event = "event:/game/06_reflection/badeline_pull_impact";
    stage.sound(event, Point::default());
    stage.act(flash(1.0));
    stage.act(Action::SetDreaming(false));
    stage.act(Action::SetBloom(0.0));
    let at = {
        let stage = &mut *stage.get();
        stage.fall_lines = None;
        stage.dreaming = false;
        stage.set_camera_offset(0.0);
        let end = stage.star_end.as_mut().expect("the climb goes on");
        end.shaking = true;
        let at = add(end.player_start, point(0.0, 8.0));
        let camera = end.camera_start;
        stage.move_camera(camera);
        if let Some(fire) = &mut stage.fire {
            fire.smoking = true;
            fire.smoke = 0.0;
        }
        if let Some(theo) = &mut stage.theo {
            theo.position.x -= 24.0;
            theo.animation = Animation::new(&THEO_ALERT);
        }
        at
    };
    stage.puppet(|puppet| {
        puppet.put(at);
        puppet.speed = Vec2::ZERO;
        puppet.animation = Some("tentacle_dangling");
        puppet.facing = Facing::Left;
    });
    {
        let mut stage = stage.get();
        stage.lead_tentacles([32.0, 400.0]);
        for hair in &mut stage.tentacles {
            hair.node = 0;
            hair.snap();
        }
    }
    let event = "event:/game/06_reflection/badeline_pull_rumble_loop";
    stage.act(Action::StartSound {
        voice: Voice::PlateauRumble,
        event,
        at: Point::default(),
    });
    nested(stage.say(Line::WatchOut, &[])).await;
    let event = "event:/game/06_reflection/badeline_pull_cliffbreak";
    stage.sound(event, Point::default());
    stage.act(Action::StopSound(Voice::PlateauRumble));
    stage.act(Action::StopSound(Voice::Campfire));
    stage.star_end(|end| end.shaking = false);
    stage.shake();
    stage.puppet(|puppet| {
        puppet.speed.y = 160.0;
        puppet.animation = Some("tentacle_pull");
    });
    stage.start_fade(3.0, true);
    let from = stage.get().camera;
    loop {
        let percent = stage.get().wipe.map_or(1.0, |wipe| wipe.percent);
        if percent >= 1.0 {
            break;
        }
        {
            let stage = &mut *stage.get();
            stage.move_camera(add(from, point(0.0, 400.0 * cube_in(percent))));
            let delta = stage.delta;
            if let Some(puppet) = &mut stage.puppet {
                puppet.speed.y += 400.0 * delta;
            }
            stage.lead_tentacles([300.0, 600.0]);
        }
        frame().await;
        // The ledge goes only now, so the player still stood on it for a tick.
        stage.get().drop_plateau();
    }
}

/// The room is over: the wipe has closed, or the scene was skipped.
fn leave_plateau(stage: &mut Stage, skipped: bool) {
    stage.rumble = None;
    stage.breathing = None;
    stage.fall_lines = None;
    stage.anxiety = 0.0;
    stage.cutscene = None;
    stage.leaving = true;
    stage.actions.push(Action::SetBloom(0.0));
    stage.set_music(None);
    let flag = Effect::SetFlag(PLATEAU_FLAG.into());
    stage.actions.extend([
        Action::Effect(flag),
        Action::SetDreaming(false),
        if skipped {
            Action::LoadLake
        } else {
            Action::FallFromSky
        },
    ]);
}

// ---------------------------------------------------------------------------
// The feather
// ---------------------------------------------------------------------------

const SCREEN_CENTER: Point = Point { x: 960.0, y: 540.0 };
/// The feather's image hangs this far above the point that it stands for.
const FEATHER_OFFSET: f32 = -128.0;

impl Breathing {
    fn new() -> Breathing {
        Breathing {
            darkness: 0.0,
            feather_alpha: 0.0,
            box_alpha: 0.0,
            speck_alpha: 0.0,
            feather_position: add(SCREEN_CENTER, point(0.0, FEATHER_OFFSET)),
            feather_rotation: 0.0,
            flutters: false,
            box_y: 0.0,
            box_half_height: 160.0,
            speck_speed: 120.0,
            losing: 0.0,
            slice: None,
            halves: None,
            rumble: None,
            feather: 0.0,
            speed: 0.0,
            multiplier: 1.0,
            held: 0.0,
            inside: 0.0,
            boxed: false,
            loses: false,
            pausing: false,
            completed: false,
            box_wave: Sine::default(),
            wave: Sine::default(),
            scripts: Vec::new(),
        }
    }

    /// Seconds for which the player has held the feather in the box, how far
    /// it is from the middle of the screen, and how fast it moves.
    pub fn progress(&self) -> (f32, f32, f32) {
        (self.held, self.feather, self.speed)
    }

    /// One tick of the player's breath. Returns true once they have lost.
    fn breathe(&mut self, pull_up: bool, delta: f32) -> bool {
        const STRENGTH: f32 = 280.0;
        let percent = self.held / 30.0;
        let mut up = pull_up;
        let mut reach = 450.0;
        if self.loses {
            // The feather no longer does what the player wants half the time.
            if self.losing * 10.0 % 1.0 > 0.5 {
                up = !up;
            }
            reach -= cube_in(self.losing) * 200.0;
        }
        let side = if up { -1.0 } else { 1.0 };
        if self.feather * side < reach {
            self.speed += side * STRENGTH * delta;
        }
        self.speed = self.speed.clamp(-200.0, 200.0);
        self.speck_speed = (self.speck_speed + side * 2800.0 * delta).clamp(-1600.0, 120.0);
        if self.multiplier == 0.0
            && (self.feather > reach && self.speed > 0.0
                || self.feather < reach && self.speed < 0.0)
        {
            self.speed = 0.0;
        }
        let stuck =
            self.feather < -reach && self.speed < 0.0 || self.feather > reach && self.speed > 0.0;
        let free = if stuck { 0.0 } else { 1.0 };
        self.multiplier = approach(self.multiplier, free, delta * 4.0);
        let height = 160.0 - 60.0 * percent;
        self.box_half_height = approach(self.box_half_height, height, delta * 16.0);
        self.feather += self.speed * self.multiplier * delta;
        self.rumble = Some(0.2);
        if self.boxed {
            let wave = self.box_wave.value();
            self.box_y = -wave * 300.0 * (1.0 - cube_in(percent));
            if (self.feather - self.box_y).abs() < self.box_half_height {
                self.inside += delta;
                if self.inside > 0.2 {
                    self.held += delta;
                }
                self.rumble = Some(0.3 * (1.0 - percent));
            } else {
                if self.inside > 0.2 {
                    self.held = (self.held - 0.5).max(0.0);
                }
                if self.held > 0.0 {
                    self.held -= 0.5 * delta;
                }
                self.inside = 0.0;
                self.rumble = Some(0.5 * (1.0 - percent));
            }
        }
        let dark = 0.65 + (percent / 0.8).min(1.0) * 0.35;
        self.darkness = approach(self.darkness, dark, delta);
        self.feather_position = add(SCREEN_CENTER, point(0.0, self.feather + FEATHER_OFFSET));
        self.flutters = self.inside <= 0.0 && self.boxed;
        self.speck_alpha = approach(self.speck_alpha, 1.0, delta);
        self.loses |= self.held > 12.0;
        if self.loses {
            self.losing += delta / 5.0;
        }
        self.loses && self.losing > 1.0
    }
}

fn has_box(stage: &Stage) -> bool {
    stage.breathing.as_ref().is_some_and(|it| it.boxed)
}

fn update_breathing(shared: &Shared) {
    {
        let mut stage = shared.get();
        let Some(breathing) = &mut stage.breathing else {
            return;
        };
        breathing.feather_rotation = breathing.wave.value() * 0.25 + 0.1;
    }
    // Its routine looks at the waves before they move on.
    let had_box = has_box(&shared.get());
    step_scripts(shared, |stage| Some(&mut stage.breathing.as_mut()?.scripts));
    let stage = &mut *shared.get();
    let delta = stage.delta;
    if let Some(breathing) = &mut stage.breathing {
        breathing.wave.update(0.25, delta);
        // The box's own wave starts on the tick after the box comes.
        if had_box {
            breathing.box_wave.update(0.12, delta);
        }
        stage.rumble = breathing.rumble;
    }
}

async fn play_breathing(stage: Shared) {
    let with = |change: &mut dyn FnMut(&mut Breathing)| {
        if let Some(breathing) = &mut stage.get().breathing {
            change(breathing);
        }
    };
    with(&mut |it| it.inside = 1.0);
    let mut progress: f32 = 0.0;
    while progress < 1.0 {
        frame().await;
        with(&mut |it| it.darkness = progress.min(1.0) * 0.65);
        progress += stage.delta();
    }
    nested(async {
        let mut alpha = 0.0;
        while alpha < 1.0 {
            alpha += stage.delta();
            with(&mut |it| it.feather_alpha = alpha);
            frame().await;
        }
        with(&mut |it| it.feather_alpha = 1.0);
    })
    .await;
    let shared = stage.clone();
    let show_box: Script = Box::pin(async move {
        shared.wait(2.0).await;
        let far = || {
            let stage = shared.get();
            let breathing = stage.breathing.as_ref();
            breathing.is_some_and(|it| it.feather.abs() > 300.0)
        };
        while far() {
            frame().await;
        }
        let mut alpha = 0.0;
        if let Some(it) = &mut shared.get().breathing {
            it.boxed = true;
        }
        while alpha < 1.0 {
            alpha += shared.delta();
            if let Some(it) = &mut shared.get().breathing {
                it.box_alpha = alpha;
            }
            frame().await;
        }
        if let Some(it) = &mut shared.get().breathing {
            it.box_alpha = 1.0;
        }
    });
    if let Some(it) = &mut stage.get().breathing {
        it.scripts.push(show_box);
    }
    loop {
        let lost = {
            let stage = &mut *stage.get();
            let (delta, pull_up) = (stage.delta, stage.pull_up);
            let Some(it) = &mut stage.breathing else {
                return;
            };
            let first = if it.loses {
                1.0 - it.losing
            } else {
                it.held / 30.0 / 0.4
            };
            stage.actions.extend([
                Action::SetMusicParameter("layer1", first),
                Action::SetMusicParameter("layer3", 1.0 - first),
            ]);
            it.breathe(pull_up, delta)
        };
        if lost {
            break;
        }
        frame().await;
    }
    with(&mut |it| it.pausing = true);
    let paused = || {
        let stage = stage.get();
        stage.breathing.as_ref().is_some_and(|it| it.pausing)
    };
    while paused() {
        let delta = stage.delta();
        with(&mut |it| {
            it.rumble = it.rumble.map(|value| approach(value, 1.0, 2.0 * delta));
            let away = sub(SCREEN_CENTER, it.feather_position);
            let step = 1.0 - 0.01_f64.powf(f64::from(delta)) as f32;
            it.feather_position = add(it.feather_position, scale(away, step));
            it.box_alpha -= delta * 10.0;
            it.speck_alpha = it.box_alpha;
        });
        frame().await;
    }
    with(&mut |it| {
        it.loses = false;
        it.losing = 0.0;
    });
    nested(cut_feather(&stage)).await;
    with(&mut |it| it.completed = true);
    let is_dark = || {
        let stage = stage.get();
        let breathing = stage.breathing.as_ref();
        breathing.is_some_and(|it| it.darkness > 0.0)
    };
    while is_dark() {
        frame().await;
        let step = stage.delta() * 10.0;
        with(&mut |it| it.darkness -= step);
    }
    stage.get().breathing = None;
}

/// Badeline cuts it in two.
async fn cut_feather(stage: &Shared) {
    let with = |change: &mut dyn FnMut(&mut Breathing)| {
        if let Some(breathing) = &mut stage.get().breathing {
            change(breathing);
        }
    };
    let yo_yo = |p: f32| {
        if p <= 0.5 {
            p * 2.0
        } else {
            1.0 - (p - 0.5) * 2.0
        }
    };
    let event = "event:/game/06_reflection/badeline_feather_slice";
    stage.sound(event, Point::default());
    with(&mut |it| {
        it.rumble = None;
        it.flutters = false;
        it.feather_rotation = 0.0;
        // Its origin moves from the top of the image to the middle.
        it.feather_position.y -= FEATHER_OFFSET;
    });
    stage.wait(0.25).await;
    let slice = |stage: &mut Stage, p: f32| {
        if let Some(it) = &mut stage.breathing {
            let from = point(128.0, -128.0);
            let at = add(it.feather_position, lerp_point(from, scale(from, -1.0), p));
            let size = point(0.25 + yo_yo(p) * 0.75, 0.5 + (1.0 - yo_yo(p)) * 0.5);
            it.slice = Some((at, scale(size, 8.0)));
        }
    };
    stage.sweep(8.0, slice).await;
    stage.shake();
    stage.act(flash(1.0));
    with(&mut |it| it.slice = None);
    let part = |stage: &mut Stage, p: f32| {
        if let Some(it) = &mut stage.breathing {
            let half = |x: f32, y: f32| add(it.feather_position, scale(point(x, y), p));
            it.halves = Some([half(-128.0, -32.0), half(128.0, 32.0)]);
            it.feather_alpha = 1.0 - p;
        }
    };
    stage.sweep(1.0, part).await;
}

// ---------------------------------------------------------------------------
// The long fall
// ---------------------------------------------------------------------------

impl Stage {
    /// `StReflectionFall`, before the player moves.
    fn update_fall(&mut self) {
        let Some(mut phase) = self.fall else {
            return;
        };
        let (delta, body) = (self.delta, self.body.expect("the player falls"));
        let wet = self.water.iter().any(|water| water.overlaps(body.hitbox));
        if calc::scene_interval(self.clock, delta, 0.05) {
            self.actions.push(Action::Trail(Trail::Player));
        }
        let puppet = self.puppet.as_mut().expect("the player falls");
        puppet.facing = Facing::Right;
        let (target, step) = if wet { (-20.0, 400.0) } else { (320.0, 225.0) };
        puppet.speed.y = approach(puppet.speed.y, target, step * delta);
        self.actions.push(Action::RemoveFeathers);
        // A box around the feet, from where the last tick left them.
        self.actions.push(Action::DestroySpinners {
            within: Some(Rect::new(body.x as i32 - 6, body.y as i32 - 6, 12, 12)),
            shakes: true,
        });
        match &mut phase {
            FallPhase::Hangs(seconds) if *seconds < 2.0 => {
                puppet.speed.y = 0.0;
                *seconds += delta;
            }
            FallPhase::Hangs(_) => {
                self.fall_lines = Some(1.0);
                puppet.speed.y = 320.0;
                phase = FallPhase::Drops;
            }
            FallPhase::Drops if wet => {
                self.fall_lines = None;
                puppet.animation = Some("bigFallRecover");
                self.cutscene = None;
                self.set_music(Some(MAIN_MUSIC));
                phase = FallPhase::Lands(1.2);
            }
            FallPhase::Drops => {}
            FallPhase::Lands(left) if *left > 0.0 => *left -= delta,
            FallPhase::Lands(_) => {
                self.fall = None;
                self.let_go = true;
                return;
            }
        }
        self.fall = Some(phase);
    }
}

// ---------------------------------------------------------------------------
// The hug
// ---------------------------------------------------------------------------

async fn embrace(stage: Shared) {
    stage.get().cutscene = Some(Cutscene::Hug);
    stage.puppet(|_| ());
    stage.land().await;
    stage.face(Facing::Right);
    stage.wait(1.0).await;
    stage.get().set_music(Some(HUG_MUSIC));
    let cues = &[Cue::StartHugMusic, Cue::Hug, Cue::CalmDown];
    nested(stage.say(Line::BossEnding, cues)).await;
    stage.wait(0.5).await;
    ease_embrace(&stage, 1.0, |it| &mut it.fade).await;
    show_picture(&stage, "hug1", "event:/game/06_reflection/hug_image_1").await;
    wait_at_picture(&stage).await;
    start_picture_sound(&stage, "event:/game/06_reflection/hug_image_2");
    nested(fade_picture(&stage, 0.0, 0.5)).await;
    stage.embrace(|it| it.picture = Some("hug2"));
    nested(fade_picture(&stage, 1.0, 1.0)).await;
    wait_at_picture(&stage).await;
    start_picture_sound(&stage, "event:/game/06_reflection/hug_image_3");
    ease_embrace(&stage, 0.5, |it| &mut it.glow).await;
    stage.wait(0.2).await;
    nested(fade_picture(&stage, 0.0, 0.5)).await;
    ease_embrace(&stage, -12.0, |it| &mut it.fade).await;
    stage.act(Action::SetMusicParameter("levelup", 1.0));
    let shared = stage.clone();
    stage.spawn(Turn::Late, async move {
        let mut alpha = 0.0;
        while alpha < 1.0 {
            alpha += shared.delta();
            if let Some(her) = &mut shared.get().crying {
                her.white = alpha;
            }
            frame().await;
        }
        if let Some(her) = &mut shared.get().crying {
            her.visible = false;
        }
    });
    stage.wait(0.5).await;
    stage.pose("idle");
    stage.wait(0.25).await;
    let x = stage.body().x as i32 - 8;
    nested(stage.walk(x, true, 1.0)).await;
    let shared = stage.clone();
    stage.spawn(Turn::Late, async move {
        shared.wait(0.5).await;
        let (from, to) = {
            let stage = shared.get();
            let (x, y) = (stage.bounds.x + 580, stage.bounds.y + 124);
            let to = sub(point(x as f32, y as f32), stage.camera);
            (stage.zoom.focus, to)
        };
        let pan = |stage: &mut Stage, p: f32| {
            stage.zoom.focus = lerp_point(from, to, sine_in_out(p));
        };
        shared.sweep(1.0, pan).await;
    });
    nested(scatter(&stage)).await;
    stage.set_flag(CONNECTION_FLAG);
    stage.act(flash(1.0));
    stage.act(Action::SetInventoryDashes(2));
    stage.get().remove_crying();
    stage.wait(0.1).await;
    stage.get().level_up(false);
    stage.wait(2.0).await;
    nested(stage.zoom_back(0.5)).await;
    end_embrace(&stage, false);
    stage.get().cutscene = None;
}

/// `while ((value += delta * speed) < 1) yield return null`, or down to 0.
async fn ease_embrace(stage: &Shared, speed: f32, of: fn(&mut Embrace) -> &mut f32) {
    loop {
        let step = stage.delta() * speed;
        let done = stage.embrace(|it| {
            let value = of(it);
            *value += step;
            if speed > 0.0 {
                *value >= 1.0
            } else {
                *value <= 0.0
            }
        });
        if done {
            break;
        }
        frame().await;
    }
}

fn start_picture_sound(stage: &Shared, event: &'static str) {
    stage.act(Action::StartSound {
        voice: Voice::HugPicture,
        event,
        at: Point::default(),
    });
}

async fn show_picture(stage: &Shared, picture: &'static str, event: &'static str) {
    stage.embrace(|it| it.picture = Some(picture));
    start_picture_sound(stage, event);
    nested(fade_picture(stage, 1.0, 1.0)).await;
}

async fn fade_picture(stage: &Shared, to: f32, seconds: f32) {
    loop {
        let step = stage.delta() / seconds;
        let done = stage.embrace(|it| {
            it.picture_fade = approach(it.picture_fade, to, step);
            it.picture_fade == to
        });
        if done {
            break;
        }
        frame().await;
    }
}

async fn wait_at_picture(stage: &Shared) {
    nested(async {
        stage.embrace(|it| it.waiting = true);
        stage.confirmed().await;
        stage.embrace(|it| it.waiting = false);
    })
    .await;
}

async fn hug(stage: &Shared) {
    let her = stage.crying(|her| her.center());
    let focus = sub(add(her, point(0.0, -24.0)), stage.get().camera);
    let shared = stage.clone();
    stage.spawn(Turn::Late, async move {
        shared.zoom_to(focus, 2.0, 0.5).await;
    });
    stage.wait(0.6).await;
    nested(stage.walk_to_exactly(her.x as i32 - 10)).await;
    stage.face(Facing::Right);
    stage.wait(0.25).await;
    stage.puppet(|puppet| {
        puppet.animates = false;
        puppet.animation = Some("hug");
    });
    stage.wait(0.5).await;
}

async fn calm_down(stage: &Shared) {
    stage.act(Action::SetAmbienceParameter("postboss", 0.0));
    stage.act(Action::SetSoundParameter {
        voice: Voice::BadelineCries,
        name: "end",
        value: 1.0,
    });
    stage.wait(0.5).await;
    stage.crying(|her| her.animation.play(&BOSS_CALMING));
    while stage.get().starfield > 0.0 {
        let delta = stage.delta();
        let alpha = stage.get().starfield - delta;
        stage.get().set_starfield(alpha);
        frame().await;
    }
    stage.wait(1.5).await;
}

/// She comes apart into eight lights, which join the player.
async fn scatter(stage: &Shared) {
    let mut size = 1.0;
    for _ in 0..8 {
        let to = size - 0.125;
        while size > to {
            stage.crying(|her| {
                her.white_scale = size;
                her.light = size;
            });
            size -= stage.delta();
            frame().await;
        }
        stage.crying(|her| {
            let at = her.position;
            her.orbs.push(Orb {
                position: at,
                ease: 1.0,
                home: add(at, point(-16.0, -40.0)),
                phase: OrbPhase::Floats {
                    speed: Point::default(),
                    target: None,
                    time: 0.0,
                },
                fresh: true,
            });
        });
    }
    stage.wait(3.25).await;
    for index in 0..8 {
        stage.crying(|her| {
            her.orbs[index].phase = OrbPhase::Circles {
                from: None,
                ease: 0.0,
                angle: index as f32 / 8.0 * TAU,
            };
        });
        stage.wait(0.2).await;
    }
    stage.wait(2.0).await;
    stage.crying(|her| {
        for orb in &mut her.orbs {
            orb.phase = OrbPhase::Joins {
                path: None,
                progress: 0.0,
            };
        }
    });
    stage.wait(1.0).await;
}

fn end_embrace(stage: &Shared, skipped: bool) {
    let mut at = stage.get();
    if skipped {
        at.actions.push(Action::StopSound(Voice::HugPicture));
    }
    at.embrace = None;
    at.zoom = Zoom::default();
    at.actions
        .push(Action::SetAmbienceParameter("postboss", 0.0));
    at.actions.push(Action::SetInventoryDashes(2));
    at.set_music(Some(HUG_MUSIC));
    if skipped {
        at.actions.push(Action::SetMusicParameter("levelup", 2.0));
        at.level_up(true);
    }
    at.set_starfield(0.0);
    at.remove_crying();
    drop(at);
    stage.release();
    stage.set_flag(CONNECTION_FLAG);
}

impl Stage {
    fn remove_crying(&mut self) {
        if let Some(her) = &mut self.crying
            && !std::mem::replace(&mut her.gone, true)
        {
            self.actions.push(Action::StopSound(Voice::BadelineCries));
        }
    }

    fn level_up(&mut self, skipped: bool) {
        let position = self.body.expect("the player has been seen").position();
        let event = "event:/game/06_reflection/hug_levelup_text_in";
        self.actions.push(sound(event, position));
        self.level_up = Some(LevelUp {
            position,
            animation: Animation::new(&LEVEL_UP),
            // The rest of the skip gives it time to come in.
            fresh: !skipped,
        });
    }

    fn update_level_up(&mut self) {
        let Some(text) = &mut self.level_up else {
            return;
        };
        if std::mem::take(&mut text.fresh) {
            return;
        }
        let changed = text.animation.update(self.delta);
        if changed && text.animation.frame == 20 {
            let event = "event:/game/06_reflection/hug_levelup_text_out";
            self.actions.push(sound(event, Point::default()));
        }
        if text.animation.done {
            self.level_up = None;
        }
    }

    fn update_orbs(&mut self) {
        let (delta, clock) = (self.delta, self.clock);
        let player = self.living();
        let (Some(her), random) = (&mut self.crying, &mut self.random) else {
            return;
        };
        for orb in &mut her.orbs {
            if std::mem::take(&mut orb.fresh) {
                continue;
            }
            orb.update(player.map(|body| body.center), clock, delta, random);
        }
    }
}

impl Orb {
    fn update(&mut self, player: Option<Point>, clock: f32, delta: f32, random: &mut Random) {
        match &mut self.phase {
            OrbPhase::Floats {
                speed,
                target,
                time,
            } => {
                // It shows at full size for a tick before it shrinks to grow.
                if target.is_none() {
                    self.ease = 0.2;
                }
                let near = |at: Point, goal: Point| length(sub(goal, at)) <= 8.0;
                let goal = loop {
                    if let Some(goal) = *target
                        && *time < 1.0
                        && !near(self.position, goal)
                    {
                        break goal;
                    }
                    let away = towards(random.next() * TAU, 16.0 + random.next() * 40.0);
                    *target = Some(add(self.home, away));
                    *time = 0.0;
                };
                let push = scale(normal(sub(goal, self.position)), 420.0 * delta);
                *speed = add(*speed, push);
                if length(*speed) > 90.0 {
                    *speed = scale(normal(*speed), 90.0);
                }
                self.position = add(self.position, scale(*speed, delta));
                *time += delta;
                self.ease = approach(self.ease, 1.0, delta * 4.0);
            }
            OrbPhase::Circles { from, ease, angle } => {
                let Some(center) = player else {
                    return;
                };
                let from = *from.get_or_insert(self.position);
                let goal = add(center, towards(clock * 2.0 + *angle, 24.0));
                *ease = approach(*ease, 1.0, delta * 2.0);
                self.position = lerp_point(from, goal, cube_in_out(*ease));
            }
            OrbPhase::Joins { path, progress } => {
                if path.is_none() {
                    *path = player.map(|center| (self.position, center));
                }
                let Some((from, to)) = path.filter(|_| *progress < 1.0) else {
                    return;
                };
                let p = *progress;
                let ease = p * p * (4.0 * p - 3.0);
                self.position = lerp_point(from, to, ease);
                self.ease = 0.2 + (1.0 - ease) * 0.8;
                *progress += delta;
            }
        }
    }
}

// ---------------------------------------------------------------------------
// The way up, and the end
// ---------------------------------------------------------------------------

/// Badeline throws the player into the last room.
async fn throw_up(stage: Shared) {
    let center = {
        let stage = &mut *stage.get();
        let boost = stage.boost.as_mut().expect("it was touched");
        boost.visible = false;
        boost.touchable = false;
        boost.holds = true;
        boost.offset = Point::default();
        boost.position
    };
    stage.sound("event:/char/badeline/booster_final", center);
    let from = stage.puppet(|puppet| {
        puppet.animates = false;
        puppet.falls = false;
        puppet.speed = Vec2::ZERO;
        puppet.animation = Some("fallSlow");
        puppet.place()
    });
    // One dash, even of two. The original means to give the second back as they
    // fly, but by then the orb that would do it is gone.
    stage.act(Action::SetDashes(1));
    stage.act(Action::RefillStamina);
    let side = if from.x > center.x { 1 } else { -1 };
    let reach = side as f32 * 4.0;
    stage.face(facing(-side));
    stage.get().double = Some(Double {
        scale: point(side as f32, 1.0),
        // She comes after the tick's doubles have moved.
        fresh: false,
        ..Double::new(center)
    });
    let gather = |stage: &mut Stage, p: f32| {
        let to = lerp_point(from, add(center, point(reach, -3.0)), p);
        let world = &stage.world;
        if let Some(puppet) = &mut stage.puppet {
            let at = puppet.exact();
            puppet.actor.move_by(world, Axis::X, to.x - at.x);
            puppet.actor.move_by(world, Axis::Y, to.y - at.y);
        }
        if let Some(double) = &mut stage.double {
            double.position = lerp_point(center, add(center, point(-reach, 3.0)), p);
        }
    };
    stage.sweep(1.0 / 0.2, gather).await;
    let focus = {
        let at = sub(stage.body().position(), stage.get().camera);
        point(at.x.clamp(120.0, 200.0), at.y.clamp(60.0, 120.0))
    };
    let shared = stage.clone();
    let zoom: Script = Box::pin(async move { shared.zoom_to(focus, 1.5, 0.18).await });
    let add_script = |script| {
        if let Some(boost) = &mut stage.get().boost {
            boost.scripts.push(script);
        }
    };
    add_script(zoom);
    stage.get().rate = 0.5;
    stage.double(|double| double.moves.play("boost"));
    stage.wait(0.1).await;
    {
        let stage = &mut *stage.get();
        if let Some(puppet) = &mut stage.puppet {
            puppet.actor.move_by(&stage.world, Axis::Y, 5.0);
        }
    }
    stage.wait(0.1).await;
    stage.shake();
    stage.act(Action::Effect(Effect::Freeze(0.1)));
    if let Some(boost) = &mut stage.get().boost {
        boost.holds = false;
    }
    frame().await;
    stage.act(Action::Flash {
        alpha: 0.5,
        player_over: true,
    });
    stage.act(shake((0.0, -1.0), 0.6));
    stage.burst(center, 0.6, (8.0, 64.0), 0.5);
    stage.get().zoom = Zoom::default();
    stage.release();
    stage.act(Action::LaunchPlayer { x: center.x });
    stage.get().rate = 1.0;
    stage.burst(center, 0.5, (24.0, 96.0), 0.4);
    stage.act(Action::Particles {
        kind: Particle::Vanish,
        count: 12,
        at: center,
        spread: point(6.0, 6.0),
        angle: None,
    });
    let stage = &mut *stage.get();
    stage.camera_offset = point(0.0, -16.0);
    stage
        .actions
        .push(Action::SetCameraOffset(point(0.0, -16.0)));
    if let Some(boost) = &mut stage.boost {
        boost.gone = true;
    }
}

fn update_boost(shared: &Shared) {
    {
        let stage = &mut *shared.get();
        let player = stage.living();
        let delta = stage.delta;
        let Some(boost) = stage.boost.as_mut().filter(|boost| !boost.gone) else {
            return;
        };
        if boost.holds
            && let Some(puppet) = &mut stage.puppet
        {
            puppet.speed = Vec2::ZERO;
        }
        if boost.touchable
            && let Some(body) = player
        {
            let away = sub(body.center, boost.position);
            let reach = clamped_map(length(away), 16.0, 64.0, 12.0, 0.0);
            let lean = scale(normal(away), reach);
            boost.offset = approach_point(boost.offset, lean, 32.0 * delta);
        }
    }
    step_scripts(shared, |stage| Some(&mut stage.boost.as_mut()?.scripts));
}

async fn say_farewell(stage: Shared) {
    stage.get().cutscene = Some(Cutscene::Ending);
    stage.act(Action::CompleteArea);
    stage.act(Action::StartDummy);
    stage.wait(1.0).await;
    stage.act(Action::SetDashes(1));
    stage.act(Action::SetInventoryDashes(1));
    let body = stage.body();
    let mut double = Double::new(body.center);
    double.speed = 80.0;
    stage.puff(double.center());
    stage.get().double = Some(double);
    stage.sound("event:/char/badeline/maddy_split", body.center);
    let to = add(body.position(), point(24.0, -20.0));
    nested(stage.float_to(to, Some(-1.0), false, false)).await;
    nested(stage.zoom_to(point(160.0, 120.0), 2.0, 1.0)).await;
    let cues = &[
        Cue::GrannyEnters,
        Cue::TheoEnters,
        Cue::TurnRightTogether,
        Cue::DoubleRight,
        Cue::DoubleLeft,
        Cue::Wait(0.4),
        Cue::TurnLeftTogether,
        Cue::RaiseFist,
        Cue::StopTired,
    ];
    nested(stage.say(Line::Ending, cues)).await;
    let at = stage.body().position();
    stage.sound("event:/char/madeline/backpack_drop", at);
    stage.act(Action::PlayerAnimation(Some("bagdown")));
    leave_chapter(&mut stage.get(), false);
}

fn leave_chapter(stage: &mut Stage, skipped: bool) {
    stage.cutscene = None;
    stage.leaving = true;
    stage.actions.push(Action::LeaveChapter { skipped });
}

/// She floats beside the player while a guest walks in.
fn float_aside(stage: &Shared, by: Point, turn: f32) {
    let shared = stage.clone();
    stage.spawn(Turn::Late, async move {
        let to = add(shared.double(|double| double.position), by);
        shared.float_to(to, Some(turn), false, false).await;
    });
}

/// `NPC.MoveTo`, which Granny also uses to climb.
async fn guest_walks(stage: &Shared, of: fn(&mut Stage) -> Option<&mut Npc>, to: Point) {
    let with = |change: &mut dyn FnMut(&mut Npc)| {
        if let Some(npc) = of(&mut stage.get()) {
            change(npc);
        }
    };
    let mut arrived = false;
    let mut speed = 0.0;
    with(&mut |npc| {
        if to.x != npc.position.x {
            npc.scale.x = (to.x - npc.position.x).signum();
        }
        let walks = if npc.animation.plays(&GRANNY_IDLE) {
            &GRANNY_WALK
        } else {
            &THEO_RUN
        };
        npc.animation.play(walks);
    });
    loop {
        let delta = stage.delta();
        with(&mut |npc| {
            let granny = npc.animation.plays(&GRANNY_WALK);
            arrived = if granny {
                npc.position == to
            } else {
                npc.position.x == to.x
            };
            if arrived {
                npc.animation
                    .play(if granny { &GRANNY_IDLE } else { &THEO_IDLE });
                return;
            }
            let fastest = if granny { 30.0 } else { 72.0 };
            speed = approach(speed, fastest, 160.0 * delta);
            if granny {
                npc.position = approach_point(npc.position, to, speed * delta);
            } else {
                npc.position.x = approach(npc.position.x, to.x, speed * delta);
            }
        });
        if arrived {
            break;
        }
        frame().await;
    }
    frame().await;
}

// ---------------------------------------------------------------------------
// The hair
// ---------------------------------------------------------------------------

impl Tentacles {
    /// Pieces that each arm bends in.
    const PIECES: usize = 10;

    fn new(
        nodes: &[Point],
        fear: f32,
        slide_until: usize,
        layer: usize,
        random: &mut Random,
    ) -> Tentacles {
        let nodes: Vec<Point> = nodes
            .iter()
            .map(|node| {
                let mut jitter = || random.range(-8.0, 8.0).floor();
                add(*node, point(jitter(), jitter()))
            })
            .collect();
        let mut hair = Tentacles {
            layer,
            out: normal(sub(nodes[0], nodes[1])),
            last_out: Point::default(),
            nodes,
            node: 0,
            ease: 0.0,
            fear,
            slide_until,
            sound_delay: 0.25,
            arms: Vec::new(),
            fresh: false,
        };
        let mut along = 0.0;
        while hair.arms.len() < 100 && along < 440.0 {
            let mut arm = Arm {
                position: Point::default(),
                approach: 0.25 + random.next() * 0.75,
                length: 32.0 + random.next() * 64.0,
                width: 4.0 + random.next() * 16.0,
                wave: random.next(),
                image: (random.next() * 3.0) as usize,
                filler: (random.next() * 3.0) as usize,
                from: Point::default(),
                percent: 0.0,
                seconds: 0.5 + random.next() * 0.25,
            };
            arm.position = hair.place_arm(arm.width, hair.nodes[0], along, None);
            along += arm.width;
            hair.arms.push(arm);
        }
        hair
    }

    /// 0xRRGGBB, before it fades at the end of the way.
    pub fn color(&self) -> u32 {
        [0x3f2a4f, 0x7b3555, 0x662847, 0x492632][self.layer.min(3)]
    }

    /// How much of its colour is left.
    pub fn brightness(&self) -> f32 {
        if self.node + 1 == self.nodes.len() {
            1.0 - self.ease
        } else {
            1.0
        }
    }

    /// Where along the way it is, how far it has turned, and where it points.
    pub fn progress(&self) -> (usize, f32, Point) {
        (self.node, self.ease, self.out)
    }

    /// The arms stand in a curve that bends around the player.
    fn place_arm(&self, width: f32, at: Point, along: f32, player: Option<Point>) -> Point {
        let offset = [110.0, 80.0, 50.0, 20.0][self.layer.min(3)];
        let base = sub(at, scale(self.out, offset));
        let side = across(self.out);
        let center = player.map_or(base, |player| {
            let reach = scale(side, 200.0);
            nearest_on_line(sub(base, reach), add(base, reach), player)
        });
        let place = add(base, scale(side, -220.0 + along + width * 0.5));
        let distance = length(sub(center, place));
        add(place, scale(self.out, distance * 0.6))
    }

    /// Whether the player is close to the place where it stands.
    fn is_near(&self, player: Point) -> bool {
        let at = self.nodes[self.node];
        let near = nearest_on_line(at, add(at, scale(self.out, 10_000.0)), player);
        length(sub(at, near)) < self.fear
    }

    /// Goes back to its next place. Returns the sound of it, if it has one.
    fn retreat(&mut self) -> Option<&'static str> {
        if self.node + 1 >= self.nodes.len() {
            return None;
        }
        self.last_out = self.out;
        self.ease = 0.0;
        self.node += 1;
        for arm in &mut self.arms {
            arm.percent = 0.0;
            arm.from = arm.position;
        }
        let way = length(sub(self.nodes[self.node - 1], self.nodes[self.node]));
        (self.layer == 0 && self.sound_delay <= 0.0).then_some(if way > 180.0 {
            "event:/game/06_reflection/scaryhair_whoosh"
        } else {
            "event:/game/06_reflection/scaryhair_move"
        })
    }

    /// Puts every arm where it belongs.
    fn snap(&mut self) {
        let mut along = 0.0;
        for index in 0..self.arms.len() {
            let width = self.arms[index].width;
            let place = self.place_arm(width, self.nodes[self.node], along, None);
            let arm = &mut self.arms[index];
            arm.percent = 1.0;
            arm.position = place;
            along += width;
        }
    }

    /// The player starts past some of its places already.
    fn awake(&mut self, player: Point) {
        let mut retreats = false;
        while self.node + 1 < self.nodes.len() && self.is_near(player) {
            self.retreat();
            retreats = true;
        }
        if retreats {
            self.ease = 1.0;
            self.snap();
        }
    }

    fn update(
        &mut self,
        player: Option<Body>,
        held_by_boss: bool,
        delta: f32,
    ) -> Option<&'static str> {
        self.sound_delay -= delta;
        let mut sounds = None;
        let feet = player.map(|body| body.position());
        if self.slide_until > self.node {
            let body = player?;
            let at = self.nodes[self.node];
            let reach = scale(self.out, 10_000.0);
            let near = nearest_on_line(sub(at, reach), add(at, reach), body.center);
            if length(sub(near, at)) < 32.0 {
                sounds = self.retreat();
                self.out = normal(sub(self.nodes[self.node - 1], self.nodes[self.node]));
            } else {
                self.drift(sub(near, scale(self.out, 190.0)), feet, delta);
            }
            return sounds;
        }
        let last = self.nodes.len() - 1;
        if let Some(body) = player
            && !held_by_boss
            && self.node < last
            && self.is_near(body.center)
        {
            sounds = self.retreat();
        }
        if self.node == 0 {
            self.drift(self.nodes[0], feet, delta);
            return sounds;
        }
        let speed = if self.node == last { 2.0 } else { 1.0 };
        self.ease = approach(self.ease, 1.0, speed * delta);
        let way = sub(self.nodes[self.node - 1], self.nodes[self.node]);
        let from = angle_of(self.last_out);
        let mut turn = angle_of(way) - from;
        while turn > PI {
            turn -= TAU;
        }
        while turn <= -PI {
            turn += TAU;
        }
        self.out = towards(from + turn * quad_out(self.ease), 1.0);
        let mut along = 0.0;
        for index in 0..self.arms.len() {
            let width = self.arms[index].width;
            let place = self.place_arm(width, self.nodes[self.node], along, feet);
            let arm = &mut self.arms[index];
            if arm.percent < 1.0 {
                arm.percent += delta / arm.seconds;
                arm.position = lerp_point(arm.from, place, cube_in_out(arm.percent));
            } else {
                arm.follow(place, delta);
            }
            along += width;
        }
        sounds
    }

    fn drift(&mut self, at: Point, player: Option<Point>, delta: f32) {
        let mut along = 0.0;
        for index in 0..self.arms.len() {
            let width = self.arms[index].width;
            let place = self.place_arm(width, at, along, player);
            self.arms[index].follow(place, delta);
            along += width;
        }
    }

    /// What to draw, back to front. `clock` is the level's own.
    pub fn pieces(&self, clock: f32) -> Vec<TentaclePiece> {
        let mut pieces = Vec::with_capacity(self.arms.len() * (Self::PIECES + 1));
        let side = scale(across(self.out), -1.0);
        let yo_yo = |p: f32| {
            if p <= 0.5 {
                p * 2.0
            } else {
                1.0 - (p - 0.5) * 2.0
            }
        };
        for arm in &self.arms {
            let start = arm.position;
            let width = scale(side, arm.width * 0.5 + 2.0);
            let back = scale(self.out, 240.0);
            pieces.push(TentaclePiece {
                corners: [
                    add(start, width),
                    sub(add(start, scale(width, 1.5)), back),
                    sub(sub(start, scale(width, 1.5)), back),
                    sub(start, width),
                ],
                image: TentacleImage::Filler(arm.filler),
            });
            let (mut last, mut last_width) = (start, width);
            let step = arm.length / Self::PIECES as f32 + yo_yo(arm.percent) * 6.0;
            for piece in 1..=Self::PIECES {
                let percent = piece as f32 / Self::PIECES as f32;
                let pace = clock * arm.wave * 1.1_f32.powi(piece as i32) * 2.0;
                let shift = arm.wave * 3.0 + piece as f32 * 0.05;
                let wave = scale(side, sin(pace + shift) * (2.0 + 4.0 * percent));
                let next = add(add(last, scale(self.out, step)), wave);
                let next_width = scale(width, 1.0 - percent);
                pieces.push(TentaclePiece {
                    corners: [
                        sub(next, next_width),
                        sub(last, last_width),
                        add(last, last_width),
                        add(next, next_width),
                    ],
                    image: TentacleImage::Arm {
                        frame: arm.image,
                        piece: Self::PIECES - piece,
                    },
                });
                (last, last_width) = (next, next_width);
            }
        }
        pieces
    }
}

impl Arm {
    fn follow(&mut self, place: Point, delta: f32) {
        let step = 1.0 - (0.1 * self.approach).powf(delta);
        self.position = lerp_point(self.position, place, step);
    }
}

impl Stage {
    fn retreat_all(&mut self) {
        for hair in &mut self.tentacles {
            let event = hair.retreat();
            let at = Point::default();
            self.actions.extend(event.map(|event| sound(event, at)));
        }
    }

    fn update_tentacles(&mut self, layers: std::ops::RangeInclusive<usize>) {
        let player = self.living();
        // She tells it when to go. Once she has left the room she still does.
        let has_boss = self.boss.is_some();
        for layer in layers.rev() {
            for hair in &mut self.tentacles {
                if hair.layer.min(4) != layer || std::mem::take(&mut hair.fresh) {
                    continue;
                }
                let event = hair.update(player, has_boss, self.delta);
                let at = Point::default();
                self.actions.extend(event.map(|event| sound(event, at)));
            }
        }
    }
}

// ---------------------------------------------------------------------------
// What the cast does by itself
// ---------------------------------------------------------------------------

/// Granny, Theo and the defeated Badeline, who all stand behind the player.
fn update_figures(shared: &Shared, respawning: bool) {
    let stage = &mut *shared.get();
    let (delta, player) = (stage.delta, stage.living());
    if let Some(theo) = &mut stage.theo {
        theo.update(delta, &mut stage.actions);
        theo.shine(stage.bounds, delta);
        theo.fall(&stage.world, delta);
    }
    if stage.farewell {
        // The Granny of the last room, who starts its only scene.
        if let Some(granny) = &mut stage.granny {
            granny.npc.update(delta, &mut stage.actions);
            granny.npc.shine(stage.bounds, delta);
        }
        if player.is_some_and(|body| body.on_ground) {
            stage.farewell = false;
            stage.queue_scene(respawning, say_farewell(shared.clone()));
        }
    } else if stage.granny.is_some()
        && let Some(talk) = stage.update_granny(player)
    {
        let scene = talk_to_granny(shared.clone(), talk);
        stage.coming = Some(Cutscene::Granny);
        stage.late.push(Box::pin(scene));
    }
    if let Some(her) = stage.crying.as_mut().filter(|her| !her.gone) {
        her.animation.update(delta);
        if !her.started && player.is_some_and(|body| body.x > her.position.x - 32.0) {
            her.started = true;
            stage.coming = Some(Cutscene::Hug);
            stage.late.push(Box::pin(embrace(shared.clone())));
        }
    }
}

impl Npc {
    fn update(&mut self, delta: f32, actions: &mut Vec<Action>) {
        if let Some(wiggle) = self.wiggle.as_mut().filter(|it| it.left > 0.0) {
            wiggle.update(delta);
            let swell = 1.0 + wiggle.value * 0.1;
            self.scale = point(swell, swell);
        }
        if !self.animation.update(delta) {
            return;
        }
        let step = "event:/char/madeline/footstep";
        let event = match self.animation.frame {
            0 | 4 if self.animation.plays(&GRANNY_WALK) => step,
            0 | 4 if self.animation.plays(&THEO_RUN) => step,
            2 if self.animation.plays(&GRANNY_WALK) => "event:/char/granny/cane_tap",
            _ => return,
        };
        actions.push(sound(event, self.position));
    }
}

impl Stage {
    /// Returns which talk starts, if one does.
    fn update_granny(&mut self, player: Option<Body>) -> Option<usize> {
        const LAST_TALK: usize = 2;
        let shows = self.puppet.is_none() && self.textbox.is_none();
        let (delta, pressed) = (self.delta, self.talk);
        let granny = self.granny.as_mut().expect("the caller has looked");
        let at = granny.npc.position;
        let mut talks = granny.talks == 0 && player.is_some_and(|body| body.x > at.x - 60.0);
        granny.talks += usize::from(talks);

        // The words over her head follow the animation of the last tick.
        let laughs = granny.npc.animation.plays(&GRANNY_LAUGH);
        if laughs && !granny.laughs {
            (granny.ha_timer, granny.ha_count) = (0.0, 0);
        }
        granny.laughs = laughs;
        granny.npc.animation.update(delta);
        let animation = &granny.npc.animation;
        let starts = animation.plays(&GRANNY_LAUGH) && animation.frame == 0;
        if starts && !granny.laughed_before {
            self.actions
                .push(sound("event:/char/granny/laugh_oneha", at));
        }
        granny.laughed_before = starts;

        if !talks && (1..=LAST_TALK).contains(&granny.talks) {
            let talker = &mut granny.talker;
            let (x, y) = (at.x as i32, at.y as i32);
            talker.hovered = player.is_some_and(|body| {
                let distance = at.x - body.x;
                body.in_control
                    && body.hitbox.overlaps(Rect::new(x - 20, y - 8, 30, 8))
                    && body.on_ground
                    && body.y < at.y + 4.0
                    && (distance.abs() <= 16.0 || body.facing.sign() == sign(distance))
            });
            let shows = shows && player.is_some();
            if talker.hovered {
                talker.hover_time += delta;
                if pressed && talker.cooldown <= 0.0 {
                    talker.cooldown = 0.1;
                    talks = true;
                }
                talker.cooldown -= delta;
            } else if shows {
                talker.hover_time = 0.0;
            }
            let lit = talker.hovered && talker.hover_time > 0.1;
            if shows && lit != talker.lit {
                talker.lit = lit;
                let event = if lit {
                    "event:/ui/game/hotspot_main_in"
                } else {
                    "event:/ui/game/hotspot_main_out"
                };
                self.actions.push(sound(event, Point::default()));
            }
            granny.talks += usize::from(talks);
        }
        talks.then(|| granny.talks - 1)
    }

    /// "Ha", again and again, over Granny's head.
    fn update_laughs(&mut self) {
        let delta = self.delta;
        let Some(granny) = &mut self.granny else {
            return;
        };
        if granny.laughs {
            granny.ha_timer -= delta;
            if granny.ha_timer <= 0.0 {
                granny.has.push(Ha {
                    age: 0.0,
                    animation: Animation::new(&HA),
                    origin: add(granny.npc.position, point(8.0, -4.0)),
                });
                granny.ha_count = (granny.ha_count + 1) % 3;
                granny.ha_timer = if granny.ha_count == 0 { 1.5 } else { 0.6 };
            }
        }
        granny.has.retain_mut(|ha| {
            let stays = ha.age <= 1.0;
            if stays {
                ha.animation.update(delta);
                ha.age += delta / (HA.frames.len() as f32 * HA.delay);
            }
            stays
        });
    }

    fn update_double(&mut self) {
        let speaker = self.textbox.as_ref().and_then(Textbox::portrait);
        if let Some(double) = &mut self.double
            && !std::mem::take(&mut double.fresh)
        {
            double.update(speaker, self.delta);
        }
        if let (Some(mood), Some(boss)) = (&mut self.boss_mood, &mut self.boss)
            && let Look::Normal { moves, .. } = &mut boss.look
        {
            mood.update(moves, speaker, self.delta);
        }
    }

    /// The blocks of the dream that sink under the player.
    fn update_star_blocks(&mut self, rides: impl Fn(Rect) -> bool) {
        let delta = self.delta;
        for index in 0..self.star_blocks.len() {
            let block = &mut self.star_blocks[index];
            if !block.sinks {
                continue;
            }
            if rides(block.area) {
                block.timer = 0.1;
            } else if block.timer > 0.0 {
                block.timer -= delta;
            }
            let goal = if block.timer > 0.0 { 1.0 } else { 0.0 };
            block.sunk = approach(block.sunk, goal, delta);
            let y = lerp(block.start_y, block.start_y + 12.0, sine_in_out(block.sunk));
            let (id, x) = (block.platform, block.area.x as f32);
            self.move_solid_to(id, point(x, y));
            if let Some(platform) = self.world.platform(id) {
                self.star_blocks[index].area = platform.rect;
            }
        }
    }

    fn show_lights(&mut self) {
        self.actions.push(Action::SetNorthernLights {
            alpha: self.northern_lights,
            offset: self.lights_down,
        });
    }

    /// The dream's music and view, which come a tick after the talk ends.
    fn join_dream(&mut self) {
        if !std::mem::take(&mut self.star_joins) {
            return;
        }
        self.set_music(Some("event:/music/lvl6/starjump"));
        for (layer, value) in ["layer1", "layer2", "layer3", "layer4"]
            .into_iter()
            .zip([1.0, 0.0, 0.0, 0.0])
        {
            self.actions.push(Action::SetMusicParameter(layer, value));
        }
        self.star_music = Some(0.0);
    }
}

// ---------------------------------------------------------------------------
// Skipping, and the textbox
// ---------------------------------------------------------------------------

/// Runs alone: nothing else moves until it ends.
async fn skip(stage: Shared, cutscene: Cutscene, intro_x: i32) {
    stage.start_fade(0.25, true);
    nested(stage.wipe_done()).await;
    match cutscene {
        Cutscene::Lake => end_lake(&stage),
        Cutscene::Granny => end_granny(&stage),
        Cutscene::Campfire => end_campfire(&stage, true),
        Cutscene::BossIntro => {
            stage.puppet(|puppet| puppet.set_x(intro_x));
            stage.drop_to_ground();
            end_boss_intro(&stage);
        }
        Cutscene::BossMiddle => {
            stage.drop_to_ground();
            end_pause(&stage);
        }
        Cutscene::Hug => end_embrace(&stage, true),
        // These leave the room while the screen is black.
        Cutscene::StarJump => return leave_plateau(&mut stage.get(), true),
        Cutscene::Fall => {
            let mut stage = stage.get();
            stage.leaving = true;
            return stage.actions.push(Action::LoadLake);
        }
        Cutscene::Ending => return leave_chapter(&mut stage.get(), true),
    }
    stage.get().zoom = Zoom::default();
    stage.open_after_skip();
    frame().await;
    end_skip(stage).await;
}

/// Waits for the black to go. The tick after that still belongs to the skip.
async fn end_skip(stage: Shared) {
    stage.wipe_done().await;
    frame().await;
    let mut stage = stage.get();
    stage.wipe = None;
    stage.cutscene = None;
}

async fn run_cue(stage: Shared, cue: Cue) {
    match cue {
        Cue::Wait(seconds) => stage.wait(seconds).await,
        Cue::ZoomIn => zoom_in_on_granny(&stage).await,
        Cue::Laugh => {
            // She takes her time before the first one.
            if !std::mem::replace(&mut stage.get().heard_laugh, true) {
                stage.wait(0.5).await;
            }
            stage.granny(|granny| granny.npc.animation.play(&GRANNY_LAUGH));
            stage.wait(1.0).await;
        }
        Cue::StopLaughing => {
            stage.granny(|granny| granny.npc.animation.play(&GRANNY_IDLE));
            stage.wait(0.25).await;
        }
        Cue::WalkLeft => step_aside(&stage, -1).await,
        Cue::WalkRight => step_aside(&stage, 1).await,
        Cue::TurnRight => {
            stage.wait(0.1).await;
            stage.face(Facing::Right);
            stage.wait(0.1).await;
        }
        Cue::TakeSelfie => take_selfie(&stage).await,
        Cue::TentaclesAppear => show_tentacles(&stage).await,
        Cue::TentaclesGrab => grab_player(&stage).await,
        Cue::Feather => {
            let mut breathing = Breathing::new();
            breathing
                .scripts
                .push(Box::pin(play_breathing(stage.clone())));
            stage.get().breathing = Some(breathing);
            while stage.get().breathing.as_ref().is_some_and(|it| !it.pausing) {
                frame().await;
            }
        }
        Cue::EndFeather => {
            let is_over = || {
                let stage = stage.get();
                stage.breathing.as_ref().is_none_or(|it| it.completed)
            };
            stage.star_end(|end| end.circling = false);
            if let Some(breathing) = &mut stage.get().breathing {
                breathing.pausing = false;
            }
            while !is_over() {
                frame().await;
            }
            stage.get().rumble = None;
        }
        Cue::CirclePlayer => circle_player(&stage).await,
        Cue::BossRises => raise_boss(&stage).await,
        Cue::StepForward => {
            let x = stage.body().x as i32 + 8;
            nested(stage.walk_to_exactly(x)).await;
        }
        Cue::StartHugMusic => {
            stage.get().set_music(Some(HUG_MUSIC));
            stage.wait(0.5).await;
        }
        Cue::Hug => hug(&stage).await,
        Cue::CalmDown => calm_down(&stage).await,
        Cue::GrannyEnters => {
            stage.wait(0.25).await;
            stage.turn_double(1.0);
            stage.wait(0.1).await;
            stage.granny(|granny| granny.npc.visible = true);
            float_aside(&stage, point(-10.0, 0.0), 1.0);
            let to = add(stage.body().position(), point(40.0, 0.0));
            fn granny(stage: &mut Stage) -> Option<&mut Npc> {
                Some(&mut stage.granny.as_mut()?.npc)
            }
            nested(guest_walks(&stage, granny, to)).await;
        }
        Cue::TheoEnters => {
            stage.act(Action::FacePlayer(Facing::Left));
            stage.turn_double(-1.0);
            stage.wait(0.25).await;
            let camera = stage.get().camera;
            let to = point(camera.x - 40.0, camera.y);
            nested(stage.pan_camera(to, 1.0, cube_in_out, 0.0)).await;
            stage.theo(|theo| theo.visible = true);
            let shared = stage.clone();
            let camera = stage.get().camera;
            stage.spawn(Turn::Late, async move {
                let to = point(camera.x + 40.0, camera.y);
                shared.pan_camera(to, 2.0, cube_in_out, 1.0).await;
            });
            float_aside(&stage, point(6.0, 4.0), -1.0);
            let to = sub(stage.body().position(), point(32.0, 0.0));
            nested(guest_walks(&stage, |stage| stage.theo.as_mut(), to)).await;
            stage.theo(|theo| theo.animation.play(&THEO_TIRED));
        }
        Cue::TurnRightTogether => {
            stage.wait(0.1).await;
            stage.act(Action::FacePlayer(Facing::Right));
            stage.wait(0.1).await;
            let to = add(stage.double(|double| double.position), point(-2.0, 10.0));
            nested(stage.float_to(to, Some(-1.0), false, false)).await;
            stage.wait(0.1).await;
        }
        Cue::DoubleRight | Cue::DoubleLeft => {
            stage.wait(0.1).await;
            let turns_right = matches!(cue, Cue::DoubleRight);
            stage.turn_double(if turns_right { 1.0 } else { -1.0 });
            stage.wait(0.1).await;
        }
        Cue::TurnLeftTogether => {
            stage.wait(0.1).await;
            stage.act(Action::FacePlayer(Facing::Left));
            stage.wait(0.05).await;
            stage.turn_double(-1.0);
            stage.wait(0.1).await;
        }
        Cue::RaiseFist => {
            stage.theo(|theo| theo.animation.play(&THEO_YOLO));
            let shared = stage.clone();
            stage.spawn(Turn::Late, async move {
                shared.tween(0.8, false, |_, _| ()).await;
                shared.theo(|theo| theo.animation.play(&THEO_YOLO_END));
            });
            frame().await;
        }
        Cue::StopTired => {
            stage.theo(|theo| theo.animation.play(&THEO_IDLE));
            frame().await;
        }
    }
}

/// The textbox's view of the scene that talks through it.
struct Talk<'a> {
    stage: &'a Shared,
    cues: &'static [Cue],
    running: &'a mut Option<Script>,
    portraits: &'a mut dyn Portraits,
}

impl Host for Talk<'_> {
    fn continue_pressed(&self) -> bool {
        let stage = self.stage.get();
        stage.confirm || stage.cancel
    }

    fn trigger_count(&self) -> usize {
        self.cues.len()
    }

    fn step_trigger(&mut self, index: usize) -> bool {
        let start = || -> Script { Box::pin(run_cue(self.stage.clone(), self.cues[index])) };
        let done = resume(self.running.get_or_insert_with(start));
        if done {
            *self.running = None;
        }
        done
    }

    fn has_portrait(&self, portrait: &Portrait) -> bool {
        self.portraits.has_portrait(portrait)
    }

    fn show_portrait(&mut self, portrait: &Portrait, restart: bool) -> bool {
        self.portraits.show_portrait(portrait, restart)
    }

    fn begin_animation_playing(&self) -> bool {
        self.portraits.begin_animation_playing()
    }

    fn animate_portrait(&mut self, delta: f32) {
        self.portraits.animate_portrait(delta);
    }

    fn box_moving(&mut self, opening: bool, portrait: Option<&Portrait>) {
        let speaker = portrait.and_then(|portrait| portrait.sprite.as_deref());
        let madeline = speaker.is_some_and(|name| name.to_ascii_lowercase().contains("madeline"));
        let event = match (madeline, opening) {
            (true, true) => "event:/ui/game/textbox_madeline_in",
            (true, false) => "event:/ui/game/textbox_madeline_out",
            (false, true) => "event:/ui/game/textbox_other_in",
            (false, false) => "event:/ui/game/textbox_other_out",
        };
        self.stage.sound(event, Point::default());
    }
}

// ---------------------------------------------------------------------------
// The story of a room
// ---------------------------------------------------------------------------

pub struct Reflection {
    stage: Shared,
    /// Scripts that run before the player in each tick, and after.
    early: Vec<Script>,
    late: Vec<Script>,
    /// The `{trigger}` that the textbox waits for.
    cue: Option<Script>,
    skip: Option<Script>,
    /// Badeline moves before the player, not after.
    boss_first: bool,
    /// Middles of the triggers that start scenes.
    lake_x: f32,
    intro_x: f32,
}

impl Reflection {
    /// Shows what moves: see [`crate::motion`].
    pub(crate) fn moves(&mut self, tour: &mut Tour) {
        let stage = &mut *self.stage.get();
        tour.all("boss", stage.boss.iter_mut().map(|it| &mut it.position));
        tour.all("shot", stage.shots.iter_mut().map(|it| &mut it.position));
        tour.all("reflection badeline", stage.double.iter_mut().map(|it| &mut it.position));
        tour.all("reflection theo", stage.theo.iter_mut().map(|it| &mut it.position));
        tour.all("reflection granny", stage.granny.iter_mut().map(|it| &mut it.npc.position));
        tour.all("crying", stage.crying.iter_mut().map(|it| &mut it.position));
        tour.all("reflection boost", stage.boost.iter_mut().map(|it| &mut it.position));
        tour.all("plateau", stage.plateau.iter_mut().map(|it| &mut it.position));
    }

    /// A copy with a stage of its own. Scripts do not come along: see
    /// [`crate::runtime::copy_whole`].
    pub(crate) fn copy(&self) -> Reflection {
        Reflection {
            stage: self.stage.copy(),
            early: self.early.clone(),
            late: self.late.clone(),
            cue: self.cue.clone(),
            skip: self.skip.clone(),
            boss_first: self.boss_first.clone(),
            lake_x: self.lake_x.clone(),
            intro_x: self.intro_x.clone(),
        }
    }

    /// Sets up a room of `map`, and adds its solids to `world`. The save's
    /// session must already count the room as visited, and `world` must hold the
    /// room's other solids: someone may stand on them at once.
    ///
    /// # Panics
    ///
    /// If the map has no such room.
    pub fn load(
        map: &Map,
        room: &str,
        save: &SaveData,
        texts: Rc<Texts>,
        arrival: Arrival,
        world: &mut World,
    ) -> Reflection {
        let room = map.room(room).expect("the map has the room");
        let session = save.session();
        let (Arrival::Load { at, .. }
        | Arrival::Fall { at }
        | Arrival::Falling { at, .. }
        | Arrival::Walk { at }) = arrival;
        let mut stage = Stage::new(room, map, texts, session.area.mode == AreaMode::Normal, at);
        stage.music = session.audio.music.event().unwrap_or_default().into();
        std::mem::swap(&mut stage.world, world);
        let shared = Shared(Rc::new(RefCell::new(stage)));
        for entity in &room.entities {
            add_entity(&shared, entity, room, |flag| session.flag(flag));
        }

        let mut borrowed = shared.get();
        let stage = &mut *borrowed;
        // `List.Sort` on whole pixels.
        stage.blocks.sort_by_key(|block| block.area.x);
        for index in 0..stage.blocks.len() {
            if matches!(stage.blocks[index].kind, BlockKind::Falls { .. }) {
                let drop = Box::pin(drop_block(shared.clone(), index));
                stage.blocks[index].scripts.push(drop);
            }
        }
        if stage.crying.is_some() && session.flag(CONNECTION_FLAG) {
            stage.crying = None;
            stage.tentacles.clear();
            stage.set_starfield(0.0);
        } else if stage.crying.is_some() {
            stage.actions.push(Action::StartSound {
                voice: Voice::BadelineCries,
                event: "event:/char/badeline/boss_idle_ground",
                at: stage.crying.as_ref().expect("she is here").position,
            });
        }
        // What updates before the player may ask at once, as the ending does.
        stage.feel_world();
        let center = stage.body.expect("it was just made").center;
        for hair in &mut stage.tentacles {
            hair.awake(center);
        }
        match arrival {
            Arrival::Fall { .. } => stage.start_fall(Falling {
                speed: Vec2::ZERO,
                phase: FallPhase::Hangs(0.0),
            }),
            Arrival::Falling { fall, .. } => stage.start_fall(fall),
            Arrival::Load { .. } | Arrival::Walk { .. } => {}
        }
        std::mem::swap(&mut stage.world, world);
        // Respawn ends by resetting the player's depth to zero. That sorts
        // the player after a scene already added at the same depth.
        let respawning = matches!(arrival, Arrival::Load { respawning: true, .. });
        if stage.cutscene == Some(Cutscene::BossMiddle) {
            stage.queue_scene(respawning, pause_fight(shared.clone()));
        }
        let has_camp = stage.plateau.is_some() && stage.theo.is_some() && stage.fire.is_some();
        if has_camp && !session.flag(CAMPFIRE_FLAG) {
            stage.queue_scene(respawning, camp(shared.clone()));
        }
        drop(borrowed);
        if has_camp && session.flag(CAMPFIRE_FLAG) {
            end_campfire(&shared, true);
        }

        let trigger = |event: &str| {
            let found = room.triggers.iter().find(|trigger| {
                trigger.name == "eventTrigger"
                    && trigger.attributes.text("event").as_deref() == Some(event)
            });
            found.map_or(0.0, |trigger| middle(area(trigger, room)).x)
        };
        Reflection {
            early: Vec::new(),
            late: Vec::new(),
            cue: None,
            skip: None,
            boss_first: matches!(arrival, Arrival::Load { .. }),
            lake_x: trigger("ch6_reflect"),
            intro_x: trigger("ch6_boss_intro"),
            stage: shared.clone(),
        }
    }

    /// What loading changed outside: run these before the first tick.
    pub fn take_actions(&mut self) -> Vec<Action> {
        std::mem::take(&mut self.stage.get().actions)
    }

    /// Starts the scene that a trigger of the map asks for, on the next tick.
    /// Call it after this tick's [`Reflection::update`]. Returns false for
    /// events that are not this chapter's.
    pub fn begin(&mut self, event: Event) -> bool {
        let stage = self.stage.clone();
        let has_boss = stage.get().boss.is_some();
        let (scene, script): (Cutscene, Script) = match event {
            Event::Reflection => {
                let x = (self.lake_x - 5.0) as i32;
                (Cutscene::Lake, Box::pin(look_into_lake(stage, x)))
            }
            Event::BossIntro if has_boss => {
                (Cutscene::BossIntro, Box::pin(wake_boss(stage, self.intro_x)))
            }
            _ => return false,
        };
        let mut stage = self.stage.get();
        stage.coming = Some(scene);
        stage.late.push(script);
        true
    }

    /// The early scripts can change the player's state before this turn's
    /// movement. Sample the time rate once for both halves of the tick.
    pub fn before_player(
        &mut self,
        input: Input<'_>,
        player: &Player,
        world: &mut World,
    ) -> Vec<Action> {
        self.take_input(input);
        if self.skip.is_some() {
            return Vec::new();
        }
        std::mem::swap(&mut self.stage.get().world, world);
        if player.state() == State::Dead {
            self.abandon();
        }
        {
            let stage = &mut *self.stage.get();
            self.early.append(&mut stage.early);
            self.late.append(&mut stage.late);
            stage.coming = None;
            stage.look(player);
            stage.admit_attacks();
        }

        // What comes before the player saw them as the last tick left them.
        self.stage.get().update_tentacles(1..=3);
        update_figures(&self.stage, player.state() == State::Respawn);
        update_breathing(&self.stage);
        // The boss added the mid-fight scene, so its turn precedes the scene.
        if self.boss_first {
            update_boss(&self.stage);
        }
        // The climb means to come first, but never tells the scene its depth.
        self.early.retain_mut(|script| !resume(script));
        self.climb();
        std::mem::swap(&mut self.stage.get().world, world);
        self.take_actions()
    }

    /// The player has moved and updated the camera. Check contacts and finish
    /// the tick in the remaining entities' order.
    pub fn update(
        &mut self,
        camera: Point,
        camera_offset: Point,
        player: &Player,
        world: &mut World,
        portraits: &mut dyn Portraits,
    ) -> Vec<Action> {
        {
            let mut stage = self.stage.get();
            std::mem::swap(&mut stage.world, world);
            stage.camera = camera;
            stage.camera_offset = camera_offset;
        }
        if let Some(skip) = &mut self.skip {
            if resume(skip) {
                self.skip = None;
            }
        } else {
            self.after_player(player, portraits);
        }
        let actions = self.finish();
        std::mem::swap(&mut self.stage.get().world, world);
        actions
    }

    fn after_player(&mut self, player: &Player, portraits: &mut dyn Portraits) {
        let hit = {
            let stage = &mut *self.stage.get();
            stage.move_player(player);
            stage.touch_attacks()
        };
        if hit {
            hit_boss(&self.stage, true);
        }
        self.touch_boost();

        if !self.boss_first {
            update_boss(&self.stage);
        }
        self.late.retain_mut(|script| !resume(script));
        self.stage.get().update_star_music();
        self.stage.get().update_double();
        self.update_textbox(portraits);
        {
            let stage = &mut *self.stage.get();
            if let Some(fire) = &mut stage.fire {
                fire.update(stage.clock, stage.delta, &mut stage.random);
            }
        }
        update_blocks(&self.stage);
        let mut stage = self.stage.get();
        let is_free = stage.puppet.is_none();
        stage.update_star_blocks(|area| {
            is_free
                && player.is_riding_solid(crate::player::Rect {
                    x: area.x,
                    y: area.y,
                    width: area.width,
                    height: area.height,
                })
        });
        stage.update_laughs();
        stage.update_orbs();
        stage.update_shots();
        stage.update_beams();
        stage.update_tentacles(0..=0);
        drop(stage);
        self.finish_late();
    }

    fn take_input(&self, input: Input<'_>) {
        let mut stage = self.stage.get();
        stage.delta = DELTA * stage.rate;
        stage.confirm = input.confirm;
        stage.cancel = input.cancel;
        stage.talk = input.talk;
        stage.up = input.up;
        stage.down = input.down;
        stage.pull_up = input.pull_up;
        stage.camera = input.camera;
        stage.camera_offset = input.camera_offset;
        stage.clock = input.clock;
        stage.invincible = input.invincible;
        stage.starfield = input.starfield;
        stage.northern_lights = input.northern_lights;
        if stage.music != input.music {
            stage.music = input.music.into();
        }
        stage.join_dream();
    }

    /// The level will load the room again. Until then nobody acts but Badeline.
    fn abandon(&mut self) {
        self.early.clear();
        self.late.clear();
        self.cue = None;
        let mut stage = self.stage.get();
        stage.early.clear();
        stage.late.clear();
        stage.puppet = None;
        stage.cutscene = None;
        stage.textbox = None;
    }

    /// The end of the climb waits for the player above a line, and closes its
    /// part of the tick here.
    fn climb(&self) {
        let starts = self.stage.get().update_star_end();
        if starts {
            let scene = end_climb(self.stage.clone());
            let mut stage = self.stage.get();
            stage.cutscene = Some(Cutscene::StarJump);
            stage.early.push(Box::pin(scene));
        }
    }

    fn touch_boost(&self) {
        let touched = {
            let stage = &mut *self.stage.get();
            let player = stage.living();
            stage.boost.as_mut().is_some_and(|boost| {
                let touched = boost.touchable
                    && player.is_some_and(|body| {
                        circle_meets(boost.position, Boost::RADIUS, body.hurtbox)
                    });
                boost.touchable &= !touched;
                touched
            })
        };
        if touched {
            let throw = Box::pin(throw_up(self.stage.clone()));
            if let Some(boost) = &mut self.stage.get().boost {
                boost.scripts.push(throw);
            }
        }
    }

    fn finish_late(&self) {
        update_boost(&self.stage);
        self.stage.get().update_level_up();
    }

    fn update_textbox(&mut self, portraits: &mut dyn Portraits) {
        // The cues change the stage, so the box leaves it meanwhile.
        let (mut textbox, cues, delta) = {
            let mut stage = self.stage.get();
            if std::mem::take(&mut stage.fresh_textbox) {
                return;
            }
            let Some(textbox) = stage.textbox.take() else {
                return;
            };
            (textbox, stage.cues, stage.delta)
        };
        let mut talk = Talk {
            stage: &self.stage,
            cues,
            running: &mut self.cue,
            portraits,
        };
        textbox.update(DELTA, delta, &mut talk);
        self.stage.get().textbox = Some(textbox);
    }

    /// What closes each tick, even while a cutscene is being skipped.
    fn finish(&self) -> Vec<Action> {
        let zooms = {
            let stage = &mut *self.stage.get();
            if let Some(wipe) = &mut stage.wipe {
                wipe.update();
            }
            stage.wipe_zoom.take()
        };
        if let Some(mut zoom) = zooms
            && !resume(&mut zoom)
        {
            self.stage.get().wipe_zoom = Some(zoom);
        }
        let stage = &mut *self.stage.get();
        let pose = stage.puppet.as_ref().and_then(Puppet::pose);
        stage.actions.extend(pose.map(Action::PosePlayer));
        if std::mem::take(&mut stage.let_go) {
            let puppet = stage.puppet.take();
            stage
                .actions
                .extend(puppet.iter().flat_map(Puppet::last_actions));
            // Only the long fall lets go like this, in the middle of the player's
            // own step. What is left of that step is to feel the water.
            stage.actions.push(Action::FeelWater);
            stage.follows_camera = false;
        }
        std::mem::take(&mut stage.actions)
    }

    /// Goes on with the skip of a scene that led into this room: until the black
    /// is gone, nothing moves. Call it as the room loads, in that skip's tick.
    pub fn finish_skip(&mut self) {
        self.stage.open_after_skip();
        {
            let mut stage = self.stage.get();
            stage.cutscene = Some(Cutscene::StarJump);
            // This tick's share, which the last room's story can no longer give.
            stage.wipe.iter_mut().for_each(Wipe::update);
        }
        self.skip = Some(Box::pin(end_skip(self.stage.clone())));
    }

    /// Lets a scene that the last tick asked for begin before the level looks at
    /// the pause button, so that the pause menu offers to skip it. Its script
    /// still starts with the tick.
    pub fn open_scene(&mut self) {
        let stage = &mut *self.stage.get();
        if let Some(scene) = stage.coming.take() {
            stage.cutscene = Some(scene);
        }
    }

    /// Starts to skip the running cutscene, as the pause menu offers. Returns
    /// false if there is none.
    pub fn skip_cutscene(&mut self) -> bool {
        let Some(cutscene) = self.stage.get().cutscene else {
            return false;
        };
        if self.skip.is_some() {
            return false;
        }
        self.early.clear();
        self.late.clear();
        self.cue = None;
        {
            let mut stage = self.stage.get();
            stage.early.clear();
            stage.late.clear();
            stage.textbox = None;
            stage.wipe_zoom = None;
        }
        let skip = skip(self.stage.clone(), cutscene, self.intro_x as i32);
        self.skip = Some(Box::pin(skip));
        true
    }

    // What the level asks each tick

    pub fn directs_player(&self) -> bool {
        self.stage.get().puppet.is_some()
    }

    /// Where to draw the player while this directs them.
    pub fn player_place(&self) -> Option<Point> {
        self.stage.get().puppet.as_ref().map(Puppet::place)
    }

    /// Where a scene has the player, with the part of a pixel that they have yet
    /// to move. For the replays' tables.
    #[cfg(test)]
    pub fn exact_player_place(&self) -> Option<Point> {
        self.stage.get().puppet.as_ref().map(|puppet| {
            let [x, y] = puppet.actor.remainder;
            add(puppet.place(), point(x, y))
        })
    }

    /// The long fall, while it lasts. When the player leaves the room at its
    /// bottom, load the one below with [`Arrival::Falling`].
    pub fn falling(&self) -> Option<Falling> {
        let stage = self.stage.get();
        let puppet = stage.puppet.as_ref()?;
        Some(Falling {
            speed: puppet.speed,
            phase: stage.fall?,
        })
    }

    /// The camera follows the directed player, as it does a free one.
    pub fn follows_camera(&self) -> bool {
        self.stage.get().follows_camera
    }

    pub fn in_cutscene(&self) -> Option<Cutscene> {
        self.stage.get().cutscene
    }

    pub fn skipping(&self) -> bool {
        self.skip.is_some()
    }

    /// The room is over. Do not pause.
    pub fn leaving(&self) -> bool {
        self.stage.get().leaving
    }

    /// How fast the next tick runs: 1 is normal.
    pub fn time_rate(&self) -> f32 {
        self.stage.get().rate
    }

    /// Badeline holds the camera back, even after she has left the room.
    pub fn camera_lock(&self) -> Option<CameraLock> {
        let stage = self.stage.get();
        let boss = stage.boss.as_ref()?;
        let max = point(
            (stage.bounds.x as f32).max(boss.position.x - 140.0),
            (stage.bounds.y as f32).max(boss.position.y - boss.camera_y),
        );
        Some(CameraLock {
            max,
            locks_y: boss.locks_y,
        })
    }

    /// Whether the player stands where they can talk to Granny.
    pub fn can_talk(&self) -> bool {
        let stage = self.stage.get();
        stage
            .granny
            .as_ref()
            .is_some_and(|granny| granny.talker.hovered)
    }

    /// How hard to shake the pad now, from 0 to 1.
    pub fn rumble(&self) -> Option<f32> {
        self.stage.get().rumble
    }

    // For drawing. Each borrows the stage, so let go before the next update.

    /// The prompt to talk to Granny.
    pub fn prompt(&self) -> Option<Prompt> {
        let stage = self.stage.get();
        let granny = stage.granny.as_ref()?;
        let at = granny.npc.position;
        (1..=2).contains(&granny.talks).then(|| Prompt {
            at: point(at.x, at.y - 24.0),
            is_lit: granny.talker.lit,
        })
    }

    /// Opacity of the light that the player gives off.
    pub fn player_light(&self) -> f32 {
        self.stage.get().light.max(0.0)
    }

    pub fn zoom(&self) -> Zoom {
        self.stage.get().zoom
    }

    /// How much the screen warps, from its middle.
    pub fn anxiety(&self) -> f32 {
        self.stage.get().anxiety
    }

    /// How much the screen tears, from 0 to 1.
    pub fn glitch(&self) -> f32 {
        self.stage.get().glitch
    }

    /// Speed of the lines that rush past a falling player, or `None`.
    pub fn fall_lines(&self) -> Option<f32> {
        self.stage.get().fall_lines
    }

    /// Opacity of the black over everything.
    pub fn darkness(&self) -> f32 {
        self.stage.get().wipe.map_or(0.0, Wipe::opacity)
    }

    pub fn draw_with<T>(&self, draw: impl FnOnce(Cast<'_>) -> T) -> T {
        let stage = self.stage.get();
        // The original hides these while the screen fades for a skip.
        let shows_papers = self.skip.is_none();
        draw(Cast {
            tentacles: &stage.tentacles,
            plateau: stage.plateau.as_ref().map(|it| it.position),
            theo: stage.theo.as_ref(),
            granny: stage.granny.as_ref().map(|it| &it.npc),
            crying: stage.crying.as_ref().filter(|her| !her.gone),
            boss: stage.boss.as_ref().filter(|boss| !boss.gone),
            double: stage.double.as_ref(),
            fire: stage.fire.as_ref(),
            blocks: &stage.blocks,
            star_blocks: &stage.star_blocks,
            laughs: stage.granny.as_ref().map_or(&[], |it| &it.has),
            shots: &stage.shots,
            beams: &stage.beams,
            boost: stage.boost.as_ref().filter(|it| it.visible),
            level_up: stage.level_up.as_ref(),
            breathing: stage.breathing.as_ref(),
            textbox: stage.textbox.as_ref(),
            chat: stage.chat.as_ref().filter(|_| shows_papers),
            selfie: stage.selfie.as_ref().filter(|_| shows_papers),
            embrace: stage.embrace.as_ref().filter(|_| shows_papers),
        })
    }
}

impl Chat {
    /// Which of the options is chosen.
    pub fn chosen(&self) -> usize {
        self.chosen
    }
}

/// What [`Reflection::draw_with`] shows, back to front, but that the first
/// layer of `tentacles` goes in front of everything in the room. The player
/// comes after `crying`, and before or after the boss.
#[derive(Clone, Copy)]
pub struct Cast<'a> {
    pub tentacles: &'a [Tentacles],
    /// Top left of `scenery/fallplateau`.
    pub plateau: Option<Point>,
    /// Draw them if they are `visible`.
    pub theo: Option<&'a Npc>,
    pub granny: Option<&'a Npc>,
    pub crying: Option<&'a Crying>,
    pub boss: Option<&'a Boss>,
    pub double: Option<&'a Double>,
    pub fire: Option<&'a Fire>,
    /// Draw those that are `visible`.
    pub blocks: &'a [Block],
    pub star_blocks: &'a [StarBlock],
    pub laughs: &'a [Ha],
    pub shots: &'a [Shot],
    pub beams: &'a [Beam],
    pub boost: Option<&'a Boost>,
    pub level_up: Option<&'a LevelUp>,
    pub breathing: Option<&'a Breathing>,
    pub textbox: Option<&'a Textbox>,
    pub chat: Option<&'a Chat>,
    pub selfie: Option<&'a Selfie>,
    pub embrace: Option<&'a Embrace>,
}

impl Stage {
    fn new(room: &Room, map: &Map, texts: Rc<Texts>, a_side: bool, at: (i32, i32)) -> Stage {
        let hitbox = standing(at);
        let hurtbox = Rect::new(hitbox.x, hitbox.y, 8, 9);
        Stage {
            texts,
            room: room.name.clone(),
            bounds: room.bounds,
            rooms: map
                .rooms
                .iter()
                .filter(|room| !room.spawns.is_empty())
                .map(|room| room.bounds)
                .collect(),
            a_side,
            delta: DELTA,
            rate: 1.0,
            confirm: false,
            cancel: false,
            talk: false,
            up: false,
            down: false,
            pull_up: false,
            camera: Point::default(),
            camera_offset: Point::default(),
            clock: 0.0,
            invincible: false,
            music: String::new(),
            starfield: 1.0,
            northern_lights: 1.0,
            dreaming: false,
            world: World::default(),
            body: Some(Body {
                x: at.0 as f32,
                y: at.1 as f32,
                center: middle(hitbox),
                hitbox,
                hurtbox,
                facing: Facing::Right,
                speed: Vec2::ZERO,
                remainder: Vec2::ZERO,
                on_ground: false,
                wall_left: false,
                wall_right: false,
                in_control: false,
                flies: false,
                at_attract_target: false,
                dead: false,
            }),
            puppet: None,
            light: 1.0,
            follows_camera: false,
            fall: None,
            let_go: false,
            fall_lines: None,
            water: Vec::new(),
            boss: None,
            boss_mood: None,
            shots: Vec::new(),
            beams: Vec::new(),
            new_shots: Vec::new(),
            new_beams: Vec::new(),
            blocks: Vec::new(),
            tentacles: Vec::new(),
            star_blocks: Vec::new(),
            star_music: None,
            star_joins: false,
            lights_down: 0.0,
            rumble: None,
            star_end: None,
            breathing: None,
            granny: None,
            heard_laugh: false,
            theo: None,
            farewell: false,
            fire: None,
            plateau: None,
            double: None,
            crying: None,
            embrace: None,
            level_up: None,
            boost: None,
            chat: None,
            selfie: None,
            cutscene: None,
            coming: None,
            textbox: None,
            cues: &[],
            fresh_textbox: false,
            zoom: Zoom::default(),
            wipe: None,
            wipe_zoom: None,
            leaving: false,
            anxiety: 0.0,
            glitch: 0.0,
            random: Random(0x9E37_79B9),
            actions: Vec::new(),
            early: Vec::new(),
            late: Vec::new(),
        }
    }

    fn start_fall(&mut self, fall: Falling) {
        self.fall = Some(fall.phase);
        if fall.phase == FallPhase::Drops {
            self.fall_lines = Some(1.0);
        }
        if !matches!(fall.phase, FallPhase::Lands(_)) {
            self.cutscene = Some(Cutscene::Fall);
        }
        self.follows_camera = true;
        let puppet = self.seize();
        puppet.moves = Mover::Fall;
        puppet.animates = false;
        puppet.speed = fall.speed;
        puppet.animation = Some(match fall.phase {
            FallPhase::Lands(_) => "bigFallRecover",
            _ => "bigFall",
        });
    }

    fn move_player(&mut self, player: &Player) {
        self.update_fall();
        let on_ground = self.body.is_some_and(|body| body.on_ground);
        if let Some(puppet) = &mut self.puppet {
            puppet.update(&self.world, on_ground, self.delta);
            // The room's edges hold a faller too, 24 pixels above the top.
            let top = self.bounds.y - 24;
            if self.fall.is_some() && puppet.actor.rect.y < top {
                puppet.actor.rect.y = top;
                puppet.speed.y = 0.0;
            }
        }
        self.look(player);
    }

    fn look(&mut self, player: &Player) {
        let body = if let Some(puppet) = &self.puppet {
            let (x, y) = puppet.position();
            let place = puppet.place();
            let hitbox = puppet.actor.rect;
            Body {
                x: place.x,
                y: place.y,
                center: add(middle(hitbox), puppet.fraction),
                hitbox,
                // As tall as the hitbox less the two pixels at the feet.
                hurtbox: Rect::new(x - 4, y - 11, 8, 9),
                facing: puppet.facing,
                speed: puppet.speed,
                remainder: vec2(puppet.actor.remainder[0], puppet.actor.remainder[1]),
                on_ground: false,
                wall_left: false,
                wall_right: false,
                in_control: false,
                flies: false,
                at_attract_target: false,
                dead: false,
            }
        } else {
            let (x, y) = player.position();
            let (exact, center) = (player.exact_position(), player.center());
            let rect = |it: crate::player::Rect| Rect::new(it.x, it.y, it.width, it.height);
            Body {
                x: x as f32,
                y: y as f32,
                center: point(center.x, center.y),
                hitbox: rect(player.hitbox()),
                hurtbox: rect(player.hurtbox()),
                facing: player.facing,
                speed: player.speed,
                remainder: vec2(exact.x - x as f32, exact.y - y as f32),
                on_ground: false,
                wall_left: false,
                wall_right: false,
                in_control: player.state() == State::Normal,
                flies: player.state() == State::Fly,
                at_attract_target: player.at_attract_target(),
                dead: player.state() == State::Dead,
            }
        };
        self.body = Some(body);
        self.feel_world();
    }

    /// What the player stands on and leans against.
    fn feel_world(&mut self) {
        let world = &self.world;
        let body = self.body.as_mut().expect("the caller has it");
        body.on_ground = world.ground_below(body.hitbox, 1, true).is_some();
        body.wall_left = world.solid_at(body.hitbox.offset(-1, 0)).is_some();
        body.wall_right = world.solid_at(body.hitbox.offset(1, 0)).is_some();
    }
}

/// Puts one of the map's entities on the stage, if it is this chapter's.
fn add_entity(shared: &Shared, entity: &Entity, room: &Room, has: impl Fn(&str) -> bool) {
    let at = in_world(entity.position, room);
    let nodes = || entity.nodes.iter().map(|node| in_world(*node, room));
    let stage = &mut *shared.get();
    match entity.name.as_str() {
        "npc" => {
            let name = entity.attributes.text("npc").unwrap_or_default();
            add_npc(stage, &name, at, has);
        }
        "finalBoss" => add_boss(shared, stage, entity, at, nodes().collect(), has),
        "finalBossFallingBlock" => {
            let kind = BlockKind::Falls {
                triggered: false,
                delay: 0.0,
                fell: false,
            };
            stage.add_block(area(entity, room), kind);
        }
        "finalBossMovingBlock" => {
            let kind = BlockKind::Moves {
                boss_node: entity.attributes.int("nodeIndex").unwrap_or(0).max(0) as usize,
                path: [at].into_iter().chain(nodes().take(1)).collect(),
                breaks: false,
            };
            stage.add_block(area(entity, room), kind);
        }
        "tentacles" => {
            let fear = match entity.attributes.text("fear_distance").as_deref() {
                Some("close") => 16.0,
                Some("medium") => 40.0,
                Some("far") => 80.0,
                _ => 0.0,
            };
            let slide = entity.attributes.int("slide_until").unwrap_or(0).max(0) as usize;
            let path: Vec<Point> = [at].into_iter().chain(nodes()).collect();
            for layer in 0..4 {
                let hair = Tentacles::new(&path, fear, slide, layer, &mut stage.random);
                stage.tentacles.push(hair);
            }
        }
        "starJumpBlock" => {
            let rect = area(entity, room);
            let platform = stage.world.add_solid(rect);
            stage
                .world
                .set_surface_sound(platform, crate::star_jump::SURFACE);
            stage.star_blocks.push(StarBlock {
                area: rect,
                platform,
                sinks: entity.attributes.bool("sinks").unwrap_or(false),
                start_y: rect.y as f32,
                timer: 0.0,
                sunk: 0.0,
            });
        }
        "plateau" => {
            let rect = Rect::new(at.x as i32 + 8, at.y as i32, 104, 4);
            let platform = stage.world.add_solid(rect);
            stage.world.set_surface_sound(platform, 23);
            stage.plateau = Some(Plateau {
                position: at,
                platform,
            });
        }
        "bonfire" => {
            stage.fire = Some(Fire {
                position: at,
                glow: 0.0,
                smoking: false,
                lit: false,
                animation: Animation::new(&FIRE_IDLE),
                smoke: 0.0,
                brightness: 0.0,
                multiplier: 0.0,
                wiggle: Wiggle::new(0.2, 4.0),
            });
        }
        // One with more stops throws the player on, which this does not do.
        "badelineBoost" if entity.nodes.is_empty() => {
            stage.boost = Some(Boost {
                position: at,
                offset: Point::default(),
                visible: true,
                touchable: true,
                holds: false,
                gone: false,
                scripts: Vec::new(),
            });
        }
        "water" => stage.water.push(area(entity, room)),
        _ => {}
    }
}

fn add_npc(stage: &mut Stage, name: &str, at: Point, has: impl Fn(&str) -> bool) {
    let granny = |npc: Npc, talks: usize| Granny {
        npc,
        talks,
        talker: Talker {
            hover_time: 0.0,
            cooldown: 0.0,
            hovered: false,
            lit: false,
        },
        ha_timer: 0.0,
        ha_count: 0,
        laughs: false,
        laughed_before: false,
        has: Vec::new(),
    };
    match name {
        "granny_06_intro" => {
            let had = (0..).take_while(|talk| has(&format!("{GRANNY_FLAG}{talk}")));
            let npc = Npc::new(at, &GRANNY_IDLE, -1.0, true);
            stage.granny = Some(granny(npc, had.count()));
        }
        "granny_06_ending" => {
            let npc = Npc::new(at, &GRANNY_IDLE, -1.0, false).glowing(FAREWELL_GLOW);
            stage.granny = Some(granny(npc, usize::MAX));
            stage.farewell = true;
        }
        "theo_06_ending" => {
            let theo = Npc::new(at, &THEO_IDLE, 1.0, false);
            stage.theo = Some(theo.glowing(FAREWELL_GLOW));
        }
        "theo_06_plateau" => {
            let theo = Npc::new(at, &THEO_IDLE, 1.0, true);
            stage.theo = Some(theo.glowing(PLATEAU_GLOW));
        }
        "badeline_06_crying" => {
            stage.crying = Some(Crying {
                position: at,
                visible: true,
                animation: Animation::new(&BOSS_SCARED),
                white: 0.0,
                white_scale: 1.0,
                light: 1.0,
                orbs: Vec::new(),
                started: false,
                gone: false,
            });
        }
        _ => {}
    }
}

fn add_boss(
    shared: &Shared,
    stage: &mut Stage,
    entity: &Entity,
    at: Point,
    path: Vec<Point>,
    has: impl Fn(&str) -> bool,
) {
    let flag = |name: &str| entity.attributes.bool(name);
    let pattern = entity.attributes.int("patternIndex").unwrap_or(0);
    let starts_hit = flag("startHit").unwrap_or(false);
    let sits = pattern == 0 && stage.room == "boss-00" && !has(BOSS_INTRO_FLAG);
    let pauses = pattern == 0 && stage.room == "boss-14" && !has(BOSS_MID_FLAG);
    let mut boss = Boss {
        position: at,
        offset: Point::default(),
        look: if pattern == 0 {
            Look::Normal {
                moves: Moves::new(if sits { "pretendDead" } else { "laugh" }),
                mirrored: !sits,
            }
        } else {
            Look::Fighting(BossImage::new(&BOSS_IDLE))
        },
        facing: if pattern == 0 { 0 } else { -1 },
        swell: 0.0,
        gone: false,
        nodes: [at].into_iter().chain(path).collect(),
        node: 0,
        pattern,
        camera_y: entity.attributes.float("cameraPastY").unwrap_or(120.0),
        locks_y: flag("cameraLockY").unwrap_or(true),
        speaks: flag("dialog").unwrap_or(false),
        starts_hit,
        moving: false,
        sitting: sits,
        touchable: true,
        saw_move: false,
        avoid: Point::default(),
        float: Sine::default(),
        wiggle: Wiggle::new(0.6, 3.0),
        charge_plays: false,
        laser_charges: false,
        attack: None,
        scripts: Vec::new(),
    };
    if sits {
        boss.position.y += 16.0;
        stage.set_music(Some("event:/music/lvl2/phone_loop"));
        stage.set_starfield(0.0);
    } else if pauses {
        // The scene is in the room before the first tick.
        stage.cutscene = Some(Cutscene::BossMiddle);
    } else if starts_hit {
        let shared = shared.clone();
        boss.scripts.push(Box::pin(async move {
            shared.tween(0.5, false, |_, _| ()).await;
            hit_boss(&shared, false);
        }));
    }
    stage.boss = Some(boss);
}

impl Stage {
    fn add_block(&mut self, area: Rect, kind: BlockKind) {
        self.blocks.push(Block {
            area,
            highlight: 0.0,
            shaking: false,
            visible: true,
            platform: self.world.add_solid(area),
            shake_left: 0.0,
            kind,
            scripts: Vec::new(),
            gone: false,
        });
    }
}

#[cfg(test)]
mod render_scale_tests {
    use super::*;
    use crate::maps::{Attributes, RoomAudio, TileGrid};
    use crate::runtime::{Flow, Frame, Game, Input, Replay, run_headless};

    fn synthetic_stage() -> Stage {
        let room = Room {
            name: "synthetic".into(),
            bounds: maps::Rect {
                x: 0,
                y: 0,
                width: 320,
                height: 180,
            },
            spawns: vec![Point::default()],
            entities: Vec::new(),
            triggers: Vec::new(),
            foreground_decals: Vec::new(),
            background_decals: Vec::new(),
            solids: TileGrid::empty_for_tests(maps::AIR),
            background: TileGrid::empty_for_tests(maps::AIR),
            foreground_tiles: TileGrid::empty_for_tests(maps::NO_TILE),
            background_tiles: TileGrid::empty_for_tests(maps::NO_TILE),
            object_tiles: TileGrid::empty_for_tests(maps::NO_TILE),
            dark: false,
            space: false,
            underwater: false,
            whisper: false,
            disable_down_transition: false,
            wind_pattern: String::new(),
            camera_offset: Point::default(),
            audio: RoomAudio {
                music: String::new(),
                alt_music: String::new(),
                ambience: String::new(),
                music_progress: None,
                ambience_progress: None,
                music_layers: [None; 4],
                delay_alt_music_fade: false,
            },
            attributes: Attributes::default(),
        };
        let map = Map {
            package: "synthetic".into(),
            rooms: vec![room.clone()],
            fillers: Vec::new(),
            foregrounds: Vec::new(),
            backgrounds: Vec::new(),
            background_color: None,
        };
        let texts = Rc::new(Texts {
            lines: Vec::new(),
            asks: Vec::new(),
            answers: Vec::new(),
        });
        Stage::new(&room, &map, texts, false, (0, 0))
    }

    #[test]
    fn a_vertical_block_step_keeps_horizontal_lift_even_below_one_pixel() {
        for dx in [3.0, 0.25] {
            let mut stage = synthetic_stage();
            let id = stage.world.add_solid(Rect::new(8, 24, 16, 16));
            stage.move_solid_to(id, point(8.0 + dx, 23.0));
            let steps: Vec<_> = stage
                .actions
                .iter()
                .filter_map(|action| match action {
                    Action::Effect(Effect::BlockMoved { lift_speed, .. }) => Some(*lift_speed),
                    _ => None,
                })
                .collect();
            let vertical = (dx / DELTA, -1.0 / DELTA);
            if dx == 3.0 {
                assert_eq!(steps, [(dx / DELTA, 0.0), vertical]);
            } else {
                assert_eq!(steps, [vertical]);
            }
        }
    }

    fn fighting_boss() -> Boss {
        Boss {
            position: point(40.0, 60.0),
            offset: point(2.0, 3.0),
            look: Look::Fighting(BossImage::new(&BOSS_IDLE)),
            facing: -1,
            swell: 0.0,
            gone: false,
            nodes: vec![point(40.0, 60.0)],
            node: 0,
            pattern: 1,
            camera_y: 120.0,
            locks_y: true,
            speaks: false,
            starts_hit: false,
            moving: false,
            sitting: false,
            touchable: true,
            saw_move: false,
            avoid: Point::default(),
            float: Sine::default(),
            wiggle: Wiggle::new(0.6, 3.0),
            charge_plays: false,
            laser_charges: false,
            attack: None,
            scripts: Vec::new(),
        }
    }

    #[test]
    fn who_runs_into_her_and_a_shot_at_once_only_hits_her() {
        for touchable in [true, false] {
            let mut stage = synthetic_stage();
            let hurtbox = Rect::new(36, 50, 8, 9);
            stage.boss = Some(Boss {
                touchable,
                ..fighting_boss()
            });
            let at = center_of(hurtbox);
            stage.shots.push(Shot {
                position: at,
                animation: Animation::new(&SHOT_CHARGE),
                anchor: at,
                velocity: Point::default(),
                appear: 0.0,
                harmless: 0.0,
                wave: Sine::default(),
                spread: 0.0,
                was_seen: true,
                dead: false,
            });
            stage.body = Some(Body {
                x: 40.0,
                y: 60.0,
                center: at,
                hitbox: hurtbox,
                hurtbox,
                facing: Facing::Left,
                speed: Vec2::ZERO,
                remainder: Vec2::ZERO,
                on_ground: false,
                wall_left: false,
                wall_right: false,
                in_control: true,
                flies: false,
                at_attract_target: false,
                dead: false,
            });
            assert_eq!(stage.touch_attacks(), touchable);
            assert_eq!(stage.body.unwrap().dead, !touchable);
        }
    }

    fn center_of(rect: Rect) -> Point {
        point(
            rect.x as f32 + rect.width as f32 / 2.0,
            rect.y as f32 + rect.height as f32 / 2.0,
        )
    }

    fn scale_bits(scale: Point) -> (u32, u32) {
        (scale.x.to_bits(), scale.y.to_bits())
    }

    #[test]
    fn fresh_image_and_skipped_ticks_keep_unit_scale() {
        let image = BossImage::new(&BOSS_IDLE);
        assert_eq!(
            scale_bits(image.rendered_scale()),
            (1.0f32.to_bits(), 1.0f32.to_bits())
        );

        let mut stage = synthetic_stage();
        stage.boss = Some(fighting_boss());
        stage.boss.as_mut().unwrap().facing = 1;
        stage.boss.as_mut().unwrap().swell = 0.75;
        stage.update_shots();
        let Look::Fighting(image) = &stage.boss.as_ref().unwrap().look else {
            panic!("expected fighting image")
        };
        assert_eq!(
            scale_bits(image.rendered_scale()),
            (1.0f32.to_bits(), 1.0f32.to_bits())
        );
    }

    #[test]
    fn actual_draw_records_scale_and_shot_origin_uses_it() {
        let mut boss = fighting_boss();
        let (drawn, stored) = {
            let Look::Fighting(image) = &boss.look else {
                panic!("expected fighting image")
            };
            let drawn = image.record_draw(1, 0.5);
            (drawn, image.rendered_scale())
        };
        let expected_swell = 1.0f32 + 0.5f32 * 0.2f32;
        assert_eq!(drawn.x.to_bits(), (1.0f32 * expected_swell).to_bits());
        assert_eq!(drawn.y.to_bits(), expected_swell.to_bits());
        assert_eq!(scale_bits(stored), scale_bits(drawn));

        let origin = boss.shot_origin();
        let center = boss.center();
        assert_eq!(
            origin.x.to_bits(),
            (center.x + boss.offset.x + 6.0 * drawn.x).to_bits()
        );
        assert_eq!(
            origin.y.to_bits(),
            (center.y + boss.offset.y + 2.0).to_bits()
        );

        boss.facing = -1;
        boss.swell = 0.0;
        let (stored, origin_after_logical_change) = {
            let Look::Fighting(image) = &boss.look else {
                panic!("expected fighting image")
            };
            (image.rendered_scale(), boss.shot_origin())
        };
        assert_eq!(scale_bits(stored), scale_bits(drawn));
        assert_eq!(origin_after_logical_change.x.to_bits(), origin.x.to_bits());

        let (next, origin_after_second_draw) = {
            let Look::Fighting(image) = &boss.look else {
                panic!("expected fighting image")
            };
            let next = image.record_draw(-1, 0.0);
            (next, boss.shot_origin())
        };
        assert_eq!(next.x.to_bits(), (-1.0f32).to_bits());
        assert_eq!(next.y.to_bits(), 1.0f32.to_bits());
        assert_eq!(
            origin_after_second_draw.x.to_bits(),
            (center.x + boss.offset.x - 6.0).to_bits()
        );
    }

    #[test]
    fn animation_restart_preserves_scale_but_replacement_resets_it() {
        let mut boss = fighting_boss();
        let drawn = {
            let Look::Fighting(image) = &boss.look else {
                panic!("expected fighting image")
            };
            image.record_draw(1, 0.5)
        };
        boss.replay(&BOSS_SHOOT);
        boss.play(&BOSS_IDLE);
        {
            let Look::Fighting(image) = &boss.look else {
                panic!("expected fighting image")
            };
            assert_eq!(scale_bits(image.rendered_scale()), scale_bits(drawn));
        }

        // This is the same fresh constructor used by hit_boss for Normal -> Fighting.
        boss.look = Look::Fighting(BossImage::new(&BOSS_HIT));
        let Look::Fighting(image) = &boss.look else {
            panic!("expected fighting image")
        };
        assert_eq!(
            scale_bits(image.rendered_scale()),
            (1.0f32.to_bits(), 1.0f32.to_bits())
        );
    }

    #[test]
    fn launch_aim_and_beam_origin_do_not_use_rendered_scale() {
        let mut stage = synthetic_stage();
        stage.boss = Some(fighting_boss());
        let target = point(100.0, 80.0);
        let shared = Shared(Rc::new(RefCell::new(stage)));
        add_shot(&shared, target);
        let stage = shared.get();
        let (position, anchor, velocity) = {
            let shot = &stage.new_shots[0];
            (shot.position, shot.anchor, shot.velocity)
        };
        let center = stage.boss.as_ref().unwrap().center();
        assert_eq!(position, center);
        assert_eq!(anchor, center);
        let expected_velocity = scale(normal(sub(target, center)), 100.0);
        assert_eq!(velocity.x.to_bits(), expected_velocity.x.to_bits());
        assert_eq!(velocity.y.to_bits(), expected_velocity.y.to_bits());

        {
            let Look::Fighting(image) = &stage.boss.as_ref().unwrap().look else {
                panic!("expected fighting image")
            };
            image.record_draw(1, 0.75);
        }
        let beam_origin = stage.boss.as_ref().unwrap().beam_origin();
        let center = stage.boss.as_ref().unwrap().center();
        let offset = stage.boss.as_ref().unwrap().offset;
        assert_eq!(beam_origin.x.to_bits(), (center.x + offset.x).to_bits());
        assert_eq!(
            beam_origin.y.to_bits(),
            (center.y + offset.y - 14.0).to_bits()
        );
        assert_eq!(
            stage.new_shots[0].velocity.x.to_bits(),
            expected_velocity.x.to_bits()
        );
        assert_eq!(
            stage.new_shots[0].velocity.y.to_bits(),
            expected_velocity.y.to_bits()
        );
    }

    #[test]
    fn appearance_refreshes_from_stored_scale_without_changing_velocity() {
        let mut stage = synthetic_stage();
        stage.boss = Some(fighting_boss());
        let target = point(100.0, 80.0);
        let shared = Shared(Rc::new(RefCell::new(stage)));
        add_shot(&shared, target);
        let mut stage = shared.get();
        let stage = &mut *stage;
        stage.shots.append(&mut stage.new_shots);
        let expected_velocity = stage.shots[0].velocity;
        let (drawn, expected_origin) = {
            let Look::Fighting(image) = &stage.boss.as_ref().unwrap().look else {
                panic!("expected fighting image")
            };
            let drawn = image.record_draw(1, 0.5);
            (drawn, stage.boss.as_ref().unwrap().shot_origin())
        };

        stage.boss.as_mut().unwrap().facing = -1;
        stage.boss.as_mut().unwrap().swell = 0.0;
        for _ in 0..6 {
            stage.update_shots();
        }
        {
            let shot = &stage.shots[0];
            assert_eq!(shot.position.x.to_bits(), expected_origin.x.to_bits());
            assert_eq!(shot.position.y.to_bits(), expected_origin.y.to_bits());
            assert_eq!(shot.anchor.x.to_bits(), expected_origin.x.to_bits());
            assert_eq!(shot.anchor.y.to_bits(), expected_origin.y.to_bits());
            assert_eq!(shot.velocity.x.to_bits(), expected_velocity.x.to_bits());
            assert_eq!(shot.velocity.y.to_bits(), expected_velocity.y.to_bits());
            assert!(shot.appear <= 0.0);
        }
        // The sixth update starts with a small positive timer and crosses zero;
        // the seventh takes the ordinary velocity branch without a new origin.
        let anchor_before_motion = stage.shots[0].anchor;
        let spread_before_motion = stage.shots[0].spread;
        stage.update_shots();
        let (position, anchor, velocity, stored, wave_after_motion) = {
            let shot = &stage.shots[0];
            let Look::Fighting(image) = &stage.boss.as_ref().unwrap().look else {
                panic!("expected fighting image")
            };
            (
                shot.position,
                shot.anchor,
                shot.velocity,
                image.rendered_scale(),
                shot.wave,
            )
        };
        let expected_anchor = add(anchor_before_motion, scale(expected_velocity, DELTA));
        assert_eq!(anchor.x.to_bits(), expected_anchor.x.to_bits());
        assert_eq!(anchor.y.to_bits(), expected_anchor.y.to_bits());
        let side = normal(across(expected_velocity));
        let sway = spread_before_motion * wave_after_motion.value() * 3.0;
        let expected_position = add(expected_anchor, scale(side, sway));
        assert_eq!(position.x.to_bits(), expected_position.x.to_bits());
        assert_eq!(position.y.to_bits(), expected_position.y.to_bits());
        assert_eq!(velocity.x.to_bits(), expected_velocity.x.to_bits());
        assert_eq!(velocity.y.to_bits(), expected_velocity.y.to_bits());
        assert_eq!(drawn.x.to_bits(), stored.x.to_bits());
    }

    #[test]
    fn gone_boss_is_not_draw_eligible_and_does_not_refresh_scale() {
        let mut stage = synthetic_stage();
        let mut boss = fighting_boss();
        boss.gone = true;
        stage.boss = Some(boss);
        let before = {
            let Look::Fighting(image) = &stage.boss.as_ref().unwrap().look else {
                panic!("expected fighting image")
            };
            image.rendered_scale()
        };
        let story = Reflection {
            stage: Shared(Rc::new(RefCell::new(stage))),
            early: Vec::new(),
            late: Vec::new(),
            cue: None,
            skip: None,
            boss_first: false,
            lake_x: 0.0,
            intro_x: 0.0,
        };
        let cast_boss = story.draw_with(|cast| cast.boss.map(|_| ()));
        assert!(cast_boss.is_none());
        let after = {
            let stage = story.stage.get();
            let Look::Fighting(image) = &stage.boss.as_ref().unwrap().look else {
                panic!("expected fighting image")
            };
            image.rendered_scale()
        };
        assert_eq!(scale_bits(after), scale_bits(before));
    }

    struct DrawCounter {
        draws: Cell<usize>,
        ticks: usize,
        scale: Cell<Point>,
    }

    impl Game for DrawCounter {
        fn tick(&mut self, _input: &Input) -> Flow {
            self.ticks += 1;
            self.scale
                .set(point(self.scale.get().x + 1.0, self.scale.get().y));
            Flow::Continue
        }

        fn draw(&self, _frame: &mut Frame) {
            self.draws.set(self.draws.get() + 1);
            self.scale.set(point(40.0, 2.0));
        }
    }

    #[test]
    fn headless_draw_cadence_is_per_input_not_per_window_present() {
        let mut game = DrawCounter {
            draws: Cell::new(0),
            ticks: 0,
            scale: Cell::new(point(1.0, 1.0)),
        };
        let replay = Replay(vec![Input::default(), Input::default(), Input::default()]);
        let mut trace = Vec::new();
        run_headless(&mut game, &replay, &mut trace).unwrap();
        assert_eq!(game.draws.get(), 3);
        assert_eq!(game.scale.get(), point(40.0, 2.0));
    }

    #[test]
    fn catch_up_ticks_skip_draw_until_one_actual_draw() {
        let mut stage = synthetic_stage();
        let mut boss = fighting_boss();
        boss.wiggle.start();
        stage.boss = Some(boss);
        let shared = Shared(Rc::new(RefCell::new(stage)));
        add_shot(&shared, point(100.0, 80.0));
        shared.get().admit_attacks();

        let observe = |shared: &Shared| {
            let stage = shared.get();
            let boss = stage.boss.as_ref().unwrap();
            let Look::Fighting(image) = &boss.look else {
                panic!("expected fighting image")
            };
            (
                image.rendered_scale(),
                boss.center(),
                boss.offset,
                boss.facing,
                boss.swell,
                boss.shot_origin(),
                stage.shots[0].position,
                stage.shots[0].anchor,
                stage.shots[0].appear,
            )
        };
        // The simulation half of a windowed catch-up iteration. These are the
        // production updates; neither one assigns the last-rendered scale.
        let tick = || {
            update_boss(&shared);
            shared.get().update_shots();
        };
        let mut draws = 0;
        let mut ticks = 0;

        for _ in 0..5 {
            tick();
            ticks += 1;
        }
        let (before, center, offset, facing, swell, origin, position, anchor, appear) =
            observe(&shared);
        assert_eq!(draws, 0);
        assert_eq!(ticks, 5);
        assert_eq!(scale_bits(before), (1.0f32.to_bits(), 1.0f32.to_bits()));
        assert!(appear > 0.0);
        let expected_origin = add(add(center, offset), point(6.0, 2.0));
        assert_eq!(origin.x.to_bits(), expected_origin.x.to_bits());
        assert_eq!(origin.y.to_bits(), expected_origin.y.to_bits());
        assert_eq!(position, origin);
        assert_eq!(anchor, origin);

        // The one actual fighting-boss render records scale once. This is the
        // same production method called by Level's fighting render branch.
        let drawn = {
            let stage = shared.get();
            let boss = stage.boss.as_ref().unwrap();
            let Look::Fighting(image) = &boss.look else {
                panic!("expected fighting image")
            };
            image.record_draw(boss.facing, boss.swell)
        };
        draws += 1;
        let expected_swell = 1.0f32 + swell * 0.2f32;
        assert_eq!(draws, 1);
        assert_eq!(
            drawn.x.to_bits(),
            (facing as f32 * expected_swell).to_bits()
        );
        assert_eq!(drawn.y.to_bits(), expected_swell.to_bits());
        let (after_draw, ..) = observe(&shared);
        assert_eq!(scale_bits(after_draw), scale_bits(drawn));

        // One more production shot update starts in the appearance branch and
        // crosses its timer. It must read retained scale, not current logical scale.
        tick();
        ticks += 1;
        let (
            after_appearance,
            center,
            offset,
            current_facing,
            logical_swell,
            origin,
            position,
            anchor,
            appear,
        ) = observe(&shared);
        assert!(appear <= 0.0);
        assert_eq!(scale_bits(after_appearance), scale_bits(after_draw));
        assert_ne!(logical_swell, swell);
        let expected_origin = add(add(center, offset), point(6.0 * after_draw.x, 2.0));
        assert_eq!(origin.x.to_bits(), expected_origin.x.to_bits());
        assert_eq!(origin.y.to_bits(), expected_origin.y.to_bits());
        assert_eq!(position, origin);
        assert_eq!(anchor, origin);
        let wrong_swell = 1.0f32 + logical_swell * 0.2f32;
        let wrong_origin = add(
            add(center, offset),
            point(6.0 * current_facing as f32 * wrong_swell, 2.0),
        );
        assert_ne!(origin.x.to_bits(), wrong_origin.x.to_bits());

        for _ in 0..2 {
            tick();
            ticks += 1;
        }
        let (after_ticks, _, _, _, logical_swell, ..) = observe(&shared);
        assert_eq!(draws, 1);
        assert_eq!(ticks, 8);
        assert_eq!(scale_bits(after_ticks), scale_bits(after_draw));
        assert_ne!(logical_swell, swell);
    }
}
