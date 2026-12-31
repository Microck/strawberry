//! Old Site's story: the dream mirror, Badeline's entrance and her chase, Theo
//! and his selfies, the poem, both phone calls and the waking between them.
//!
//! [`OldSite`] is the story of one room. Make a new one with [`OldSite::load`]
//! whenever a room loads. Call [`OldSite::before_player`] before movement,
//! then [`OldSite::update`] after the player and before `Traversal::update`.
//! Apply each half's actions before continuing. Badeline keeps updating
//! after the player's death. While skipping, run only the second half.
//!
//! - [`OldSite::skipping`]: while true, nothing else in the level moves.
//! - [`OldSite::in_cutscene`]: the pause menu offers a skip, not a retry.
//! - [`OldSite::can_talk`]: a press of Talk must not also dash or jump.
//!
//! The dream mirror draws itself. Each tick, after [`OldSite::update`] and once
//! the player's sprite has settled, call [`OldSite::reflect_player`]. In each
//! frame call
//! [`OldSite::draw_mirror`] behind the room's things, [`OldSite::draw_double`]
//! right after the player and [`OldSite::draw_shards`] in front of all of them.
//!
//! The phone calls and the poem start from the map's triggers. Pass those
//! events to [`OldSite::begin`].
//!
//! Dark chasers are not only in this chapter, and chase in its B-Side and
//! C-Side too, so load this for any room that has one.
//!
//! As in the Prologue, `async` functions that [`resume`] steps once a tick
//! stand in for the original's coroutines, so that each takes as many frames.

use std::cell::{RefCell, RefMut};
use std::collections::VecDeque;
use std::f32::consts::{PI, TAU};
use std::future::{Future, poll_fn};
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context, Poll, Waker};

use crate::motion::Tour;
use crate::atlas::{Atlas, Image, Sprite};
use crate::dialog::{
    self, Color, Host, Language, Layout, Metrics, Portrait, SaveField, Text, Textbox,
};
use crate::entities::Effect;
use crate::maps::{self, Point, Room};
use crate::player::{Facing, Player, State, Vec2, vec2};
use crate::prologue::{Portraits, Zoom};
use crate::runtime::{Routine, DELTA, Frame, HEIGHT, WIDTH, calc};
use crate::save::{AreaMode, SaveData};
use crate::solids::{Rect, World};
use crate::traversal::Traversal;
use crate::triggers::{Event, Prompt};

/// Badeline has shown herself, and chases from now on.
pub const INTRO_FLAG: &str = "evil_maddy_intro";
/// The poem has been read once.
pub const POEM_FLAG: &str = "poem_read";
/// The room where the player wakes up from the dream.
pub const AWAKE_ROOM: &str = "end_0";
/// Where [`OldSite::anxiety`] distorts the screen from, as a part of its size.
pub const ANXIETY_ORIGIN: Point = Point { x: 0.5, y: 0.75 };

const THEO_COUNTER: &str = "theo";
const THEO_DONE: &str = "theoDoneTalking";
const THEO_WAS_NEW: &str = "hadntMetTheoAtStart";
const MET_THEO: &str = "MetTheo";
const THEO_KNOWS_NAME: &str = "TheoKnowsName";

/// How long Badeline stays behind the player, in seconds. Each further one
/// keeps [`CHASER_SPACING`] more.
const CHASE_DELAY: f32 = 1.55;
const CHASER_SPACING: f32 = 0.4;
/// How long the player's path is kept for her.
const PATH_SECONDS: f32 = 4.0;

const WALK_SPEED: f32 = 64.0;
const RUN_SPEED: f32 = 90.0;

// ---------------------------------------------------------------------------
// What goes in and out
// ---------------------------------------------------------------------------

#[derive(Clone, Copy)]
enum Line {
    Badeline,
    Dream,
    TheoNew,
    TheoUnnamed,
    TheoA,
    TheoAExtended,
    TheoB,
    TheoC,
    TheoD,
    TheoE,
    Ending,
    Journal,
}

/// Dialog keys, in the order of [`Line`].
const LINES: [&str; 12] = [
    "CH2_BADELINE_INTRO",
    "CH2_DREAM_PHONECALL",
    "CH2_THEO_INTRO_NEVER_MET",
    "CH2_THEO_INTRO_NEVER_INTRODUCED",
    "CH2_THEO_A",
    "CH2_THEO_A_EXT",
    "CH2_THEO_B",
    "CH2_THEO_C",
    "CH2_THEO_D",
    "CH2_THEO_E",
    "CH2_END_PHONECALL",
    "CH2_JOURNAL",
];

/// The chapter's words in the player's language, laid out once.
pub struct Texts {
    lines: Vec<Text>,
    poem: Text,
}

impl Texts {
    /// `metrics` and `line_height` are those of the language's font.
    pub fn new(
        language: &Language,
        metrics: &dyn Metrics,
        line_height: i32,
        save: Option<SaveField<'_>>,
    ) -> dialog::Result<Texts> {
        let parse = |key: &str, max_line_width, lines_per_page, start_fade, color| {
            let layout = Layout {
                language,
                metrics,
                max_line_width,
                lines_per_page,
                start_fade,
                color,
                save,
                // Only `{%}` text draws from this, and the chapter has none.
                random: &mut |_| 0,
            };
            Text::parse(language.get(key), layout)
        };
        let (lines, width) = Textbox::page_size(line_height);
        Ok(Texts {
            lines: LINES
                .iter()
                .map(|key| parse(key, width, Some(lines), 0.0, Color::LIGHT_GRAY))
                .collect::<dialog::Result<_>>()?,
            poem: parse("CH2_POEM", Page::LINE_WIDTH, None, 1.0, Color::rgb(0, 0, 0))?,
        })
    }

    /// The poem, to centre line by line on `gui/poempage` at 0.7 of its size
    /// and 0.6 of full opacity.
    pub fn poem(&self) -> &Text {
        &self.poem
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Input<'a> {
    /// Confirm or cancel went down this tick. Either turns the textbox's pages
    /// and puts away a photo, but only confirm puts away the poem.
    pub confirm: bool,
    pub cancel: bool,
    /// Badeline waits for the player to move after a respawn.
    pub just_respawned: bool,
    /// Top left of the view, after this tick's move.
    pub camera: Point,
    /// Seconds that the level has run, across rooms, counting this tick.
    pub clock: f32,
    /// The assist that keeps Badeline's touch from killing.
    pub invincible: bool,
    /// What the player's sprite now plays. Badeline copies it.
    pub animation: &'a str,
    /// What the player sounded since the last call. Badeline repeats it.
    pub sounds: &'a [Echo],
}

/// A sound of the player's, or Badeline's copy of one.
#[derive(Clone, Debug, PartialEq)]
pub struct Echo {
    pub event: String,
    pub parameter: Option<(&'static str, f32)>,
    pub kind: EchoKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EchoKind {
    Once,
    /// Lasts until [`EchoKind::Stop`] with the same event.
    Loop,
    Stop,
}

/// A sound that something later changes or stops. One of each plays. Stop them
/// all when the room goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Voice {
    MirrorHum,
    MirrorBreak,
    MirrorSting,
    PhoneLamp,
    PhoneRing,
    PhoneTone,
    TheoTaps,
}

/// The original's particle types.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Particle {
    /// `BadelineOldsite.P_Vanish`
    Vanish,
    /// `Payphone.P_Snow` and `P_SnowB`, in front of everything.
    Snow,
    SnowB,
}

/// Something for the level to do.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// Sounds, screen shake, session flags and deaths, as for entities.
    Effect(Effect),
    StartDummy,
    EndDummy,
    FacePlayer(Facing),
    WalkPlayer { facing: Facing, speed: f32 },
    EndWalk,
    EndExactWalk { facing: Facing, snap: Option<i32> },
    StartRun,
    PlayerAnimation(Option<&'static str>),
    StopPlayer,
    PlacePlayer(i32),
    WaitForMovement,
    SetDashes(i32),
    /// Put the view's top left corner here.
    MoveCamera(Point),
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
    /// Harmless if it has ended.
    StopSound(Voice),
    /// Cut every sound in `bus:/gameplay_sfx`.
    StopGameplaySounds,
    /// Badeline repeats a sound of the player's. Set `chaser_count` to
    /// `chaser` as well.
    Echo {
        chaser: usize,
        at: Point,
        echo: Echo,
    },
    /// Leave an afterimage of this chaser in the colour of the player's hair.
    Trail {
        chaser: usize,
    },
    /// Change the music, or stop it, without telling the session.
    PlayMusic(Option<&'static str>),
    /// Give the session this music, or none, and play what the session says.
    SetMusic(Option<&'static str>),
    /// A white flash over the whole screen.
    Flash,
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
    /// Clear the particles in front of everything.
    ClearParticles,
    /// Set the session's counter.
    SetCounter(&'static str, i32),
    /// Set the save file's own flag: `SaveData::set_flag`.
    SetSaveFlag(&'static str),
    /// Give the session's inventory the dream dash. The room's blocks have it.
    LearnDreamDash,
    /// Wake up. Keep the berries that follow the player, clear the session's
    /// `dreaming`, and load [`AWAKE_ROOM`] with the player waking up at the
    /// spawn point nearest its bottom left corner. Its music is
    /// `event:/music/lvl2/awake` and its ambience `event:/env/amb/02_awake`.
    WakeUp,
    /// The screen is black. Save, and show the chapter's end.
    LeaveChapter,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cutscene {
    Mirror,
    Badeline,
    Theo,
    Poem,
    DreamPhonecall,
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

/// `yield return seconds`
async fn wait(seconds: f32) {
    let mut left = seconds;
    frame().await;
    while left > 0.0 {
        left -= DELTA;
        frame().await;
    }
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
    let (x, y) = (to.x - from.x, to.y - from.y);
    let distance = x.hypot(y);
    if distance <= step {
        to
    } else {
        point(from.x + x / distance * step, from.y + y / distance * step)
    }
}

fn point(x: f32, y: f32) -> Point {
    Point { x, y }
}

fn lerp(from: f32, to: f32, amount: f32) -> f32 {
    from + (to - from) * amount
}

fn lerp_point(from: Point, to: Point, amount: f32) -> Point {
    point(lerp(from.x, to.x, amount), lerp(from.y, to.y, amount))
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

fn sine_in_out(t: f32) -> f32 {
    -(PI * t.clamp(0.0, 1.0)).cos() / 2.0 + 0.5
}

/// Pulls back a little before it goes.
fn back_in(t: f32) -> f32 {
    t * t * (2.70158 * t - 1.70158)
}

fn back_out(t: f32) -> f32 {
    1.0 - back_in(1.0 - t)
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

/// Flicker and jitter, which the original draws from a generator seeded by the
/// clock. A fixed seed keeps replays exact. This is xorshift.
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

    fn choose(&mut self, from: &[f32]) -> f32 {
        from[(self.next() * from.len() as f32) as usize]
    }
}

/// A one-shot tween. The original starts one from a coroutine of the same
/// entity, so it first moves on the tick after.
#[derive(Clone)]
struct Tween {
    seconds: f32,
    left: f32,
    fresh: bool,
}

impl Tween {
    fn new(seconds: f32) -> Tween {
        Tween {
            seconds,
            left: seconds,
            fresh: true,
        }
    }

    /// How far it has come, from 0 to 1, or `None` before it moves.
    fn update(&mut self) -> Option<f32> {
        if std::mem::take(&mut self.fresh) {
            return None;
        }
        self.left -= DELTA;
        Some(1.0 - self.left.max(0.0) / self.seconds)
    }

    fn is_done(&self) -> bool {
        self.left <= 0.0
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

macro_rules! clip {
    ($name:ident, $path:literal, $delay:literal, $frames:expr $(, $next:ident)?) => {
        static $name: Clip = Clip {
            path: $path,
            delay: $delay,
            frames: &$frames,
            next: clip!(@next $($next)?),
        };
    };
    (@next) => { None };
    (@next $next:ident) => { Some(&$next) };
}

clip!(
    GLASS_WHOLE,
    "objects/mirror/glassbg",
    0.08,
    [0],
    GLASS_WHOLE
);
clip!(
    GLASS_BREAK,
    "objects/mirror/glassbreak",
    0.08,
    run::<9>(0),
    GLASS_BROKEN
);
clip!(
    GLASS_BROKEN,
    "objects/mirror/glassbreak",
    0.08,
    [9],
    GLASS_BROKEN
);

clip!(PHONE_IDLE, "cutscenes/payphone/phone", 0.1, [0], PHONE_IDLE);
clip!(
    PHONE_PICK_UP,
    "cutscenes/payphone/phone",
    0.08,
    run::<11>(1)
);
clip!(
    PHONE_TALK,
    "cutscenes/payphone/phone",
    0.08,
    [11],
    PHONE_TALK
);
clip!(
    PHONE_JUMP_BACK,
    "cutscenes/payphone/phone",
    0.08,
    run::<6>(12)
);
clip!(PHONE_SCARE, "cutscenes/payphone/phone", 0.08, run::<4>(18));
clip!(
    PHONE_TRANSFORM,
    "cutscenes/payphone/phone",
    0.08,
    run::<24>(22)
);
clip!(
    PHONE_EAT,
    "cutscenes/payphone/phone",
    0.08,
    [
        46, 47, 48, 49, 50, 51, 52, 53, 54, 55, 56, 57, 58, 59, 60, 61, 62, 63, 64, 65, 66, 67, 68,
        69, 70, 71, 72, 73, 83, 83, 84, 84, 85, 85, 86, 86, 87, 87, 74, 75, 76, 77, 78, 79, 80, 81,
        82,
    ]
);
clip!(
    PHONE_MONSTER,
    "cutscenes/payphone/phone",
    0.2,
    run::<5>(83),
    PHONE_MONSTER
);

clip!(
    THEO_IDLE,
    "characters/theo/theo",
    0.1,
    run::<10>(0),
    THEO_IDLE
);
clip!(
    THEO_GET_PHONE,
    "characters/theo/theo",
    0.11,
    run::<7>(86),
    THEO_USE_PHONE
);
clip!(
    THEO_USE_PHONE,
    "characters/theo/theo",
    0.1,
    run::<8>(93),
    THEO_USE_PHONE
);
clip!(
    THEO_SELFIE,
    "characters/theo/theo",
    0.1,
    run::<16>(124),
    THEO_IDLE
);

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

    fn plays(&self, clip: &'static Clip) -> bool {
        std::ptr::eq(self.clip, clip) && !self.done
    }

    /// Goes on if the clip already plays.
    fn play(&mut self, clip: &'static Clip) {
        if !self.plays(clip) {
            *self = Animation::new(clip);
        }
    }

    fn update(&mut self) {
        if self.done {
            return;
        }
        self.timer += DELTA;
        if self.timer < self.clip.delay {
            return;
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
    }

    fn image(&self) -> (&'static str, usize) {
        (self.clip.path, self.clip.frames[self.frame])
    }
}

/// An animation of the `badeline` sprite in `Sprites.xml`.
struct Look {
    name: &'static str,
    /// Atlas images below `characters/badeline/`.
    path: &'static str,
    /// Seconds for each image. Zero holds the first.
    delay: f32,
    frames: &'static [usize],
    /// What follows, which is itself for a loop. Empty if the last image stays.
    next: &'static str,
}

const fn look(
    name: &'static str,
    path: &'static str,
    delay: f32,
    frames: &'static [usize],
    next: &'static str,
) -> Look {
    Look {
        name,
        path,
        delay,
        frames,
        next,
    }
}

static BADELINE_LOOKS: [Look; 39] = [
    look("idle", "idle", 0.1, &run::<9>(0), "idle"),
    look("idleA", "idle", 0.1, &run::<9>(0), "idleA"),
    look("idleB", "idle", 0.1, &run::<9>(0), "idleB"),
    look("idleC", "idle", 0.1, &run::<9>(0), "idleC"),
    look("lookUp", "lookUp", 0.1, &run::<8>(0), ""),
    look("walk", "walk", 0.06, &run::<12>(0), "walk"),
    look("push", "push", 0.1, &run::<16>(0), "push"),
    look("runSlow", "runSlow", 0.07, &run::<12>(0), "runFast"),
    look("runFast", "runFast", 0.05, &run::<12>(0), "runFast"),
    look("runStumble", "runStumble", 0.05, &STUMBLE_FRAMES, "runFast"),
    look("dash", "dash", 0.06, &run::<4>(0), "dash"),
    look(
        "dreamDashIn",
        "dreamDash",
        0.04,
        &run::<4>(0),
        "dreamDashLoop",
    ),
    look(
        "dreamDashLoop",
        "dreamDash",
        0.03,
        &run::<13>(4),
        "dreamDashLoop",
    ),
    look("dreamDashOut", "dreamDash", 0.04, &run::<4>(17), ""),
    look("slide", "slide", 0.03, &run::<3>(0), "slide"),
    look("jumpSlow", "jumpSlow", 0.1, &run::<2>(0), "jumpSlow"),
    look("jumpFast", "jumpFast", 0.1, &run::<2>(0), "jumpFast"),
    look("fallSlow", "jumpSlow", 0.1, &run::<2>(2), ""),
    look("fallFast", "jumpFast", 0.1, &run::<2>(2), ""),
    look("tired", "tired", 0.18, &run::<4>(0), "tired"),
    look("wallslide", "climb", 0.0, &[0], "wallslide"),
    look(
        "climbLookBackStart",
        "climb",
        0.08,
        &run::<3>(6),
        "climbLookBack",
    ),
    look("climbLookBack", "climb", 0.0, &[8], "climbLookBack"),
    look("climbup", "climb", 0.04, &run::<6>(0), "climbup"),
    look("duck", "duck", 0.0, &[0], "duck"),
    look("edge", "edge", 0.25, &run::<14>(0), "edge"),
    look("sleep", "sleep", 0.1, &SLEEP_FRAMES, ""),
    look("faint", "faint", 0.1, &run::<11>(0), "fainted"),
    look("fainted", "faint", 0.1, &[10], "fainted"),
    look("flip", "flip", 0.04, &run::<8>(0), "runFast"),
    look("skid", "flip", 0.04, &[8], "skid"),
    look("dangling", "dangling", 0.11, &run::<10>(0), "dangling"),
    look("spawn", "spawn", 0.08, &SPAWN_FRAMES, "fallSlow"),
    look("laugh", "laugh", 0.04, &run::<6>(0), "laugh"),
    look("angry", "angry", 0.04, &run::<6>(0), "angry"),
    look("boost", "boost", 0.05, &run::<10>(0), ""),
    look("pretendDead", "sleep", 0.0, &[23], "pretendDead"),
    look("spin", "spin", 0.1, &run::<14>(0), "spin"),
    look("hug", "hug", 0.08, &[0], "hug"),
];

const STUMBLE_FRAMES: [usize; 14] = [10, 11, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11];
const SPAWN_FRAMES: [usize; 13] = [0, 0, 0, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9];
const SLEEP_FRAMES: [usize; 29] = [
    0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 10, 10, 10, 10, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20,
    21, 22, 23,
];

/// Where her hair sits in each image, for a figure that faces right: how far
/// from its usual place, and which image of the bangs. Images without an entry
/// have no hair. The last images of `spawn` do, but nothing plays that.
type HairSpot = (i8, i8, u8);
#[rustfmt::skip] // One spot a line would take 200 of them.
static HAIR_SPOTS: [(&str, &[HairSpot]); 23] = [
    ("idle", &[
        (0, -2, 0), (0, -2, 0), (0, -2, 0), (0, -2, 0), (0, -1, 0), (0, -1, 0),
        (0, -1, 0), (0, -1, 0), (0, -1, 0),
    ]),
    ("lookUp", &[
        (0, -2, 0), (0, -2, 0), (0, -2, 0), (0, -2, 0), (-1, -1, 1), (-1, -2, 1),
        (-1, -2, 1), (-1, -2, 1), (-1, -3, 1),
    ]),
    ("edge", &[
        (-1, -2, 0), (-1, -2, 0), (-1, -2, 0), (-1, -1, 0), (-1, -1, 0), (-1, -1, 0),
        (-1, -2, 0), (0, -2, 0), (1, -2, 0), (0, -2, 0), (0, -1, 0), (-1, -1, 0),
        (-1, -1, 0), (-1, -2, 0),
    ]),
    ("walk", &[
        (0, -2, 0), (0, -1, 0), (0, -1, 0), (0, -1, 0), (0, -3, 0), (0, -2, 0),
        (0, -1, 0), (0, -1, 0), (0, -1, 0), (0, -1, 0), (0, -3, 0), (0, -2, 0),
    ]),
    ("push", &[
        (1, -2, 0), (1, -1, 0), (1, -1, 0), (1, -1, 0), (1, -3, 0), (1, -3, 0),
        (1, -3, 0), (1, -2, 0), (1, -1, 0), (1, -1, 0), (1, -1, 0), (1, -1, 0),
        (1, -3, 0), (1, -2, 0), (1, -2, 0), (1, -2, 0),
    ]),
    ("runSlow", &[
        (1, -2, 0), (1, -1, 0), (1, -1, 0), (1, -1, 0), (1, -3, 0), (1, -2, 0),
        (1, -1, 0), (1, -1, 0), (1, -1, 0), (1, -1, 0), (1, -3, 0), (1, -2, 0),
    ]),
    ("runFast", &[
        (1, -2, 0), (1, -1, 0), (1, -1, 0), (1, -1, 0), (1, -3, 0), (1, -2, 0),
        (1, -1, 0), (1, -1, 0), (1, -1, 0), (1, -1, 0), (1, -3, 0), (1, -2, 0),
    ]),
    ("runStumble", &[
        (1, 1, 0), (1, 2, 0), (1, 2, 0), (1, 0, 0), (1, -2, 0), (1, -2, 0),
        (1, -1, 0), (1, -1, 0), (1, -1, 0), (1, -1, 0), (1, -3, 0), (1, -2, 0),
    ]),
    ("dash", &[
        (2, 0, 0), (2, 0, 0), (2, 0, 0), (2, 1, 0),
    ]),
    ("dreamDash", &[
        (2, 0, 0), (1, 0, 0), (0, 0, 0), (0, 0, 0), (1, 1, 0), (2, 1, 0),
        (2, 1, 0), (2, 0, 0), (1, 0, 0), (1, 0, 0), (1, 0, 0), (1, 0, 0),
        (1, 0, 0), (1, 0, 0), (1, 0, 0), (1, 0, 0), (1, 0, 0), (0, 0, 0),
        (1, 0, 0), (1, 0, 0), (2, 1, 0),
    ]),
    ("slide", &[
        (0, 3, 0), (0, 3, 0), (0, 3, 0),
    ]),
    ("jumpSlow", &[
        (1, -3, 0), (1, -3, 0), (1, -2, 0), (0, -2, 0),
    ]),
    ("jumpFast", &[
        (1, -3, 0), (1, -3, 0), (1, -2, 0), (0, -2, 0),
    ]),
    ("tired", &[
        (0, 1, 0), (0, 2, 0), (0, 1, 0), (0, 0, 0),
    ]),
    ("climb", &[
        (0, -2, 0), (0, -2, 0), (0, -2, 0), (0, -2, 0), (-1, -2, 0), (-1, -2, 0),
        (0, -1, 0), (1, -2, 1), (2, -2, 2),
    ]),
    ("duck", &[
        (0, 3, 0),
    ]),
    ("flip", &[
        (-1, -1, 2), (-1, -1, 1), (0, -1, 1), (1, -1, 0), (1, -1, 0), (1, 0, 0),
        (2, 0, 0), (2, 0, 0), (2, 0, 0),
    ]),
    ("dangling", &[
        (0, -2, 0), (0, -2, 0), (0, -2, 0), (0, -2, 0), (-1, -2, 0), (-1, -2, 0),
        (-1, -2, 0), (-1, -2, 0), (-1, -2, 0), (-1, -2, 0),
    ]),
    ("faint", &[
        (0, 1, 0), (0, 1, 0), (0, 1, 0), (0, 1, 0), (1, 1, 0), (2, 1, 0),
        (2, 2, 0), (5, 5, 0), (6, 8, 0), (6, 7, 0),
    ]),
    ("laugh", &[
        (0, -3, 0), (0, -3, 0), (0, -3, 0), (0, -2, 0), (0, -2, 0), (0, -2, 0),
    ]),
    ("angry", &[
        (-1, -3, 0), (-1, -3, 0), (-1, -3, 0), (-1, -2, 0), (-1, -2, 0), (-1, -2, 0),
    ]),
    ("boost", &[
        (0, -2, 0), (0, -2, 0), (0, -2, 0), (0, -2, 0), (0, 0, 0), (0, -6, 0),
        (0, -3, 0), (0, -1, 0), (0, -1, 0), (0, -2, 0),
    ]),
    ("hug", &[
        (0, 2, 0),
    ]),
];

fn badeline_animation(name: &str) -> Option<&'static str> {
    let mut all = BADELINE_LOOKS.iter().map(|look| look.name);
    all.find(|known| known.eq_ignore_ascii_case(name))
}

/// What Badeline's sprite plays.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Moves {
    /// An animation of the `badeline` sprite in `Sprites.xml`.
    pub animation: &'static str,
    /// Goes up whenever the animation starts over.
    pub starts: u32,
    frame: usize,
    timer: f32,
    /// It has ended, and its last image stays.
    over: bool,
}

impl Moves {
    fn new(animation: &'static str) -> Moves {
        Moves {
            animation,
            starts: 0,
            frame: 0,
            timer: 0.0,
            over: false,
        }
    }

    fn look(&self) -> &'static Look {
        let mut all = BADELINE_LOOKS.iter();
        all.find(|look| look.name == self.animation)
            .expect("she has every animation that she is given")
    }

    /// Starts it over even if it already plays. Returns whether a foot falls.
    fn restart(&mut self, animation: &'static str) -> bool {
        *self = Moves {
            starts: self.starts + 1,
            ..Moves::new(animation)
        };
        self.steps()
    }

    fn play(&mut self, animation: &'static str) -> bool {
        (self.animation != animation || self.over) && self.restart(animation)
    }

    /// Plays what the player does. Their own animation of that name has ended
    /// too by the time hers has, and stays so. Only a slow fall starts over.
    fn copy(&mut self, animation: &'static str) -> bool {
        (self.animation != animation || self.over && animation == "fallSlow")
            && self.restart(animation)
    }

    /// Returns whether a foot falls.
    fn update(&mut self) -> bool {
        let look = self.look();
        if self.over || look.delay == 0.0 {
            return false;
        }
        self.timer += DELTA;
        if self.timer < look.delay {
            return false;
        }
        self.timer -= look.delay;
        self.frame += 1;
        if self.frame == look.frames.len() {
            if look.next.is_empty() {
                self.frame -= 1;
                self.over = true;
                return false;
            }
            self.frame = 0;
            self.animation = look.next;
        }
        self.steps()
    }

    fn steps(&self) -> bool {
        matches!(self.animation, "walk" | "runSlow" | "runFast") && self.frame.is_multiple_of(6)
    }

    /// The atlas image, below `characters/badeline/`, and its frame.
    fn image(&self) -> (&'static str, usize) {
        let look = self.look();
        (look.path, look.frames[self.frame])
    }

    fn hair_spot(&self) -> Option<HairSpot> {
        let (path, frame) = self.image();
        let (_, spots) = HAIR_SPOTS.iter().find(|(name, _)| *name == path)?;
        spots.get(frame).copied()
    }
}

/// Badeline's hair: four locks, each of which hangs from the one before.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Hair {
    nodes: [Point; 4],
    facing: Facing,
}

impl Hair {
    /// How far apart two locks can get.
    const REACH: f32 = 3.0;

    fn new(at: Point) -> Hair {
        Hair {
            nodes: [at; 4],
            facing: Facing::Right,
        }
    }

    /// Moves it after the figure, whose feet are at `feet`.
    fn update(&mut self, feet: Point, facing: Facing, height: f32, moves: &Moves) {
        self.facing = facing;
        let side = facing.sign() as f32;
        let (x, y, _) = moves.hair_spot().unwrap_or_default();
        let root = point(
            feet.x + f32::from(x) * side,
            feet.y - 9.0 * height + f32::from(y),
        );
        self.nodes[0] = root;
        let mut previous = root;
        let mut target = point(root.x - side, root.y + 2.0);
        for (index, node) in self.nodes.iter_mut().enumerate().skip(1) {
            let speed = (1.0 - index as f32 / 4.0 * 0.5) * 64.0;
            *node = approach_point(*node, target, speed * DELTA);
            let (x, y) = (node.x - previous.x, node.y - previous.y);
            let distance = x.hypot(y);
            if distance > Self::REACH {
                let part = Self::REACH / distance;
                *node = point(previous.x + x * part, previous.y + y * part);
            }
            previous = *node;
            target = point(node.x - side * 0.5, node.y + 2.0);
        }
    }
}

// ---------------------------------------------------------------------------
// The player
// ---------------------------------------------------------------------------

fn rect(hitbox: crate::player::Rect) -> Rect {
    Rect::new(hitbox.x, hitbox.y, hitbox.width, hitbox.height)
}

/// The player at the start of this part of the tick.
#[derive(Clone, Copy)]
struct Body {
    x: f32,
    y: f32,
    hitbox: Rect,
    /// What Badeline can touch.
    hurtbox: Rect,
    facing: Facing,
    on_ground: bool,
    wall_left: bool,
    wall_right: bool,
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

/// Where the player was, for Badeline to follow.
#[derive(Clone)]
struct Footprint {
    position: Point,
    clock: f32,
    facing: Facing,
    animation: Option<&'static str>,
    sounds: Vec<Echo>,
}

// ---------------------------------------------------------------------------
// The cast
// ---------------------------------------------------------------------------

/// The player's image in the dream mirror, as Badeline.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Reflection {
    /// Its feet, from the middle of the glass's bottom edge.
    pub offset: Point,
    pub facing: Facing,
    pub moves: Moves,
    /// How far the player's sprite squashes and stretches.
    scale: Vec2,
    /// It hangs in the glass, whose top left corner is the origin.
    hair: Hair,
}

/// The dream mirror. Its foot stands on `position`.
///
/// [`OldSite::draw_mirror`] draws it.
#[derive(Clone)]
pub struct Mirror {
    pub position: Point,
    pub reflection: Option<Reflection>,
    pub shine: f32,
    pub shine_alpha: f32,
    /// The glass is broken, and the pieces left in the frame show the room.
    pub shards: bool,
    /// How far each piece, an image of `objects/mirror/mirrormask`, shifts what
    /// it shows.
    pub tilts: [(i32, i32); 6],
    /// In front of the mirror, where the player's steps sound from it too.
    area: Rect,
    glass: Animation,
    smashed: bool,
    /// The reflection copies the player.
    follows: bool,
    /// The shine moves with the camera.
    shines: bool,
    /// The side the player left by, and so where the scene leaves them.
    side: i32,
}

impl Mirror {
    const SHINE_HEIGHT: f32 = 73.0;

    fn new(position: Point, broken: bool, random: &mut Random) -> Mirror {
        let clip = if broken { &GLASS_BROKEN } else { &GLASS_WHOLE };
        Mirror {
            position,
            reflection: (!broken).then(|| Reflection {
                offset: Point::default(),
                facing: Facing::Right,
                moves: Moves::new("idle"),
                scale: vec2(1.0, 1.0),
                hair: Hair::new(point(0.0, 200.0)),
            }),
            shine: 0.0,
            shine_alpha: 0.5,
            shards: broken,
            tilts: std::array::from_fn(|_| {
                let x = 5 + (random.next() * 8.0) as i32;
                (x, 2 + (random.next() * 4.0) as i32)
            }),
            area: Rect::new(position.x as i32 - 24, position.y as i32 - 71, 48, 71),
            glass: Animation::new(clip),
            smashed: broken,
            follows: true,
            shines: true,
            side: 1,
        }
    }

    fn center(&self) -> Point {
        point(self.position.x, self.position.y - 35.5)
    }

    /// The breaking glass: its atlas image and frame, with the bottom centre on
    /// `position`. `None` while the glass is whole.
    pub fn glass(&self) -> Option<(&'static str, usize)> {
        self.smashed.then(|| self.glass.image())
    }

    /// Where the scene leaves the player.
    fn end_x(&self) -> i32 {
        self.position.x as i32 + 8 * self.side
    }

    /// Where the top of the shine is. It moves with the camera until the scene
    /// takes it over.
    fn shine_from(&self, camera: Point) -> f32 {
        if !self.shines {
            return self.shine;
        }
        let shift = (camera.y * 0.8 % Self::SHINE_HEIGHT) as i32;
        Self::SHINE_HEIGHT - shift as f32
    }

    /// Copies the player. Returns whether the reflection takes a step.
    fn reflect(&mut self, player: &Player, animation: &str, camera: Point) -> bool {
        if self.smashed {
            return false;
        }
        self.shine = self.shine_from(camera);
        let position = self.position;
        let Some(reflection) = self.reflection.as_mut().filter(|_| self.follows) else {
            return false;
        };
        let (x, y) = player.position();
        reflection.offset = point(position.x - x as f32, y as f32 - position.y);
        reflection.facing = facing(-player.facing.sign());
        let steps = badeline_animation(animation).is_some_and(|name| reflection.moves.copy(name));
        steps && self.area.overlaps(rect(player.hitbox()))
    }
}

// ---------------------------------------------------------------------------
// Drawing the mirror
// ---------------------------------------------------------------------------

/// How much more than the view a reflected room shows on each side.
pub const REFLECTED_MARGIN: usize = 32;
pub const REFLECTED_WIDTH: usize = WIDTH + 2 * REFLECTED_MARGIN;
pub const REFLECTED_HEIGHT: usize = HEIGHT + 2 * REFLECTED_MARGIN;

const BADELINE_HAIR: [u8; 4] = [0x9b, 0x3f, 0xb5, 255];
const BLACK: [u8; 4] = [0, 0, 0, 255];
const WHITE: [u8; 4] = [255; 4];

/// The game's pictures, and where the camera is as the frame is drawn.
#[derive(Clone, Copy)]
pub struct Art<'a> {
    /// `Gameplay`, with its textures.
    pub atlas: &'a Atlas,
    pub textures: &'a [Image],
    pub camera: Point,
}

impl Art<'_> {
    /// The world's position of the view's top left pixel.
    fn view(&self) -> Point {
        point(self.camera.x.floor(), self.camera.y.floor())
    }
}

/// Pixels to draw on, premultiplied and in rows.
struct Canvas<'a> {
    pixels: &'a mut [[u8; 4]],
    width: usize,
}

impl Canvas<'_> {
    fn of(frame: &mut Frame) -> Canvas<'_> {
        Canvas {
            pixels: &mut frame.pixels,
            width: WIDTH,
        }
    }

    fn blend(&mut self, x: i32, y: i32, color: [f32; 4]) {
        let height = self.pixels.len() / self.width;
        if !(0..self.width as i32).contains(&x) || !(0..height as i32).contains(&y) {
            return;
        }
        // Rounds as the graphics card does. The glass goes through so many
        // layers that cutting off fractions would darken it.
        let under = &mut self.pixels[y as usize * self.width + x as usize];
        for (under, over) in under.iter_mut().zip(color) {
            let kept = f32::from(*under) * (1.0 - color[3]);
            *under = (over.min(1.0) * 255.0 + kept).round() as u8;
        }
    }
}

/// How to draw a sprite.
struct Stamp {
    /// Where `origin`, a point in the sprite's untrimmed image, goes.
    at: Point,
    origin: Point,
    /// A negative width mirrors it.
    scale: Vec2,
    /// Radians clockwise, after scaling.
    angle: f32,
    tint: [u8; 4],
}

impl Stamp {
    /// Draws the sprite with its top left corner on `at`.
    fn plain(at: Point, tint: [u8; 4]) -> Stamp {
        Stamp {
            at,
            origin: Point::default(),
            scale: vec2(1.0, 1.0),
            angle: 0.0,
            tint,
        }
    }

    fn draw(&self, art: Art<'_>, sprite: &Sprite, canvas: &mut Canvas<'_>) {
        let texture = &art.textures[sprite.source];
        let texels = texture.rgba.as_chunks::<4>().0;
        let tint = self.tint.map(|part| f32::from(part) / 255.0);
        let (sin, cos) = self.angle.sin_cos();
        // Every corner lies in this circle.
        let wide = self.origin.x.max(sprite.width as f32 - self.origin.x) * self.scale.x;
        let high = self.origin.y.max(sprite.height as f32 - self.origin.y) * self.scale.y;
        let reach = wide.hypot(high);
        let around = |at: f32| (at - reach).floor() as i32..=(at + reach).ceil() as i32;
        for y in around(self.at.y) {
            for x in around(self.at.x) {
                // Turn the pixel's centre back into the stored rectangle.
                let (dx, dy) = (x as f32 + 0.5 - self.at.x, y as f32 + 0.5 - self.at.y);
                let (dx, dy) = (dx * cos + dy * sin, dy * cos - dx * sin);
                let column = dx / self.scale.x + self.origin.x - sprite.draw_offset.0 as f32;
                let row = dy / self.scale.y + self.origin.y - sprite.draw_offset.1 as f32;
                let (column, row) = (column.floor() as i32, row.floor() as i32);
                if (0..sprite.clip.width as i32).contains(&column)
                    && (0..sprite.clip.height as i32).contains(&row)
                {
                    let row = (sprite.clip.y as usize + row as usize) * texture.width as usize;
                    let texel = texels[row + sprite.clip.x as usize + column as usize];
                    let shade = |part: usize| f32::from(texel[part]) / 255.0 * tint[part];
                    canvas.blend(x, y, std::array::from_fn(shade));
                }
            }
        }
    }
}

/// A colour less opaque, cut off to bytes as the original's is.
fn fade(color: [u8; 4], alpha: f32) -> [u8; 4] {
    color.map(|part| (f32::from(part) * alpha) as u8)
}

/// Badeline as she is drawn, in the room or in the glass.
struct Figure<'a> {
    /// The canvas's top left corner, where `feet` and her hair are measured.
    corner: Point,
    feet: Point,
    facing: Facing,
    /// Without her direction.
    scale: Vec2,
    moves: &'a Moves,
    hair: &'a Hair,
}

impl Figure<'_> {
    fn draw(&self, art: Art<'_>, canvas: &mut Canvas<'_>) {
        self.draw_hair(art, canvas);
        let (path, frame) = self.moves.image();
        let path = format!("characters/badeline/{path}");
        if let Some(sprite) = art.atlas.frame(&path, frame) {
            let stamp = Stamp {
                at: self.place(point(self.feet.x.floor(), self.feet.y.floor())),
                origin: point(sprite.width as f32 / 2.0, sprite.height as f32),
                scale: vec2(self.facing.sign() as f32 * self.scale.x, self.scale.y),
                angle: 0.0,
                tint: WHITE,
            };
            stamp.draw(art, sprite, canvas);
        }
    }

    fn place(&self, at: Point) -> Point {
        point(at.x - self.corner.x, at.y - self.corner.y)
    }

    fn draw_hair(&self, art: Art<'_>, canvas: &mut Canvas<'_>) {
        let Some((_, _, bangs)) = self.moves.hair_spot() else {
            return;
        };
        let bangs = (art.atlas).frame("characters/player/bangs", usize::from(bangs));
        let lock = art.atlas.sprite("characters/player/hair00");
        let (Some(bangs), Some(lock)) = (bangs, lock) else {
            return;
        };
        let mut draw = |index: usize, (x, y): (f32, f32), tint| {
            let node = self.hair.nodes[index];
            let size = 1.0 - index as f32 / 4.0 * 0.75;
            let (sprite, node, width) = if index == 0 {
                let node = point(node.x.floor(), node.y.floor());
                (bangs, node, self.hair.facing.sign() as f32)
            } else {
                (lock, node, size)
            };
            let stamp = Stamp {
                at: self.place(point(node.x + x, node.y + y)),
                origin: point(5.0, 5.0),
                scale: vec2(width * self.scale.x, size),
                angle: 0.0,
                tint,
            };
            stamp.draw(art, sprite, canvas);
        };
        // An outline around all of it, then the locks from the last to the first.
        for index in 0..4 {
            for side in [(-1.0, 0.0), (1.0, 0.0), (0.0, -1.0), (0.0, 1.0)] {
                draw(index, side, BLACK);
            }
        }
        for index in (0..4).rev() {
            draw(index, (0.0, 0.0), BADELINE_HAIR);
        }
    }
}

/// The glass's size in pixels.
const GLASS: (usize, usize) = (54, 29);

/// From the middle of the glass's bottom edge to its top left corner.
fn in_glass(offset: Point) -> Point {
    let (width, height) = GLASS;
    point(offset.x + width as f32 / 2.0, offset.y + height as f32)
}

impl Mirror {
    fn draw(&self, art: Art<'_>, room: &[[u8; 4]], canvas: &mut Canvas<'_>) {
        let view = art.view();
        let foot = point(self.position.x - view.x, self.position.y - view.y);
        let corner = point(foot.x - GLASS.0 as f32 / 2.0, foot.y - GLASS.1 as f32);
        match self.glass() {
            Some((path, frame)) => {
                if let Some(glass) = art.atlas.frame(path, frame) {
                    Stamp::plain(corner, WHITE).draw(art, glass, canvas);
                }
            }
            None => paste(&self.draw_glass(art), corner, 0.7, canvas),
        }
        let draw_frame = |canvas: &mut Canvas<'_>| {
            if let Some(sprite) = art.atlas.sprite("objects/mirror/frame") {
                let (width, height) = (sprite.width as f32, sprite.height as f32);
                let at = point(foot.x - width / 2.0, foot.y - height);
                Stamp::plain(at, WHITE).draw(art, sprite, canvas);
            }
        };
        // The original draws the frame twice, so its soft edges come out darker.
        draw_frame(canvas);
        if self.shards {
            paste(&self.reflect_room(art, room, corner), corner, 0.5, canvas);
        }
        draw_frame(canvas);
    }

    /// The whole glass, with Badeline in it and the shine over her.
    fn draw_glass(&self, art: Art<'_>) -> Vec<[u8; 4]> {
        let mut pixels = vec![[0; 4]; GLASS.0 * GLASS.1];
        let glass = &mut Canvas {
            pixels: &mut pixels,
            width: GLASS.0,
        };
        if let Some(back) = art.atlas.sprite("objects/mirror/glassbg") {
            Stamp::plain(Point::default(), WHITE).draw(art, back, glass);
        }
        if let Some(her) = &self.reflection {
            let figure = Figure {
                corner: Point::default(),
                feet: in_glass(her.offset),
                facing: her.facing,
                scale: her.scale,
                moves: &her.moves,
                hair: &her.hair,
            };
            figure.draw(art, glass);
        }
        if let Some(front) = art.atlas.sprite("objects/mirror/glassfg") {
            let top = self.shine_from(art.camera);
            for top in [top, top - Self::SHINE_HEIGHT] {
                let tint = fade(WHITE, self.shine_alpha);
                Stamp::plain(point(0.0, top), tint).draw(art, front, glass);
            }
        }
        pixels
    }

    /// What the pieces left in the frame show of the room.
    fn reflect_room(&self, art: Art<'_>, room: &[[u8; 4]], corner: Point) -> Vec<[u8; 4]> {
        assert_eq!(room.len(), REFLECTED_WIDTH * REFLECTED_HEIGHT);
        // Each piece's colour tells how far off it looks, up to 32 pixels, as
        // the original's shader reads it.
        let mut masks = vec![[0; 4]; GLASS.0 * GLASS.1];
        for (index, tilt) in self.tilts.iter().enumerate() {
            if let Some(mask) = art.atlas.frame("objects/mirror/mirrormask", index) {
                let part = |tilt: i32| ((0.5 + tilt as f32 / 64.0) * 255.0) as u8;
                let tint = [part(tilt.0), part(tilt.1), 0, 255];
                let canvas = &mut Canvas {
                    pixels: &mut masks,
                    width: GLASS.0,
                };
                Stamp::plain(Point::default(), tint).draw(art, mask, canvas);
            }
        }
        let look = |index: usize, mask: [u8; 4]| {
            let off = |part: u8| ((f32::from(part) / 255.0 - 0.5) * 64.0).floor() as i32;
            let along = |at: f32, step: usize, off: i32, size: usize| {
                let at = at as i32 + (REFLECTED_MARGIN + step) as i32 + off;
                at.clamp(0, size as i32 - 1) as usize
            };
            let (column, row) = (index % GLASS.0, index / GLASS.0);
            let x = along(corner.x, column, off(mask[0]), REFLECTED_WIDTH);
            let y = along(corner.y, row, off(mask[1]), REFLECTED_HEIGHT);
            let seen = room[y * REFLECTED_WIDTH + x];
            // Reflections are darker and bluer than the room.
            let color = [0.75, 0.75, 1.4, 1.0].map(|part| part * f32::from(mask[3]) / 255.0);
            std::array::from_fn(|part| (f32::from(seen[part]) * color[part]).round() as u8)
        };
        let masks = masks.into_iter().enumerate();
        masks.map(|(index, mask)| look(index, mask)).collect()
    }
}

/// Draws an image of the glass's size.
fn paste(image: &[[u8; 4]], corner: Point, alpha: f32, canvas: &mut Canvas<'_>) {
    let alpha = f32::from(fade(WHITE, alpha)[3]) / 255.0;
    for (index, pixel) in image.iter().enumerate() {
        let (x, y) = ((index % GLASS.0) as i32, (index / GLASS.0) as i32);
        let color = pixel.map(|part| f32::from(part) / 255.0 * alpha);
        canvas.blend(corner.x as i32 + x, corner.y as i32 + y, color);
    }
}

/// A splinter of the mirror's glass: `DreamMirror.P_Shatter`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shard {
    pub position: Point,
    pub speed: Vec2,
    /// Radians, and radians a second.
    pub rotation: f32,
    pub spin: f32,
    /// Seconds left, and how many there were.
    pub life: f32,
    pub lifetime: f32,
    alpha: f32,
}

impl Shard {
    /// Flies about `angle` from near `middle`.
    fn new(middle: Point, angle: f32, random: &mut Random) -> Shard {
        let mut between = |from, to| lerp(from, to, random.next());
        let x = between(-8.0, 8.0);
        let position = point(middle.x + x, middle.y + between(-8.0, 8.0));
        // 50 degrees wide.
        let angle = angle + between(-0.436_332_3, 0.436_332_3);
        let speed = between(110.0, 130.0);
        let lifetime = between(0.4, 0.8);
        let rotation = between(0.0, TAU);
        let spin = between(PI / 2.0, PI * 1.5);
        Shard {
            position,
            speed: vec2(angle.cos() * speed, angle.sin() * speed),
            rotation,
            spin: if between(0.0, 1.0) < 0.5 { spin } else { -spin },
            life: lifetime,
            lifetime,
            alpha: 1.0,
        }
    }

    /// Returns false once it is gone.
    fn update(&mut self) -> bool {
        // It fades over the last quarter.
        self.alpha = (self.life / self.lifetime / 0.25).min(1.0);
        self.life -= DELTA;
        self.rotation += self.spin * DELTA;
        self.position.x += self.speed.x * DELTA;
        self.position.y += self.speed.y * DELTA;
        let slowed = 0.05_f32.powf(DELTA);
        self.speed.x *= slowed;
        self.speed.y = (self.speed.y + 40.0 * DELTA) * slowed;
        self.life > 0.0
    }

    fn draw(&self, art: Art<'_>, canvas: &mut Canvas<'_>) {
        let Some(sprite) = art.atlas.sprite("particles/triangle") else {
            return;
        };
        let view = art.view();
        let stamp = Stamp {
            at: point(
                self.position.x.trunc() - view.x,
                self.position.y.trunc() - view.y,
            ),
            origin: point(sprite.width as f32 / 2.0, sprite.height as f32 / 2.0),
            scale: vec2(1.0, 1.0),
            angle: self.rotation,
            tint: fade([0xbd, 0xef, 0xf9, 255], self.alpha),
        };
        stamp.draw(art, sprite, canvas);
    }
}

/// Badeline where a scene places her.
#[derive(Clone)]
pub struct Double {
    /// The middle of her feet.
    pub position: Point,
    pub facing: Facing,
    pub moves: Moves,
    /// How far she floats below `position`.
    pub float: f32,
    /// She swells for a moment when her mood changes.
    pub scale: f32,
    /// How far she floats at most.
    floatness: f32,
    float_angle: f32,
    swell: Option<f32>,
    /// What to go back to when the textbox shows no strong mood.
    mood_over: Option<&'static str>,
    /// Came this tick, so she shows and starts to move on the next.
    fresh: bool,
    hair: Hair,
}

impl Double {
    fn new(position: Point, animation: &'static str, facing: Facing, floatness: f32) -> Double {
        Double {
            position,
            facing,
            moves: Moves::new(animation),
            float: 0.0,
            scale: 1.0,
            floatness,
            float_angle: 0.0,
            swell: None,
            mood_over: None,
            fresh: true,
            hair: Hair::new(Point::default()),
        }
    }

    /// The middle of her collider.
    fn center(&self) -> Point {
        point(self.position.x, self.position.y - 4.0)
    }

    /// Returns whether she takes a step.
    fn update(&mut self, speaker: Option<&Portrait>) -> bool {
        let steps = self.moves.update();
        let mood = speaker
            .filter(|it| {
                let name = it.sprite.as_deref().unwrap_or_default();
                name.eq_ignore_ascii_case("badeline")
            })
            .and_then(|it| it.animation.as_deref())
            .and_then(|mood| match mood.to_ascii_lowercase().as_str() {
                "scoff" => Some("laugh"),
                "yell" | "freaka" | "freakb" | "freakc" => Some("angry"),
                _ => None,
            });
        if let Some(mood) = mood {
            if self.mood_over.is_none() {
                self.mood_over = Some(self.moves.animation);
                if mood == "angry" {
                    self.swell = Some(0.0);
                }
            }
            self.moves.play(mood);
        } else if let Some(before) = self.mood_over.take() {
            if self.moves.animation == "angry" {
                self.swell = Some(0.0);
            }
            self.moves.play(before);
        }
        if let Some(time) = &mut self.swell {
            *time += DELTA;
            let left = (1.0 - *time / 0.5).max(0.0);
            self.scale = 1.0 + 0.25 * (TAU * 4.0 * *time).cos() * left;
            self.swell = (left > 0.0).then_some(*time);
        }
        self.float_angle += TAU * 0.25 * DELTA;
        self.float = self.float_angle.sin() * self.floatness;
        self.settle_hair();
        steps
    }

    fn settle_hair(&mut self) {
        let feet = point(self.position.x, self.position.y + self.float);
        self.hair.update(feet, self.facing, self.scale, &self.moves);
    }
}

/// A Badeline that follows the player's path and kills on contact.
#[derive(Clone)]
pub struct Chaser {
    /// The middle of her feet.
    pub position: Point,
    pub visible: bool,
    pub hair: bool,
    pub moves: Moves,
    /// Negative widths mirror her: she then faces left.
    pub scale: Point,
    pub alpha: f32,
    /// How far to draw her from `position`.
    pub offset: Point,
    /// She laughs at a dead player, in front of everything.
    pub laughs: bool,
    index: usize,
    /// Where the map puts her.
    home: Point,
    /// Touching her kills.
    deadly: bool,
    hovers: bool,
    hover_time: f32,
    /// She has a player to watch.
    watches: bool,
    follows: bool,
    /// She no longer copies the player's looks.
    aloof: bool,
    appearing: Option<Tween>,
    approaching: Option<(Tween, Point, Point)>,
    scripts: Vec<Script>,
    /// Sounds that go on until the player's do not.
    loops: Vec<String>,
    gone: bool,
}

impl Chaser {
    fn new(position: Point, index: usize) -> Chaser {
        Chaser {
            position,
            visible: false,
            hair: true,
            moves: Moves::new("fallSlow"),
            scale: point(1.0, 1.0),
            alpha: 1.0,
            offset: Point::default(),
            laughs: false,
            index,
            home: position,
            deadly: false,
            hovers: false,
            hover_time: 0.0,
            watches: false,
            follows: false,
            aloof: false,
            appearing: None,
            approaching: None,
            scripts: Vec::new(),
            loops: Vec::new(),
            gone: false,
        }
    }

    /// Which one of the room's chasers she is, from 0. Each has paler hair:
    /// `index / 6` of the way from `9B3FB5` to white.
    pub fn index(&self) -> usize {
        self.index
    }

    fn spacing(&self) -> f32 {
        CHASER_SPACING * self.index as f32
    }

    fn center(&self) -> Point {
        point(self.position.x, self.position.y - 4.0)
    }

    fn touches(&self, hurtbox: Rect) -> bool {
        let Point { x, y } = self.position;
        self.deadly
            && x + 3.0 > hurtbox.x as f32
            && x - 3.0 < hurtbox.right() as f32
            && y - 1.0 > hurtbox.y as f32
            && y - 7.0 < hurtbox.bottom() as f32
    }

    fn turn(&mut self, side: i32) {
        self.scale.x = self.scale.x.abs() * side as f32;
    }

    fn echo(&mut self, echo: &Echo, actions: &mut Vec<Action>) {
        let playing = self.loops.iter().position(|event| *event == echo.event);
        match (echo.kind, playing) {
            (EchoKind::Loop, Some(_)) | (EchoKind::Stop, None) => return,
            (EchoKind::Loop, None) => self.loops.push(echo.event.clone()),
            (EchoKind::Stop, Some(index)) => {
                self.loops.swap_remove(index);
            }
            (EchoKind::Once, _) => {}
        }
        actions.push(Action::Echo {
            chaser: self.index,
            at: self.position,
            echo: echo.clone(),
        });
    }

    fn stop_loops(&mut self, actions: &mut Vec<Action>) {
        for event in std::mem::take(&mut self.loops) {
            actions.push(Action::Echo {
                chaser: self.index,
                at: self.position,
                echo: Echo {
                    event,
                    parameter: None,
                    kind: EchoKind::Stop,
                },
            });
        }
    }
}

#[derive(Clone)]
pub struct Payphone {
    pub position: Point,
    animation: Animation,
    /// The lamp at (-6, -45) shines, with a fade from 8 to 96 pixels, and its
    /// bloom has 0.8 opacity and a radius of 8. The original marks the light as
    /// a spotlight that points down, but its renderer never reads the mark, so
    /// it is as round as any other.
    pub lit: bool,
    /// How far `cutscenes/payphone/blink`, which shows while the lamp flickers
    /// off, is out of line with the phone.
    pub blink_x: f32,
    /// Opacity of the monster's light at (16, -28), fading from 32 to 48.
    pub glow: f32,
    broken: bool,
    glowing: Option<Tween>,
    flicker_timer: f32,
    flicker_seconds: f32,
    last_frame: usize,
}

#[derive(Clone)]
pub(crate) struct IdlePhone {
    pub(crate) phone: Payphone,
    random: Random,
}

impl IdlePhone {
    pub(crate) fn new(at: Point, actions: &mut Vec<Action>) -> Self {
        Self {
            phone: Payphone::new(at, actions),
            random: Random(0x9E37_79B9),
        }
    }

    pub(crate) fn update(&mut self, clock: f32, camera: Point) -> Vec<Action> {
        let mut actions = Vec::new();
        self.phone
            .update(clock, camera, &mut self.random, &mut actions);
        actions
    }
}

impl Payphone {
    fn new(at: Point, actions: &mut Vec<Action>) -> Self {
        let phone = Payphone {
            position: at,
            animation: Animation::new(&PHONE_IDLE),
            lit: true,
            blink_x: 0.0,
            glow: 0.0,
            broken: false,
            glowing: None,
            flicker_timer: 0.0,
            flicker_seconds: 0.1,
            last_frame: 0,
        };
        actions.extend([
            Action::StartSound {
                voice: Voice::PhoneLamp,
                event: "event:/env/local/02_old_site/phone_lamp",
                at,
            },
            Action::SetSoundParameter {
                voice: Voice::PhoneLamp,
                name: "on",
                value: 1.0,
            },
        ]);
        phone
    }

    /// Its atlas image and frame. The image's bottom centre goes on `position`.
    pub fn image(&self) -> (&'static str, usize) {
        self.animation.image()
    }

    /// Whether to draw the dark lamp over the lit one.
    pub fn blinks(&self) -> bool {
        !self.lit && !self.broken
    }

    fn update(&mut self, clock: f32, camera: Point, random: &mut Random, out: &mut Vec<Action>) {
        self.animation.update();
        let was_lit = self.lit;
        if self.broken {
            self.lit = false;
        } else {
            self.flicker_timer -= DELTA;
            if self.flicker_timer <= 0.0 {
                if calc::scene_interval(clock, DELTA, 0.025) {
                    self.lit = random.next() > 0.5;
                }
                if self.flicker_timer < -self.flicker_seconds {
                    self.flicker_timer = random.choose(&[0.4, 0.6, 0.8, 1.0]);
                    self.flicker_seconds = random.choose(&[0.1, 0.2, 0.05]);
                    self.lit = true;
                }
            }
        }
        if self.lit != was_lit {
            out.push(Action::SetSoundParameter {
                voice: Voice::PhoneLamp,
                name: "on",
                value: f32::from(u8::from(self.lit)),
            });
        }
        // It bites, and the snow at its foot flies up.
        let frame = self.animation.frame;
        if self.animation.plays(&PHONE_EAT) && frame == 5 && self.last_frame != 5 {
            let at = point(camera.x + 236.0, camera.y + 152.0);
            for (kind, count, width) in [(Particle::Snow, 10, 10.0), (Particle::SnowB, 8, 6.0)] {
                out.push(Action::Particles {
                    kind,
                    count,
                    at,
                    spread: point(width, 0.0),
                    angle: None,
                });
            }
            out.push(shake((0.0, 1.0), 0.3));
        }
        self.last_frame = frame;
    }
}

/// Where the player can talk to Theo.
#[derive(Clone)]
struct Talker {
    hover_time: f32,
    cooldown: f32,
    hovered: bool,
    lit: bool,
}

#[derive(Clone)]
pub struct Theo {
    pub position: Point,
    /// Whether to mirror him: he then faces left.
    pub mirrored: bool,
    animation: Animation,
    talker: Option<Talker>,
    /// How many talks he has had, or -1 for a first meeting.
    talks: i32,
    taps: bool,
}

impl Theo {
    /// His atlas image and frame. The image's bottom centre goes on `position`.
    pub fn image(&self) -> (&'static str, usize) {
        self.animation.image()
    }
}

/// A photo on the 1920x1080 screen that text is laid out on.
#[derive(Clone, Default)]
pub struct Selfie {
    /// Middle of the photo, `selfie` of the portraits' atlas.
    pub position: Point,
    pub rotation: f32,
    /// How much of `selfieFilter` covers it, in pixels from the right edge.
    pub filter: i32,
    filtering: Option<Tween>,
    waiting: bool,
    /// Seconds for which it has waited for a button.
    timer: f32,
}

impl Selfie {
    /// Both images are square.
    const SIZE: f32 = 800.0;

    /// Where to centre `textboxbutton`, once the photo waits for a button.
    pub fn button(&self) -> Option<Point> {
        let corner = Self::SIZE / 2.0;
        self.waiting.then(|| {
            point(
                self.position.x + corner + 40.0,
                self.position.y + corner + bounce(self.timer),
            )
        })
    }
}

/// The page with the poem, on the same screen as [`Selfie`].
#[derive(Clone, Default)]
pub struct Page {
    pub position: Point,
    pub rotation: f32,
    pub alpha: f32,
    timer: f32,
    closing: bool,
}

impl Page {
    /// Size of `poempage`.
    const SIZE: (f32, f32) = (855.0, 580.0);
    /// The page's width less 120 pixels, for text at 0.7 of its size.
    const LINE_WIDTH: i32 = 1050;

    /// Where to centre `textboxbutton`.
    pub fn button(&self) -> Option<Point> {
        (!self.closing).then(|| {
            point(
                self.position.x + (Self::SIZE.0 / 2.0).floor() + 40.0,
                self.position.y + Self::SIZE.1 / 2.0 + bounce(self.timer),
            )
        })
    }
}

/// The button hint drops for a quarter of each second.
fn bounce(timer: f32) -> f32 {
    if timer % 1.0 < 0.25 { 6.0 } else { 0.0 }
}

/// Black closing in on a circle, or opening from it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spotlight {
    /// Centre on the 320x180 screen.
    pub focus: Point,
    /// Radius on the 1920x1080 screen.
    pub radius: f32,
}

/// Black over the screen.
#[derive(Clone, Copy)]
struct Wipe {
    percent: f32,
    seconds: f32,
    /// To black, not from it.
    closing: bool,
    /// Close in on this point. Without it, fade.
    focus: Option<Point>,
    /// Came this tick, so it first moves on the next.
    fresh: bool,
}

impl Wipe {
    fn opacity(self) -> f32 {
        match (self.focus, self.closing) {
            (Some(_), _) => 0.0,
            (None, true) => cube_out(self.percent),
            (None, false) => 1.0 - cube_in(self.percent),
        }
    }

    /// It closes fast, holds a small circle, and closes fast again.
    fn spotlight(self) -> Option<Spotlight> {
        const HELD: f32 = 288.0;
        let open = 1.0 - self.percent;
        let radius = if open < 0.2 {
            cube_in_out(open / 0.2) * HELD
        } else if open < 0.8 {
            HELD
        } else {
            lerp(HELD, 1920.0, (open - 0.8) / 0.2)
        };
        self.focus.map(|focus| Spotlight { focus, radius })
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

fn in_world(place: Point, room: &Room) -> Point {
    point(
        room.bounds.x as f32 + place.x,
        room.bounds.y as f32 + place.y,
    )
}

// ---------------------------------------------------------------------------
// The stage
// ---------------------------------------------------------------------------

/// What a `{trigger}` in a text stands for.
#[derive(Clone, Copy)]
enum Cue {
    TurnAround,
    Reveal,
    Laugh,
    StopLaughing,
    ShowDouble,
    ShowPhotos,
    HidePhotos,
    Selfie,
    FilteredSelfie,
    StepBack,
}

/// Everything the scripts share.
#[derive(Clone)]
struct Stage {
    texts: Rc<Texts>,
    room: String,
    bounds: maps::Rect,
    /// The chapter's own dream, not its B-Side or C-Side. Only that has music
    /// and scenes for Badeline.
    a_side: bool,
    confirm: bool,
    cancel: bool,
    camera: Point,
    clock: f32,
    invincible: bool,

    body: Option<Body>,
    hides_player: bool,
    light: f32,
    /// The player has not moved since a respawn.
    just_respawned: bool,
    path: VecDeque<Footprint>,

    mirror: Option<Mirror>,
    /// Glass that flies from the mirror.
    shards: Vec<Shard>,
    double: Option<Double>,
    chasers: Vec<Chaser>,
    payphone: Option<Payphone>,
    wire: Option<Point>,
    theo: Option<Theo>,
    /// The player met Theo in this session.
    theo_was_new: bool,
    met_theo: bool,
    theo_knows_name: bool,
    poem_read: bool,
    selfie: Option<Selfie>,
    page: Option<Page>,

    cutscene: Option<Cutscene>,
    /// The scene whose script starts with the next tick.
    coming: Option<Cutscene>,
    textbox: Option<Textbox>,
    cues: &'static [Cue],
    /// The textbox opened this tick, so it starts on the next.
    fresh_textbox: bool,
    zoom: Zoom,
    wipe: Option<Wipe>,
    leaving: bool,
    anxiety: Anxiety,
    /// Asks the first dream block to wake up.
    wake_block: bool,
    block_waking: bool,
    learned: bool,

    random: Random,
    actions: Vec<Action>,
    /// Scripts queued for the next tick at scenery depth and player depth.
    early: Vec<Script>,
    late: Vec<Script>,
}

/// The screen warps while Badeline shows herself.
#[derive(Clone, Default)]
struct Anxiety {
    level: f32,
    target: f32,
    angle: f32,
    jitter: f32,
    value: f32,
}

/// A script's way to the stage. Never hold a borrow over an `await`.
#[derive(Clone)]
struct Shared(Rc<RefCell<Stage>>);

impl Shared {
    /// Another stage like this one, not another way to it as a clone is.
    fn copy(&self) -> Shared {
        Shared(Rc::new(RefCell::new(Stage::clone(&self.0.borrow()))))
    }

    fn get(&self) -> RefMut<'_, Stage> {
        self.0.borrow_mut()
    }

    fn spawn(&self, script: impl Future<Output = ()> + 'static) {
        self.get().late.push(Box::pin(script));
    }

    fn act(&self, action: Action) {
        self.get().actions.push(action);
    }

    fn sound(&self, event: &'static str, at: Point) {
        self.act(sound(event, at));
    }

    fn start_sound(&self, voice: Voice, event: &'static str, at: Point) {
        self.act(Action::StartSound { voice, event, at });
    }

    /// Music for the chapter's own scenes, which its other sides go without.
    fn play_music(&self, event: &'static str) {
        if self.get().a_side {
            self.act(Action::PlayMusic(Some(event)));
        }
    }

    // The cast

    fn body(&self) -> Body {
        self.get().body.expect("scripts run after the first look")
    }

    fn face(&self, facing: Facing) {
        self.act(Action::FacePlayer(facing));
    }

    fn mirror<T>(&self, change: impl FnOnce(&mut Mirror) -> T) -> T {
        let mut stage = self.get();
        change(stage.mirror.as_mut().expect("the script has a mirror"))
    }

    fn chaser<T>(&self, index: usize, change: impl FnOnce(&mut Chaser) -> T) -> T {
        change(&mut self.get().chasers[index])
    }

    fn payphone<T>(&self, change: impl FnOnce(&mut Payphone) -> T) -> T {
        let mut stage = self.get();
        change(stage.payphone.as_mut().expect("the script has a payphone"))
    }

    fn theo<T>(&self, change: impl FnOnce(&mut Theo) -> T) -> T {
        change(self.get().theo.as_mut().expect("the script has Theo"))
    }

    // The player

    /// The phone walk and mirror run coast for the last four pixels.
    async fn walk_to(&self, x: f32) {
        self.travel(x, false).await;
    }

    async fn run_to(&self, x: f32) {
        self.travel(x, true).await;
    }

    async fn travel(&self, x: f32, run: bool) {
        self.act(Action::StartDummy);
        let offset = || x - self.body().x;
        if offset().abs() <= 4.0 {
            return;
        }
        let side = sign(offset());
        let facing = facing(side);
        let speed = if run { RUN_SPEED } else { WALK_SPEED };
        if run {
            self.act(Action::StartRun);
        }
        self.face(facing);
        while offset().abs() > 4.0 && (run || !self.body().wall(side)) {
            self.act(Action::WalkPlayer { facing, speed });
            frame().await;
        }
        self.act(Action::EndWalk);
    }

    /// Theo's exact walk stops immediately. Only crossing the target snaps X.
    async fn walk_to_exactly(&self, x: i32) {
        self.act(Action::StartDummy);
        let offset = || x as f32 - self.body().x;
        let side = sign(offset());
        if side == 0 {
            return;
        }
        let facing = facing(side);
        let snap = loop {
            if offset() == 0.0 || self.body().wall(side) {
                break None;
            }
            if sign(offset()) != side {
                break Some(x);
            }
            self.act(Action::WalkPlayer { facing, speed: WALK_SPEED });
            frame().await;
        };
        self.act(Action::EndExactWalk { facing, snap });
    }

    // The view

    /// The focus jumps, which does not show while nothing is zoomed.
    async fn zoom_to(&self, to: Zoom, seconds: f32) {
        self.get().zoom.focus = to.focus;
        self.ease_zoom(to.factor, seconds).await;
    }

    async fn zoom_back(&self, seconds: f32) {
        self.ease_zoom(1.0, seconds).await;
        self.get().zoom = Zoom::default();
    }

    async fn ease_zoom(&self, to: f32, seconds: f32) {
        let from = self.get().zoom.factor;
        let mut progress = 0.0;
        while progress < 1.0 {
            self.get().zoom.factor = lerp(from, to, sine_in_out(progress));
            frame().await;
            progress += DELTA / seconds;
        }
        self.get().zoom.factor = to;
    }

    /// Eases the camera from where it is. It stops one step short of `to`, as
    /// in the original.
    async fn pan_camera(&self, to: Point, seconds: f32) {
        let from = self.get().camera;
        let mut progress = 0.0;
        while progress < 1.0 {
            self.move_camera(lerp_point(from, to, cube_in_out(progress)));
            frame().await;
            progress += DELTA / seconds;
        }
    }

    fn move_camera(&self, to: Point) {
        let mut stage = self.get();
        stage.camera = to;
        stage.actions.push(Action::MoveCamera(to));
    }

    fn start_fade(&self, seconds: f32, closing: bool) {
        self.get().wipe = Some(Wipe {
            percent: 0.0,
            seconds,
            closing,
            focus: None,
            fresh: true,
        });
    }

    async fn wipe_done(&self) {
        while self.get().wipe.is_some_and(|wipe| wipe.percent < 1.0) {
            frame().await;
        }
    }

    // Words

    /// Shows a text, and runs `cues` at its triggers.
    async fn say(&self, line: Line, cues: &'static [Cue]) {
        {
            let mut stage = self.get();
            stage.textbox = Some(Textbox::new(stage.texts.lines[line as usize].clone()));
            stage.cues = cues;
            stage.fresh_textbox = true;
        }
        while self.get().textbox.as_ref().is_some_and(Textbox::is_open) {
            frame().await;
        }
        self.get().textbox = None;
    }

    // Effects

    /// Badeline comes or goes in a puff.
    fn puff(&self, center: Point) {
        self.act(Action::Burst {
            at: center,
            seconds: 0.5,
            radius: (24.0, 96.0),
            strength: 0.4,
        });
        self.act(Action::Particles {
            kind: Particle::Vanish,
            count: 12,
            at: center,
            spread: point(6.0, 6.0),
            angle: None,
        });
    }
}

// ---------------------------------------------------------------------------
// The dream mirror
// ---------------------------------------------------------------------------

/// Waits for the player to pass the mirror. Runs before they move.
async fn watch_mirror(stage: Shared) {
    let near = || {
        let hitbox = stage.body().hitbox;
        stage.mirror(|mirror| mirror.area.overlaps(hitbox))
    };
    frame().await;
    while !near() {
        frame().await;
    }
    stage.mirror(|mirror| {
        mirror.area.x -= 16;
        mirror.area.width += 32;
    });
    stage.act(Action::PlayMusic(None));
    while near() {
        frame().await;
    }
    stage.get().coming = Some(Cutscene::Mirror);
    stage.spawn(break_mirror(stage.clone()));
}

async fn break_mirror(stage: Shared) {
    stage.get().cutscene = Some(Cutscene::Mirror);
    let (position, center) = stage.mirror(|mirror| (mirror.position, mirror.center()));
    let side = sign(stage.body().x - position.x);
    stage.mirror(|mirror| mirror.side = side);
    let event = "event:/music/lvl2/dreamblock_sting_pt1";
    stage.start_sound(Voice::MirrorHum, event, center);
    stage.act(Action::StartDummy);
    wait(1.0).await;
    stage.face(facing(-side));
    wait(0.4).await;
    nested(stage.run_to(position.x + 8.0 * side as f32)).await;
    wait(0.5).await;
    let camera = stage.get().camera;
    let close_up = Zoom {
        factor: 2.0,
        focus: point(position.x - camera.x, position.y - camera.y - 24.0),
    };
    nested(stage.zoom_to(close_up, 1.0)).await;
    wait(0.5).await;
    nested(let_badeline_out(&stage, position, side as f32)).await;

    stage.act(Action::PlayerAnimation(Some("lookUp")));
    let camera = stage.get().camera;
    let up = point(camera.x, camera.y - 80.0);
    stage.pan_camera(up, 1.0 / 1.2).await;
    let zoom = stage.clone();
    stage.spawn(async move {
        wait(1.2).await;
        nested(zoom.zoom_back(3.0)).await;
    });
    frame().await;
    stage.get().wake_block = true;
    // The block wakes up later in the tick than this looks, so the frame that
    // leaving its routine costs has passed when this sees that it is done.
    loop {
        frame().await;
        if !stage.get().block_waking {
            break;
        }
    }
    wait(0.5).await;
    end_mirror(&stage, false);
    stage.get().cutscene = None;
}

/// The reflection walks up to the glass, breaks it and runs off.
async fn let_badeline_out(stage: &Shared, position: Point, side: f32) {
    let play = |animation| {
        stage.mirror(|mirror| {
            if let Some(reflection) = &mut mirror.reflection {
                reflection.moves.play(animation);
            }
        });
    };
    let offset = || stage.mirror(|mirror| mirror.reflection.map_or(0.0, |it| it.offset.x));
    stage.mirror(|mirror| mirror.follows = false);
    play("runFast");
    while offset().abs() > 3.0 {
        stage.mirror(|mirror| {
            if let Some(reflection) = &mut mirror.reflection {
                reflection.offset.x += side * 32.0 * DELTA;
            }
        });
        frame().await;
    }
    play("idle");
    wait(0.65).await;
    let event = "event:/game/02_old_site/sequence_mirror";
    stage.start_sound(Voice::MirrorBreak, event, position);
    wait(0.15).await;
    let event = "event:/music/lvl2/dreamblock_sting_pt2";
    stage.start_sound(Voice::MirrorSting, event, position);
    stage.mirror(|mirror| mirror.shines = false);
    while stage.mirror(|mirror| mirror.shine != 33.0 || mirror.shine_alpha < 1.0) {
        stage.mirror(|mirror| {
            mirror.shine = approach(mirror.shine, 33.0, 120.0 * DELTA);
            mirror.shine_alpha = approach(mirror.shine_alpha, 1.0, 4.0 * DELTA);
        });
        frame().await;
    }
    stage.mirror(|mirror| {
        mirror.smashed = true;
        mirror.glass.play(&GLASS_BREAK);
    });
    wait(0.6).await;
    stage.act(shake((0.0, 0.0), 0.3));
    scatter_glass(stage, position);
    {
        let stage = &mut *stage.get();
        let mirror = stage.mirror.as_mut();
        stage.double = mirror.and_then(|mirror| {
            mirror.shards = true;
            let her = mirror.reflection.take()?;
            let at = point(position.x + her.offset.x, position.y + her.offset.y);
            Some(Double {
                // The original forgets that the glass has an origin of its own,
                // so her hair trails from the far top left for a moment.
                hair: her.hair,
                ..Double::new(at, "idle", her.facing, 0.0)
            })
        });
    }
    wait(1.2).await;

    let step = |double: &mut Double, speed: &mut f32| {
        *speed -= side * 128.0 * DELTA;
        double.position.x += *speed * DELTA;
    };
    let double = |change: &mut dyn FnMut(&mut Double)| {
        let mut stage = stage.get();
        let double = stage.double.as_mut().expect("she has come out");
        change(double);
        (double.position.x - position.x).abs()
    };
    let mut speed = -side * 32.0;
    let mut distance = double(&mut |it| {
        it.facing = facing(-side as i32);
        it.moves.play("runFast");
    });
    while distance < 60.0 {
        distance = double(&mut |it| step(it, &mut speed));
        frame().await;
    }
    double(&mut |it| {
        it.moves.play("jumpFast");
    });
    while distance < 128.0 {
        distance = double(&mut |it| {
            step(it, &mut speed);
            it.position.y -= speed.abs() * DELTA * 0.8;
        });
        frame().await;
    }
    stage.get().double = None;
    wait(1.5).await;
}

/// Half of the glass's 8 pixel cells throw two shards each, outwards.
fn scatter_glass(stage: &Shared, position: Point) {
    let stage = &mut *stage.get();
    for column in 0..7 {
        for row in 0..4 {
            if stage.random.next() >= 0.5 {
                continue;
            }
            let (x, y) = (column as f32 * 8.0 - 27.0, row as f32 * 8.0 - 29.0);
            let middle = point(position.x + x + 4.0, position.y + y + 4.0);
            for _ in 0..2 {
                let shard = Shard::new(middle, y.atan2(x), &mut stage.random);
                stage.shards.push(shard);
            }
        }
    }
}

/// Leaves everything as the scene does. Skipping it comes here too.
fn end_mirror(stage: &Shared, skipped: bool) {
    let stage = &mut *stage.get();
    stage.actions.push(Action::StopSound(Voice::MirrorHum));
    if skipped {
        stage.double = None;
        stage.actions.extend([
            Action::StopSound(Voice::MirrorBreak),
            Action::StopSound(Voice::MirrorSting),
            Action::ClearParticles,
        ]);
    }
    if let Some(mirror) = &mut stage.mirror {
        mirror.smashed = true;
        mirror.shards = true;
        mirror.shines = false;
        mirror.reflection = None;
        mirror.glass.play(&GLASS_BROKEN);
        stage.actions.extend([
            Action::EndDummy,
            Action::PlayerAnimation(None),
            Action::StopPlayer,
            Action::PlacePlayer(mirror.end_x()),
            Action::FacePlayer(facing(-mirror.side)),
        ]);
    }
    stage.zoom = Zoom::default();
    stage.learned = true;
    stage.actions.push(Action::LearnDreamDash);
    let music = Some("event:/music/lvl2/mirror");
    stage.actions.push(Action::SetMusic(music));
}

// ---------------------------------------------------------------------------
// Badeline
// ---------------------------------------------------------------------------

/// Where the entrance leaves Badeline, from where she lies.
const INTRO_RISE: (f32, f32) = (8.0, -24.0);

async fn meet_badeline(stage: Shared) {
    stage.get().anxiety.target = 1.0;
    while !stage.body().on_ground {
        frame().await;
    }
    stage.act(Action::StartDummy);
    wait(1.0).await;
    stage.play_music("event:/music/lvl2/evil_madeline");
    const CUES: &[Cue] = &[Cue::TurnAround, Cue::Reveal, Cue::Laugh, Cue::StopLaughing];
    nested(stage.say(Line::Badeline, CUES)).await;
    stage.get().anxiety.target = 0.0;
    nested(stage.zoom_back(0.5)).await;
    end_badeline(&stage);
    stage.get().cutscene = None;
}

async fn turn_around(stage: &Shared) {
    stage.face(Facing::Left);
    wait(0.2).await;
    let left = stage.get().bounds.x as f32;
    let panning = stage.clone();
    let to = point(left, stage.get().camera.y);
    stage.spawn(async move {
        panning.pan_camera(to, 0.5).await;
        panning.move_camera(to);
    });
    let close_up = Zoom {
        factor: 2.0,
        focus: point(84.0, 135.0),
    };
    nested(stage.zoom_to(close_up, 0.5)).await;
    wait(0.2).await;
}

async fn reveal_badeline(stage: &Shared) {
    let from = stage.chaser(0, |her| her.position);
    stage.sound("event:/game/02_old_site/sequence_badeline_intro", from);
    wait(0.1).await;
    stage.act(Action::Burst {
        at: point(from.x, from.y - 4.0),
        seconds: 0.8,
        radius: (8.0, 48.0),
        strength: 0.5,
    });
    wait(0.1).await;
    stage.chaser(0, |her| {
        her.hovers = true;
        her.hair = true;
        her.moves.play("fallSlow");
    });
    let to = point(from.x + INTRO_RISE.0, from.y + INTRO_RISE.1);
    let mut progress = 0.0;
    while progress < 1.0 {
        let at = lerp_point(from, to, cube_in_out(progress));
        stage.chaser(0, |her| her.position = at);
        frame().await;
        progress += DELTA;
    }
    let her_x = stage.chaser(0, |her| her.position.x);
    stage.face(facing(sign(her_x - stage.body().x)));
    wait(1.0).await;
}

fn end_badeline(stage: &Shared) {
    stage.face(Facing::Left);
    {
        let mut stage = stage.get();
        stage.actions.push(Action::PlayMusic(None));
        stage.anxiety = Anxiety::default();
        stage.zoom = Zoom::default();
        // She does not move before the player does.
        stage.just_respawned = true;
        stage.actions.push(Action::WaitForMovement);
        let flag = Effect::SetFlag(INTRO_FLAG.into());
        stage.actions.push(Action::Effect(flag));
    }
    let chase = Box::pin(chase(stage.clone(), 0));
    stage.chaser(0, |her| {
        let home = her.home;
        her.position = point(home.x + INTRO_RISE.0, home.y + INTRO_RISE.1);
        her.visible = true;
        her.hair = true;
        her.hovers = false;
        her.moves.play("fallSlow");
        her.scripts.push(chase);
    });
    stage.act(Action::EndDummy);
}

/// Badeline flies at the player, and from then on follows their path.
async fn chase(stage: Shared, index: usize) {
    stage.chaser(index, |her| {
        her.hovers = true;
        her.watches = true;
    });
    while stage.get().just_respawned {
        frame().await;
    }
    let to = stage.body().position();
    wait(stage.chaser(index, |her| her.spacing())).await;
    stage.chaser(index, |her| {
        if !her.visible {
            her.visible = true;
            her.scale = Point::default();
            her.alpha = 0.0;
            her.appearing = Some(Tween::new(0.5));
        }
        her.moves.play("fallSlow");
        her.hair = true;
        her.hovers = false;
    });
    if stage.get().a_side {
        stage.act(Action::SetMusic(Some("event:/music/lvl2/chase")));
    }
    nested(async {
        const SECONDS: f32 = CHASE_DELAY - 0.1;
        let from = stage.chaser(index, |her| her.position);
        stage.act(Action::Effect(Effect::Sound {
            event: "event:/char/badeline/level_entry",
            position: from,
            parameters: vec![("chaser_count", index as f32)],
        }));
        stage.chaser(index, |her| {
            her.approaching = Some((Tween::new(SECONDS), from, to));
        });
        wait(SECONDS).await;
    })
    .await;
    stage.chaser(index, |her| {
        her.deadly = true;
        her.follows = true;
    });
    if stage.get().room == "2" {
        let ending = Box::pin(end_chase(stage.clone(), index));
        stage.chaser(index, |her| her.scripts.push(ending));
    }
}

/// In the last room of the chase she stops at a ledge, laughs and goes.
async fn end_chase(stage: Shared, index: usize) {
    let bounds = stage.get().bounds;
    let ledge = point((bounds.x + 148) as f32, (bounds.y + 168 + 184) as f32);
    while stage.chaser(index, |her| her.position != ledge) {
        frame().await;
        stage.chaser(index, |her| {
            her.position.x = her.position.x.min(ledge.x);
            her.position.y = her.position.y.min(ledge.y);
        });
    }
    stage.chaser(index, |her| {
        her.follows = false;
        her.aloof = true;
        her.moves.play("laugh");
        her.scale.x = 1.0;
    });
    wait(1.0).await;
    let (at, center) = stage.chaser(index, |her| (her.position, her.center()));
    stage.sound("event:/char/badeline/disappear", at);
    stage.puff(center);
    let stage = &mut *stage.get();
    let her = &mut stage.chasers[index];
    her.stop_loops(&mut stage.actions);
    // RemoveSelf queues the entity for removal at the next BeforeUpdate. Keep
    // her visible for the rest of this tick; update_chasers hides her next tick.
    her.gone = true;
}

// ---------------------------------------------------------------------------
// Theo
// ---------------------------------------------------------------------------

/// Runs with Theo, before the player moves.
async fn talk_to_theo(stage: Shared) {
    let (met, known, was_new) = {
        let stage = stage.get();
        (stage.met_theo, stage.theo_knows_name, stage.theo_was_new)
    };
    if !met || !known {
        let flag = Effect::SetFlag(THEO_WAS_NEW.into());
        stage.act(Action::Effect(flag));
        stage.get().theo_was_new = true;
        let line = if met {
            stage.act(Action::SetSaveFlag(THEO_KNOWS_NAME));
            stage.get().theo_knows_name = true;
            Line::TheoUnnamed
        } else {
            stage.act(Action::SetSaveFlag(MET_THEO));
            stage.get().met_theo = true;
            Line::TheoNew
        };
        nested(stand_right_of_theo(&stage, Some(48))).await;
        nested(stage.say(line, &[])).await;
    } else {
        const FIRST: &[Cue] = &[Cue::ShowPhotos, Cue::HidePhotos, Cue::Selfie, Cue::StepBack];
        let talks = stage.theo(|theo| theo.talks);
        if talks <= 0 {
            nested(stand_right_of_theo(&stage, None)).await;
            wait(0.2).await;
            if was_new {
                nested(step_back(&stage)).await;
                nested(stage.say(Line::TheoA, &FIRST[..3])).await;
            } else {
                nested(stage.say(Line::TheoAExtended, FIRST)).await;
            }
        } else {
            let (line, cues): (_, &[Cue]) = match talks {
                1 => (Line::TheoB, &[Cue::FilteredSelfie]),
                2 => (Line::TheoC, &[]),
                3 => (Line::TheoD, &[]),
                _ => (Line::TheoE, &[]),
            };
            nested(stand_right_of_theo(&stage, Some(48))).await;
            nested(stage.say(line, cues)).await;
        }
    }
    end_theo(&stage, false);
    stage.get().cutscene = None;
}

async fn stand_right_of_theo(stage: &Shared, spacing: Option<i32>) {
    nested(approach_theo(stage, spacing, Some(1))).await;
}

async fn step_back(stage: &Shared) {
    nested(approach_theo(stage, Some(48), None)).await;
}

/// Walks to `spacing` pixels from Theo, on `side` or else the side the player
/// is on. Without `spacing`, any place at least 12 pixels away will do.
async fn approach_theo(stage: &Shared, spacing: Option<i32>, side: Option<i32>) {
    let theo = stage.theo(|theo| theo.position.x);
    let from_theo = stage.body().x - theo;
    let here = sign(from_theo);
    let side = match side.unwrap_or(here) {
        0 => 1,
        side => side,
    };
    stage.act(Action::StartDummy);
    let too_close = from_theo.abs() < 12.0 || here != side;
    if let Some(spacing) = spacing.or(too_close.then_some(12)) {
        nested(stage.walk_to_exactly(theo as i32 + side * spacing)).await;
    }
    stage.face(facing(-side));
    stage.theo(|theo| theo.mirrored = side < 0);
    frame().await;
}

fn end_theo(stage: &Shared, skipped: bool) {
    let (x, talks) = stage.theo(|theo| {
        theo.mirrored = false;
        theo.talks += 1;
        if theo.talks == 5 {
            theo.talker = None;
        }
        (theo.position.x as i32, theo.talks)
    });
    if talks == 5 {
        let flag = Effect::SetFlag(THEO_DONE.into());
        stage.act(Action::Effect(flag));
    }
    stage.act(Action::SetCounter(THEO_COUNTER, talks));
    stage.get().selfie = None;
    stage.act(Action::EndDummy);
    if skipped {
        stage.act(Action::PlacePlayer(x + 48));
        stage.face(Facing::Left);
    }
}

async fn show_photos(stage: &Shared) {
    nested(approach_theo(stage, Some(10), None)).await;
    stage.theo(|theo| theo.animation.play(&THEO_GET_PHONE));
    wait(2.0).await;
}

/// Theo takes a photo by surprise.
async fn take_selfie(stage: &Shared) {
    wait(0.5).await;
    let at = stage.theo(|theo| theo.position);
    stage.sound("event:/game/02_old_site/theoselfie_foley", at);
    stage.theo(|theo| {
        theo.mirrored = !theo.mirrored;
        theo.animation.play(&THEO_SELFIE);
    });
    wait(1.0).await;
    nested(async {
        stage.act(Action::Flash);
        wait(0.5).await;
        nested(open_photo(stage)).await;
        close_photo(stage).await;
    })
    .await;
    stage.theo(|theo| theo.mirrored = !theo.mirrored);
}

async fn show_filtered_selfie(stage: &Shared) {
    nested(async {
        nested(open_photo(stage)).await;
        wait(0.5).await;
        let filter = "event:/game/02_old_site/theoselfie_photo_filter";
        stage.sound(filter, Point::default());
        if let Some(selfie) = &mut stage.get().selfie {
            // Photos update after the textbox, so this moves at once.
            selfie.filtering = Some(Tween {
                fresh: false,
                ..Tween::new(0.4)
            });
        }
        let filtering = || {
            let stage = stage.get();
            let selfie = stage.selfie.as_ref();
            selfie.is_some_and(|selfie| selfie.filtering.is_some())
        };
        nested(async {
            while filtering() {
                frame().await;
            }
        })
        .await;
        close_photo(stage).await;
    })
    .await;
}

async fn open_photo(stage: &Shared) {
    let event = "event:/game/02_old_site/theoselfie_photo_in";
    stage.sound(event, Point::default());
    stage.get().selfie = Some(Selfie::default());
    let from = point(992.0, 1080.0 + Selfie::SIZE / 2.0);
    let mut percent = 0.0;
    while percent < 1.0 {
        percent += DELTA;
        if let Some(selfie) = &mut stage.get().selfie {
            selfie.position = lerp_point(from, point(960.0, 540.0), cube_out(percent));
            selfie.rotation = lerp(0.5, 0.0, back_out(percent));
        }
        frame().await;
    }
}

/// Waits for a button, and puts the photo away.
async fn close_photo(stage: &Shared) {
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
        stage.sound("event:/ui/main/button_lowkey", Point::default());
        set_waiting(false);
    })
    .await;
    nested(async {
        let event = "event:/game/02_old_site/theoselfie_photo_out";
        stage.sound(event, Point::default());
        let to = point(928.0, -Selfie::SIZE / 2.0);
        let mut percent = 0.0;
        while percent < 1.0 {
            percent += DELTA * 2.0;
            if let Some(selfie) = &mut stage.get().selfie {
                selfie.position = lerp_point(point(960.0, 540.0), to, back_in(percent));
                selfie.rotation = lerp(0.0, -0.15, back_in(percent));
            }
            frame().await;
        }
        frame().await;
        stage.get().selfie = None;
    })
    .await;
}

// ---------------------------------------------------------------------------
// The poem
// ---------------------------------------------------------------------------

async fn read_poem(stage: Shared) {
    stage.act(Action::StartDummy);
    if !stage.get().poem_read {
        nested(stage.say(Line::Journal, &[])).await;
        wait(0.1).await;
    }
    stage.get().page = Some(Page::default());
    let middle = point(960.0, 540.0);
    nested(async {
        stage.sound("event:/game/03_resort/memo_in", Point::default());
        let mut progress = 0.0;
        while progress < 1.0 {
            let eased = cube_out(progress);
            if let Some(page) = &mut stage.get().page {
                page.position = lerp_point(point(middle.x, middle.y + 200.0), middle, eased);
                page.alpha = eased;
                page.rotation = lerp(-0.1, 0.05, eased);
            }
            frame().await;
            progress += DELTA;
        }
    })
    .await;
    while !stage.get().confirm {
        frame().await;
    }
    stage.sound("event:/ui/main/button_lowkey", Point::default());
    nested(async {
        stage.sound("event:/game/03_resort/memo_out", Point::default());
        let (from, tilt) = {
            let mut stage = stage.get();
            let page = stage.page.as_mut().expect("the page is open");
            page.closing = true;
            (page.position, page.rotation)
        };
        let mut progress = 0.0;
        while progress < 1.0 {
            let eased = cube_in(progress);
            if let Some(page) = &mut stage.get().page {
                page.position = lerp_point(from, point(middle.x, middle.y - 200.0), eased);
                page.alpha = 1.0 - eased;
                page.rotation = lerp(tilt, tilt + 0.1, eased);
            }
            frame().await;
            progress += DELTA * 1.5;
        }
        stage.get().page = None;
    })
    .await;
    end_poem(&stage);
    stage.get().cutscene = None;
}

fn end_poem(stage: &Shared) {
    {
        let mut stage = stage.get();
        stage.page = None;
        stage.poem_read = true;
        let flag = Effect::SetFlag(POEM_FLAG.into());
        stage.actions.push(Action::Effect(flag));
    }
    stage.act(Action::EndDummy);
}

// ---------------------------------------------------------------------------
// The payphone
// ---------------------------------------------------------------------------

/// Plays a clip to its end.
async fn play_phone(stage: &Shared, clip: &'static Clip) {
    stage.payphone(|phone| phone.animation.play(clip));
    nested(async {
        while !stage.payphone(|phone| phone.animation.done) {
            frame().await;
        }
    })
    .await;
}

/// The player's light goes out, this much a second.
async fn dim_player(stage: &Shared, rate: f32) {
    while stage.get().light > 0.0 {
        stage.get().light -= rate * DELTA;
        frame().await;
    }
}

/// The phone's own frames show the player from here on.
async fn pick_up(stage: &Shared) {
    stage.get().hides_player = true;
    let at = stage.body().position();
    stage.sound("event:/game/02_old_site/sequence_phone_pickup", at);
    play_phone(stage, &PHONE_PICK_UP).await;
}

async fn answer_dream_phone(stage: Shared) {
    let phone = stage.payphone(|phone| phone.position);
    stage.act(Action::StartDummy);
    stage.act(Action::SetDashes(1));
    wait(0.3).await;
    let event = "event:/game/02_old_site/sequence_phone_ring_loop";
    stage.start_sound(Voice::PhoneRing, event, phone);
    dim_player(&stage, 2.0).await;
    wait(3.2).await;
    nested(stage.walk_to(phone.x - 24.0)).await;
    wait(1.5).await;
    stage.face(Facing::Left);
    wait(1.5).await;
    stage.face(Facing::Right);
    wait(0.25).await;
    nested(stage.walk_to(phone.x - 4.0)).await;
    wait(1.5).await;
    let ring = stage.clone();
    stage.spawn(async move {
        let mut left = 0.43 - DELTA;
        while left > 0.0 {
            frame().await;
            left -= DELTA;
        }
        ring.act(Action::SetSoundParameter {
            voice: Voice::PhoneRing,
            name: "end",
            value: 1.0,
        });
    });
    pick_up(&stage).await;
    wait(1.0).await;
    stage.play_music("event:/music/lvl2/phone_loop");
    stage.payphone(|phone| phone.animation.play(&PHONE_TALK));
    nested(stage.say(Line::Dream, &[Cue::ShowDouble])).await;
    if stage.get().double.is_some() {
        stage.play_music("event:/music/lvl2/phone_end");
        let double = stage.get().double.take();
        if let Some(double) = double {
            stage.sound("event:/char/badeline/disappear", double.position);
            stage.puff(double.center());
        }
        wait(1.0).await;
    }

    stage.spawn(drop_wire(stage.clone()));
    stage.payphone(|phone| {
        phone.broken = true;
        phone.glowing = Some(Tween::new(2.0));
    });
    stage.act(shake((0.0, 0.0), 0.2));
    let event = "event:/game/02_old_site/sequence_phone_transform";
    stage.sound(event, phone);
    play_phone(&stage, &PHONE_TRANSFORM).await;
    wait(0.4).await;
    play_phone(&stage, &PHONE_EAT).await;
    stage.payphone(|phone| phone.animation.play(&PHONE_MONSTER));
    wait(1.2).await;
    // Too late to skip.
    stage.get().cutscene = None;
    stage.start_fade(0.5, true);
    stage.wipe_done().await;
    // The original takes two more frames to act on a finished wipe.
    frame().await;
    wake_from_dream(&stage);
}

fn wake_from_dream(stage: &Shared) {
    let mut stage = stage.get();
    stage.zoom = Zoom::default();
    stage.actions.push(Action::WakeUp);
}

async fn show_double(stage: &Shared) {
    let close_up = Zoom {
        factor: 2.0,
        focus: point(240.0, 116.0),
    };
    nested(stage.zoom_to(close_up, 0.5)).await;
    let phone = stage.payphone(|phone| phone.position);
    let at = point(phone.x + 32.0, phone.y - 24.0);
    let double = Double::new(at, "fallSlow", Facing::Left, 2.0);
    stage.sound("event:/char/badeline/appear", at);
    stage.puff(double.center());
    stage.get().double = Some(double);
    wait(0.2).await;
    stage.payphone(|phone| phone.blink_x += 1.0);
    play_phone(stage, &PHONE_JUMP_BACK).await;
    play_phone(stage, &PHONE_SCARE).await;
    wait(1.2).await;
}

/// The wire comes off the phone and slides out of the room.
async fn drop_wire(stage: Shared) {
    wait(0.5).await;
    let right = {
        let bounds = stage.get().bounds;
        (bounds.x + bounds.width) as f32
    };
    let mut speed = Point::default();
    while stage.get().wire.is_some_and(|wire| wire.x < right) {
        speed.x += 0.7 * 200.0 * DELTA;
        speed.y += 200.0 * DELTA;
        if let Some(wire) = &mut stage.get().wire {
            wire.x += speed.x * DELTA;
            wire.y += speed.y * DELTA;
        }
        frame().await;
    }
}

async fn call_home(stage: Shared) {
    let phone = stage.payphone(|phone| phone.position);
    stage.act(Action::StartDummy);
    stage.act(Action::SetDashes(1));
    dim_player(&stage, 1.25).await;
    wait(1.0).await;
    nested(stage.walk_to(phone.x - 4.0)).await;
    wait(0.2).await;
    stage.face(Facing::Right);
    wait(0.5).await;
    pick_up(&stage).await;
    wait(0.25).await;
    let event = "event:/game/02_old_site/sequence_phone_ringtone_loop";
    stage.start_sound(Voice::PhoneTone, event, stage.body().position());
    wait(6.0).await;
    stage.act(Action::StopSound(Voice::PhoneTone));
    stage.payphone(|phone| phone.animation.play(&PHONE_TALK));
    nested(stage.say(Line::Ending, &[])).await;
    wait(0.3).await;

    let body = stage.body();
    {
        let mut stage = stage.get();
        stage.cutscene = None;
        stage.leaving = true;
        let camera = stage.camera;
        stage.wipe = Some(Wipe {
            percent: 0.0,
            seconds: 1.8,
            closing: true,
            focus: Some(point(body.x - camera.x, body.y - camera.y - 8.0)),
            fresh: true,
        });
    }
    stage.sound("event:/game/general/spotlight_outro", Point::default());
    stage.wipe_done().await;
    frame().await;
    stage.act(Action::LeaveChapter);
}

// ---------------------------------------------------------------------------
// Skipping, and the textbox
// ---------------------------------------------------------------------------

/// Runs alone: nothing else moves until it ends.
async fn skip(stage: Shared, cutscene: Cutscene) {
    stage.start_fade(0.25, true);
    nested(stage.wipe_done()).await;
    match cutscene {
        Cutscene::Mirror => end_mirror(&stage, true),
        Cutscene::Badeline => end_badeline(&stage),
        Cutscene::Theo => end_theo(&stage, true),
        Cutscene::Poem => end_poem(&stage),
        // Both leave the room while the screen is black.
        Cutscene::DreamPhonecall => return wake_from_dream(&stage),
        Cutscene::Ending => {
            stage.get().leaving = true;
            return stage.act(Action::LeaveChapter);
        }
    }
    stage.get().zoom = Zoom::default();
    stage.start_fade(0.25, false);
    // The original adds this one to the screen by hand, so it moves at once.
    if let Some(wipe) = &mut stage.get().wipe {
        wipe.fresh = false;
    }
    nested(stage.wipe_done()).await;
    let mut stage = stage.get();
    stage.wipe = None;
    stage.cutscene = None;
}

async fn run_cue(stage: Shared, cue: Cue) {
    match cue {
        Cue::TurnAround => turn_around(&stage).await,
        Cue::Reveal => reveal_badeline(&stage).await,
        Cue::Laugh => {
            wait(0.2).await;
            stage.chaser(0, |her| her.moves.restart("laugh"));
            frame().await;
        }
        Cue::StopLaughing => {
            stage.chaser(0, |her| her.moves.restart("fallSlow"));
            frame().await;
        }
        Cue::ShowDouble => show_double(&stage).await,
        Cue::ShowPhotos => show_photos(&stage).await,
        Cue::HidePhotos => {
            stage.theo(|theo| theo.animation.play(&THEO_IDLE));
            wait(0.5).await;
        }
        Cue::Selfie => take_selfie(&stage).await,
        Cue::FilteredSelfie => show_filtered_selfie(&stage).await,
        Cue::StepBack => step_back(&stage).await,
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

pub struct OldSite {
    stage: Shared,
    early: Vec<Script>,
    late: Vec<Script>,
    /// The `{trigger}` that the textbox waits for.
    cue: Option<Script>,
    skip: Option<Script>,
}

impl OldSite {
    /// Shows what moves: see [`crate::motion`].
    pub(crate) fn moves(&mut self, tour: &mut Tour) {
        let stage = &mut *self.stage.get();
        tour.all("site badeline", stage.double.iter_mut().map(|it| &mut it.position));
        tour.all("chaser", stage.chasers.iter_mut().map(|it| &mut it.position));
        tour.all("site theo", stage.theo.iter_mut().map(|it| &mut it.position));
        tour.all("shard", stage.shards.iter_mut().map(|it| &mut it.position));
    }

    /// A copy with a stage of its own. Scripts do not come along: see
    /// [`crate::runtime::copy_whole`].
    pub(crate) fn copy(&self) -> OldSite {
        OldSite {
            stage: self.stage.copy(),
            early: self.early.clone(),
            late: self.late.clone(),
            cue: self.cue.clone(),
            skip: self.skip.clone(),
        }
    }

    /// Sets up a room. The save's session must already count it as visited.
    pub fn load(room: &Room, save: &SaveData, texts: Rc<Texts>) -> OldSite {
        let session = save.session();
        let shared = Shared(Rc::new(RefCell::new(Stage {
            texts,
            room: room.name.clone(),
            bounds: room.bounds,
            a_side: session.area.mode == AreaMode::Normal,
            confirm: false,
            cancel: false,
            camera: Point::default(),
            clock: 0.0,
            invincible: false,
            body: None,
            hides_player: false,
            light: 1.0,
            just_respawned: false,
            path: VecDeque::new(),
            mirror: None,
            shards: Vec::new(),
            double: None,
            chasers: Vec::new(),
            payphone: None,
            wire: None,
            theo: None,
            theo_was_new: session.flag(THEO_WAS_NEW),
            met_theo: save.flags.contains(MET_THEO),
            theo_knows_name: save.flags.contains(THEO_KNOWS_NAME),
            poem_read: session.flag(POEM_FLAG),
            selfie: None,
            page: None,
            cutscene: None,
            coming: None,
            textbox: None,
            cues: &[],
            fresh_textbox: false,
            zoom: Zoom::default(),
            wipe: None,
            leaving: false,
            anxiety: Anxiety::default(),
            wake_block: false,
            block_waking: false,
            learned: false,
            random: Random(0x9E37_79B9),
            actions: Vec::new(),
            early: Vec::new(),
            late: Vec::new(),
        })));

        for entity in &room.entities {
            let at = in_world(entity.position, room);
            let stage = &mut *shared.get();
            match entity.name.as_str() {
                "dreammirror" => {
                    let broken = session.inventory.dream_dash;
                    stage.mirror = Some(Mirror::new(at, broken, &mut stage.random));
                    if !broken {
                        stage.early.push(Box::pin(watch_mirror(shared.clone())));
                    }
                }
                "darkChaser" => {
                    let chaser = Chaser::new(at, stage.chasers.len());
                    stage.chasers.push(chaser);
                }
                "payphone" => {
                    stage.payphone = Some(Payphone::new(at, &mut stage.actions));
                }
                "wire" => {
                    stage.wire.get_or_insert(at);
                }
                "npc" if entity.attributes.text("npc").as_deref() == Some("theo_02_campfire") => {
                    stage.theo = Some(Theo {
                        position: at,
                        mirrored: false,
                        animation: Animation::new(&THEO_IDLE),
                        talker: (!session.flag(THEO_DONE)).then_some(Talker {
                            hover_time: 0.0,
                            cooldown: 0.0,
                            hovered: false,
                            lit: false,
                        }),
                        talks: session.counter(THEO_COUNTER),
                        taps: false,
                    });
                }
                _ => {}
            }
        }

        let visited = |room: &str| session.level_flags.contains(room);
        let stage = &mut *shared.get();
        if stage.a_side && (visited("11") || !visited("3")) {
            // She is not here yet, or no longer.
            stage.chasers.clear();
        } else if stage.a_side && room.name == "3" && !session.flag(INTRO_FLAG) {
            if let Some(her) = stage.chasers.first_mut() {
                her.visible = true;
                her.hair = false;
                her.moves.play("pretendDead");
                stage.actions.push(Action::SetMusic(None));
                // The scene comes with the room, before its script has a turn.
                stage.cutscene = Some(Cutscene::Badeline);
                stage.late.push(Box::pin(meet_badeline(shared.clone())));
            }
        } else {
            for her in &mut stage.chasers {
                her.scripts.push(Box::pin(chase(shared.clone(), her.index)));
            }
        }
        OldSite {
            stage: shared.clone(),
            early: Vec::new(),
            late: Vec::new(),
            cue: None,
            skip: None,
        }
    }

    /// CutsceneEntity.Added starts the scene before the clock. Its coroutine
    /// runs at the cutscene's depth, after the player.
    pub fn begin(&mut self, event: Event) -> bool {
        let has_payphone = self.stage.get().payphone.is_some();
        let stage = self.stage.clone();
        let (scene, script): (Cutscene, Script) = match event {
            Event::OldSiteDreamEnd if has_payphone => {
                (Cutscene::DreamPhonecall, Box::pin(answer_dream_phone(stage)))
            }
            Event::OldSiteEnd if has_payphone => (Cutscene::Ending, Box::pin(call_home(stage))),
            Event::Journal => (Cutscene::Poem, Box::pin(read_poem(stage))),
            _ => return false,
        };
        let mut stage = self.stage.get();
        stage.cutscene = Some(scene);
        stage.late.push(script);
        true
    }

    /// The mirror watcher, Theo and the phone have greater depth than the
    /// player. Scripts that they add start on the next tick.
    pub fn before_player(
        &mut self,
        player: &Player,
        world: &World,
        talk: bool,
        clock: f32,
        camera: Point,
    ) -> Vec<Action> {
        if player.state() == State::Dead {
            self.abandon();
        }
        {
            let stage = &mut *self.stage.get();
            stage.coming = None;
            self.early.append(&mut stage.early);
            // Depth-zero scenes precede a respawning player. IntroRespawnEnd
            // puts the player back at depth zero after those scenes, so they
            // still run first on the tick they give control back.
            if player.state() == State::Respawn {
                self.early.append(&mut stage.late);
            } else {
                self.late.append(&mut stage.late);
            }
            if !self.early.is_empty() || stage.mirror.is_some() || stage.theo.is_some() {
                stage.look(player, world);
            }
        }
        self.update_scenery(player.state(), talk, clock, camera);
        self.early.retain_mut(|script| !resume(script));
        self.stage.get().sound_theo();
        std::mem::take(&mut self.stage.get().actions)
    }

    /// The player's footprint, the cutscenes and Badeline follow movement.
    pub fn update(
        &mut self,
        input: Input<'_>,
        player: &Player,
        world: &World,
        traversal: &mut Traversal,
        portraits: &mut dyn Portraits,
    ) -> Vec<Action> {
        self.take_input(input, traversal);
        if let Some(double) = &mut self.stage.get().double {
            double.fresh = false;
        }
        if let Some(skip) = &mut self.skip {
            if resume(skip) {
                self.skip = None;
            }
            // The original stops everything during a skip but the hair.
            if let Some(double) = &mut self.stage.get().double {
                double.settle_hair();
            }
            return self.finish(traversal);
        }
        if player.state() == State::Dead {
            self.abandon();
        }
        self.stage.get().look(player, world);
        self.stage.get().touch_chasers();
        self.stage.get().leave_footprint(input);

        self.late.retain_mut(|script| !resume(script));
        self.stage.get().update_anxiety();
        self.update_textbox(portraits);
        self.stage.get().update_figures();
        self.update_chasers();
        self.stage.get().shards.retain_mut(Shard::update);
        self.finish(traversal)
    }

    fn take_input(&self, input: Input<'_>, traversal: &Traversal) {
        let mut stage = self.stage.get();
        stage.confirm = input.confirm;
        stage.cancel = input.cancel;
        stage.just_respawned = input.just_respawned;
        stage.camera = input.camera;
        stage.clock = input.clock;
        stage.invincible = input.invincible;
        stage.block_waking = traversal.is_waking();
    }

    /// The level will load the room again. Until then nobody acts but Badeline.
    fn abandon(&mut self) {
        self.early.clear();
        self.late.clear();
        self.cue = None;
        let mut stage = self.stage.get();
        stage.early.clear();
        stage.late.clear();
        stage.cutscene = None;
        stage.textbox = None;
    }

    /// The mirror, Theo and the payphone, which stand behind the player.
    fn update_scenery(&self, state: State, talk: bool, clock: f32, camera: Point) {
        let stage = &mut *self.stage.get();
        if let Some(mirror) = &mut stage.mirror {
            mirror.glass.update();
            let body = stage.body.expect("the mirror sees the player");
            let near = mirror.area.overlaps(body.hitbox) && !mirror.smashed;
            let steps = mirror.reflection.as_mut().is_some_and(|her| {
                let steps = her.moves.update();
                let feet = in_glass(her.offset);
                her.hair.update(feet, her.facing, her.scale.y, &her.moves);
                steps
            });
            if steps && near {
                let step = sound("event:/char/badeline/footstep", mirror.center());
                stage.actions.push(step);
            }
        }
        if let Some(body) = stage.body && stage.update_theo(body, state, talk) {
            let talk = Box::pin(talk_to_theo(self.stage.clone()));
            stage.early.push(talk);
        }
        if let Some(phone) = &mut stage.payphone {
            phone.update(clock, camera, &mut stage.random, &mut stage.actions);
        }
    }

    fn update_textbox(&mut self, portraits: &mut dyn Portraits) {
        // The cues change the stage, so the box leaves it meanwhile.
        let (mut textbox, cues) = {
            let mut stage = self.stage.get();
            if std::mem::take(&mut stage.fresh_textbox) {
                return;
            }
            let Some(textbox) = stage.textbox.take() else {
                return;
            };
            (textbox, stage.cues)
        };
        let mut talk = Talk {
            stage: &self.stage,
            cues,
            running: &mut self.cue,
            portraits,
        };
        textbox.update(DELTA, DELTA, &mut talk);
        self.stage.get().textbox = Some(textbox);
    }

    fn update_chasers(&self) {
        let count = self.stage.get().chasers.len();
        for index in 0..count {
            let mut scripts = {
                let stage = &mut *self.stage.get();
                let dead = stage.body.is_some_and(|body| body.dead);
                let her = &mut stage.chasers[index];
                if her.gone {
                    // BeforeUpdate removed the queued entity before this tick.
                    her.visible = false;
                    continue;
                }
                her.follow(dead, stage.clock, &stage.path, &mut stage.actions);
                std::mem::take(&mut her.scripts)
            };
            // They may add to her scripts, for the next tick.
            scripts.retain_mut(|script| !resume(script));
            let stage = &mut *self.stage.get();
            let her = &mut stage.chasers[index];
            scripts.append(&mut her.scripts);
            her.scripts = scripts;
            her.update_tweens(stage.clock, &mut stage.actions);
        }
    }

    /// What closes each tick, even while a cutscene is being skipped.
    fn finish(&self, traversal: &mut Traversal) -> Vec<Action> {
        let stage = &mut *self.stage.get();
        if std::mem::take(&mut stage.wake_block) {
            traversal.wake_dream_block();
        }
        if std::mem::take(&mut stage.learned) {
            traversal.learn_dream_dash();
        }
        if let Some(wipe) = &mut stage.wipe {
            wipe.update();
        }
        std::mem::take(&mut stage.actions)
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
        let mut stage = self.stage.get();
        stage.early.clear();
        stage.late.clear();
        stage.textbox = None;
        stage.anxiety = Anxiety::default();
        if cutscene == Cutscene::Ending {
            stage.actions.push(Action::StopGameplaySounds);
        }
        self.skip = Some(Box::pin(skip(self.stage.clone(), cutscene)));
        true
    }

    // What the level asks each tick

    pub fn in_cutscene(&self) -> Option<Cutscene> {
        self.stage.get().cutscene
    }

    pub fn skipping(&self) -> bool {
        self.skip.is_some()
    }

    /// The chapter is over but for the black closing in. Do not pause.
    pub fn leaving(&self) -> bool {
        self.stage.get().leaving
    }

    /// Whether the player stands where they can talk to Theo.
    pub fn can_talk(&self) -> bool {
        let stage = self.stage.get();
        let talker = stage.theo.as_ref().and_then(|theo| theo.talker.as_ref());
        talker.is_some_and(|talker| talker.hovered)
    }

    // For drawing. Each borrows the stage, so let go before the next update.

    /// The prompt to talk to Theo.
    pub fn prompt(&self) -> Option<Prompt> {
        let stage = self.stage.get();
        let theo = stage.theo.as_ref()?;
        theo.talker.as_ref().map(|talker| Prompt {
            at: point(theo.position.x, theo.position.y - 24.0),
            is_lit: talker.lit,
        })
    }

    /// The payphone's own frames show the player instead.
    pub fn hides_player(&self) -> bool {
        self.stage.get().hides_player
    }

    /// Opacity of the light that the player gives off.
    pub fn player_light(&self) -> f32 {
        self.stage.get().light.max(0.0)
    }

    pub fn zoom(&self) -> Zoom {
        self.stage.get().zoom
    }

    /// How much the screen warps, from [`ANXIETY_ORIGIN`].
    pub fn anxiety(&self) -> f32 {
        self.stage.get().anxiety.value
    }

    /// Opacity of the black over everything.
    pub fn darkness(&self) -> f32 {
        self.stage.get().wipe.map_or(0.0, Wipe::opacity)
    }

    /// All but this circle is black.
    pub fn spotlight(&self) -> Option<Spotlight> {
        self.stage.get().wipe.and_then(Wipe::spotlight)
    }

    /// Where the room's first wire starts, which its `Traversal` keeps still.
    /// It comes off the payphone at the end of the dream.
    pub fn wire_start(&self) -> Option<Point> {
        self.stage.get().wire
    }

    // The mirror, which draws itself

    /// The mirror sees the player after the scripts have changed their sprite.
    /// Returns the position of a reflected footstep.
    pub fn reflect_player(&mut self, player: &Player, animation: &str, camera: Point) -> Option<Point> {
        let mut stage = self.stage.get();
        let mirror = stage.mirror.as_mut()?;
        (player.state() != State::Dead && mirror.reflect(player, animation, camera))
            .then(|| mirror.center())
    }

    /// How far the player's sprite now squashes and stretches, in both cases
    /// more than zero. Call it each tick, once that has settled. The reflection
    /// copies it.
    pub fn set_player_scale(&mut self, scale: Vec2) {
        if let Some(mirror) = &mut self.stage.get().mirror
            && !mirror.smashed
            && mirror.follows
            && let Some(her) = &mut mirror.reflection
        {
            her.scale = scale;
        }
    }

    /// Whether [`OldSite::draw_mirror`] has a use for the room's reflection.
    pub fn reflects_room(&self) -> bool {
        self.stage.get().mirror.as_ref().is_some_and(|it| it.shards)
    }

    /// Draws the mirror and what it shows. It belongs right behind everything
    /// that stands in the room, in front of the background's tiles and decals.
    ///
    /// Once the room is [reflected](OldSite::reflects_room), `room` holds what
    /// the pieces can show: the player, people, berries and the like, but not
    /// Badeline, drawn on nothing at all. It is [`REFLECTED_WIDTH`] by
    /// [`REFLECTED_HEIGHT`] premultiplied pixels, and shows
    /// [`REFLECTED_MARGIN`] more than the view on each side.
    pub fn draw_mirror(&self, art: Art<'_>, room: &[[u8; 4]], frame: &mut Frame) {
        if let Some(mirror) = &self.stage.get().mirror {
            mirror.draw(art, room, &mut Canvas::of(frame));
        }
    }

    /// Draws the Badeline that a scene has placed, with her hair. She stands in
    /// front of the player.
    pub fn draw_double(&self, art: Art<'_>, frame: &mut Frame) {
        let stage = self.stage.get();
        let Some(her) = stage.double.as_ref().filter(|her| !her.fresh) else {
            return;
        };
        let view = art.view();
        let feet = point(her.position.x, her.position.y + her.float);
        let figure = Figure {
            corner: view,
            feet,
            facing: her.facing,
            scale: vec2(her.scale, her.scale),
            moves: &her.moves,
            hair: &her.hair,
        };
        figure.draw(art, &mut Canvas::of(frame));
    }

    /// Draws the glass that flies from the mirror, in front of the room.
    pub fn draw_shards(&self, art: Art<'_>, frame: &mut Frame) {
        for shard in &self.stage.get().shards {
            shard.draw(art, &mut Canvas::of(frame));
        }
    }

    pub fn draw_with<T>(&self, draw: impl FnOnce(Cast<'_>) -> T) -> T {
        let stage = self.stage.get();
        // The original hides these while the screen fades for a skip.
        let shows_papers = self.skip.is_none();
        draw(Cast {
            mirror: stage.mirror.as_ref(),
            theo: stage.theo.as_ref(),
            payphone: stage.payphone.as_ref(),
            double: stage.double.as_ref().filter(|her| !her.fresh),
            shards: &stage.shards,
            chasers: &stage.chasers,
            textbox: stage.textbox.as_ref(),
            selfie: stage.selfie.as_ref().filter(|_| shows_papers),
            page: stage.page.as_ref().filter(|_| shows_papers),
        })
    }
}

/// What [`OldSite::draw_with`] shows, back to front. The player goes in front
/// of the payphone and behind the double.
#[derive(Clone, Copy)]
pub struct Cast<'a> {
    pub mirror: Option<&'a Mirror>,
    pub theo: Option<&'a Theo>,
    pub payphone: Option<&'a Payphone>,
    pub double: Option<&'a Double>,
    pub shards: &'a [Shard],
    /// Draw those that are `visible`.
    pub chasers: &'a [Chaser],
    pub textbox: Option<&'a Textbox>,
    pub selfie: Option<&'a Selfie>,
    pub page: Option<&'a Page>,
}

impl Stage {
    fn look(&mut self, player: &Player, world: &World) {
        let (x, y) = player.position();
        let hitbox = rect(player.hitbox());
        self.body = Some(Body {
            x: x as f32,
            y: y as f32,
            hitbox,
            hurtbox: rect(player.hurtbox()),
            facing: player.facing,
            on_ground: world.ground_below(hitbox, 1, true).is_some(),
            wall_left: world.solid_at(hitbox.offset(-1, 0)).is_some(),
            wall_right: world.solid_at(hitbox.offset(1, 0)).is_some(),
            dead: player.state() == State::Dead,
        });
    }

    /// Returns whether the player starts to talk to him.
    fn update_theo(&mut self, body: Body, state: State, talk: bool) -> bool {
        let Some(theo) = &mut self.theo else {
            return false;
        };
        theo.animation.update();
        let Some(talker) = &mut theo.talker else {
            return false;
        };
        let (x, y) = (theo.position.x as i32, theo.position.y as i32);
        let distance = theo.position.x - body.x;
        talker.hovered = state == State::Normal
            && body.hitbox.overlaps(Rect::new(x - 20, y - 8, 100, 8))
            && body.on_ground
            && body.y < theo.position.y + 4.0
            && (distance.abs() <= 16.0 || body.facing.sign() == sign(distance));
        // The prompt keeps its look while a scene hides it.
        let shows = state != State::Dummy && self.textbox.is_none() && !body.dead;
        if talker.hovered {
            talker.hover_time += DELTA;
        } else if shows {
            talker.hover_time = 0.0;
        }
        let mut talks = false;
        if talker.hovered {
            if talk && talker.cooldown <= 0.0 {
                talker.cooldown = 0.1;
                talks = true;
            }
            talker.cooldown -= DELTA;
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
        if talks {
            if !self.met_theo || !self.theo_knows_name {
                theo.talks = -1;
                self.actions.push(Action::SetCounter(THEO_COUNTER, -1));
            }
            self.cutscene = Some(Cutscene::Theo);
        }
        talks
    }

    fn sound_theo(&mut self) {
        let Some(theo) = &mut self.theo else {
            return;
        };
        let taps = theo.animation.plays(&THEO_USE_PHONE);
        if taps != std::mem::replace(&mut theo.taps, taps) {
            self.actions.push(if taps {
                Action::StartSound {
                    voice: Voice::TheoTaps,
                    event: "event:/char/theo/phone_taps_loop",
                    at: theo.position,
                }
            } else {
                Action::StopSound(Voice::TheoTaps)
            });
        }
    }

    /// Badeline moves after the player, so they meet her where she last was.
    fn touch_chasers(&mut self) {
        let Some(body) = self.body.as_mut().filter(|body| !body.dead) else {
            return;
        };
        if self.invincible {
            return;
        }
        let mut chasers = self.chasers.iter();
        if let Some(her) = chasers.find(|her| !her.gone && her.touches(body.hurtbox)) {
            let (x, y) = (body.x - her.position.x, body.y - her.position.y);
            let length = x.hypot(y);
            let direction = if length == 0.0 {
                (0.0, 0.0)
            } else {
                (x / length, y / length)
            };
            // She laughs in this very tick.
            body.dead = true;
            let kill = Effect::Kill { direction };
            self.actions.push(Action::Effect(kill));
        }
    }

    /// Records the player for Badeline to follow.
    fn leave_footprint(&mut self, input: Input<'_>) {
        let Some(body) = self.body.filter(|body| !body.dead) else {
            return;
        };
        if self.chasers.is_empty() {
            return;
        }
        let clock = self.clock;
        self.path
            .retain(|print| clock - print.clock <= PATH_SECONDS);
        self.path.push_back(Footprint {
            position: body.position(),
            clock,
            facing: body.facing,
            animation: badeline_animation(input.animation),
            // The original has room for five.
            sounds: input
                .sounds
                .iter()
                .filter_map(badeline_echo)
                .take(5)
                .collect(),
        });
    }

    fn update_anxiety(&mut self) {
        if self.cutscene != Some(Cutscene::Badeline) {
            return;
        }
        let anxiety = &mut self.anxiety;
        anxiety.angle += TAU * 0.3 * DELTA;
        anxiety.level = approach(anxiety.level, anxiety.target, 2.5 * DELTA);
        if calc::scene_interval(self.clock, DELTA, 0.1) {
            anxiety.jitter = lerp(-0.1, 0.1, self.random.next());
        }
        let wave = anxiety.jitter + anxiety.angle.sin() * 0.3;
        anxiety.value = anxiety.level * wave.max(0.0);
    }

    /// Those that a scene adds, which come after it in each tick. Each first
    /// moves on the tick after it appears, but for a photo's filter.
    fn update_figures(&mut self) {
        let speaker = self.textbox.as_ref().and_then(Textbox::portrait);
        if let Some(double) = &mut self.double
            && !double.fresh
            && double.update(speaker)
        {
            let step = sound("event:/char/badeline/footstep", double.position);
            self.actions.push(step);
        }
        if let Some(selfie) = &mut self.selfie {
            if let Some(tween) = &mut selfie.filtering {
                let percent = tween.update().unwrap_or_default();
                let width = Selfie::SIZE * sine_in_out(percent);
                selfie.filter = width.round_ties_even() as i32;
                if tween.is_done() {
                    selfie.filtering = None;
                }
            }
            if selfie.waiting {
                selfie.timer += DELTA;
            }
        }
        if let Some(page) = &mut self.page {
            page.timer += DELTA;
        }
        if let Some(phone) = &mut self.payphone
            && let Some(tween) = &mut phone.glowing
        {
            phone.glow = tween.update().unwrap_or(phone.glow);
            if tween.is_done() {
                phone.glowing = None;
            }
        }
    }
}

/// Badeline's version of the player's sound, if she has one.
fn badeline_echo(echo: &Echo) -> Option<Echo> {
    let event = if echo.event == "event:/game/general/assist_screenbottom" {
        echo.event.clone()
    } else {
        let name = echo.event.strip_prefix("event:/char/madeline/")?;
        format!(
            "event:/char/badeline/{}",
            name.replace("madeline", "badeline")
        )
    };
    Some(Echo {
        event,
        ..echo.clone()
    })
}

/// Where the player was `ago` seconds before `clock`, or `None` if the path
/// does not go back that far.
fn footprint(path: &VecDeque<Footprint>, clock: f32, ago: f32) -> Option<&Footprint> {
    let index = path.iter().position(|print| clock - print.clock <= ago)?;
    let print = &path[index];
    // Without an older one, this may be the start of the path.
    (index > 0 || ago - (clock - print.clock) < 0.02).then_some(print)
}

impl Chaser {
    fn follow(
        &mut self,
        dead: bool,
        clock: f32,
        path: &VecDeque<Footprint>,
        actions: &mut Vec<Action>,
    ) {
        if dead && self.watches {
            self.moves.play("laugh");
            self.offset.x = self.hover_time.sin() * 4.0;
            self.hovers = true;
            self.hover_time += DELTA * 2.0;
            self.laughs = true;
            self.stop_loops(actions);
            self.trail(clock, actions);
        } else if self.follows
            && let Some(print) = footprint(path, clock, CHASE_DELAY + self.spacing())
        {
            self.position = approach_point(self.position, print.position, 500.0 * DELTA);
            if !self.aloof {
                if let Some(animation) = print.animation {
                    self.moves.copy(animation);
                }
                self.turn(print.facing.sign());
            }
            for echo in &print.sounds {
                self.echo(echo, actions);
            }
            self.trail(clock, actions);
        }
        if self.hovers {
            self.hover_time += DELTA;
            self.offset.y = (self.hover_time * 2.0).sin() * 4.0;
        } else {
            self.offset.y = approach(self.offset.y, 0.0, 4.0 * DELTA);
        }
        self.moves.update();
    }

    fn update_tweens(&mut self, clock: f32, actions: &mut Vec<Action>) {
        if let Some(tween) = &mut self.appearing {
            if let Some(percent) = tween.update() {
                self.alpha = cube_in(percent);
                self.scale = point(self.alpha, self.alpha);
            }
            if tween.is_done() {
                self.appearing = None;
            }
        }
        if let Some((mut tween, from, to)) = self.approaching.take() {
            if let Some(percent) = tween.update() {
                self.position = lerp_point(from, to, cube_in(percent));
                if to.x != from.x {
                    self.turn(sign(to.x - from.x));
                }
                self.trail(clock, actions);
            }
            if !tween.is_done() {
                self.approaching = Some((tween, from, to));
            }
        }
    }

    fn trail(&self, clock: f32, actions: &mut Vec<Action>) {
        if calc::scene_interval(clock, DELTA, 0.1) {
            actions.push(Action::Trail { chaser: self.index });
        }
    }
}
